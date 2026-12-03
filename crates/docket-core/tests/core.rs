use std::{
    collections::VecDeque,
    fs,
    io::{Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
    thread,
};

#[cfg(unix)]
use std::os::unix::fs::{PermissionsExt, symlink};

use docket_core::{
    CLAUDE_CODE_PROVIDER_KIND, DocketCore, DocketError, ModelInvocationInput, ModelProfileInput,
    ModelRuntime, ModelRuntimeRequest, ModelRuntimeResponse, NoteChatInput, RouteInboxItemInput,
};
use futures_util::future::BoxFuture;
use serde_json::json;
use tempfile::tempdir;

#[cfg(unix)]
#[test]
fn docket_repairs_private_directory_and_database_modes() {
    let parent = tempdir().expect("temporary Docket parent");
    let data_dir = parent.path().join("docket");
    fs::create_dir(&data_dir).expect("create permissive Docket directory");
    fs::set_permissions(&data_dir, fs::Permissions::from_mode(0o755))
        .expect("make Docket directory permissive");
    let database = data_dir.join("docket.sqlite3");
    fs::write(&database, []).expect("create permissive Docket database");
    fs::set_permissions(&database, fs::Permissions::from_mode(0o644))
        .expect("make Docket database permissive");

    let core = DocketCore::open(&data_dir).expect("open Docket securely");
    assert_eq!(
        fs::metadata(&data_dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(&database).unwrap().permissions().mode() & 0o777,
        0o600
    );

    let keeper = rusqlite::Connection::open(core.db_path()).expect("open sidecar keeper");
    keeper
        .execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE private_mode_probe (value INTEGER NOT NULL);
             INSERT INTO private_mode_probe (value) VALUES (1);",
        )
        .expect("create Docket WAL and SHM");
    for suffix in ["-wal", "-shm"] {
        let sidecar = data_dir.join(format!("docket.sqlite3{suffix}"));
        fs::set_permissions(&sidecar, fs::Permissions::from_mode(0o644))
            .expect("make Docket sidecar permissive");
    }
    core.list_notes(false)
        .expect("reopen Docket connection and repair sidecars");
    for suffix in ["-wal", "-shm"] {
        assert_eq!(
            fs::metadata(data_dir.join(format!("docket.sqlite3{suffix}")))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
}

#[cfg(unix)]
#[test]
fn docket_rejects_symlinked_storage_database_and_sidecar_paths() {
    let parent = tempdir().expect("temporary Docket parent");
    let real_root = parent.path().join("real-docket");
    fs::create_dir(&real_root).expect("create real Docket root");
    let linked_root = parent.path().join("linked-docket");
    symlink(&real_root, &linked_root).expect("symlink Docket root");
    assert!(matches!(
        DocketCore::open(&linked_root),
        Err(DocketError::Io(_))
    ));

    let data_dir = parent.path().join("docket");
    fs::create_dir(&data_dir).expect("create Docket directory");
    let outside = parent.path().join("outside.sqlite3");
    fs::write(&outside, []).expect("create outside database");
    let database = data_dir.join("docket.sqlite3");
    symlink(&outside, &database).expect("symlink Docket database");
    assert!(matches!(
        DocketCore::open(&data_dir),
        Err(DocketError::Io(_))
    ));

    fs::remove_file(&database).expect("remove Docket database symlink");
    DocketCore::open(&data_dir).expect("create real Docket database");
    let wal = data_dir.join("docket.sqlite3-wal");
    symlink(&outside, &wal).expect("symlink Docket WAL");
    assert!(matches!(
        DocketCore::open(&data_dir),
        Err(DocketError::Io(_))
    ));
}

#[derive(Debug)]
struct FakeModelRuntime {
    ready: bool,
    responses: Mutex<VecDeque<String>>,
    requests: Mutex<Vec<ModelRuntimeRequest>>,
}

impl FakeModelRuntime {
    fn new(ready: bool, responses: impl IntoIterator<Item = String>) -> Self {
        Self {
            ready,
            responses: Mutex::new(responses.into_iter().collect()),
            requests: Mutex::new(Vec::new()),
        }
    }

    fn requests(&self) -> Vec<ModelRuntimeRequest> {
        self.requests.lock().expect("runtime requests").clone()
    }
}

impl ModelRuntime for FakeModelRuntime {
    fn is_ready(&self, provider_kind: &str) -> bool {
        self.ready && provider_kind == CLAUDE_CODE_PROVIDER_KIND
    }

    fn invoke(
        &self,
        request: ModelRuntimeRequest,
    ) -> BoxFuture<'static, docket_core::Result<ModelRuntimeResponse>> {
        self.requests
            .lock()
            .expect("record runtime request")
            .push(request);
        let response = self
            .responses
            .lock()
            .expect("runtime responses")
            .pop_front()
            .expect("fake runtime response");
        Box::pin(async move { Ok(ModelRuntimeResponse { text: response }) })
    }
}

#[test]
fn notes_persist_with_revisions_search_and_backlinks() {
    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");

    let alpha = core
        .create_note(
            "Alpha",
            "Alpha links to [[Beta]] and contains a #work marker.",
            "user",
            "desktop",
            "manual",
        )
        .expect("create Alpha");
    let beta = core
        .create_note(
            "Beta",
            "Durable retrieval target",
            "user",
            "desktop",
            "manual",
        )
        .expect("create Beta");

    let alpha = core.get_note(&alpha.note.summary.id).expect("reload Alpha");
    assert_eq!(alpha.outgoing_links.len(), 1);
    assert_eq!(
        alpha.outgoing_links[0].to_note_id.as_deref(),
        Some(beta.note.summary.id.as_str())
    );
    assert_eq!(alpha.note.summary.tags, vec!["work"]);

    let beta = core.get_note(&beta.note.summary.id).expect("reload Beta");
    assert_eq!(beta.backlinks.len(), 1);
    assert_eq!(beta.backlinks[0].from_note_title, "Alpha");

    let updated = core
        .update_note(
            &alpha.note.summary.id,
            "Alpha",
            "Alpha now contains the rareword and still links to [[Beta]].",
            alpha.note.summary.revision,
            "user",
            "desktop",
            "manual edit",
        )
        .expect("update Alpha");
    assert_eq!(updated.note.summary.revision, 2);
    assert_eq!(updated.revisions.len(), 2);
    assert_eq!(core.search("rareword", 10).expect("search").len(), 1);

    let conflict = core.update_note(
        &alpha.note.summary.id,
        "Stale edit",
        "This edit was based on revision one.",
        1,
        "agent",
        "codex",
        "MCP update",
    );
    assert!(matches!(conflict, Err(DocketError::Conflict(_))));

    drop(core);
    let reopened = DocketCore::open(directory.path()).expect("reopen Docket");
    assert_eq!(reopened.list_notes(false).expect("list notes").len(), 2);
}

#[test]
fn quick_capture_creates_and_appends_to_one_inbox_note() {
    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");

    let first = core
        .capture_to_inbox(
            "Remember the customer follow-up.",
            "user",
            "desktop",
            "desktop:quick-capture",
        )
        .expect("create Inbox capture");
    assert_eq!(first.note.summary.title, "Inbox");
    assert_eq!(first.note.summary.note_kind, "system");
    assert_eq!(first.note.summary.source_kind, "system");
    assert_eq!(first.note.source_path.as_deref(), Some("docket://inbox"));
    assert_eq!(first.note.summary.entry_date, None);
    assert_eq!(first.note.summary.revision, 1);
    assert_eq!(first.note.body, "- Remember the customer follow-up.");

    let second = core
        .capture_to_inbox(
            "Draft the outline\nwith the launch evidence.",
            "user",
            "desktop",
            "desktop:quick-capture",
        )
        .expect("append Inbox capture");
    assert_eq!(second.note.summary.id, first.note.summary.id);
    assert_eq!(second.note.summary.revision, 2);
    assert_eq!(
        second.note.body,
        "- Remember the customer follow-up.\n- Draft the outline\n  with the launch evidence."
    );
    assert_eq!(
        core.list_notes(false)
            .expect("list active notes")
            .iter()
            .filter(|note| note.title.eq_ignore_ascii_case("Inbox"))
            .count(),
        1
    );
    assert!(
        core.search("launch evidence", 10)
            .expect("managed capture source stays out of global search")
            .is_empty()
    );

    let mut inbox_items = core.bootstrap().expect("bootstrap").inbox_items;
    inbox_items.sort_by_key(|item| item.inbox_note_revision);
    assert_eq!(inbox_items.len(), 2);
    assert_eq!(inbox_items[0].body, "Remember the customer follow-up.");
    assert_eq!(inbox_items[0].status, "open");
    assert_eq!(inbox_items[0].inbox_note_id, first.note.summary.id);
    assert_eq!(inbox_items[0].inbox_note_revision, 1);
    assert_eq!(inbox_items[0].actor_kind, "user");
    assert_eq!(inbox_items[0].actor_id, "desktop");
    assert_eq!(inbox_items[0].provenance, "desktop:quick-capture");
    assert_eq!(
        inbox_items[1].body,
        "Draft the outline\nwith the launch evidence."
    );
    assert_eq!(inbox_items[1].inbox_note_revision, 2);

    drop(core);
    let reopened = DocketCore::open(directory.path()).expect("reopen Docket");
    assert_eq!(
        reopened
            .list_inbox_items(Some("open"))
            .expect("persistent open captures")
            .len(),
        2
    );
}

#[test]
fn quick_capture_does_not_commandeer_a_user_note_named_inbox() {
    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");
    let user_note = core
        .create_note(
            "Inbox",
            "Personal notes that must remain mine.",
            "user",
            "desktop",
            "manual create",
        )
        .expect("create ordinary Inbox note");

    let source = core
        .capture_to_inbox(
            "A separate quick capture.",
            "user",
            "desktop",
            "desktop:quick-capture",
        )
        .expect("capture without commandeering user note");
    assert_ne!(source.note.summary.id, user_note.note.summary.id);
    assert_eq!(source.note.summary.title, "Inbox 2");
    assert_eq!(source.note.summary.note_kind, "system");
    assert_eq!(source.note.summary.source_kind, "system");
    assert_eq!(source.note.source_path.as_deref(), Some("docket://inbox"));

    let preserved = core
        .get_note(&user_note.note.summary.id)
        .expect("read preserved user note");
    assert_eq!(preserved.note.summary.title, "Inbox");
    assert_eq!(preserved.note.summary.note_kind, "note");
    assert_eq!(preserved.note.summary.source_kind, "manual");
    assert_eq!(preserved.note.body, "Personal notes that must remain mine.");

    let second = core
        .capture_to_inbox(
            "Another separate capture.",
            "user",
            "desktop",
            "desktop:quick-capture",
        )
        .expect("reuse marked system source");
    assert_eq!(second.note.summary.id, source.note.summary.id);
    assert_eq!(second.note.summary.title, "Inbox 2");
    assert!(second.note.body.contains("Another separate capture."));
    assert_eq!(
        core.get_note(&user_note.note.summary.id)
            .expect("user note remains unchanged")
            .note
            .body,
        "Personal notes that must remain mine."
    );
}

#[test]
fn managed_inbox_and_task_source_notes_are_excluded_from_global_search() {
    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");
    let inbox_source = core
        .capture_to_inbox(
            "singularnebula capture content",
            "user",
            "desktop",
            "desktop:quick-capture",
        )
        .expect("create managed Inbox source");
    assert!(
        core.search("singularnebula", 20)
            .expect("search open capture")
            .iter()
            .all(|result| result.id != inbox_source.note.summary.id)
    );

    let item = core
        .list_inbox_items(Some("open"))
        .expect("list open capture")
        .pop()
        .expect("captured item");
    let routed = core
        .route_inbox_item(
            &RouteInboxItemInput {
                item_id: item.id,
                destination_kind: "note".into(),
                title: Some("Nebula reference".into()),
                body: None,
                due_at: None,
                category: None,
                entry_date: None,
            },
            "user",
            "desktop",
            "inbox:route",
        )
        .expect("route capture to visible note");
    let routed_note_id = routed.item.routed_to_id.as_deref().expect("routed note ID");
    let routed_results = core
        .search("singularnebula", 20)
        .expect("search routed capture");
    assert!(
        routed_results
            .iter()
            .any(|result| result.id == routed_note_id)
    );
    assert!(
        routed_results
            .iter()
            .all(|result| result.id != inbox_source.note.summary.id)
    );

    let task = core
        .create_task(
            "Review auroracascade evidence",
            "",
            None,
            None,
            None,
            "user",
            "desktop",
            "task:direct",
        )
        .expect("create managed task source");
    let task_results = core
        .search("auroracascade", 20)
        .expect("search task phrase");
    assert!(
        task_results
            .iter()
            .any(|result| result.kind == "knowledge" && result.id == task.id)
    );
    assert!(
        task_results
            .iter()
            .all(|result| !(result.kind == "note" && result.note_id == task.note_id))
    );
}

#[test]
fn managed_inbox_and_task_sources_do_not_leak_into_the_graph() {
    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");
    let user_inbox = core
        .create_note(
            "Inbox",
            "A user-owned note must remain in the graph.",
            "user",
            "desktop",
            "manual create",
        )
        .expect("create user Inbox note");
    let inbox_source = core
        .capture_to_inbox(
            "Managed graph content linking to [[Managed Ghost Target]].",
            "user",
            "desktop",
            "desktop:quick-capture",
        )
        .expect("create managed Inbox source");
    let linker = core
        .create_note(
            "User linker",
            &format!("A user link to [[{}]].", inbox_source.note.summary.title),
            "user",
            "desktop",
            "manual create",
        )
        .expect("create link targeting managed source");
    let task = core
        .create_task(
            "Retained graph task",
            "Task knowledge stays visible.",
            None,
            None,
            None,
            "user",
            "desktop",
            "task:direct",
        )
        .expect("create task with managed source");
    let dismissed_task = core
        .create_task(
            "Dismissed graph task",
            "This task and its relation must disappear.",
            None,
            None,
            None,
            "user",
            "desktop",
            "task:direct",
        )
        .expect("create task to dismiss");
    core.update_knowledge_item(
        &dismissed_task.id,
        "dismissed",
        "user",
        "desktop",
        "task:dismiss",
    )
    .expect("dismiss graph task");
    let relation_id = "relation_dismissed_graph_task";
    let connection = rusqlite::Connection::open(core.db_path()).expect("open relation fixture");
    connection
        .execute(
            "INSERT INTO relations
             (id, workspace_id, from_kind, from_id, from_title, to_kind, to_id, to_title,
              relation_type, provenance, created_at)
             VALUES (?1, 'workspace_default', 'knowledge', ?2, ?3, 'note', ?4, ?5,
                     'related_to', 'test:graph-relation', ?6)",
            rusqlite::params![
                relation_id,
                dismissed_task.id,
                dismissed_task.title,
                linker.note.summary.id,
                linker.note.summary.title,
                dismissed_task.created_at
            ],
        )
        .expect("insert relation from dismissed task");
    drop(connection);

    let graph = core.graph().expect("build filtered graph");
    assert!(
        graph
            .nodes
            .iter()
            .any(|node| node.id == user_inbox.note.summary.id)
    );
    assert!(
        graph
            .nodes
            .iter()
            .any(|node| node.id == linker.note.summary.id)
    );
    assert!(
        graph
            .nodes
            .iter()
            .any(|node| node.id == task.id && node.kind == "task")
    );
    for managed_id in [&inbox_source.note.summary.id, &task.note_id] {
        assert!(graph.nodes.iter().all(|node| &node.id != managed_id));
        assert!(
            graph
                .edges
                .iter()
                .all(|edge| &edge.from != managed_id && &edge.to != managed_id)
        );
    }
    assert!(
        graph
            .nodes
            .iter()
            .all(|node| node.label != "Managed Ghost Target")
    );
    assert!(graph.nodes.iter().all(|node| node.id != dismissed_task.id));
    assert!(graph.edges.iter().all(|edge| {
        edge.id != relation_id && edge.from != dismissed_task.id && edge.to != dismissed_task.id
    }));
}

#[test]
fn inbox_items_can_be_routed_or_archived_with_valid_destinations() {
    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");
    core.capture_to_inbox(
        "Turn this into a task.",
        "user",
        "desktop",
        "desktop:quick-capture",
    )
    .expect("capture task thought");
    core.capture_to_inbox(
        "This can be discarded.",
        "user",
        "desktop",
        "desktop:quick-capture",
    )
    .expect("capture disposable thought");
    let items = core
        .list_inbox_items(Some("open"))
        .expect("list open inbox items");
    let routed_item = items
        .iter()
        .find(|item| item.body.contains("task"))
        .expect("routable inbox item");
    let archived_item = items
        .iter()
        .find(|item| item.body.contains("discarded"))
        .expect("archivable inbox item");
    let task = core
        .create_task(
            "Follow up",
            "Created while processing Inbox.",
            Some("2026-09-01"),
            None,
            None,
            "user",
            "desktop",
            "inbox:route",
        )
        .expect("create routed task");

    let routed = core
        .update_inbox_item(&routed_item.id, "routed", Some("task"), Some(&task.id))
        .expect("route inbox item");
    assert_eq!(routed.status, "routed");
    assert_eq!(routed.routed_to_kind.as_deref(), Some("task"));
    assert_eq!(routed.routed_to_id.as_deref(), Some(task.id.as_str()));

    let archived = core
        .update_inbox_item(&archived_item.id, "archived", None, None)
        .expect("archive inbox item");
    assert_eq!(archived.status, "archived");
    let bootstrap_items = core.bootstrap().expect("bootstrap").inbox_items;
    assert_eq!(bootstrap_items.len(), 1);
    assert_eq!(bootstrap_items[0].id, archived_item.id);
    assert_eq!(bootstrap_items[0].status, "archived");
    assert!(matches!(
        core.update_inbox_item(
            &routed_item.id,
            "routed",
            Some("task"),
            Some("missing-task")
        ),
        Err(DocketError::NotFound(_))
    ));
    assert!(matches!(
        core.update_inbox_item(&routed_item.id, "archived", Some("task"), Some(&task.id)),
        Err(DocketError::Validation(_))
    ));
}

#[test]
fn atomic_inbox_route_is_idempotent_and_rolls_back_failed_destinations() {
    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");
    core.capture_to_inbox(
        "Plan the release\nInclude the migration evidence.",
        "user",
        "desktop",
        "desktop:quick-capture",
    )
    .expect("capture task candidate");
    let item = core
        .list_inbox_items(Some("open"))
        .expect("list open Inbox items")
        .pop()
        .expect("captured Inbox item");
    let route = RouteInboxItemInput {
        item_id: item.id.clone(),
        destination_kind: "task".into(),
        title: None,
        body: None,
        due_at: Some("2026-09-04".into()),
        category: Some("  Work  ".into()),
        entry_date: None,
    };

    let first = core
        .route_inbox_item(&route, "user", "desktop", "inbox:route")
        .expect("route Inbox item to task");
    assert!(!first.replayed);
    assert_eq!(first.item.status, "routed");
    assert_eq!(first.item.routed_to_kind.as_deref(), Some("task"));
    let destination_id = first
        .item
        .routed_to_id
        .clone()
        .expect("task destination ID");
    let tasks = core
        .list_knowledge_items(Some("task"), Some("open"))
        .expect("list routed task");
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].id, destination_id);
    assert_eq!(tasks[0].title, "Plan the release");
    assert_eq!(tasks[0].body, "Include the migration evidence.");
    assert_eq!(tasks[0].due_at.as_deref(), Some("2026-09-04"));
    assert_eq!(tasks[0].category.as_deref(), Some("Work"));

    let retry = core
        .route_inbox_item(&route, "user", "desktop", "inbox:route:retry")
        .expect("return existing task on stale retry");
    assert!(retry.replayed);
    assert_eq!(
        retry.item.routed_to_id.as_deref(),
        Some(destination_id.as_str())
    );
    assert_eq!(
        core.list_knowledge_items(Some("task"), Some("open"))
            .expect("no duplicate task")
            .len(),
        1
    );

    let conflicting = RouteInboxItemInput {
        destination_kind: "note".into(),
        ..route.clone()
    };
    assert!(matches!(
        core.route_inbox_item(&conflicting, "user", "desktop", "inbox:route"),
        Err(DocketError::Conflict(_))
    ));

    core.capture_to_inbox(
        "A route that must fail atomically.",
        "user",
        "desktop",
        "desktop:quick-capture",
    )
    .expect("capture invalid task candidate");
    let failed_item = core
        .list_inbox_items(Some("open"))
        .expect("list remaining open item")
        .into_iter()
        .find(|candidate| candidate.body.contains("fail atomically"))
        .expect("invalid task candidate");
    let invalid = RouteInboxItemInput {
        item_id: failed_item.id.clone(),
        destination_kind: "task".into(),
        title: None,
        body: None,
        due_at: Some("next week".into()),
        category: None,
        entry_date: None,
    };
    assert!(matches!(
        core.route_inbox_item(&invalid, "user", "desktop", "inbox:route"),
        Err(DocketError::Validation(_))
    ));
    assert_eq!(
        core.list_inbox_items(Some("open"))
            .expect("failed route leaves item open")
            .into_iter()
            .filter(|candidate| candidate.id == failed_item.id)
            .count(),
        1
    );
    assert_eq!(
        core.list_knowledge_items(Some("task"), Some("open"))
            .expect("failed route creates no task")
            .len(),
        1
    );
}

