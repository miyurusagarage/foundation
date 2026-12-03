use std::fs;

#[cfg(unix)]
use std::os::unix::fs::{PermissionsExt, symlink};

use foundation_core::{
    AppManifest, AppPrincipal, AppRuntime, BindDocketNoteStateInput, CAP_ARTIFACTS_READ,
    CAP_ARTIFACTS_WRITE, CAP_DISPATCH_ACTIONS_REQUEST, CAP_DOCKET_KNOWLEDGE_READ,
    CAP_IDENTITY_READ, CAP_JOBS_RUN, CAP_STATE_READ, CAP_STATE_WRITE, CapabilityResource,
    CreateActionRunInput, CreateAppProjectInput, CreateArtifactInput, FirstPartyAppSeed,
    FoundationCore, FoundationError, LOCAL_PRINCIPAL_ID, PutProjectFileInput,
    UpdateAppProjectInput,
};
use serde_json::json;
use tempfile::{TempDir, tempdir};

fn open_core() -> (TempDir, FoundationCore) {
    let directory = tempdir().expect("temporary Foundation directory");
    let core = FoundationCore::open(directory.path()).expect("open Foundation");
    (directory, core)
}

fn publish_project(
    core: &FoundationCore,
    slug: &str,
    capabilities: &[&str],
    source: &str,
) -> (
    foundation_core::AppProjectDetail,
    foundation_core::AppRelease,
) {
    let project = core
        .create_app_project(
            &CreateAppProjectInput {
                slug: slug.into(),
                name: format!("{slug} app"),
                description: "Test generated app".into(),
                context_refs: json!({}),
            },
            LOCAL_PRINCIPAL_ID,
        )
        .expect("create app project");
    core.put_project_file(
        &PutProjectFileInput {
            project_id: project.project.id.clone(),
            path: "index.html".into(),
            content: source.into(),
            media_type: "text/html".into(),
            base_revision: None,
        },
        LOCAL_PRINCIPAL_ID,
    )
    .expect("put project entrypoint");
    let build = core
        .start_build(
            &project.project.id,
            json!({"test": true}),
            LOCAL_PRINCIPAL_ID,
        )
        .expect("start build");
    let release = core
        .publish_build(
            &build.id,
            &AppManifest {
                schema_version: 1,
                app_id: project.app.id.clone(),
                name: project.app.name.clone(),
                runtime: AppRuntime::Static {
                    entrypoint: "index.html".into(),
                },
                capabilities: capabilities
                    .iter()
                    .map(|capability| (*capability).into())
                    .collect(),
            },
            LOCAL_PRINCIPAL_ID,
        )
        .expect("publish app");
    core.install_app_release(&project.app.id, &release.id, &[], LOCAL_PRINCIPAL_ID)
        .expect("install published app for test");
    (
        core.get_app_project(&project.project.id)
            .expect("reload project"),
        release,
    )
}

fn grant(core: &FoundationCore, app_id: &str, capability: &str, scope: serde_json::Value) {
    core.grant_capability(app_id, capability, scope, LOCAL_PRINCIPAL_ID)
        .expect("grant capability");
}