#[test]
fn atomic_inbox_route_creates_notes_journal_entries_and_archival() {
    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");
    for body in [
        "A useful reference note.",
        "What I learned today.",
        "A disposable thought.",
    ] {
        core.capture_to_inbox(body, "user", "desktop", "desktop:quick-capture")
            .expect("capture routable Inbox item");
    }
    let items = core
        .list_inbox_items(Some("open"))
        .expect("list routable Inbox items");
    let find_item = |needle: &str| {
        items
            .iter()
            .find(|item| item.body.contains(needle))
            .expect("matching Inbox item")
            .clone()
    };

    let note_item = find_item("reference");
    let note_route = RouteInboxItemInput {
        item_id: note_item.id,
        destination_kind: "note".into(),
        title: Some("Reference for later".into()),
        body: None,
        due_at: None,
        category: None,
        entry_date: None,
    };
    let note_result = core
        .route_inbox_item(&note_route, "user", "desktop", "inbox:route")
        .expect("route Inbox item to note");
    let note = core
        .get_note(
            note_result
                .item
                .routed_to_id
                .as_deref()
                .expect("note destination ID"),
        )
        .expect("read routed note");
    assert_eq!(note.note.summary.title, "Reference for later");
    assert_eq!(note.note.body, "A useful reference note.");
    core.archive_note(&note.note.summary.id, "user", "desktop")
        .expect("archive routed note destination");
    assert!(matches!(
        core.route_inbox_item(&note_route, "user", "desktop", "inbox:route:retry"),
        Err(DocketError::Conflict(_))
    ));

    let journal_item = find_item("learned");
    let journal_route = RouteInboxItemInput {
        item_id: journal_item.id,
        destination_kind: "journal".into(),
        title: None,
        body: None,
        due_at: None,
        category: None,
        entry_date: Some("2026-08-30".into()),
    };
    let journal_result = core
        .route_inbox_item(&journal_route, "user", "desktop", "inbox:route")
        .expect("route Inbox item to journal");
    let journal = core
        .get_note(
            journal_result
                .item
                .routed_to_id
                .as_deref()
                .expect("journal destination ID"),
        )
        .expect("read routed journal");
    assert_eq!(journal.note.summary.note_kind, "journal");
    assert_eq!(
        journal.note.summary.entry_date.as_deref(),
        Some("2026-08-30")
    );
    assert_eq!(journal.note.body, "What I learned today.");

    let archive_item = find_item("disposable");
    let archive_route = RouteInboxItemInput {
        item_id: archive_item.id,
        destination_kind: "archive".into(),
        title: None,
        body: None,
        due_at: None,
        category: None,
        entry_date: None,
    };
    let archived = core
        .route_inbox_item(&archive_route, "user", "desktop", "inbox:archive")
        .expect("archive Inbox item");
    assert_eq!(archived.item.status, "archived");
    assert!(archived.item.routed_to_kind.is_none());
    assert!(archived.item.routed_to_id.is_none());
    let archive_retry = core
        .route_inbox_item(&archive_route, "user", "desktop", "inbox:archive:retry")
        .expect("idempotently retry Inbox archival");
    assert!(archive_retry.replayed);
}

#[test]
fn docket_managed_inbox_and_task_sources_reject_direct_mutation() {
    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");
    let inbox = core
        .capture_to_inbox(
            "Protected Inbox source.",
            "user",
            "desktop",
            "desktop:quick-capture",
        )
        .expect("create managed Inbox source");
    let task = core
        .create_task(
            "Protected task source",
            "",
            None,
            None,
            None,
            "user",
            "desktop",
            "task:direct",
        )
        .expect("create managed task source");
    let task_source = core.get_note(&task.note_id).expect("read task source");

    for source in [&inbox, &task_source] {
        assert!(matches!(
            core.update_note(
                &source.note.summary.id,
                "Corrupted system source",
                "This must not be written.",
                source.note.summary.revision,
                "mcp",
                "caller",
                "direct mutation"
            ),
            Err(DocketError::Conflict(_))
        ));
        assert!(matches!(
            core.archive_note(&source.note.summary.id, "mcp", "caller"),
            Err(DocketError::Conflict(_))
        ));
        let unchanged = core
            .get_note(&source.note.summary.id)
            .expect("managed source remains readable");
        assert_eq!(
            unchanged.note.summary.revision,
            source.note.summary.revision
        );
        assert_eq!(unchanged.note.body, source.note.body);
        assert!(!unchanged.note.summary.archived);
    }
}

#[test]
fn journal_entries_are_date_unique_validated_and_persistent() {
    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");
    let first = core
        .get_or_create_journal_entry("2026-08-30", "user", "desktop", "journal:open")
        .expect("create journal entry");
    assert_eq!(first.note.summary.note_kind, "journal");
    assert_eq!(first.note.summary.entry_date.as_deref(), Some("2026-08-30"));
    assert_eq!(first.note.summary.revision, 1);

    let same = core
        .get_or_create_journal_entry("2026-08-30", "user", "desktop", "journal:open")
        .expect("reuse journal entry");
    assert_eq!(same.note.summary.id, first.note.summary.id);
    assert_eq!(same.note.summary.revision, 1);
    let updated = core
        .update_note(
            &first.note.summary.id,
            &first.note.summary.title,
            "Today I made Docket more useful.",
            first.note.summary.revision,
            "user",
            "desktop",
            "journal:edit",
        )
        .expect("write journal entry");
    assert_eq!(updated.note.summary.note_kind, "journal");
    assert_eq!(
        updated.note.summary.entry_date.as_deref(),
        Some("2026-08-30")
    );
    assert!(matches!(
        core.get_or_create_journal_entry("2026-02-30", "user", "desktop", "journal:open"),
        Err(DocketError::Validation(_))
    ));

    drop(core);
    let reopened = DocketCore::open(directory.path()).expect("reopen Docket");
    let persistent = reopened
        .get_or_create_journal_entry("2026-08-30", "user", "desktop", "journal:open")
        .expect("open persistent journal entry");
    assert_eq!(persistent.note.summary.id, first.note.summary.id);
    assert_eq!(persistent.note.summary.revision, 2);
    assert_eq!(persistent.note.body, "Today I made Docket more useful.");
    assert_eq!(
        reopened
            .list_notes(true)
            .expect("list all notes")
            .iter()
            .filter(|note| note.note_kind == "journal"
                && note.entry_date.as_deref() == Some("2026-08-30"))
            .count(),
        1
    );
}

#[test]
fn direct_tasks_persist_details_status_due_date_and_system_source() {
    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");
    let task = core
        .create_task(
            "Book dentist appointment",
            "Call the clinic near home.",
            Some("2026-09-03"),
            Some("  Health  "),
            None,
            "user",
            "desktop",
            "task:direct",
        )
        .expect("create direct task");
    assert_eq!(task.kind, "task");
    assert_eq!(task.status, "open");
    assert_eq!(task.due_at.as_deref(), Some("2026-09-03"));
    assert_eq!(task.category.as_deref(), Some("Health"));
    assert_eq!(task.provenance, "task:direct");
    let source = core.get_note(&task.note_id).expect("read task source note");
    assert_eq!(source.note.summary.note_kind, "system");
    assert_eq!(source.note.summary.source_kind, "system");
    assert_eq!(source.note.summary.revision, task.source_revision);
    assert!(source.note.body.contains("Book dentist appointment"));
    assert!(
        source
            .note
            .body
            .contains(&format!("docket-task:{}", task.id))
    );

    let updated = core
        .update_task(
            &task.id,
            "Book annual dentist appointment",
            "Use the clinic near home.",
            "done",
            Some("2026-09-03"),
            Some("Personal admin"),
            None,
            "user",
            "desktop",
            "task:edit",
        )
        .expect("update direct task");
    assert_eq!(updated.title, "Book annual dentist appointment");
    assert_eq!(updated.body, "Use the clinic near home.");
    assert_eq!(updated.status, "done");
    assert_eq!(updated.due_at.as_deref(), Some("2026-09-03"));
    assert_eq!(updated.category.as_deref(), Some("Personal admin"));
    let first_completion = updated
        .completed_at
        .clone()
        .expect("completion transition is exposed");
    let edited_while_done = core
        .update_task(
            &task.id,
            "Book annual dentist appointment",
            "Ask for a morning appointment.",
            "done",
            Some("2026-09-03"),
            Some("  Personal admin  "),
            None,
            "user",
            "desktop",
            "task:edit",
        )
        .expect("edit completed task");
    assert_eq!(
        edited_while_done.completed_at.as_deref(),
        Some(first_completion.as_str())
    );
    let reopened = core
        .update_knowledge_item(&task.id, "open", "user", "desktop", "task:reopen")
        .expect("reopen completed task");
    assert_eq!(reopened.completed_at, None);
    let recompleted = core
        .update_knowledge_item(&task.id, "done", "user", "desktop", "task:complete")
        .expect("complete task again");
    assert!(recompleted.completed_at.as_deref() >= Some(first_completion.as_str()));
    assert!(matches!(
        core.create_task("", "", None, None, None, "user", "desktop", "task:direct"),
        Err(DocketError::Validation(_))
    ));
    assert!(matches!(
        core.create_task(
            "Invalid date",
            "",
            Some("next Thursday"),
            None,
            None,
            "user",
            "desktop",
            "task:direct"
        ),
        Err(DocketError::Validation(_))
    ));
    assert!(matches!(
        core.create_task(
            "Timestamp due date",
            "",
            Some("2026-09-03T09:30:00+02:00"),
            None,
            None,
            "user",
            "desktop",
            "task:direct"
        ),
        Err(DocketError::Validation(_))
    ));
    assert!(matches!(
        core.update_task(
            &task.id,
            "Book annual dentist appointment",
            "",
            "someday",
            None,
            None,
            None,
            "user",
            "desktop",
            "task:edit"
        ),
        Err(DocketError::Validation(_))
    ));

    drop(core);
    let reopened = DocketCore::open(directory.path()).expect("reopen Docket");
    let persisted = reopened
        .list_knowledge_items(Some("task"), Some("done"))
        .expect("list persisted completed tasks");
    assert_eq!(persisted.len(), 1);
    assert_eq!(persisted[0].id, task.id);
    assert_eq!(persisted[0].due_at.as_deref(), Some("2026-09-03"));
    assert_eq!(persisted[0].category.as_deref(), Some("Personal admin"));
}