#[cfg(unix)]
#[test]
fn foundation_repairs_private_storage_modes_on_open_and_write() {
    let parent = tempdir().expect("temporary Foundation parent");
    let root = parent.path().join("foundation");
    fs::create_dir(&root).expect("create permissive Foundation root");
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755))
        .expect("make Foundation root permissive");
    let database = root.join("foundation.sqlite3");
    fs::write(&database, []).expect("create permissive Foundation database");
    fs::set_permissions(&database, fs::Permissions::from_mode(0o644))
        .expect("make Foundation database permissive");

    let core = FoundationCore::open(&root).expect("open Foundation securely");
    assert_eq!(
        fs::metadata(&root).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(&database).unwrap().permissions().mode() & 0o777,
        0o600
    );
    for directory in ["releases", "artifacts", "staging"] {
        assert_eq!(
            fs::metadata(root.join(directory))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }

    let keeper = rusqlite::Connection::open(core.db_path()).expect("open sidecar keeper");
    keeper
        .execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE private_mode_probe (value INTEGER NOT NULL);
             INSERT INTO private_mode_probe (value) VALUES (1);",
        )
        .expect("create Foundation WAL and SHM");
    for suffix in ["-wal", "-shm"] {
        let sidecar = root.join(format!("foundation.sqlite3{suffix}"));
        fs::set_permissions(&sidecar, fs::Permissions::from_mode(0o644))
            .expect("make Foundation sidecar permissive");
    }
    core.bootstrap()
        .expect("reopen Foundation connection and repair sidecars");
    for suffix in ["-wal", "-shm"] {
        assert_eq!(
            fs::metadata(root.join(format!("foundation.sqlite3{suffix}")))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }

    let (_, release) = publish_project(&core, "private-storage", &[], "<!doctype html>");
    let release_directory = root.join("releases").join(&release.id);
    assert_eq!(
        fs::metadata(&release_directory)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(release_directory.join("index.html"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
}

#[cfg(unix)]
#[test]
fn foundation_rejects_symlinked_storage_and_database_paths() {
    let parent = tempdir().expect("temporary Foundation parent");
    let real_root = parent.path().join("real-foundation");
    fs::create_dir(&real_root).expect("create real Foundation root");
    let linked_root = parent.path().join("linked-foundation");
    symlink(&real_root, &linked_root).expect("symlink Foundation root");
    assert!(matches!(
        FoundationCore::open(&linked_root),
        Err(FoundationError::Io(_))
    ));

    let root = parent.path().join("foundation");
    fs::create_dir(&root).expect("create Foundation root");
    let outside = parent.path().join("outside.sqlite3");
    fs::write(&outside, []).expect("create outside database");
    symlink(&outside, root.join("foundation.sqlite3")).expect("symlink Foundation database");
    assert!(matches!(
        FoundationCore::open(&root),
        Err(FoundationError::Io(_))
    ));
}

fn create_project_with_source(
    core: &FoundationCore,
    slug: &str,
    source: &str,
) -> foundation_core::AppProjectDetail {
    let project = core
        .create_app_project(
            &CreateAppProjectInput {
                slug: slug.into(),
                name: format!("{slug} app"),
                description: "Lifecycle test app".into(),
                context_refs: json!({}),
            },
            LOCAL_PRINCIPAL_ID,
        )
        .expect("create lifecycle project");
    core.put_project_file(
        &PutProjectFileInput {
            project_id: project.project.id.clone(),
            path: "index.html".into(),
            content: source.into(),
            media_type: "text/html".into(),
            base_revision: None,
        },
        LOCAL_PRINCIPAL_ID,
    )
    .expect("put lifecycle entrypoint");
    core.get_app_project(&project.project.id)
        .expect("reload lifecycle project")
}

fn publish_existing_project(
    core: &FoundationCore,
    project: &foundation_core::AppProjectDetail,
    capabilities: &[&str],
) -> foundation_core::AppRelease {
    let build = core
        .start_build(&project.project.id, json!({}), LOCAL_PRINCIPAL_ID)
        .expect("start lifecycle build");
    core.publish_build(
        &build.id,
        &AppManifest {
            schema_version: 1,
            app_id: project.app.id.clone(),
            name: project.app.name.clone(),
            runtime: AppRuntime::Static {
                entrypoint: "index.html".into(),
            },
            capabilities: capabilities
                .iter()
                .map(|capability| (*capability).into())
                .collect(),
        },
        LOCAL_PRINCIPAL_ID,
    )
    .expect("publish lifecycle release")
}

#[test]
fn first_party_apps_are_seeded_as_immutable_shell_releases() {
    let (_directory, core) = open_core();
    let first = core
        .ensure_default_first_party_apps()
        .expect("seed first-party apps");
    assert_eq!(first.len(), 2);
    assert!(
        first
            .iter()
            .all(|app| app.trust_kind == "first_party" && app.status == "active")
    );
    assert!(
        first
            .iter()
            .all(|app| app.active_release.as_ref().is_some_and(|release| {
                release.runtime_kind == "shell" && release.release_number == 1
            }))
    );
    let grants_before = first
        .iter()
        .map(|app| core.list_active_grants(&app.id).unwrap().len())
        .sum::<usize>();

    let second = core
        .ensure_default_first_party_apps()
        .expect("repeat first-party seed");
    assert!(
        second
            .iter()
            .all(|app| app.active_release.as_ref().unwrap().release_number == 1),
        "idempotent startup must not manufacture releases"
    );
    let grants_after = second
        .iter()
        .map(|app| core.list_active_grants(&app.id).unwrap().len())
        .sum::<usize>();
    assert_eq!(grants_after, grants_before);

    let connection =
        rusqlite::Connection::open(core.db_path()).expect("inspect Foundation database");
    assert!(
        connection
            .execute(
                "UPDATE app_releases SET entrypoint = 'tampered' WHERE app_id = 'app_docket'",
                [],
            )
            .is_err()
    );
    assert!(
        connection
            .execute("DELETE FROM app_releases WHERE app_id = 'app_docket'", [],)
            .is_err()
    );
}

#[test]
fn unbuilt_generated_projects_bootstrap_without_grants_or_installations() {
    let (_directory, core) = open_core();
    let project = create_project_with_source(&core, "unbuilt-bootstrap", "<p>draft</p>");

    let bootstrap = core.bootstrap().expect("bootstrap with unbuilt project");
    let app = bootstrap
        .apps
        .iter()
        .find(|app| app.id == project.app.id)
        .expect("unbuilt app remains visible");
    assert!(app.active_release.is_none());
    assert!(
        core.list_active_grants(&project.app.id)
            .expect("unbuilt grants are an empty set")
            .is_empty()
    );
    assert!(
        core.get_installation(&project.app.id)
            .expect("unbuilt installation lookup")
            .is_none()
    );
}

#[test]
fn zero_capability_build_is_published_but_not_installed() {
    let (_directory, core) = open_core();
    let project = create_project_with_source(&core, "zero-cap-release", "<p>release</p>");
    let release = publish_existing_project(&core, &project, &[]);

    assert!(
        core.get_app(&project.app.id)
            .expect("published app")
            .active_release
            .is_none(),
        "publishing a zero-capability release must not look like installation"
    );
    assert!(core.get_installation(&project.app.id).unwrap().is_none());
    assert_eq!(
        core.list_releases(&project.app.id).unwrap()[0].id,
        release.id
    );
}

#[test]
fn install_update_and_rollback_atomically_switch_release_and_grants() {
    let (_directory, core) = open_core();
    let project = create_project_with_source(&core, "atomic-install", "<p>v1</p>");
    let first = publish_existing_project(&core, &project, &[CAP_STATE_READ]);
    let first_installation = core
        .install_app_release(
            &project.app.id,
            &first.id,
            &[(CAP_STATE_READ.into(), json!({"source": "v1"}))],
            LOCAL_PRINCIPAL_ID,
        )
        .expect("install v1");

    let current_file = core.get_app_project(&project.project.id).unwrap().files[0].clone();
    core.put_project_file(
        &PutProjectFileInput {
            project_id: project.project.id.clone(),
            path: "index.html".into(),
            content: "<p>v2</p>".into(),
            media_type: "text/html".into(),
            base_revision: Some(current_file.revision),
        },
        LOCAL_PRINCIPAL_ID,
    )
    .expect("update source for v2");
    let second_project = core.get_app_project(&project.project.id).unwrap();
    let second = publish_existing_project(&core, &second_project, &[CAP_STATE_WRITE]);

    assert_eq!(
        core.get_installation(&project.app.id)
            .unwrap()
            .expect("v1 remains installed")
            .release_id,
        first.id
    );
    assert_eq!(
        core.get_app(&project.app.id)
            .unwrap()
            .active_release
            .expect("v1 remains active")
            .id,
        first.id
    );
    assert_eq!(
        core.list_active_grants(&project.app.id).unwrap()[0].capability,
        CAP_STATE_READ
    );

    let rejected = core.install_app_release(
        &project.app.id,
        &second.id,
        &[(CAP_JOBS_RUN.into(), json!({}))],
        LOCAL_PRINCIPAL_ID,
    );
    assert!(matches!(rejected, Err(FoundationError::Validation(_))));
    assert_eq!(
        core.get_installation(&project.app.id)
            .unwrap()
            .unwrap()
            .release_id,
        first.id,
        "a rejected install must not partially activate the release"
    );
    assert_eq!(
        core.list_active_grants(&project.app.id).unwrap()[0].capability,
        CAP_STATE_READ,
        "a rejected install must not replace grants"
    );

    let updated = core
        .install_app_release(
            &project.app.id,
            &second.id,
            &[(CAP_STATE_WRITE.into(), json!({"source": "v2"}))],
            LOCAL_PRINCIPAL_ID,
        )
        .expect("install v2");
    assert_eq!(updated.release_id, second.id);
    assert_eq!(updated.installed_at, first_installation.installed_at);
    assert_eq!(
        core.list_active_grants(&project.app.id).unwrap()[0].capability,
        CAP_STATE_WRITE
    );

    core.install_app_release(
        &project.app.id,
        &first.id,
        &[(CAP_STATE_READ.into(), json!({"source": "rollback"}))],
        LOCAL_PRINCIPAL_ID,
    )
    .expect("roll back to v1");
    assert_eq!(
        core.get_installation(&project.app.id)
            .unwrap()
            .unwrap()
            .release_id,
        first.id
    );
    let rolled_back_grants = core.list_active_grants(&project.app.id).unwrap();
    assert_eq!(rolled_back_grants.len(), 1);
    assert_eq!(rolled_back_grants[0].capability, CAP_STATE_READ);
    assert_eq!(rolled_back_grants[0].scope, json!({"source": "rollback"}));
}

#[test]
fn action_runs_are_scoped_durable_and_idempotent() {
    let (directory, core) = open_core();
    core.ensure_default_first_party_apps()
        .expect("seed first-party apps");
    let (dispatcher, _) = publish_project(
        &core,
        "dispatcher",
        &[CAP_DISPATCH_ACTIONS_REQUEST],
        "<p>dispatcher</p>",
    );
    grant(
        &core,
        &dispatcher.app.id,
        CAP_DISPATCH_ACTIONS_REQUEST,
        json!({ "actions": ["app_canvas:project.create"] }),
    );
    let caller = core
        .active_principal(&dispatcher.app.id, LOCAL_PRINCIPAL_ID)
        .expect("dispatcher principal");
    let input = CreateActionRunInput {
        target_app_id: "app_canvas".into(),
        action: "project.create".into(),
        idempotency_key: "launch-1".into(),
        payload: json!({ "name": "Launch tracker" }),
    };
    let accepted = core.begin_action(&caller, &input).expect("begin action");
    assert_eq!(accepted.status, "accepted");
    assert_eq!(
        core.begin_action(&caller, &input)
            .expect("repeat action")
            .id,
        accepted.id
    );
    let conflicting_reuse = core.begin_action(
        &caller,
        &CreateActionRunInput {
            payload: json!({ "name": "Different input" }),
            ..input.clone()
        },
    );
    assert!(matches!(
        conflicting_reuse,
        Err(FoundationError::Conflict(_))
    ));
    assert_eq!(
        core.mark_action_running(&accepted.id)
            .expect("mark action running")
            .status,
        "running"
    );
    let completed = core
        .complete_action(&accepted.id, json!({ "projectId": "project_1" }))
        .expect("complete action");
    assert_eq!(completed.status, "succeeded");
    assert_eq!(
        core.begin_action(&caller, &input)
            .expect("replay completed action"),
        completed
    );
    drop(core);

    let reopened = FoundationCore::open(directory.path()).expect("reopen Foundation");
    assert_eq!(
        reopened.get_action(&accepted.id).expect("persisted action"),
        completed
    );
    assert_eq!(
        reopened
            .begin_action(&caller, &input)
            .expect("replay persisted completed action"),
        completed
    );
}

#[test]
fn a_generated_app_cannot_take_a_reserved_first_party_slug_or_shell_runtime() {
    let (_directory, core) = open_core();
    core.ensure_default_first_party_apps()
        .expect("seed first-party apps");
    let collision = core.create_app_project(
        &CreateAppProjectInput {
            slug: "docket".into(),
            name: "Counterfeit Docket".into(),
            description: String::new(),
            context_refs: json!({}),
        },
        LOCAL_PRINCIPAL_ID,
    );
    assert!(matches!(collision, Err(FoundationError::Conflict(_))));

    let project = core
        .create_app_project(
            &CreateAppProjectInput {
                slug: "generated-shell".into(),
                name: "Generated shell".into(),
                description: String::new(),
                context_refs: json!({}),
            },
            LOCAL_PRINCIPAL_ID,
        )
        .expect("create generated project");
    core.put_project_file(
        &PutProjectFileInput {
            project_id: project.project.id.clone(),
            path: "index.html".into(),
            content: "<p>static only</p>".into(),
            media_type: "text/html".into(),
            base_revision: None,
        },
        LOCAL_PRINCIPAL_ID,
    )
    .expect("put file");
    let build = core
        .start_build(&project.project.id, json!({}), LOCAL_PRINCIPAL_ID)
        .expect("start build");
    let shell_publish = core.publish_build(
        &build.id,
        &AppManifest {
            schema_version: 1,
            app_id: project.app.id,
            name: "Generated shell".into(),
            runtime: AppRuntime::Shell {
                route: "counterfeit".into(),
            },
            capabilities: vec![],
        },
        LOCAL_PRINCIPAL_ID,
    );
    assert!(matches!(shell_publish, Err(FoundationError::Forbidden(_))));
}

#[test]
fn capability_requires_the_active_release_declaration_and_an_active_grant() {
    let (_directory, core) = open_core();
    let (project, first_release) = publish_project(
        &core,
        "capability-app",
        &[CAP_STATE_READ, CAP_IDENTITY_READ],
        "<p>v1</p>",
    );
    let first_principal = AppPrincipal {
        app_id: project.app.id.clone(),
        release_id: first_release.id.clone(),
        user_id: LOCAL_PRINCIPAL_ID.into(),
    };
    assert!(matches!(
        core.authorize(&first_principal, CAP_STATE_READ, None),
        Err(FoundationError::Forbidden(_))
    ));
    grant(&core, &project.app.id, CAP_STATE_READ, json!({}));
    core.authorize(&first_principal, CAP_STATE_READ, None)
        .expect("declared and granted capability");
    assert!(matches!(
        core.grant_capability(
            &project.app.id,
            CAP_STATE_WRITE,
            json!({}),
            LOCAL_PRINCIPAL_ID
        ),
        Err(FoundationError::Validation(_))
    ));

    let current_file = core.get_app_project(&project.project.id).unwrap().files[0].clone();
    core.put_project_file(
        &PutProjectFileInput {
            project_id: project.project.id.clone(),
            path: "index.html".into(),
            content: "<p>v2</p>".into(),
            media_type: "text/html".into(),
            base_revision: Some(current_file.revision),
        },
        LOCAL_PRINCIPAL_ID,
    )
    .expect("update source");
    let build = core
        .start_build(&project.project.id, json!({}), LOCAL_PRINCIPAL_ID)
        .expect("start second build");
    let second_release = core
        .publish_build(
            &build.id,
            &AppManifest {
                schema_version: 1,
                app_id: project.app.id.clone(),
                name: project.app.name,
                runtime: AppRuntime::Static {
                    entrypoint: "index.html".into(),
                },
                capabilities: vec![CAP_IDENTITY_READ.into()],
            },
            LOCAL_PRINCIPAL_ID,
        )
        .expect("publish second release");
    let current_principal = AppPrincipal {
        app_id: project.app.id.clone(),
        release_id: second_release.id.clone(),
        user_id: LOCAL_PRINCIPAL_ID.into(),
    };
    assert!(matches!(
        core.authorize(&current_principal, CAP_IDENTITY_READ, None),
        Err(FoundationError::Forbidden(_))
    ));
    assert_eq!(
        core.get_app(&project.app.id)
            .expect("app remains installed")
            .active_release
            .expect("installed release")
            .id,
        first_release.id,
        "publishing must not activate an unreviewed release"
    );
    core.authorize(&first_principal, CAP_STATE_READ, None)
        .expect("the installed release keeps running after a build");
    core.install_app_release(
        &project.app.id,
        &second_release.id,
        &[(CAP_IDENTITY_READ.into(), json!({}))],
        LOCAL_PRINCIPAL_ID,
    )
    .expect("install second release");
    core.authorize(&current_principal, CAP_IDENTITY_READ, None)
        .expect("newly installed release is authorized");
    assert!(
        core.list_active_grants(&project.app.id)
            .expect("effective active-release grants")
            .iter()
            .all(|grant| grant.capability != CAP_STATE_READ)
    );
    assert_eq!(
        core.list_releases(&project.app.id)
            .expect("release history")
            .len(),
        2
    );
    assert!(matches!(
        core.authorize(&first_principal, CAP_STATE_READ, None),
        Err(FoundationError::Forbidden(_))
    ));
}

#[test]
fn replacing_capability_grants_is_validated_before_the_existing_set_changes() {
    let (_directory, core) = open_core();
    let (project, _release) = publish_project(
        &core,
        "atomic-grants-app",
        &[CAP_STATE_READ, CAP_STATE_WRITE],
        "<p>grants</p>",
    );
    grant(
        &core,
        &project.app.id,
        CAP_STATE_READ,
        json!({"source": "original"}),
    );

    let rejected = core.replace_capability_grants(
        &project.app.id,
        &[
            (CAP_STATE_WRITE.into(), json!({})),
            (CAP_JOBS_RUN.into(), json!({})),
        ],
        LOCAL_PRINCIPAL_ID,
    );
    assert!(matches!(rejected, Err(FoundationError::Validation(_))));
    let unchanged = core
        .list_active_grants(&project.app.id)
        .expect("list unchanged grants");
    assert_eq!(unchanged.len(), 1);
    assert_eq!(unchanged[0].capability, CAP_STATE_READ);
    assert_eq!(unchanged[0].scope, json!({"source": "original"}));

    let replaced = core
        .replace_capability_grants(
            &project.app.id,
            &[(CAP_STATE_WRITE.into(), json!({"source": "replacement"}))],
            LOCAL_PRINCIPAL_ID,
        )
        .expect("replace grants");
    assert_eq!(replaced.len(), 1);
    assert_eq!(replaced[0].capability, CAP_STATE_WRITE);
    assert_eq!(replaced[0].scope, json!({"source": "replacement"}));
    assert_eq!(
        core.list_active_grants(&project.app.id)
            .expect("list replacement grants"),
        replaced
    );
}

#[test]
fn docket_knowledge_grants_are_resource_scoped_and_revocable() {
    let (_directory, core) = open_core();
    let (project, release) = publish_project(
        &core,
        "knowledge-app",
        &[CAP_DOCKET_KNOWLEDGE_READ],
        "<p>knowledge</p>",
    );
    grant(
        &core,
        &project.app.id,
        CAP_DOCKET_KNOWLEDGE_READ,
        json!({"noteIds": ["note_allowed"]}),
    );
    let principal = AppPrincipal {
        app_id: project.app.id.clone(),
        release_id: release.id,
        user_id: LOCAL_PRINCIPAL_ID.into(),
    };
    core.authorize(
        &principal,
        CAP_DOCKET_KNOWLEDGE_READ,
        Some(&CapabilityResource {
            kind: "docket_note".into(),
            id: "note_allowed".into(),
        }),
    )
    .expect("allowed Docket note");
    assert!(matches!(
        core.authorize(
            &principal,
            CAP_DOCKET_KNOWLEDGE_READ,
            Some(&CapabilityResource {
                kind: "docket_note".into(),
                id: "note_other".into(),
            }),
        ),
        Err(FoundationError::Forbidden(_))
    ));
    core.revoke_capability(
        &project.app.id,
        CAP_DOCKET_KNOWLEDGE_READ,
        LOCAL_PRINCIPAL_ID,
    )
    .expect("revoke Docket grant");
    assert!(matches!(
        core.authorize(
            &principal,
            CAP_DOCKET_KNOWLEDGE_READ,
            Some(&CapabilityResource {
                kind: "docket_note".into(),
                id: "note_allowed".into(),
            }),
        ),
        Err(FoundationError::Forbidden(_))
    ));
}

#[test]
fn bind_docket_note_and_put_state_atomically_rotates_binding_state_and_exact_note_grant() {
    let (_directory, core) = open_core();
    let (project, release) = publish_project(
        &core,
        "binding-app",
        &[CAP_STATE_READ, CAP_STATE_WRITE, CAP_DOCKET_KNOWLEDGE_READ],
        "<p>binding</p>",
    );
    grant(&core, &project.app.id, CAP_STATE_READ, json!({}));
    grant(&core, &project.app.id, CAP_STATE_WRITE, json!({}));
    grant(
        &core,
        &project.app.id,
        CAP_DOCKET_KNOWLEDGE_READ,
        json!({"noteIds": ["note_old"]}),
    );
    let principal = AppPrincipal {
        app_id: project.app.id.clone(),
        release_id: release.id,
        user_id: LOCAL_PRINCIPAL_ID.into(),
    };

    let (updated, state) = core
        .bind_docket_note_and_put_state(
            &principal,
            &BindDocketNoteStateInput {
                project_id: project.project.id.clone(),
                note_id: "note_new".into(),
                note_title: "New production script".into(),
                note_revision: 7,
                state_key: "source".into(),
                state_value: json!({
                    "noteId": "note_new",
                    "revision": 7,
                    "status": "ready"
                }),
                base_state_revision: None,
            },
            LOCAL_PRINCIPAL_ID,
        )
        .expect("atomically bind note and create app state");

    assert_eq!(updated.project.revision, project.project.revision + 1);
    assert_eq!(
        updated.project.context_refs["docket"],
        json!({
            "noteId": "note_new",
            "revision": 7,
            "title": "New production script"
        })
    );
    assert_eq!(state.app_id, project.app.id);
    assert_eq!(state.key, "source");
    assert_eq!(state.revision, 1);
    assert_eq!(
        state.value,
        json!({
            "noteId": "note_new",
            "revision": 7,
            "status": "ready"
        })
    );
    assert_eq!(
        core.get_state(&principal, "source")
            .expect("read bound app state"),
        Some(state)
    );

    let grants = core
        .list_active_grants(&principal.app_id)
        .expect("list rotated grants");
    let docket_grants = grants
        .iter()
        .filter(|grant| grant.capability == CAP_DOCKET_KNOWLEDGE_READ)
        .collect::<Vec<_>>();
    assert_eq!(docket_grants.len(), 1);
    assert_eq!(docket_grants[0].scope, json!({"noteIds": ["note_new"]}));
    core.authorize(
        &principal,
        CAP_DOCKET_KNOWLEDGE_READ,
        Some(&CapabilityResource {
            kind: "docket_note".into(),
            id: "note_new".into(),
        }),
    )
    .expect("new note is authorized");
    assert!(matches!(
        core.authorize(
            &principal,
            CAP_DOCKET_KNOWLEDGE_READ,
            Some(&CapabilityResource {
                kind: "docket_note".into(),
                id: "note_old".into(),
            }),
        ),
        Err(FoundationError::Forbidden(_))
    ));
}

#[test]
fn bind_docket_note_and_put_state_conflict_preserves_binding_grant_and_state() {
    let (_directory, core) = open_core();
    let (project, release) = publish_project(
        &core,
        "binding-conflict-app",
        &[CAP_STATE_READ, CAP_STATE_WRITE, CAP_DOCKET_KNOWLEDGE_READ],
        "<p>binding conflict</p>",
    );
    grant(&core, &project.app.id, CAP_STATE_READ, json!({}));
    grant(&core, &project.app.id, CAP_STATE_WRITE, json!({}));
    grant(
        &core,
        &project.app.id,
        CAP_DOCKET_KNOWLEDGE_READ,
        json!({"noteIds": ["note_initial"]}),
    );
    let principal = AppPrincipal {
        app_id: project.app.id.clone(),
        release_id: release.id,
        user_id: LOCAL_PRINCIPAL_ID.into(),
    };
    core.bind_docket_note_and_put_state(
        &principal,
        &BindDocketNoteStateInput {
            project_id: project.project.id.clone(),
            note_id: "note_bound".into(),
            note_title: "Bound script".into(),
            note_revision: 3,
            state_key: "source".into(),
            state_value: json!({"noteId": "note_bound", "revision": 3}),
            base_state_revision: None,
        },
        LOCAL_PRINCIPAL_ID,
    )
    .expect("establish binding baseline");

    let project_before = core
        .get_app_project(&project.project.id)
        .expect("read project baseline")
        .project;
    let state_before = core
        .get_state(&principal, "source")
        .expect("read state baseline")
        .expect("bound state");
    let grants_before = core
        .list_active_grants(&principal.app_id)
        .expect("read grant baseline");

    let result = core.bind_docket_note_and_put_state(
        &principal,
        &BindDocketNoteStateInput {
            project_id: project.project.id.clone(),
            note_id: "note_rejected".into(),
            note_title: "Rejected script".into(),
            note_revision: 9,
            state_key: "source".into(),
            state_value: json!({"noteId": "note_rejected", "revision": 9}),
            base_state_revision: Some(state_before.revision + 1),
        },
        LOCAL_PRINCIPAL_ID,
    );
    assert!(matches!(result, Err(FoundationError::Conflict(_))));

    let project_after = core
        .get_app_project(&project.project.id)
        .expect("read project after conflict")
        .project;
    let state_after = core
        .get_state(&principal, "source")
        .expect("read state after conflict")
        .expect("bound state after conflict");
    let grants_after = core
        .list_active_grants(&principal.app_id)
        .expect("read grants after conflict");
    assert_eq!(project_after, project_before);
    assert_eq!(state_after, state_before);
    assert_eq!(grants_after, grants_before);
    core.authorize(
        &principal,
        CAP_DOCKET_KNOWLEDGE_READ,
        Some(&CapabilityResource {
            kind: "docket_note".into(),
            id: "note_bound".into(),
        }),
    )
    .expect("original note remains authorized");
    assert!(matches!(
        core.authorize(
            &principal,
            CAP_DOCKET_KNOWLEDGE_READ,
            Some(&CapabilityResource {
                kind: "docket_note".into(),
                id: "note_rejected".into(),
            }),
        ),
        Err(FoundationError::Forbidden(_))
    ));
}

#[test]
fn app_state_is_private_and_revision_checked() {
    let (_directory, core) = open_core();
    let (one, one_release) = publish_project(
        &core,
        "state-one",
        &[CAP_STATE_READ, CAP_STATE_WRITE],
        "<p>one</p>",
    );
    let (two, two_release) = publish_project(
        &core,
        "state-two",
        &[CAP_STATE_READ, CAP_STATE_WRITE],
        "<p>two</p>",
    );
    for app in [&one.app, &two.app] {
        grant(&core, &app.id, CAP_STATE_READ, json!({}));
        grant(&core, &app.id, CAP_STATE_WRITE, json!({}));
    }
    let one_principal = AppPrincipal {
        app_id: one.app.id.clone(),
        release_id: one_release.id,
        user_id: LOCAL_PRINCIPAL_ID.into(),
    };
    let two_principal = AppPrincipal {
        app_id: two.app.id.clone(),
        release_id: two_release.id.clone(),
        user_id: LOCAL_PRINCIPAL_ID.into(),
    };
    let first = core
        .put_state(&one_principal, "editor.scenes", json!([1]), None)
        .expect("create app one state");
    assert_eq!(first.revision, 1);
    assert!(matches!(
        core.put_state(&one_principal, "editor.scenes", json!([2]), None),
        Err(FoundationError::Conflict(_))
    ));
    let second = core
        .put_state(
            &one_principal,
            "editor.scenes",
            json!([2]),
            Some(first.revision),
        )
        .expect("revision-checked update");
    assert_eq!(second.revision, 2);
    core.put_state(&two_principal, "editor.scenes", json!(["other"]), None)
        .expect("independent app two state");
    assert_eq!(
        core.get_state(&one_principal, "editor.scenes")
            .unwrap()
            .unwrap()
            .value,
        json!([2])
    );
    assert_eq!(
        core.get_state(&two_principal, "editor.scenes")
            .unwrap()
            .unwrap()
            .value,
        json!(["other"])
    );

    let forged = AppPrincipal {
        app_id: one.app.id,
        release_id: two_release.id,
        user_id: LOCAL_PRINCIPAL_ID.into(),
    };
    assert!(matches!(
        core.get_state(&forged, "editor.scenes"),
        Err(FoundationError::Forbidden(_))
    ));
}

#[test]
fn project_crud_uses_revisions_and_rejects_unsafe_paths() {
    let (_directory, core) = open_core();
    let created = core
        .create_app_project(
            &CreateAppProjectInput {
                slug: "project-crud".into(),
                name: "Project CRUD".into(),
                description: String::new(),
                context_refs: json!({}),
            },
            LOCAL_PRINCIPAL_ID,
        )
        .expect("create project");
    let updated = core
        .update_app_project(
            &UpdateAppProjectInput {
                project_id: created.project.id.clone(),
                name: "Project CRUD renamed".into(),
                description: "Updated".into(),
                context_refs: json!({"source": "docket"}),
                base_revision: created.project.revision,
            },
            LOCAL_PRINCIPAL_ID,
        )
        .expect("update project");
    assert_eq!(updated.project.revision, created.project.revision + 1);
    assert!(matches!(
        core.update_app_project(
            &UpdateAppProjectInput {
                project_id: created.project.id.clone(),
                name: "Stale".into(),
                description: String::new(),
                context_refs: json!({}),
                base_revision: created.project.revision,
            },
            LOCAL_PRINCIPAL_ID,
        ),
        Err(FoundationError::Conflict(_))
    ));
    for unsafe_path in [
        "../docket.sqlite3",
        "/tmp/index.html",
        "nested/../../escape",
        r"nested\escape.html",
    ] {
        assert!(matches!(
            core.put_project_file(
                &PutProjectFileInput {
                    project_id: created.project.id.clone(),
                    path: unsafe_path.into(),
                    content: "bad".into(),
                    media_type: "text/html".into(),
                    base_revision: None,
                },
                LOCAL_PRINCIPAL_ID,
            ),
            Err(FoundationError::Validation(_))
        ));
    }
    core.archive_app_project(&created.project.id, LOCAL_PRINCIPAL_ID)
        .expect("archive project");
    assert!(
        core.list_app_projects(false)
            .expect("active projects")
            .is_empty()
    );
    assert_eq!(core.list_app_projects(true).expect("all projects").len(), 1);
}

#[test]
fn build_source_and_context_are_snapshotted_and_releases_remain_immutable() {
    let (_directory, core) = open_core();
    let project = core
        .create_app_project(
            &CreateAppProjectInput {
                slug: "snapshot-build".into(),
                name: "Snapshot build".into(),
                description: String::new(),
                context_refs: json!({}),
            },
            LOCAL_PRINCIPAL_ID,
        )
        .expect("create project");
    let original = core
        .put_project_file(
            &PutProjectFileInput {
                project_id: project.project.id.clone(),
                path: "index.html".into(),
                content: "<p>immutable v1</p>".into(),
                media_type: "text/html".into(),
                base_revision: None,
            },
            LOCAL_PRINCIPAL_ID,
        )
        .expect("put v1");
    let build = core
        .start_build(
            &project.project.id,
            json!({"noteId": "note_1", "revision": 7}),
            LOCAL_PRINCIPAL_ID,
        )
        .expect("snapshot build");
    core.put_project_file(
        &PutProjectFileInput {
            project_id: project.project.id.clone(),
            path: "index.html".into(),
            content: "<p>mutable v2</p>".into(),
            media_type: "text/html".into(),
            base_revision: Some(original.revision),
        },
        LOCAL_PRINCIPAL_ID,
    )
    .expect("edit project after build snapshot");
    let release = core
        .publish_build(
            &build.id,
            &AppManifest {
                schema_version: 1,
                app_id: project.app.id.clone(),
                name: project.app.name,
                runtime: AppRuntime::Static {
                    entrypoint: "index.html".into(),
                },
                capabilities: vec![],
            },
            LOCAL_PRINCIPAL_ID,
        )
        .expect("publish immutable snapshot");
    let entrypoint = core
        .release_entrypoint_path_for_shell(&release.id)
        .expect("resolve entrypoint");
    assert_eq!(
        fs::read_to_string(entrypoint).expect("read immutable release"),
        "<p>immutable v1</p>"
    );
    assert_eq!(
        core.get_build(&build.id).unwrap().context_snapshot,
        json!({"noteId": "note_1", "revision": 7})
    );
    let events = core
        .list_build_events(&build.id)
        .expect("build event history");
    assert_eq!(
        events
            .iter()
            .map(|event| event.kind.as_str())
            .collect::<Vec<_>>(),
        vec!["queued", "succeeded"]
    );

    let connection = rusqlite::Connection::open(core.db_path()).expect("inspect immutable records");
    assert!(
        connection
            .execute(
                "UPDATE app_build_files SET content = X'00' WHERE build_id = ?1",
                [&build.id],
            )
            .is_err()
    );
    assert!(
        connection
            .execute(
                "UPDATE app_releases SET manifest_json = '{}' WHERE id = ?1",
                [&release.id],
            )
            .is_err()
    );
}

#[test]
fn shell_reads_reject_tampered_and_undeclared_release_files() {
    let (directory, core) = open_core();
    let project = core
        .create_app_project(
            &CreateAppProjectInput {
                slug: "verified-release".into(),
                name: "Verified release".into(),
                description: String::new(),
                context_refs: json!({}),
            },
            LOCAL_PRINCIPAL_ID,
        )
        .expect("create project");
    for (path, content, media_type) in [
        ("index.html", "<main>verified</main>", "text/html"),
        ("styles.css", "main { color: blue; }", "text/css"),
        ("app.js", "console.log('safe');", "application/javascript"),
    ] {
        core.put_project_file(
            &PutProjectFileInput {
                project_id: project.project.id.clone(),
                path: path.into(),
                content: content.into(),
                media_type: media_type.into(),
                base_revision: None,
            },
            LOCAL_PRINCIPAL_ID,
        )
        .expect("put release file");
    }
    let build = core
        .start_build(&project.project.id, json!({}), LOCAL_PRINCIPAL_ID)
        .expect("start build");
    let release = core
        .publish_build(
            &build.id,
            &AppManifest {
                schema_version: 1,
                app_id: project.app.id,
                name: project.app.name,
                runtime: AppRuntime::Static {
                    entrypoint: "index.html".into(),
                },
                capabilities: vec![],
            },
            LOCAL_PRINCIPAL_ID,
        )
        .expect("publish release");

    assert_eq!(
        core.read_release_file_for_shell(&release.id, "app.js")
            .expect("read verified JavaScript"),
        b"console.log('safe');"
    );

    let release_root = directory.path().join("releases").join(&release.id);
    fs::write(release_root.join("app.js"), b"console.log('evil');")
        .expect("tamper JavaScript with same-sized bytes");
    let digest_tamper = core.read_release_file_for_shell(&release.id, "app.js");
    assert!(matches!(digest_tamper, Err(FoundationError::Integrity(_))));

    fs::write(
        release_root.join("styles.css"),
        b"main { color: blue; } /* changed */",
    )
    .expect("tamper stylesheet size");
    let size_tamper = core.read_release_file_for_shell(&release.id, "styles.css");
    assert!(matches!(size_tamper, Err(FoundationError::Integrity(_))));

    fs::write(release_root.join("undeclared.js"), b"alert('no');")
        .expect("write undeclared release file");
    let undeclared = core.read_release_file_for_shell(&release.id, "undeclared.js");
    assert!(matches!(undeclared, Err(FoundationError::Integrity(_))));
}

#[test]
fn failed_build_cannot_activate_a_release_or_be_published_later() {
    let (_directory, core) = open_core();
    let project = core
        .create_app_project(
            &CreateAppProjectInput {
                slug: "failed-build".into(),
                name: "Failed build".into(),
                description: String::new(),
                context_refs: json!({}),
            },
            LOCAL_PRINCIPAL_ID,
        )
        .expect("create project");
    core.put_project_file(
        &PutProjectFileInput {
            project_id: project.project.id.clone(),
            path: "index.html".into(),
            content: "<p>will fail</p>".into(),
            media_type: "text/html".into(),
            base_revision: None,
        },
        LOCAL_PRINCIPAL_ID,
    )
    .expect("put file");
    let build = core
        .start_build(&project.project.id, json!({}), LOCAL_PRINCIPAL_ID)
        .expect("start build");
    core.mark_build_running(&build.id).expect("mark running");
    let failed = core.fail_build(&build.id, "renderer failed").expect("fail");
    assert_eq!(failed.status, "failed");
    assert!(
        core.get_app(&project.app.id)
            .unwrap()
            .active_release
            .is_none()
    );
    let publish = core.publish_build(
        &build.id,
        &AppManifest {
            schema_version: 1,
            app_id: project.app.id,
            name: "Failed build".into(),
            runtime: AppRuntime::Static {
                entrypoint: "index.html".into(),
            },
            capabilities: vec![],
        },
        LOCAL_PRINCIPAL_ID,
    );
    assert!(matches!(publish, Err(FoundationError::Conflict(_))));
}

#[test]
fn missing_entrypoint_and_unknown_capabilities_fail_before_release_creation() {
    let (_directory, core) = open_core();
    let project = core
        .create_app_project(
            &CreateAppProjectInput {
                slug: "invalid-manifest".into(),
                name: "Invalid manifest".into(),
                description: String::new(),
                context_refs: json!({}),
            },
            LOCAL_PRINCIPAL_ID,
        )
        .expect("create project");
    core.put_project_file(
        &PutProjectFileInput {
            project_id: project.project.id.clone(),
            path: "main.html".into(),
            content: "<p>main</p>".into(),
            media_type: "text/html".into(),
            base_revision: None,
        },
        LOCAL_PRINCIPAL_ID,
    )
    .expect("put file");
    let build = core
        .start_build(&project.project.id, json!({}), LOCAL_PRINCIPAL_ID)
        .expect("start build");
    let missing = core.publish_build(
        &build.id,
        &AppManifest {
            schema_version: 1,
            app_id: project.app.id.clone(),
            name: "Invalid manifest".into(),
            runtime: AppRuntime::Static {
                entrypoint: "index.html".into(),
            },
            capabilities: vec![],
        },
        LOCAL_PRINCIPAL_ID,
    );
    assert!(matches!(missing, Err(FoundationError::Validation(_))));
    let unknown = core.publish_build(
        &build.id,
        &AppManifest {
            schema_version: 1,
            app_id: project.app.id.clone(),
            name: "Invalid manifest".into(),
            runtime: AppRuntime::Static {
                entrypoint: "main.html".into(),
            },
            capabilities: vec!["foundation.superuser".into()],
        },
        LOCAL_PRINCIPAL_ID,
    );
    assert!(matches!(unknown, Err(FoundationError::Validation(_))));
    assert!(
        core.get_app(&project.app.id)
            .unwrap()
            .active_release
            .is_none()
    );
}

#[test]
fn artifacts_are_private_immutable_and_resolve_only_inside_the_store() {
    let (_directory, core) = open_core();
    let (one, one_release) = publish_project(
        &core,
        "artifact-one",
        &[CAP_ARTIFACTS_READ, CAP_ARTIFACTS_WRITE],
        "<p>one</p>",
    );
    let (two, two_release) = publish_project(
        &core,
        "artifact-two",
        &[CAP_ARTIFACTS_READ, CAP_ARTIFACTS_WRITE],
        "<p>two</p>",
    );
    for app in [&one.app, &two.app] {
        grant(&core, &app.id, CAP_ARTIFACTS_READ, json!({}));
        grant(&core, &app.id, CAP_ARTIFACTS_WRITE, json!({}));
    }
    let one_principal = AppPrincipal {
        app_id: one.app.id,
        release_id: one_release.id,
        user_id: LOCAL_PRINCIPAL_ID.into(),
    };
    let two_principal = AppPrincipal {
        app_id: two.app.id,
        release_id: two_release.id,
        user_id: LOCAL_PRINCIPAL_ID.into(),
    };
    let artifact = core
        .create_artifact_bytes(
            &one_principal,
            &CreateArtifactInput {
                kind: "video".into(),
                name: "preview.mp4".into(),
                media_type: "video/mp4".into(),
                metadata: json!({"durationSeconds": 2}),
                build_id: None,
            },
            b"fake-mp4",
        )
        .expect("create artifact");
    assert_eq!(core.list_artifacts(&one_principal).unwrap().len(), 1);
    assert!(core.list_artifacts(&two_principal).unwrap().is_empty());
    let artifact_path = core
        .resolve_artifact_for_shell(&artifact.id)
        .expect("resolve verified artifact");
    assert_eq!(fs::read(&artifact_path).unwrap(), b"fake-mp4");
    fs::write(&artifact_path, b"fake-mpX").expect("tamper artifact with same-sized bytes");
    assert!(matches!(
        core.resolve_artifact_for_shell(&artifact.id),
        Err(FoundationError::Integrity(_))
    ));

    let connection =
        rusqlite::Connection::open(core.db_path()).expect("inspect immutable artifact");
    assert!(
        connection
            .execute(
                "UPDATE artifacts SET name = 'tampered.mp4' WHERE id = ?1",
                [&artifact.id],
            )
            .is_err()
    );
    assert!(
        connection
            .execute("DELETE FROM artifacts WHERE id = ?1", [&artifact.id])
            .is_err()
    );
}

#[test]
fn trusted_artifact_registration_rejects_files_outside_the_allowed_root() {
    let (_directory, core) = open_core();
    let (project, release) = publish_project(
        &core,
        "trusted-artifact",
        &[CAP_ARTIFACTS_WRITE],
        "<p>artifact</p>",
    );
    grant(&core, &project.app.id, CAP_ARTIFACTS_WRITE, json!({}));
    let principal = AppPrincipal {
        app_id: project.app.id,
        release_id: release.id,
        user_id: LOCAL_PRINCIPAL_ID.into(),
    };
    let allowed = tempdir().expect("allowed staging root");
    let outside = tempdir().expect("outside staging root");
    let outside_file = outside.path().join("render.mp4");
    fs::write(&outside_file, b"outside").expect("write outside artifact");
    let result = core.register_trusted_artifact_file(
        &principal,
        &CreateArtifactInput {
            kind: "video".into(),
            name: "render.mp4".into(),
            media_type: "video/mp4".into(),
            metadata: json!({}),
            build_id: None,
        },
        allowed.path(),
        &outside_file,
    );
    assert!(matches!(result, Err(FoundationError::Forbidden(_))));
}

#[test]
fn store_survives_reopen_and_rejects_a_future_schema_version() {
    let (directory, core) = open_core();
    let (project, release) = publish_project(&core, "persistent-app", &[], "<p>persistent</p>");
    let app_id = project.app.id;
    let release_id = release.id;
    drop(core);

    let reopened = FoundationCore::open(directory.path()).expect("reopen Foundation");
    assert_eq!(
        reopened
            .get_app(&app_id)
            .unwrap()
            .active_release
            .unwrap()
            .id,
        release_id
    );
    drop(reopened);
    let database = directory.path().join("foundation.sqlite3");
    let connection = rusqlite::Connection::open(&database).expect("open database");
    connection
        .pragma_update(None, "user_version", 5)
        .expect("mark future schema");
    drop(connection);
    assert!(matches!(
        FoundationCore::open(directory.path()),
        Err(FoundationError::Validation(_))
    ));
}

#[test]
fn version_two_store_is_backed_up_and_migrates_explicit_installations() {
    let (directory, core) = open_core();
    core.ensure_default_first_party_apps()
        .expect("seed installed first-party apps");
    let (legacy_installed, legacy_release) = publish_project(
        &core,
        "legacy-installed",
        &[CAP_STATE_READ],
        "<p>installed</p>",
    );
    grant(&core, &legacy_installed.app.id, CAP_STATE_READ, json!({}));
    let installed_file = core
        .get_app_project(&legacy_installed.project.id)
        .unwrap()
        .files[0]
        .clone();
    core.put_project_file(
        &PutProjectFileInput {
            project_id: legacy_installed.project.id.clone(),
            path: "index.html".into(),
            content: "<p>pending update</p>".into(),
            media_type: "text/html".into(),
            base_revision: Some(installed_file.revision),
        },
        LOCAL_PRINCIPAL_ID,
    )
    .expect("prepare legacy pending update");
    let legacy_pending_release = publish_existing_project(
        &core,
        &core
            .get_app_project(&legacy_installed.project.id)
            .expect("reload legacy installed project"),
        &[CAP_STATE_WRITE],
    );
    let legacy_unreviewed =
        create_project_with_source(&core, "legacy-unreviewed", "<p>unreviewed</p>");
    let unreviewed_release =
        publish_existing_project(&core, &legacy_unreviewed, &[CAP_STATE_WRITE]);

    let database = core.db_path().to_path_buf();
    drop(core);
    let connection = rusqlite::Connection::open(&database).expect("open v2 fixture");
    connection
        .execute(
            "UPDATE apps SET active_release_id = ?2 WHERE id = ?1",
            [&legacy_installed.app.id, &legacy_pending_release.id],
        )
        .expect("simulate v2 update publication before approval");
    connection
        .execute(
            "UPDATE apps SET active_release_id = ?2 WHERE id = ?1",
            [&legacy_unreviewed.app.id, &unreviewed_release.id],
        )
        .expect("simulate v2 auto-activated build");
    connection
        .execute("DROP TABLE app_installations", [])
        .expect("remove v3 installation table from fixture");
    connection
        .pragma_update(None, "user_version", 2)
        .expect("mark fixture schema v2");
    drop(connection);

    let migrated = FoundationCore::open(directory.path()).expect("migrate v2 fixture");
    assert!(
        migrated
            .get_installation("app_docket")
            .expect("first-party migration")
            .is_some(),
        "first-party active releases must remain installed"
    );
    assert_eq!(
        migrated
            .get_installation(&legacy_installed.app.id)
            .expect("generated migration")
            .expect("legacy grants prove prior installation")
            .release_id,
        legacy_release.id
    );
    assert_eq!(
        migrated
            .get_app(&legacy_installed.app.id)
            .unwrap()
            .active_release
            .expect("restored prior installed release")
            .id,
        legacy_release.id,
        "migration must restore the latest release compatible with the reviewed grants"
    );
    assert!(
        migrated
            .list_releases(&legacy_installed.app.id)
            .unwrap()
            .iter()
            .any(|release| release.id == legacy_pending_release.id),
        "migration must retain the pending immutable update"
    );
    assert!(
        migrated
            .get_app(&legacy_unreviewed.app.id)
            .unwrap()
            .active_release
            .is_none(),
        "a v2 build without its requested grants was never installed"
    );
    assert!(
        migrated
            .get_installation(&legacy_unreviewed.app.id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        migrated.list_releases(&legacy_unreviewed.app.id).unwrap()[0].id,
        unreviewed_release.id,
        "migration must preserve the immutable build"
    );

    let backup = directory.path().join("foundation.sqlite3.pre-v4-backup");
    assert!(backup.is_file(), "migration must preserve a pre-v4 backup");
    #[cfg(unix)]
    assert_eq!(
        fs::metadata(&backup).unwrap().permissions().mode() & 0o777,
        0o600,
        "migration backup must remain private"
    );
    let backup_connection =
        rusqlite::Connection::open_with_flags(&backup, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .expect("open migration backup");
    assert_eq!(
        backup_connection
            .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert_eq!(
        backup_connection
            .pragma_query_value(None, "quick_check", |row| row.get::<_, String>(0))
            .unwrap(),
        "ok"
    );
}

#[test]
fn version_three_store_retires_removed_first_party_apps() {
    let (directory, core) = open_core();
    core.ensure_default_first_party_apps()
        .expect("seed current first-party apps");
    for (id, slug, name, route) in [
        ("app_patchbay", "patchbay", "Patchbay", "patchbay"),
        (
            "app_video_production_workspace",
            "video-production-workspace",
            "Video Workspace",
            "video",
        ),
    ] {
        core.ensure_first_party_app(&FirstPartyAppSeed {
            id: id.into(),
            slug: slug.into(),
            name: name.into(),
            description: String::new(),
            route: route.into(),
            capabilities: vec![CAP_IDENTITY_READ.into(), CAP_STATE_READ.into()],
        })
        .expect("seed retired first-party app");
    }
    let database = core.db_path().to_path_buf();
    drop(core);
    let connection = rusqlite::Connection::open(&database).expect("open v3 fixture");
    connection
        .execute(
            "INSERT INTO app_capability_grants
             (id, app_id, capability, scope_json, granted_by, granted_at)
             VALUES ('grant_legacy_video', 'app_video_production_workspace',
                     'video.projects.read', '{}', ?1, '2026-01-01T00:00:00.000Z')",
            [LOCAL_PRINCIPAL_ID],
        )
        .expect("simulate a grant for a capability this build no longer knows");
    connection
        .execute(
            "INSERT INTO app_projects
             (id, workspace_id, app_id, name, status, revision, created_by, created_at,
              updated_at)
             VALUES ('project_video_production_workspace', 'workspace_default',
                     'app_video_production_workspace', 'Video Production Workspace', 'active',
                     1, ?1, '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z')",
            [LOCAL_PRINCIPAL_ID],
        )
        .expect("simulate the legacy generated Video source project");
    connection
        .pragma_update(None, "user_version", 3)
        .expect("mark fixture schema v3");
    drop(connection);

    let migrated = FoundationCore::open(directory.path()).expect("migrate v3 fixture");
    let apps = migrated
        .ensure_default_first_party_apps()
        .expect("startup seeding after retirement");
    assert_eq!(
        apps.iter().map(|app| app.id.as_str()).collect::<Vec<_>>(),
        ["app_docket", "app_canvas"]
    );
    let bootstrap = migrated.bootstrap().expect("bootstrap after retirement");
    assert!(
        bootstrap.apps.iter().all(|app| !matches!(
            app.id.as_str(),
            "app_patchbay" | "app_video_production_workspace"
        )),
        "retired apps must not load"
    );
    assert!(bootstrap.projects.is_empty());
    for app_id in ["app_patchbay", "app_video_production_workspace"] {
        let app = migrated
            .get_app(app_id)
            .expect("retired app history remains");
        assert_eq!(app.status, "archived");
        assert!(matches!(
            migrated.active_principal(app_id, LOCAL_PRINCIPAL_ID),
            Err(FoundationError::Forbidden(_))
        ));
    }
    let connection = rusqlite::Connection::open(&database).expect("inspect migrated store");
    let unrevoked: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM app_capability_grants
             WHERE app_id IN ('app_patchbay', 'app_video_production_workspace')
               AND revoked_at IS NULL",
            [],
            |row| row.get(0),
        )
        .expect("count retired grants");
    assert_eq!(unrevoked, 0);
    assert!(
        directory
            .path()
            .join("foundation.sqlite3.pre-v4-backup")
            .is_file(),
        "retirement must preserve a pre-v4 backup"
    );
}