#[test]
fn task_priority_reordering_is_atomic_and_persists_without_touching_edit_recency() {
    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");
    let first = core
        .create_task(
            "First priority",
            "",
            None,
            None,
            None,
            "user",
            "desktop",
            "task:direct",
        )
        .expect("create first task");
    let second = core
        .create_task(
            "Second priority",
            "",
            None,
            None,
            None,
            "user",
            "desktop",
            "task:direct",
        )
        .expect("create second task");
    let third = core
        .create_task(
            "Third priority",
            "",
            None,
            None,
            None,
            "user",
            "desktop",
            "task:direct",
        )
        .expect("create third task");

    let desired = vec![first.id.clone(), third.id.clone(), second.id.clone()];
    let reordered = core
        .reorder_tasks(&desired, "user", "desktop", "task:reorder")
        .expect("reorder tasks");
    assert_eq!(
        reordered
            .iter()
            .map(|task| task.id.as_str())
            .collect::<Vec<_>>(),
        desired.iter().map(String::as_str).collect::<Vec<_>>()
    );
    assert_eq!(
        reordered
            .iter()
            .map(|task| task.task_sort_order)
            .collect::<Vec<_>>(),
        vec![Some(0), Some(1), Some(2)]
    );

    let first_rank = reordered[0].task_sort_order;
    let edited = core
        .update_task(
            &first.id,
            "First priority, edited",
            "Still first.",
            "open",
            None,
            None,
            None,
            "user",
            "desktop",
            "task:edit",
        )
        .expect("edit reordered task");
    assert_eq!(edited.task_sort_order, first_rank);
    let completed = core
        .update_knowledge_item(&third.id, "done", "user", "desktop", "task:complete")
        .expect("complete reordered task");
    assert_eq!(completed.task_sort_order, Some(1));
    let reopened = core
        .update_knowledge_item(&third.id, "open", "user", "desktop", "task:reopen")
        .expect("reopen reordered task");
    assert_eq!(reopened.task_sort_order, Some(1));

    let before_invalid = core
        .list_knowledge_items(Some("task"), None)
        .expect("list task priorities")
        .into_iter()
        .map(|task| (task.id, task.task_sort_order))
        .collect::<std::collections::BTreeMap<_, _>>();
    assert!(matches!(
        core.reorder_tasks(
            &[first.id.clone(), first.id.clone()],
            "user",
            "desktop",
            "task:reorder"
        ),
        Err(DocketError::Validation(_))
    ));
    assert!(matches!(
        core.reorder_tasks(
            &[first.id.clone(), "missing-task".into()],
            "user",
            "desktop",
            "task:reorder"
        ),
        Err(DocketError::NotFound(_))
    ));
    assert_eq!(
        core.list_knowledge_items(Some("task"), None)
            .expect("list tasks after rejected reorder")
            .into_iter()
            .map(|task| (task.id, task.task_sort_order))
            .collect::<std::collections::BTreeMap<_, _>>(),
        before_invalid
    );

    drop(core);
    let reopened_core = DocketCore::open(directory.path()).expect("reopen Docket");
    let mut persisted = reopened_core
        .list_knowledge_items(Some("task"), Some("open"))
        .expect("list persisted priorities");
    persisted.sort_by_key(|task| task.task_sort_order);
    assert_eq!(
        persisted
            .into_iter()
            .map(|task| task.id)
            .collect::<Vec<_>>(),
        desired
    );
}

#[test]
fn dismissed_tasks_leave_search_and_reopened_tasks_are_reindexed() {
    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");
    let task = core
        .create_task(
            "Review quasarberries evidence",
            "A deliberately unique search phrase.",
            None,
            None,
            None,
            "user",
            "desktop",
            "task:direct",
        )
        .expect("create searchable task");
    let task_is_searchable = |core: &DocketCore| {
        core.search("quasarberries", 20)
            .expect("search task phrase")
            .iter()
            .any(|result| result.kind == "knowledge" && result.id == task.id)
    };
    assert!(task_is_searchable(&core));

    core.update_knowledge_item(&task.id, "dismissed", "user", "desktop", "task:dismiss")
        .expect("dismiss task");
    assert!(!task_is_searchable(&core));

    core.update_knowledge_item(&task.id, "open", "user", "desktop", "task:reopen")
        .expect("reopen task");
    assert!(task_is_searchable(&core));
}

#[test]
fn archive_hides_note_and_restore_reindexes_it() {
    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");
    let note = core
        .create_note(
            "Recoverable note",
            "This note contains archive-reindex-token.",
            "user",
            "desktop",
            "manual",
        )
        .expect("create note");
    let note_id = note.note.summary.id.clone();

    assert!(
        core.list_notes(false)
            .expect("active notes")
            .iter()
            .any(|candidate| candidate.id == note_id)
    );
    assert!(
        core.search("archive-reindex-token", 10)
            .expect("search active note")
            .iter()
            .any(|result| result.id == note_id)
    );

    core.archive_note(&note_id, "user", "desktop")
        .expect("archive note");
    let archived = core.get_note(&note_id).expect("read archived note");
    assert!(archived.note.summary.archived);
    assert!(
        core.list_notes(false)
            .expect("active notes after archive")
            .iter()
            .all(|candidate| candidate.id != note_id)
    );
    assert!(
        core.list_notes(true)
            .expect("all notes after archive")
            .iter()
            .any(|candidate| candidate.id == note_id && candidate.archived)
    );
    assert!(
        core.search("archive-reindex-token", 10)
            .expect("search after archive")
            .is_empty()
    );

    let update = core.update_note(
        &note_id,
        "Recoverable note",
        "An archived note must not be editable.",
        archived.note.summary.revision,
        "user",
        "desktop",
        "edit archived note",
    );
    match update {
        Err(DocketError::Conflict(message)) => assert!(message.contains("archived")),
        other => panic!("expected archived-note conflict, got {other:?}"),
    }

    let restored = core
        .restore_note(&note_id, "user", "desktop")
        .expect("restore note");
    assert!(!restored.note.summary.archived);
    assert!(
        core.list_notes(false)
            .expect("active notes after restore")
            .iter()
            .any(|candidate| candidate.id == note_id)
    );
    assert!(
        core.search("archive-reindex-token", 10)
            .expect("search restored note")
            .iter()
            .any(|result| result.id == note_id)
    );
}

#[test]
fn knowledge_context_is_revision_exact_and_rejects_archived_or_unknown_notes() {
    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");
    let note = core
        .create_note(
            "Shared source",
            "# Script\n\nA revision-bound source for a generated app.",
            "user",
            "desktop",
            "manual",
        )
        .expect("create note");
    let note_id = note.note.summary.id.clone();

    let context = core
        .knowledge_context(std::slice::from_ref(&note_id))
        .expect("read bounded context");
    assert_eq!(context.documents.len(), 1);
    assert_eq!(context.documents[0].note_id, note_id);
    assert_eq!(context.documents[0].revision, 1);
    assert_eq!(
        context.documents[0].body,
        "# Script\n\nA revision-bound source for a generated app."
    );

    core.archive_note(&note_id, "user", "desktop")
        .expect("archive source");
    assert!(matches!(
        core.knowledge_context(std::slice::from_ref(&note_id)),
        Err(DocketError::Conflict(_))
    ));
    assert!(matches!(
        core.knowledge_context(&["missing-note".into()]),
        Err(DocketError::NotFound(_))
    ));
}

#[tokio::test]
async fn local_organizer_only_changes_canonical_knowledge_after_review() {
    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");
    let note = core
        .create_note(
            "Docket launch",
            "Decision: Keep the canonical store local.\n- [ ] Document the MCP server\nWhat should sync look like?",
            "user",
            "desktop",
            "manual",
        )
        .expect("create note");

    let local_profile = core
        .list_model_profiles()
        .expect("profiles")
        .into_iter()
        .find(|profile| profile.provider_kind == "local_rules")
        .expect("built-in profile");
    let proposal = core
        .organize_note(&note.note.summary.id, &local_profile.id)
        .await
        .expect("organize note");

    assert_eq!(proposal.status, "pending");
    assert_eq!(proposal.source_revision, 1);
    assert!(proposal.items.iter().any(|item| item.kind == "decision"));
    assert!(proposal.items.iter().any(|item| item.kind == "task"));
    assert!(proposal.items.iter().any(|item| item.kind == "open_loop"));
    assert!(
        core.list_knowledge_items(None, None)
            .expect("knowledge before review")
            .is_empty()
    );

    let task_item_id = proposal
        .items
        .iter()
        .find(|item| item.kind == "task")
        .expect("task proposal item")
        .id
        .clone();
    let decision_item_id = proposal
        .items
        .iter()
        .find(|item| item.kind == "decision")
        .expect("decision proposal item")
        .id
        .clone();
    let connection = rusqlite::Connection::open(core.db_path()).expect("open proposal fixture");
    connection
        .execute(
            "UPDATE proposal_items SET metadata_json = ?2 WHERE id = ?1",
            rusqlite::params![task_item_id, r#"{"category":"  Release  "}"#],
        )
        .expect("categorize proposed task");
    connection
        .execute(
            "UPDATE proposal_items SET metadata_json = ?2 WHERE id = ?1",
            rusqlite::params![decision_item_id, r#"{"category":"Must stay task-only"}"#],
        )
        .expect("set ignored category on non-task proposal");
    drop(connection);

    let selected = proposal
        .items
        .iter()
        .map(|item| item.id.clone())
        .collect::<Vec<_>>();
    let applied = core
        .apply_proposal(&proposal.id, &selected, "user", "desktop")
        .expect("apply proposal");

    assert_eq!(
        applied.note.summary.revision, 1,
        "reviewed extraction must not rewrite the note"
    );
    assert_eq!(applied.knowledge_items.len(), 3);
    assert_eq!(
        applied
            .knowledge_items
            .iter()
            .find(|item| item.kind == "task")
            .expect("accepted task")
            .category
            .as_deref(),
        Some("Release")
    );
    assert!(
        applied
            .knowledge_items
            .iter()
            .filter(|item| item.kind != "task")
            .all(|item| item.category.is_none())
    );
    assert!(
        applied
            .knowledge_items
            .iter()
            .all(|item| item.provenance.contains(&proposal.id))
    );
    assert_eq!(
        core.list_proposals(Some("applied"))
            .expect("applied proposals")
            .len(),
        1
    );
}

#[tokio::test]
async fn note_chat_is_grounded_and_does_not_change_the_note() {
    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");
    let note = core
        .create_note(
            "Helios launch",
            "# Helios launch\n\nThe beta moves to July 15.\n\nTom owns legal sign-off.",
            "user",
            "desktop",
            "manual",
        )
        .expect("create note");
    let profile = core
        .list_model_profiles()
        .expect("profiles")
        .into_iter()
        .find(|profile| profile.provider_kind == "local_rules")
        .expect("built-in profile");
    let note_id = note.note.summary.id.clone();

    let result = core
        .chat_with_note(&NoteChatInput {
            note_id: note_id.clone(),
            profile_id: profile.id,
            question: "When does the beta move?".into(),
        })
        .await
        .expect("chat with note");
    assert!(result.answer.contains("July 15"));
    assert_eq!(result.note_revision, 1);
    assert_eq!(result.user_message.content, "When does the beta move?");
    assert_eq!(result.assistant_message.content, result.answer);

    let reloaded = core.get_note(&note_id).expect("reload unchanged note");
    assert_eq!(reloaded.note.summary.revision, 1);
    assert_eq!(reloaded.note.body, note.note.body);
    drop(core);

    let reopened = DocketCore::open(directory.path()).expect("reopen Docket");
    let conversation = reopened
        .list_note_chat_messages(&note_id)
        .expect("load persisted conversation");
    assert_eq!(conversation.len(), 2);
    assert_eq!(conversation[0].role, "user");
    assert_eq!(conversation[1].role, "assistant");
    assert!(conversation[1].content.contains("July 15"));

    let error = reopened
        .chat_with_note(&NoteChatInput {
            note_id,
            profile_id: "profile_local_rules".into(),
            question: " ".into(),
        })
        .await
        .expect_err("empty question should fail");
    assert!(matches!(error, DocketError::Validation(_)));
}

#[tokio::test]
async fn openai_compatible_profile_can_drive_a_local_model_endpoint() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake model server");
    let address = listener.local_addr().expect("fake model address");
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept model request");
        let mut request = Vec::new();
        let mut buffer = [0_u8; 4096];
        loop {
            let read = stream.read(&mut buffer).expect("read model request");
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..read]);
            let Some(header_end) = request.windows(4).position(|window| window == b"\r\n\r\n")
            else {
                continue;
            };
            let headers = String::from_utf8_lossy(&request[..header_end]);
            let content_length = headers
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(str::trim)
                        .and_then(|value| value.parse::<usize>().ok())
                })
                .unwrap_or(0);
            if request.len() >= header_end + 4 + content_length {
                break;
            }
        }
        let request = String::from_utf8_lossy(&request);
        assert!(request.starts_with("POST /v1/chat/completions HTTP/1.1"));
        assert!(request.contains("docket-test-model"));

        let organizer = json!({
            "summary": "One reviewed decision",
            "items": [{
                "kind": "decision",
                "title": "Keep storage local",
                "body": "SQLite remains canonical.",
                "confidence": 0.93
            }],
            "relations": []
        });
        let response_body = json!({
            "choices": [{"message": {"content": organizer.to_string()}}]
        })
        .to_string();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            response_body.len(),
            response_body
        );
        stream
            .write_all(response.as_bytes())
            .expect("write model response");
    });

    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");
    let profile = core
        .save_model_profile(&ModelProfileInput {
            id: None,
            name: "Local OpenAI-compatible test".into(),
            provider_kind: "openai_compatible".into(),
            base_url: format!("http://{address}/v1"),
            model: "docket-test-model".into(),
            effort: "high".into(),
            api_key_env: Some("PATH".into()),
            api_key: None,
            clear_api_key: false,
            temperature: 0.1,
            max_tokens: 512,
            json_mode: true,
            is_default: false,
            system_prompt: None,
            custom_headers: json!({}),
        })
        .expect("save local model profile");
    let note = core
        .create_note(
            "Architecture",
            "Decision: Keep storage local.",
            "user",
            "desktop",
            "manual",
        )
        .expect("create source note");
    let proposal = core
        .organize_note(&note.note.summary.id, &profile.id)
        .await
        .expect("organize through OpenAI-compatible endpoint");

    assert_eq!(proposal.summary, "One reviewed decision");
    assert_eq!(proposal.items.len(), 1);
    assert_eq!(proposal.items[0].title, "Keep storage local");
    server.join().expect("join fake model server");
}

#[tokio::test]
async fn generic_model_invocation_returns_raw_output_and_records_source_provenance() {
    let response_content = json!({"title": "Owned by the calling application"});
    let expected_content = response_content.to_string();
    let (address, server) =
        spawn_fake_model_server_inspecting("validation-model", response_content, |request| {
            assert_eq!(request["response_format"]["type"], "json_object");
            let messages = request["messages"]
                .as_array()
                .expect("generic invocation messages");
            assert_eq!(messages[0]["role"], "system");
            assert_eq!(
                messages[0]["content"],
                "Return the requested application data as JSON."
            );
            assert_eq!(messages[1]["role"], "user");
            assert_eq!(messages[1]["content"], "Create the first project revision.");
        });

    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");
    let profile = core
        .save_model_profile(&ModelProfileInput {
            base_url: format!("http://{address}/v1"),
            ..test_profile_input("")
        })
        .expect("save generic invocation profile");
    let input = ModelInvocationInput {
        profile_id: profile.id.clone(),
        purpose: "external.project.generate".into(),
        source_object_id: Some("external_project_123".into()),
        prompt: "Create the first project revision.".into(),
        system_instructions: "Return the requested application data as JSON.".into(),
        response_schema: Some(json!({
            "type": "json_schema",
            "name": "project_revision",
            "strict": true,
            "schema": {
                "type": "object",
                "additionalProperties": false,
                "required": ["title"],
                "properties": {"title": {"type": "string"}}
            }
        })),
    };
    assert_eq!(
        serde_json::to_value(&input).expect("serialize invocation input")["sourceObjectId"],
        "external_project_123"
    );

    let result = core
        .invoke_model(&input)
        .await
        .expect("invoke generic model gateway");
    server.join().expect("join generic invocation model server");

    assert_eq!(result.raw_text, expected_content);
    assert_eq!(result.profile_id, profile.id);
    assert_eq!(result.profile_name, profile.name);
    assert_eq!(result.provider_kind, "openai_compatible");
    assert_eq!(result.model, "validation-model");
    assert_eq!(result.purpose, "external.project.generate");
    assert_eq!(
        result.source_object_id.as_deref(),
        Some("external_project_123")
    );
    assert!(result.model_run_id.starts_with("modelrun_"));
    assert!(!result.generated_at.is_empty());
    assert_eq!(result.profile_snapshot["model"], "validation-model");
    assert_eq!(
        serde_json::to_value(&result).expect("serialize invocation result")["rawText"],
        expected_content
    );

    let connection =
        rusqlite::Connection::open(core.db_path()).expect("open generic model-run store");
    let model_run: (
        String,
        Option<String>,
        Option<String>,
        String,
        String,
        Option<String>,
    ) = connection
        .query_row(
            "SELECT profile_id, note_id, source_object_id, purpose, status, error
             FROM model_runs WHERE id = ?1",
            [&result.model_run_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .expect("load generic model run");
    assert_eq!(model_run.0, profile.id);
    assert_eq!(model_run.1, None);
    assert_eq!(model_run.2.as_deref(), Some("external_project_123"));
    assert_eq!(model_run.3, "external.project.generate");
    assert_eq!(model_run.4, "completed");
    assert_eq!(model_run.5, None);
}

#[tokio::test]
async fn proposal_keeps_sanitized_profile_snapshot_after_profile_edit() {
    let organizer = json!({
        "summary": "Snapshot proposal",
        "items": [{
            "kind": "decision",
            "title": "Keep the original profile evidence",
            "body": "The proposal must retain the profile used for its run.",
            "confidence": 0.91
        }],
        "relations": []
    });
    let (address, server) = spawn_fake_model_server("snapshot-model-v1", organizer);
    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");
    let profile = core
        .save_model_profile(&ModelProfileInput {
            id: None,
            name: "Snapshot profile v1".into(),
            provider_kind: "openai_compatible".into(),
            base_url: format!("http://{address}/v1"),
            model: "snapshot-model-v1".into(),
            effort: "high".into(),
            api_key_env: None,
            api_key: None,
            clear_api_key: false,
            temperature: 0.15,
            max_tokens: 700,
            json_mode: true,
            is_default: false,
            system_prompt: Some("Original organizer prompt".into()),
            custom_headers: json!({"openai-project": "original-project"}),
        })
        .expect("save original model profile");
    let note = core
        .create_note(
            "Snapshot source",
            "Decision: retain the exact model profile evidence.",
            "user",
            "desktop",
            "manual",
        )
        .expect("create source note");
    let proposal = core
        .organize_note(&note.note.summary.id, &profile.id)
        .await
        .expect("organize with original profile");
    server.join().expect("join fake model server");

    let original_snapshot = proposal
        .profile_snapshot
        .clone()
        .expect("proposal profile snapshot");
    assert_eq!(original_snapshot["name"], "Snapshot profile v1");
    assert_eq!(original_snapshot["model"], "snapshot-model-v1");
    assert_eq!(original_snapshot["temperature"], 0.15);
    assert_eq!(
        original_snapshot["customHeaderNames"],
        json!(["openai-project"])
    );
    assert!(original_snapshot.get("customHeaders").is_none());
    assert!(original_snapshot.get("apiKey").is_none());
    assert!(original_snapshot.get("hasSecret").is_none());

    let edited = core
        .save_model_profile(&ModelProfileInput {
            id: Some(profile.id.clone()),
            name: "Snapshot profile v2".into(),
            provider_kind: "openai_compatible".into(),
            base_url: "https://example.invalid/v2".into(),
            model: "snapshot-model-v2".into(),
            effort: "high".into(),
            api_key_env: None,
            api_key: None,
            clear_api_key: false,
            temperature: 0.8,
            max_tokens: 1400,
            json_mode: false,
            is_default: false,
            system_prompt: Some("Edited organizer prompt".into()),
            custom_headers: json!({"openai-project": "edited-project"}),
        })
        .expect("edit model profile");
    assert_eq!(edited.model, "snapshot-model-v2");

    let reloaded = core
        .list_proposals(Some("pending"))
        .expect("reload pending proposals")
        .into_iter()
        .find(|candidate| candidate.id == proposal.id)
        .expect("reloaded proposal");
    assert_eq!(reloaded.profile_snapshot, Some(original_snapshot));
}

#[tokio::test]
async fn relation_uses_stable_proposal_item_ids_after_title_edit() {
    let organizer = json!({
        "summary": "Project and task relation",
        "items": [
            {
                "kind": "project",
                "title": "Original Project",
                "body": "A project extracted from the source note.",
                "confidence": 0.94
            },
            {
                "kind": "task",
                "title": "Ship Docket v0",
                "body": "Complete the first local release.",
                "confidence": 0.92
            }
        ],
        "relations": [{
            "fromTitle": "Original Project",
            "toTitle": "Ship Docket v0",
            "relationType": "belongs_to"
        }]
    });
    let (address, server) = spawn_fake_model_server("relation-model", organizer);
    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");
    let profile = core
        .save_model_profile(&ModelProfileInput {
            id: None,
            name: "Relation profile".into(),
            provider_kind: "openai_compatible".into(),
            base_url: format!("http://{address}/v1"),
            model: "relation-model".into(),
            effort: "high".into(),
            api_key_env: None,
            api_key: None,
            clear_api_key: false,
            temperature: 0.1,
            max_tokens: 800,
            json_mode: true,
            is_default: false,
            system_prompt: None,
            custom_headers: json!({}),
        })
        .expect("save relation model profile");
    let note = core
        .create_note(
            "Release planning",
            "Project: Original Project. Task: Ship Docket v0.",
            "user",
            "desktop",
            "manual",
        )
        .expect("create relation source note");
    let proposal = core
        .organize_note(&note.note.summary.id, &profile.id)
        .await
        .expect("organize relation source");
    server.join().expect("join fake model server");

    let project_item = proposal
        .items
        .iter()
        .find(|item| item.kind == "project")
        .expect("project proposal item");
    let task_item = proposal
        .items
        .iter()
        .find(|item| item.kind == "task")
        .expect("task proposal item");
    let relation_item = proposal
        .items
        .iter()
        .find(|item| item.kind == "relation")
        .expect("relation proposal item");
    assert_eq!(
        relation_item.metadata["fromItemId"].as_str(),
        Some(project_item.id.as_str())
    );
    assert_eq!(
        relation_item.metadata["toItemId"].as_str(),
        Some(task_item.id.as_str())
    );

    core.update_proposal_item(
        &project_item.id,
        "Renamed Project",
        &project_item.body,
        true,
    )
    .expect("edit proposed project title");
    let selected = proposal
        .items
        .iter()
        .map(|item| item.id.clone())
        .collect::<Vec<_>>();
    let applied = core
        .apply_proposal(&proposal.id, &selected, "user", "desktop")
        .expect("apply edited proposal");

    let project = applied
        .knowledge_items
        .iter()
        .find(|item| item.title == "Renamed Project")
        .expect("accepted renamed project");
    let task = applied
        .knowledge_items
        .iter()
        .find(|item| item.title == "Ship Docket v0")
        .expect("accepted task");
    let relation = core
        .list_relations()
        .expect("list relations")
        .into_iter()
        .find(|relation| relation.relation_type == "belongs_to")
        .expect("accepted relation");
    assert_eq!(relation.from_kind, "knowledge");
    assert_eq!(relation.from_id, project.id);
    assert_eq!(relation.from_title, "Renamed Project");
    assert_eq!(relation.to_kind, "knowledge");
    assert_eq!(relation.to_id.as_deref(), Some(task.id.as_str()));
    assert_eq!(relation.to_title, "Ship Docket v0");
}

#[test]
fn markdown_import_is_deduplicated_and_export_is_portable() {
    let directory = tempdir().expect("temporary Docket directory");
    let import_directory = tempdir().expect("temporary import directory");
    let export_directory = tempdir().expect("temporary export directory");
    let source = import_directory.path().join("project-note.md");
    fs::write(&source, "# Project note\n\nA portable Markdown body.\n").expect("write source note");
    let core = DocketCore::open(directory.path()).expect("open Docket");

    let first = core
        .import_markdown(std::slice::from_ref(&source), "user", "desktop")
        .expect("first import");
    let second = core
        .import_markdown(std::slice::from_ref(&source), "user", "desktop")
        .expect("duplicate import");
    assert_eq!(first.imported, 1);
    assert_eq!(second.skipped, 1);

    let exported = core
        .export_workspace(export_directory.path())
        .expect("export workspace");
    assert_eq!(exported.exported, 1);
    let export_path = std::path::PathBuf::from(exported.directory);
    assert!(export_path.join("docket-export.json").exists());
    assert_ne!(export_path, export_directory.path());
    let markdown = fs::read_dir(&export_path)
        .expect("list export")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| path.extension().and_then(|value| value.to_str()) == Some("md"))
        .expect("exported Markdown note");
    #[cfg(unix)]
    {
        assert_eq!(
            fs::metadata(&export_path).unwrap().permissions().mode() & 0o777,
            0o700
        );
        for private_file in [export_path.join("docket-export.json"), markdown.clone()] {
            assert_eq!(
                fs::metadata(private_file).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
    let content = fs::read_to_string(markdown).expect("read exported Markdown");
    assert!(content.contains("docketId:"));
    assert!(content.contains("A portable Markdown body."));
}

#[test]
fn profile_validation_blocks_credential_smuggling() {
    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");

    for base_url in [
        "https://user:password@example.com/v1",
        "https://example.com/v1?api_key=secret",
        "https://example.com/v1#secret",
        "http://example.com/v1",
    ] {
        let result = core.save_model_profile(&test_profile_input(base_url));
        assert!(
            matches!(result, Err(DocketError::Validation(_))),
            "{base_url}"
        );
    }

    let mut header_profile = test_profile_input("https://example.com/v1");
    header_profile.custom_headers = json!({"x-private-token": "secret"});
    assert!(matches!(
        core.save_model_profile(&header_profile),
        Err(DocketError::Validation(_))
    ));
}

#[tokio::test]
async fn configured_environment_credentials_fail_closed() {
    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");
    let mut input = test_profile_input("http://127.0.0.1:9/v1");
    input.api_key_env = Some("DOCKET_TEST_INTENTIONALLY_UNSET_KEY".into());
    let profile = core.save_model_profile(&input).expect("save env profile");

    assert!(matches!(
        core.test_model_profile(&profile.id).await,
        Err(DocketError::Secret(_))
    ));
}

#[tokio::test]
async fn claude_code_runtime_drives_every_shared_model_path() {
    let organizer = json!({
        "summary": "Runtime proposal",
        "items": [{
            "kind": "decision",
            "title": "Use the host runtime",
            "body": "Claude Code runs through the host-supplied runtime.",
            "confidence": 0.93
        }],
        "relations": []
    });
    let runtime = Arc::new(FakeModelRuntime::new(
        true,
        [
            json!({"status": "Docket ready"}).to_string(),
            organizer.to_string(),
            "The note says to use the host runtime.".into(),
            json!({"title": "Runtime-generated project"}).to_string(),
        ],
    ));
    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path())
        .expect("open Docket")
        .with_model_runtime(runtime.clone());
    let profile = core
        .save_model_profile(&claude_code_profile_input())
        .expect("save Claude Code profile");
    assert_eq!(profile.provider_kind, CLAUDE_CODE_PROVIDER_KIND);
    assert_eq!(profile.base_url, "");
    assert_eq!(profile.credential_kind, "external");
    assert_eq!(profile.effort, "xhigh");
    assert!(profile.has_secret);

    let test = core
        .test_model_profile(&profile.id)
        .await
        .expect("test Claude Code profile");
    assert!(test.ok);

    let note = core
        .create_note(
            "Runtime source",
            "Decision: Use the host runtime.",
            "user",
            "desktop",
            "manual",
        )
        .expect("create runtime source note");
    let proposal = core
        .organize_note(&note.note.summary.id, &profile.id)
        .await
        .expect("organize through runtime");
    assert_eq!(proposal.summary, "Runtime proposal");
    assert_eq!(
        proposal
            .profile_snapshot
            .as_ref()
            .expect("proposal profile snapshot")["effort"],
        "xhigh"
    );

    let chat = core
        .chat_with_note(&NoteChatInput {
            note_id: note.note.summary.id.clone(),
            profile_id: profile.id.clone(),
            question: "What does this note say?".into(),
        })
        .await
        .expect("chat through runtime");
    assert_eq!(chat.answer, "The note says to use the host runtime.");

    let invocation = core
        .invoke_model(&ModelInvocationInput {
            profile_id: profile.id.clone(),
            purpose: "runtime.integration".into(),
            source_object_id: Some("source_123".into()),
            prompt: "Return a project title.".into(),
            system_instructions: "Return JSON only.".into(),
            response_schema: Some(json!({
                "type": "json_schema",
                "name": "project",
                "strict": true,
                "schema": {
                    "type": "object",
                    "required": ["title"],
                    "properties": {"title": {"type": "string"}}
                }
            })),
        })
        .await
        .expect("generic invocation through runtime");
    assert_eq!(
        invocation.raw_text,
        json!({"title": "Runtime-generated project"}).to_string()
    );

    let requests = runtime.requests();
    assert_eq!(requests.len(), 4);
    assert!(requests.iter().all(|request| {
        request.provider == CLAUDE_CODE_PROVIDER_KIND
            && request.model == "claude-opus-4-8"
            && request.effort == "xhigh"
            && request.settings.temperature == 0.2
            && request.settings.max_tokens == 2_400
            && request.settings.json_mode
    }));
    assert!(requests[0].response_schema.is_some());
    assert!(requests[1].response_schema.is_some());
    assert!(requests[2].response_schema.is_none());
    assert!(requests[3].response_schema.is_some());
    assert_eq!(requests[3].prompt, "Return a project title.");
    assert_eq!(requests[3].system, "Return JSON only.");
    let serialized_request =
        serde_json::to_value(&requests[3]).expect("serialize host runtime request");
    assert_eq!(serialized_request["provider"], CLAUDE_CODE_PROVIDER_KIND);
    assert_eq!(serialized_request["responseSchema"]["name"], "project");
    assert_eq!(serialized_request["settings"]["maxTokens"], 2_400);
}

#[tokio::test]
async fn claude_code_profiles_fail_closed_without_a_ready_runtime() {
    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");
    let profile = core
        .save_model_profile(&claude_code_profile_input())
        .expect("save disconnected Claude Code profile");
    assert!(!profile.has_secret);
    assert!(matches!(
        core.test_model_profile(&profile.id).await,
        Err(DocketError::Secret(_))
    ));

    let runtime = Arc::new(FakeModelRuntime::new(false, []));
    let core = core.with_model_runtime(runtime.clone());
    let reloaded = core
        .get_model_profile(&profile.id)
        .expect("reload disconnected Claude Code profile");
    assert!(!reloaded.has_secret);
    assert!(matches!(
        core.test_model_profile(&profile.id).await,
        Err(DocketError::Secret(_))
    ));
    assert!(runtime.requests().is_empty());
}

#[test]
fn claude_code_profiles_reject_profile_level_credentials_and_invalid_effort() {
    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");
    let saved = core
        .save_model_profile(&claude_code_profile_input())
        .expect("save Claude Code profile without credentials");
    assert_eq!(saved.credential_kind, "external");

    let mut custom_url = claude_code_profile_input();
    custom_url.base_url = "https://api.anthropic.com".into();
    assert!(matches!(
        core.save_model_profile(&custom_url),
        Err(DocketError::Validation(_))
    ));

    let mut api_key = claude_code_profile_input();
    api_key.api_key = Some("secret".into());
    assert!(matches!(
        core.save_model_profile(&api_key),
        Err(DocketError::Validation(_))
    ));

    let mut environment = claude_code_profile_input();
    environment.api_key_env = Some("CLAUDE_CODE_OAUTH_TOKEN".into());
    assert!(matches!(
        core.save_model_profile(&environment),
        Err(DocketError::Validation(_))
    ));

    let mut headers = claude_code_profile_input();
    headers.custom_headers = json!({"anthropic-beta": "unsafe-profile-override"});
    assert!(matches!(
        core.save_model_profile(&headers),
        Err(DocketError::Validation(_))
    ));

    let mut effort = claude_code_profile_input();
    effort.effort = "ultra".into();
    assert!(matches!(
        core.save_model_profile(&effort),
        Err(DocketError::Validation(_))
    ));
}

#[test]
fn version_three_store_migrates_to_scoped_credentials() {
    let directory = tempdir().expect("temporary Docket directory");
    let database = directory.path().join("docket.sqlite3");
    let core = DocketCore::open(directory.path()).expect("create current Docket store");
    drop(core);

    let connection = rusqlite::Connection::open(&database).expect("open migration fixture");
    connection
        .execute("ALTER TABLE model_profiles DROP COLUMN credential_kind", [])
        .expect("remove v4 credential column");
    connection
        .pragma_update(None, "user_version", 3)
        .expect("mark fixture as v3");
    drop(connection);

    let migrated = DocketCore::open(directory.path()).expect("migrate v3 store");
    let local = migrated
        .list_model_profiles()
        .expect("list migrated profiles")
        .into_iter()
        .find(|profile| profile.provider_kind == "local_rules")
        .expect("local profile");
    assert_eq!(local.credential_kind, "none");
    let connection = rusqlite::Connection::open(database).expect("reopen migrated database");
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .expect("read migrated version");
    assert_eq!(version, 14);
    assert_eq!(local.effort, "high");
}

#[test]
fn version_seven_store_adds_model_effort() {
    let directory = tempdir().expect("temporary Docket directory");
    let database = directory.path().join("docket.sqlite3");
    let core = DocketCore::open(directory.path()).expect("create current Docket store");
    drop(core);

    let connection = rusqlite::Connection::open(&database).expect("open migration fixture");
    connection
        .execute("ALTER TABLE model_profiles DROP COLUMN effort", [])
        .expect("remove v8 effort column");
    connection
        .pragma_update(None, "user_version", 7)
        .expect("mark fixture as v7");
    drop(connection);

    let migrated = DocketCore::open(directory.path()).expect("migrate v7 store");
    let local = migrated
        .list_model_profiles()
        .expect("list migrated profiles")
        .into_iter()
        .find(|profile| profile.provider_kind == "local_rules")
        .expect("local profile");
    assert_eq!(local.effort, "high");
    let connection = rusqlite::Connection::open(database).expect("reopen migrated database");
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .expect("read migrated version");
    assert_eq!(version, 14);
}

#[test]
fn version_nine_store_adds_internal_oauth_account_id() {
    let directory = tempdir().expect("temporary Docket directory");
    let database = directory.path().join("docket.sqlite3");
    let core = DocketCore::open(directory.path()).expect("create current Docket store");
    drop(core);

    let connection = rusqlite::Connection::open(&database).expect("open migration fixture");
    connection
        .execute("ALTER TABLE auth_connections DROP COLUMN account_id", [])
        .expect("remove v10 OAuth account ID column");
    connection
        .pragma_update(None, "user_version", 9)
        .expect("mark fixture as v9");
    drop(connection);

    let migrated = DocketCore::open(directory.path()).expect("migrate v9 store");
    drop(migrated);
    let connection = rusqlite::Connection::open(database).expect("reopen migrated database");
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .expect("read migrated version");
    assert_eq!(version, 14);
    let account_id_columns: i64 = connection
        .query_row(
            "SELECT count(*) FROM pragma_table_info('auth_connections') WHERE name = 'account_id'",
            [],
            |row| row.get(0),
        )
        .expect("inspect migrated OAuth account ID column");
    assert_eq!(account_id_columns, 1);
}

#[test]
fn version_ten_store_adds_daily_task_and_inbox_contracts() {
    let directory = tempdir().expect("temporary Docket directory");
    let database = directory.path().join("docket.sqlite3");
    let core = DocketCore::open(directory.path()).expect("create current Docket store");
    drop(core);

    let connection = rusqlite::Connection::open(&database).expect("open migration fixture");
    connection
        .execute_batch(
            "DROP TABLE inbox_items;
             DROP INDEX idx_notes_workspace_journal_date;
             ALTER TABLE notes DROP COLUMN entry_date;
             ALTER TABLE notes DROP COLUMN note_kind;
             ALTER TABLE knowledge_items DROP COLUMN due_at;",
        )
        .expect("remove v11 life-support contracts");
    connection
        .pragma_update(None, "user_version", 10)
        .expect("mark fixture as v10");
    drop(connection);

    let migrated = DocketCore::open(directory.path()).expect("migrate v10 store");
    let bootstrap = migrated.bootstrap().expect("bootstrap migrated store");
    assert!(bootstrap.inbox_items.is_empty());
    drop(migrated);

    let connection = rusqlite::Connection::open(database).expect("reopen migrated database");
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .expect("read migrated version");
    assert_eq!(version, 14);
    for (table, column) in [
        ("notes", "note_kind"),
        ("notes", "entry_date"),
        ("knowledge_items", "due_at"),
    ] {
        let count: i64 = connection
            .query_row(
                "SELECT count(*) FROM pragma_table_info(?1) WHERE name = ?2",
                rusqlite::params![table, column],
                |row| row.get(0),
            )
            .expect("inspect migrated column");
        assert_eq!(count, 1, "missing {table}.{column}");
    }
    let inbox_table: i64 = connection
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'inbox_items'",
            [],
            |row| row.get(0),
        )
        .expect("inspect migrated Inbox table");
    assert_eq!(inbox_table, 1);
}

#[test]
fn version_twelve_store_adds_deterministic_task_priority() {
    let directory = tempdir().expect("temporary Docket directory");
    let database = directory.path().join("docket.sqlite3");
    let core = DocketCore::open(directory.path()).expect("create current Docket store");
    let first = core
        .create_task(
            "Older task",
            "",
            None,
            None,
            None,
            "user",
            "desktop",
            "task:direct",
        )
        .expect("create older task");
    let second = core
        .create_task(
            "Newer task",
            "",
            None,
            None,
            None,
            "user",
            "desktop",
            "task:direct",
        )
        .expect("create newer task");
    drop(core);

    let connection = rusqlite::Connection::open(&database).expect("open migration fixture");
    connection
        .execute("DROP INDEX idx_knowledge_task_sort", [])
        .expect("remove task priority index");
    connection
        .execute(
            "ALTER TABLE knowledge_items DROP COLUMN task_sort_order",
            [],
        )
        .expect("remove v13 task priority column");
    connection
        .pragma_update(None, "user_version", 12)
        .expect("mark fixture as v12");
    drop(connection);

    let migrated = DocketCore::open(directory.path()).expect("migrate v12 store");
    let mut tasks = migrated
        .list_knowledge_items(Some("task"), Some("open"))
        .expect("list migrated tasks");
    tasks.sort_by_key(|task| task.task_sort_order);
    assert_eq!(tasks.len(), 2);
    assert_eq!(tasks[0].id, second.id);
    assert_eq!(tasks[1].id, first.id);
    assert_eq!(tasks[0].task_sort_order, Some(0));
    assert_eq!(tasks[1].task_sort_order, Some(1));
    drop(migrated);

    let connection = rusqlite::Connection::open(database).expect("reopen migrated database");
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .expect("read migrated version");
    assert_eq!(version, 14);
    let priority_columns: i64 = connection
        .query_row(
            "SELECT count(*) FROM pragma_table_info('knowledge_items') WHERE name = 'task_sort_order'",
            [],
            |row| row.get(0),
        )
        .expect("inspect migrated task priority column");
    assert_eq!(priority_columns, 1);
}

#[test]
fn version_thirteen_store_adds_optional_task_categories() {
    let directory = tempdir().expect("temporary Docket directory");
    let database = directory.path().join("docket.sqlite3");
    let core = DocketCore::open(directory.path()).expect("create current Docket store");
    let task = core
        .create_task(
            "Existing uncategorized task",
            "",
            None,
            None,
            None,
            "user",
            "desktop",
            "task:direct",
        )
        .expect("create migration fixture task");
    drop(core);

    let connection = rusqlite::Connection::open(&database).expect("open migration fixture");
    connection
        .execute("ALTER TABLE knowledge_items DROP COLUMN task_category", [])
        .expect("remove v14 task category column");
    connection
        .pragma_update(None, "user_version", 13)
        .expect("mark fixture as v13");
    drop(connection);

    let migrated = DocketCore::open(directory.path()).expect("migrate v13 store");
    let migrated_task = migrated
        .list_knowledge_items(Some("task"), Some("open"))
        .expect("list migrated tasks")
        .into_iter()
        .find(|candidate| candidate.id == task.id)
        .expect("existing task survives migration");
    assert_eq!(migrated_task.category, None);
    drop(migrated);

    let connection = rusqlite::Connection::open(database).expect("reopen migrated database");
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .expect("read migrated version");
    assert_eq!(version, 14);
    let category_columns: i64 = connection
        .query_row(
            "SELECT count(*) FROM pragma_table_info('knowledge_items') WHERE name = 'task_category'",
            [],
            |row| row.get(0),
        )
        .expect("inspect migrated task category column");
    assert_eq!(category_columns, 1);
}

#[test]
fn version_eleven_restores_an_unreferenced_user_note_named_inbox() {
    let directory = tempdir().expect("temporary Docket directory");
    let database = directory.path().join("docket.sqlite3");
    let core = DocketCore::open(directory.path()).expect("create current Docket store");
    let user_note = core
        .create_note(
            "Inbox",
            "A private list, not Docket's capture source.",
            "user",
            "desktop",
            "manual create",
        )
        .expect("create user Inbox note");
    let note_id = user_note.note.summary.id;
    drop(core);

    let connection = rusqlite::Connection::open(&database).expect("open v11 fixture");
    connection
        .execute(
            "UPDATE notes SET note_kind = 'system' WHERE id = ?1",
            [&note_id],
        )
        .expect("simulate title-based v11 classification");
    connection
        .pragma_update(None, "user_version", 11)
        .expect("mark fixture as v11");
    drop(connection);

    let migrated = DocketCore::open(directory.path()).expect("migrate v11 store");
    let restored = migrated
        .get_note(&note_id)
        .expect("read restored user note");
    assert_eq!(restored.note.summary.note_kind, "note");
    assert_eq!(restored.note.summary.source_kind, "manual");
    assert_eq!(
        restored.note.body,
        "A private list, not Docket's capture source."
    );
    let source = migrated
        .capture_to_inbox(
            "Capture after migration.",
            "user",
            "desktop",
            "desktop:quick-capture",
        )
        .expect("create separate marked source");
    assert_ne!(source.note.summary.id, note_id);
    assert_eq!(source.note.source_path.as_deref(), Some("docket://inbox"));
}

#[test]
fn version_eleven_splits_captures_already_appended_to_a_user_inbox_note() {
    let directory = tempdir().expect("temporary Docket directory");
    let database = directory.path().join("docket.sqlite3");
    let core = DocketCore::open(directory.path()).expect("create current Docket store");
    let user_note = core
        .create_note(
            "Inbox",
            "My original Inbox content.",
            "user",
            "desktop",
            "manual create",
        )
        .expect("create user Inbox note");
    let note_id = user_note.note.summary.id;
    let created_at = user_note.note.summary.updated_at;
    drop(core);

    let captured_body = "My original Inbox content.\n- Captured by the buggy v11 path.";
    let connection = rusqlite::Connection::open(&database).expect("open v11 fixture");
    connection
        .execute(
            "UPDATE notes
             SET body = ?2, revision = 2, note_kind = 'system', updated_at = ?3
             WHERE id = ?1",
            rusqlite::params![note_id, captured_body, created_at],
        )
        .expect("simulate capture appended to user note");
    connection
        .execute(
            "INSERT INTO revisions
             (id, note_id, revision, title, body, actor_kind, actor_id, provenance, created_at)
             VALUES ('revision_legacy_inbox_capture', ?1, 2, 'Inbox', ?2,
                     'user', 'desktop', 'desktop:quick-capture', ?3)",
            rusqlite::params![note_id, captured_body, created_at],
        )
        .expect("record simulated capture revision");
    connection
        .execute(
            "INSERT INTO inbox_items
             (id, workspace_id, body, status, inbox_note_id, inbox_note_revision,
              actor_kind, actor_id, provenance, created_at, updated_at)
             VALUES ('inboxitem_legacy', 'workspace_default',
                     'Captured by the buggy v11 path.', 'open', ?1, 2,
                     'user', 'desktop', 'desktop:quick-capture', ?2, ?2)",
            rusqlite::params![note_id, created_at],
        )
        .expect("record simulated atomic Inbox item");
    connection
        .pragma_update(None, "user_version", 11)
        .expect("mark fixture as v11");
    drop(connection);

    let migrated = DocketCore::open(directory.path()).expect("migrate commandeered v11 store");
    let restored = migrated
        .get_note(&note_id)
        .expect("read restored user note");
    assert_eq!(restored.note.summary.note_kind, "note");
    assert_eq!(restored.note.body, captured_body);

    let items = migrated
        .list_inbox_items(Some("open"))
        .expect("read migrated Inbox item");
    assert_eq!(items.len(), 1);
    assert_ne!(items[0].inbox_note_id, note_id);
    assert_eq!(items[0].inbox_note_revision, 1);
    let source = migrated
        .get_note(&items[0].inbox_note_id)
        .expect("read split system source");
    assert_eq!(source.note.summary.note_kind, "system");
    assert_eq!(source.note.summary.source_kind, "system");
    assert_eq!(source.note.source_path.as_deref(), Some("docket://inbox"));
    assert_eq!(source.note.body, "- Captured by the buggy v11 path.");

    let retry_source = migrated
        .capture_to_inbox(
            "A later capture uses the marker.",
            "user",
            "desktop",
            "desktop:quick-capture",
        )
        .expect("reuse split system source");
    assert_eq!(retry_source.note.summary.id, source.note.summary.id);
    assert!(
        retry_source
            .note
            .body
            .contains("A later capture uses the marker.")
    );
}

#[test]
fn version_eleven_normalizes_legacy_task_due_dates() {
    let directory = tempdir().expect("temporary Docket directory");
    let database = directory.path().join("docket.sqlite3");
    let core = DocketCore::open(directory.path()).expect("create current Docket store");
    let date_task = core
        .create_task(
            "Date task",
            "",
            Some("2026-09-03"),
            None,
            None,
            "user",
            "desktop",
            "task:direct",
        )
        .expect("create date task");
    let timestamp_task = core
        .create_task(
            "Timestamp task",
            "",
            Some("2026-09-04"),
            None,
            None,
            "user",
            "desktop",
            "task:direct",
        )
        .expect("create timestamp fixture task");
    let invalid_task = core
        .create_task(
            "Invalid legacy task",
            "",
            Some("2026-09-05"),
            None,
            None,
            "user",
            "desktop",
            "task:direct",
        )
        .expect("create invalid fixture task");
    drop(core);

    let connection = rusqlite::Connection::open(&database).expect("open v11 fixture");
    connection
        .execute(
            "UPDATE knowledge_items SET due_at = ?2 WHERE id = ?1",
            rusqlite::params![timestamp_task.id, "2026-09-04T23:30:00-05:00"],
        )
        .expect("set legacy RFC3339 due date");
    connection
        .execute(
            "UPDATE knowledge_items SET due_at = ?2 WHERE id = ?1",
            rusqlite::params![invalid_task.id, "next Thursday"],
        )
        .expect("set invalid legacy due date");
    connection
        .pragma_update(None, "user_version", 11)
        .expect("mark fixture as v11");
    drop(connection);

    let migrated = DocketCore::open(directory.path()).expect("migrate v11 due dates");
    let tasks = migrated
        .list_knowledge_items(Some("task"), Some("open"))
        .expect("list migrated tasks");
    let due_for = |item_id: &str| {
        tasks
            .iter()
            .find(|task| task.id == item_id)
            .expect("migrated task")
            .due_at
            .as_deref()
    };
    assert_eq!(due_for(&date_task.id), Some("2026-09-03"));
    assert_eq!(due_for(&timestamp_task.id), Some("2026-09-04"));
    assert_eq!(due_for(&invalid_task.id), None);

    drop(tasks);
    drop(migrated);
    let connection = rusqlite::Connection::open(&database).expect("reopen current fixture");
    connection
        .execute(
            "UPDATE knowledge_items SET due_at = ?2 WHERE id = ?1",
            rusqlite::params![invalid_task.id, "2026-09-06T08:15:00Z"],
        )
        .expect("set timestamp after the store already reached v12");
    drop(connection);
    let repaired = DocketCore::open(directory.path()).expect("repair current-version due date");
    let repaired_task = repaired
        .list_knowledge_items(Some("task"), Some("open"))
        .expect("list repaired current tasks")
        .into_iter()
        .find(|task| task.id == invalid_task.id)
        .expect("repaired current task");
    assert_eq!(repaired_task.due_at.as_deref(), Some("2026-09-06"));
}

fn test_profile_input(base_url: &str) -> ModelProfileInput {
    ModelProfileInput {
        id: None,
        name: "Validation profile".into(),
        provider_kind: "openai_compatible".into(),
        base_url: base_url.into(),
        model: "validation-model".into(),
        effort: "high".into(),
        api_key_env: None,
        api_key: None,
        clear_api_key: false,
        temperature: 0.2,
        max_tokens: 512,
        json_mode: true,
        is_default: false,
        system_prompt: None,
        custom_headers: json!({}),
    }
}

fn claude_code_profile_input() -> ModelProfileInput {
    ModelProfileInput {
        id: None,
        name: "Claude Code profile".into(),
        provider_kind: CLAUDE_CODE_PROVIDER_KIND.into(),
        base_url: String::new(),
        model: "claude-opus-4-8".into(),
        effort: "xhigh".into(),
        api_key_env: None,
        api_key: None,
        clear_api_key: false,
        temperature: 0.2,
        max_tokens: 2_400,
        json_mode: true,
        is_default: false,
        system_prompt: None,
        custom_headers: json!({}),
    }
}

fn spawn_fake_model_server(
    expected_model: &'static str,
    organizer: serde_json::Value,
) -> (std::net::SocketAddr, thread::JoinHandle<()>) {
    spawn_fake_model_server_inspecting(expected_model, organizer, |_| {})
}

fn spawn_fake_model_server_inspecting<F>(
    expected_model: &'static str,
    response_content: serde_json::Value,
    inspect_request: F,
) -> (std::net::SocketAddr, thread::JoinHandle<()>)
where
    F: FnOnce(&serde_json::Value) + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake model server");
    let address = listener.local_addr().expect("fake model address");
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept model request");
        let mut request = Vec::new();
        let mut buffer = [0_u8; 4096];
        loop {
            let read = stream.read(&mut buffer).expect("read model request");
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..read]);
            let Some(header_end) = request.windows(4).position(|window| window == b"\r\n\r\n")
            else {
                continue;
            };
            let headers = String::from_utf8_lossy(&request[..header_end]);
            let content_length = headers
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(str::trim)
                        .and_then(|value| value.parse::<usize>().ok())
                })
                .unwrap_or(0);
            if request.len() >= header_end + 4 + content_length {
                break;
            }
        }
        let header_end = request
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .expect("complete model request headers");
        let request_line_end = request
            .windows(2)
            .position(|window| window == b"\r\n")
            .expect("model request line");
        assert_eq!(
            String::from_utf8_lossy(&request[..request_line_end]),
            "POST /v1/chat/completions HTTP/1.1"
        );
        let request_body: serde_json::Value =
            serde_json::from_slice(&request[header_end + 4..]).expect("model request JSON");
        assert_eq!(request_body["model"], expected_model);
        inspect_request(&request_body);

        let response_body = json!({
            "choices": [{"message": {"content": response_content.to_string()}}]
        })
        .to_string();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            response_body.len(),
            response_body
        );
        stream
            .write_all(response.as_bytes())
            .expect("write model response");
    });
    (address, server)
}

#[test]
fn task_impact_round_trips_and_low_is_the_default() {
    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");

    let plain = core
        .create_task(
            "Water plants",
            "",
            None,
            None,
            None,
            "user",
            "desktop",
            "task:direct",
        )
        .expect("create task without impact");
    assert_eq!(plain.impact, None);

    let task = core
        .create_task(
            "Fix the release build",
            "",
            None,
            None,
            Some("high"),
            "user",
            "desktop",
            "task:direct",
        )
        .expect("create high-impact task");
    assert_eq!(task.impact.as_deref(), Some("high"));

    let lowered = core
        .update_task(
            &task.id,
            &task.title,
            "",
            "open",
            None,
            None,
            Some("medium"),
            "user",
            "desktop",
            "task:update",
        )
        .expect("lower task impact");
    assert_eq!(lowered.impact.as_deref(), Some("medium"));

    let cleared = core
        .update_task(
            &task.id,
            &task.title,
            "",
            "open",
            None,
            None,
            Some("low"),
            "user",
            "desktop",
            "task:update",
        )
        .expect("set task impact to low");
    assert_eq!(cleared.impact, None, "low impact is stored as no impact");

    let listed = core
        .bootstrap()
        .expect("bootstrap")
        .knowledge_items
        .into_iter()
        .find(|item| item.id == task.id)
        .expect("task listed");
    assert_eq!(listed.impact, None);

    assert!(matches!(
        core.create_task(
            "Bad impact",
            "",
            None,
            None,
            Some("urgent"),
            "user",
            "desktop",
            "task:direct"
        ),
        Err(DocketError::Validation(_))
    ));
}
