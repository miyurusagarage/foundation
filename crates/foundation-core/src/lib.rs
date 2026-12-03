mod models;
mod schema;

use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    time::Duration,
};

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};

use chrono::{SecondsFormat, Utc};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params, types::Type,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub use models::*;

pub const LOCAL_PRINCIPAL_ID: &str = "principal_local";
pub const DEFAULT_WORKSPACE_ID: &str = "workspace_default";

const MAX_PROJECT_FILE_BYTES: usize = 4 * 1024 * 1024;
const MAX_STATE_BYTES: usize = 256 * 1024;
const MAX_CONTEXT_BYTES: usize = 1024 * 1024;
const MAX_INLINE_ARTIFACT_BYTES: usize = 16 * 1024 * 1024;
const MAX_ACTION_PAYLOAD_BYTES: usize = 1024 * 1024;
const MAX_ACTION_RESULT_BYTES: usize = 1024 * 1024;
#[cfg(unix)]
const PRIVATE_DIRECTORY_MODE: u32 = 0o700;
#[cfg(unix)]
const PRIVATE_FILE_MODE: u32 = 0o600;

pub const CAP_IDENTITY_READ: &str = "foundation.identity.read";
pub const CAP_STATE_READ: &str = "foundation.state.read";
pub const CAP_STATE_WRITE: &str = "foundation.state.write";
pub const CAP_ARTIFACTS_READ: &str = "foundation.artifacts.read";
pub const CAP_ARTIFACTS_WRITE: &str = "foundation.artifacts.write";
pub const CAP_JOBS_RUN: &str = "foundation.jobs.run";
pub const CAP_DOCKET_KNOWLEDGE_READ: &str = "docket.knowledge.read";
pub const CAP_DOCKET_PROPOSALS_CREATE: &str = "docket.proposals.create";
pub const CAP_DISPATCH_ACTIONS_REQUEST: &str = "dispatch.actions.request";

const KNOWN_CAPABILITIES: &[&str] = &[
    CAP_IDENTITY_READ,
    CAP_STATE_READ,
    CAP_STATE_WRITE,
    CAP_ARTIFACTS_READ,
    CAP_ARTIFACTS_WRITE,
    CAP_JOBS_RUN,
    CAP_DOCKET_KNOWLEDGE_READ,
    CAP_DOCKET_PROPOSALS_CREATE,
    CAP_DISPATCH_ACTIONS_REQUEST,
];

// Earlier builds shipped these as first-party apps. Their records are kept for
// history but archived and stripped of authority so they never load again.
const RETIRED_FIRST_PARTY_APP_IDS: &[&str] = &["app_patchbay", "app_video_production_workspace"];

#[derive(Debug, thiserror::Error)]
pub enum FoundationError {
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("validation failed: {0}")]
    Validation(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("integrity check failed: {0}")]
    Integrity(String),
}

pub type Result<T> = std::result::Result<T, FoundationError>;

#[derive(Debug, Clone)]
pub struct FoundationCore {
    root_dir: PathBuf,
    db_path: PathBuf,
    releases_dir: PathBuf,
    artifacts_dir: PathBuf,
    staging_dir: PathBuf,
}

impl FoundationCore {
    pub fn open(root_dir: impl AsRef<Path>) -> Result<Self> {
        let root_dir = root_dir.as_ref().to_path_buf();
        secure_private_directory(&root_dir)?;
        // SQLite's NOFOLLOW mode rejects a symlink in any ancestor (including macOS's
        // ordinary /var -> /private/var alias), so retain the no-follow guarantee on a
        // canonical path after rejecting a symlink at the app-owned root itself.
        #[cfg(unix)]
        let root_dir = fs::canonicalize(root_dir)?;
        let releases_dir = root_dir.join("releases");
        let artifacts_dir = root_dir.join("artifacts");
        let staging_dir = root_dir.join("staging");
        secure_private_directory(&releases_dir)?;
        secure_private_directory(&artifacts_dir)?;
        secure_private_directory(&staging_dir)?;
        let core = Self {
            db_path: root_dir.join("foundation.sqlite3"),
            root_dir,
            releases_dir,
            artifacts_dir,
            staging_dir,
        };
        prepare_private_sqlite_file(&core.db_path)?;
        core.back_up_before_migration()?;
        core.initialize()?;
        Ok(core)
    }

    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    fn connection(&self) -> Result<Connection> {
        prepare_private_sqlite_file(&self.db_path)?;
        harden_existing_sqlite_sidecars(&self.db_path)?;
        let flags = OpenFlags::default();
        #[cfg(unix)]
        let flags = flags | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let connection = Connection::open_with_flags(&self.db_path, flags)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;",
        )?;
        harden_existing_sqlite_sidecars(&self.db_path)?;
        Ok(connection)
    }

    fn back_up_before_migration(&self) -> Result<()> {
        if !self.db_path.is_file() {
            return Ok(());
        }
        let connection = self.connection()?;
        let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version <= 0 || version >= schema::SCHEMA_VERSION {
            return Ok(());
        }
        let (busy, _, _): (i64, i64, i64) =
            connection.query_row("PRAGMA wal_checkpoint(FULL)", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?;
        if busy != 0 {
            return Err(FoundationError::Conflict(
                "Foundation could not checkpoint its store before migration".into(),
            ));
        }
        drop(connection);

        let backup_path = self.root_dir.join(format!(
            "foundation.sqlite3.pre-v{}-backup",
            schema::SCHEMA_VERSION
        ));
        match fs::symlink_metadata(&backup_path) {
            Ok(_) => {
                harden_existing_private_file(&backup_path)?;
                validate_migration_backup(&backup_path, version)?;
                return Ok(());
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let temporary_path = self.root_dir.join(format!(
            ".foundation.sqlite3.pre-v{}-{}.tmp",
            schema::SCHEMA_VERSION,
            Uuid::new_v4().simple()
        ));
        let copy_result = (|| -> Result<()> {
            fs::copy(&self.db_path, &temporary_path)?;
            harden_existing_private_file(&temporary_path)?;
            fs::File::open(&temporary_path)?.sync_all()?;
            validate_migration_backup(&temporary_path, version)?;
            fs::rename(&temporary_path, &backup_path)?;
            fs::File::open(&self.root_dir)?.sync_all()?;
            Ok(())
        })();
        if copy_result.is_err() {
            let _ = fs::remove_file(&temporary_path);
        }
        copy_result
    }

    fn initialize(&self) -> Result<()> {
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i64 =
            transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version > schema::SCHEMA_VERSION {
            return Err(FoundationError::Validation(format!(
                "This Foundation store uses schema version {version}, but this build supports up to {}",
                schema::SCHEMA_VERSION
            )));
        }
        transaction.execute_batch(schema::SCHEMA)?;
        if version < 3 {
            migrate_explicit_installations(&transaction)?;
        }
        if version < 4 {
            retire_removed_first_party_apps(&transaction)?;
        }
        transaction.pragma_update(None, "user_version", schema::SCHEMA_VERSION)?;
        let timestamp = now();
        transaction.execute(
            "INSERT OR IGNORE INTO principals
             (id, kind, display_name, created_at, updated_at)
             VALUES (?1, 'local_user', 'Local user', ?2, ?2)",
            params![LOCAL_PRINCIPAL_ID, timestamp],
        )?;
        transaction.execute(
            "INSERT OR IGNORE INTO workspaces
             (id, name, created_at, updated_at)
             VALUES (?1, 'My Foundation', ?2, ?2)",
            params![DEFAULT_WORKSPACE_ID, timestamp],
        )?;
        transaction.execute(
            "INSERT OR IGNORE INTO workspace_memberships
             (workspace_id, principal_id, role, created_at)
             VALUES (?1, ?2, 'owner', ?3)",
            params![DEFAULT_WORKSPACE_ID, LOCAL_PRINCIPAL_ID, timestamp],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn bootstrap(&self) -> Result<FoundationBootstrap> {
        let connection = self.connection()?;
        Ok(FoundationBootstrap {
            principal: query_principal(&connection, LOCAL_PRINCIPAL_ID)?,
            workspace: query_workspace(&connection, DEFAULT_WORKSPACE_ID, LOCAL_PRINCIPAL_ID)?,
            apps: query_apps(&connection, false)?,
            projects: query_projects(&connection, false)?,
        })
    }

    pub fn list_apps(&self, include_archived: bool) -> Result<Vec<FoundationApp>> {
        let connection = self.connection()?;
        query_apps(&connection, include_archived)
    }

    pub fn begin_action(
        &self,
        caller: &AppPrincipal,
        input: &CreateActionRunInput,
    ) -> Result<ActionRun> {
        validate_identifier(&input.target_app_id, "target app ID")?;
        validate_action(&input.action)?;
        validate_idempotency_key(&input.idempotency_key)?;
        validate_json_size(&input.payload, MAX_ACTION_PAYLOAD_BYTES, "action payload")?;
        let scoped_action = format!("{}:{}", input.target_app_id, input.action);
        self.authorize(
            caller,
            CAP_DISPATCH_ACTIONS_REQUEST,
            Some(&CapabilityResource {
                kind: "action".into(),
                id: scoped_action,
            }),
        )?;

        let timestamp = now();
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let target = query_app(&transaction, &input.target_app_id)?;
        if target.status != "active" || target.active_release.is_none() {
            return Err(FoundationError::Conflict(format!(
                "target app {} is not available",
                input.target_app_id
            )));
        }
        let existing_id: Option<String> = transaction
            .query_row(
                "SELECT id FROM action_runs WHERE caller_app_id = ?1 AND idempotency_key = ?2",
                params![caller.app_id, input.idempotency_key],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(existing_id) = existing_id {
            let existing = query_action_run(&transaction, &existing_id)?;
            if existing.target_app_id != input.target_app_id
                || existing.action != input.action
                || existing.payload != input.payload
            {
                return Err(FoundationError::Conflict(
                    "the idempotency key was already used for a different action".into(),
                ));
            }
            transaction.commit()?;
            return Ok(existing);
        }
        let action_id = id("action");
        transaction.execute(
            "INSERT INTO action_runs
             (id, workspace_id, caller_app_id, target_app_id, action, idempotency_key,
              payload_json, status, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'accepted', ?8, ?8)",
            params![
                action_id,
                DEFAULT_WORKSPACE_ID,
                caller.app_id,
                input.target_app_id,
                input.action,
                input.idempotency_key,
                serde_json::to_string(&input.payload)?,
                timestamp
            ],
        )?;
        let action = query_action_run(&transaction, &action_id)?;
        transaction.commit()?;
        Ok(action)
    }

    pub fn mark_action_running(&self, action_id: &str) -> Result<ActionRun> {
        self.transition_action(action_id, "running", None, None)
    }

    pub fn complete_action(&self, action_id: &str, result: Value) -> Result<ActionRun> {
        validate_json_size(&result, MAX_ACTION_RESULT_BYTES, "action result")?;
        self.transition_action(action_id, "succeeded", Some(result), None)
    }

    pub fn fail_action(&self, action_id: &str, error: &str) -> Result<ActionRun> {
        validate_text(error, 8_000, "action error")?;
        self.transition_action(action_id, "failed", None, Some(error.trim().to_string()))
    }

    pub fn get_action(&self, action_id: &str) -> Result<ActionRun> {
        validate_identifier(action_id, "action ID")?;
        let connection = self.connection()?;
        query_action_run(&connection, action_id)
    }

    fn transition_action(
        &self,
        action_id: &str,
        status: &str,
        result: Option<Value>,
        error: Option<String>,
    ) -> Result<ActionRun> {
        validate_identifier(action_id, "action ID")?;
        let timestamp = now();
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = query_action_run(&transaction, action_id)?;
        if matches!(current.status.as_str(), "succeeded" | "failed") {
            return Ok(current);
        }
        let completed_at = matches!(status, "succeeded" | "failed").then_some(timestamp.clone());
        transaction.execute(
            "UPDATE action_runs
             SET status = ?2, result_json = ?3, error = ?4, updated_at = ?5, completed_at = ?6
             WHERE id = ?1",
            params![
                action_id,
                status,
                result.map(|value| value.to_string()),
                error,
                timestamp,
                completed_at
            ],
        )?;
        let action = query_action_run(&transaction, action_id)?;
        transaction.commit()?;
        Ok(action)
    }

    pub fn get_app(&self, app_id: &str) -> Result<FoundationApp> {
        let connection = self.connection()?;
        query_app(&connection, app_id)
    }

    pub fn get_release(&self, release_id: &str) -> Result<AppRelease> {
        let connection = self.connection()?;
        query_release(&connection, release_id)
    }

    pub fn get_installation(&self, app_id: &str) -> Result<Option<AppInstallation>> {
        let connection = self.connection()?;
        let app = query_app(&connection, app_id)?;
        let installation = query_installation(&connection, app_id)?;
        match (&app.active_release, &installation) {
            (None, None) => Ok(None),
            (Some(active), Some(installed)) if active.id == installed.release_id => {
                Ok(installation)
            }
            _ => Err(FoundationError::Integrity(format!(
                "app {app_id} has inconsistent active-release and installation records"
            ))),
        }
    }

    pub fn list_releases(&self, app_id: &str) -> Result<Vec<AppRelease>> {
        let connection = self.connection()?;
        query_app(&connection, app_id)?;
        let mut statement = connection.prepare(
            "SELECT id FROM app_releases
             WHERE app_id = ?1 ORDER BY release_number DESC",
        )?;
        let ids = statement
            .query_map([app_id], |row| row.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        ids.iter()
            .map(|release_id| query_release(&connection, release_id))
            .collect()
    }

    pub fn active_principal(&self, app_id: &str, user_id: &str) -> Result<AppPrincipal> {
        let app = self.get_app(app_id)?;
        if app.status != "active" {
            return Err(FoundationError::Forbidden(format!(
                "app {app_id} is archived"
            )));
        }
        let release = app.active_release.ok_or_else(|| {
            FoundationError::Conflict(format!("app {app_id} has no active release"))
        })?;
        let connection = self.connection()?;
        query_principal(&connection, user_id)?;
        Ok(AppPrincipal {
            app_id: app_id.to_string(),
            release_id: release.id,
            user_id: user_id.to_string(),
        })
    }

    pub fn ensure_default_first_party_apps(&self) -> Result<Vec<FoundationApp>> {
        default_first_party_seeds()
            .iter()
            .map(|seed| self.ensure_first_party_app(seed))
            .collect()
    }

    pub fn ensure_first_party_app(&self, seed: &FirstPartyAppSeed) -> Result<FoundationApp> {
        validate_identifier(&seed.id, "first-party app ID")?;
        validate_slug(&seed.slug)?;
        validate_name(&seed.name)?;
        validate_shell_route(&seed.route)?;
        let capabilities = normalize_capabilities(&seed.capabilities)?;
        let manifest = AppManifest {
            schema_version: 1,
            app_id: seed.id.clone(),
            name: seed.name.trim().to_string(),
            runtime: AppRuntime::Shell {
                route: seed.route.clone(),
            },
            capabilities: capabilities.clone(),
        };
        validate_manifest(&manifest, "first_party", &[])?;
        let manifest_json = canonical_manifest(&manifest)?;
        let manifest_sha256 = sha256(manifest_json.as_bytes());
        let timestamp = now();
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure_actor(&transaction, LOCAL_PRINCIPAL_ID)?;

        let by_slug: Option<(String, String)> = transaction
            .query_row(
                "SELECT id, trust_kind FROM apps
                 WHERE workspace_id = ?1 AND slug = ?2",
                params![DEFAULT_WORKSPACE_ID, seed.slug],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((id, trust_kind)) = by_slug {
            if id != seed.id || trust_kind != "first_party" {
                return Err(FoundationError::Conflict(format!(
                    "reserved first-party slug {} is already owned by app {id}",
                    seed.slug
                )));
            }
            transaction.execute(
                "UPDATE apps
                 SET name = ?2, description = ?3, trust_kind = 'first_party', updated_at = ?4
                 WHERE id = ?1",
                params![
                    seed.id,
                    seed.name.trim(),
                    seed.description.trim(),
                    timestamp
                ],
            )?;
        } else {
            let id_conflict: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM apps WHERE id = ?1)",
                [&seed.id],
                |row| row.get(0),
            )?;
            if id_conflict {
                return Err(FoundationError::Conflict(format!(
                    "first-party app ID {} is already in use",
                    seed.id
                )));
            }
            transaction.execute(
                "INSERT INTO apps
                 (id, workspace_id, slug, name, description, trust_kind, status,
                  created_by, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'first_party', 'active', ?6, ?7, ?7)",
                params![
                    seed.id,
                    DEFAULT_WORKSPACE_ID,
                    seed.slug,
                    seed.name.trim(),
                    seed.description.trim(),
                    LOCAL_PRINCIPAL_ID,
                    timestamp
                ],
            )?;
        }

        let active: Option<(String, String)> = transaction
            .query_row(
                "SELECT r.id, r.manifest_sha256
                 FROM apps a
                 JOIN app_releases r ON r.id = a.active_release_id
                 WHERE a.id = ?1",
                [&seed.id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let active_hash = active.as_ref().map(|(_, hash)| hash.as_str());
        let installed_release_id = if active_hash != Some(manifest_sha256.as_str()) {
            let release_id = id("release");
            let release_number = next_release_number(&transaction, &seed.id)?;
            transaction.execute(
                "INSERT INTO app_releases
                 (id, app_id, release_number, runtime_kind, entrypoint, manifest_json,
                  manifest_sha256, files_json, bundle_sha256, source_build_id,
                  created_by, created_at)
                 VALUES (?1, ?2, ?3, 'shell', ?4, ?5, ?6, '[]', ?6, NULL, ?7, ?8)",
                params![
                    release_id,
                    seed.id,
                    release_number,
                    seed.route,
                    manifest_json,
                    manifest_sha256,
                    LOCAL_PRINCIPAL_ID,
                    timestamp
                ],
            )?;
            transaction.execute(
                "UPDATE apps
                 SET active_release_id = ?2, status = 'active', archived_at = NULL, updated_at = ?3
                 WHERE id = ?1",
                params![seed.id, release_id, timestamp],
            )?;
            release_id
        } else {
            active.map(|(release_id, _)| release_id).ok_or_else(|| {
                FoundationError::Integrity(format!(
                    "first-party app {} has a release digest without a release",
                    seed.id
                ))
            })?
        };
        transaction.execute(
            "INSERT INTO app_installations
             (app_id, release_id, installed_by, installed_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?4)
             ON CONFLICT(app_id) DO UPDATE SET
               release_id = excluded.release_id,
               installed_by = excluded.installed_by,
               updated_at = CASE
                 WHEN app_installations.release_id = excluded.release_id
                   THEN app_installations.updated_at
                 ELSE excluded.updated_at
               END",
            params![seed.id, installed_release_id, LOCAL_PRINCIPAL_ID, timestamp],
        )?;
        transaction.commit()?;

        let existing_grants = self.list_unrevoked_grants(&seed.id)?;
        for grant in existing_grants.iter().filter(|grant| {
            !capabilities
                .iter()
                .any(|capability| capability == &grant.capability)
                || (grant.capability != CAP_DISPATCH_ACTIONS_REQUEST && grant.scope != json!({}))
        }) {
            self.revoke_capability(&seed.id, &grant.capability, LOCAL_PRINCIPAL_ID)?;
        }
        for capability in capabilities {
            // Action dispatch is always resource-scoped. Granting it with an empty
            // scope would turn a narrow first-party integration into authority to
            // invoke every registered action.
            if capability == CAP_DISPATCH_ACTIONS_REQUEST {
                continue;
            }
            if !existing_grants
                .iter()
                .any(|grant| grant.capability == capability && grant.scope == json!({}))
            {
                self.grant_capability(&seed.id, &capability, json!({}), LOCAL_PRINCIPAL_ID)?;
            }
        }
        self.get_app(&seed.id)
    }

    pub fn create_app_project(
        &self,
        input: &CreateAppProjectInput,
        actor_id: &str,
    ) -> Result<AppProjectDetail> {
        let app_id = id("app");
        let project_id = id("project");
        validate_slug(&input.slug)?;
        validate_name(&input.name)?;
        validate_text(&input.description, 4_000, "project description")?;
        validate_json_size(&input.context_refs, MAX_CONTEXT_BYTES, "project context")?;
        let timestamp = now();
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure_actor(&transaction, actor_id)?;
        let exists: bool = transaction.query_row(
            "SELECT EXISTS(
               SELECT 1 FROM apps WHERE workspace_id = ?1 AND slug = ?2
             )",
            params![DEFAULT_WORKSPACE_ID, input.slug],
            |row| row.get(0),
        )?;
        if exists {
            return Err(FoundationError::Conflict(format!(
                "an app with slug {} already exists",
                input.slug
            )));
        }
        transaction.execute(
            "INSERT INTO apps
             (id, workspace_id, slug, name, description, trust_kind, status,
              created_by, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'generated', 'active', ?6, ?7, ?7)",
            params![
                app_id,
                DEFAULT_WORKSPACE_ID,
                input.slug,
                input.name.trim(),
                input.description.trim(),
                actor_id,
                timestamp
            ],
        )?;
        transaction.execute(
            "INSERT INTO app_projects
             (id, workspace_id, app_id, name, description, status, revision,
              context_refs_json, created_by, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'active', 1, ?6, ?7, ?8, ?8)",
            params![
                project_id,
                DEFAULT_WORKSPACE_ID,
                app_id,
                input.name.trim(),
                input.description.trim(),
                serde_json::to_string(&input.context_refs)?,
                actor_id,
                timestamp
            ],
        )?;
        transaction.commit()?;
        self.get_app_project(&project_id)
    }

    pub fn get_app_project(&self, project_id: &str) -> Result<AppProjectDetail> {
        let connection = self.connection()?;
        let project = query_project(&connection, project_id)?;
        Ok(AppProjectDetail {
            app: query_app(&connection, &project.app_id)?,
            files: query_project_files(&connection, project_id)?,
            builds: query_builds(&connection, project_id)?,
            project,
        })
    }

    pub fn list_app_projects(&self, include_archived: bool) -> Result<Vec<AppProject>> {
        let connection = self.connection()?;
        query_projects(&connection, include_archived)
    }

    pub fn update_app_project(
        &self,
        input: &UpdateAppProjectInput,
        actor_id: &str,
    ) -> Result<AppProjectDetail> {
        validate_name(&input.name)?;
        validate_text(&input.description, 4_000, "project description")?;
        validate_json_size(&input.context_refs, MAX_CONTEXT_BYTES, "project context")?;
        let timestamp = now();
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure_actor(&transaction, actor_id)?;
        let current: Option<(i64, String, String)> = transaction
            .query_row(
                "SELECT revision, status, app_id FROM app_projects WHERE id = ?1",
                [&input.project_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let (revision, status, app_id) = current.ok_or_else(|| {
            FoundationError::NotFound(format!("app project {}", input.project_id))
        })?;
        if status != "active" {
            return Err(FoundationError::Conflict(format!(
                "app project {} is archived",
                input.project_id
            )));
        }
        if revision != input.base_revision {
            return Err(FoundationError::Conflict(format!(
                "app project {} is at revision {revision}, not {}",
                input.project_id, input.base_revision
            )));
        }
        transaction.execute(
            "UPDATE app_projects
             SET name = ?2, description = ?3, context_refs_json = ?4,
                 revision = revision + 1, updated_at = ?5
             WHERE id = ?1",
            params![
                input.project_id,
                input.name.trim(),
                input.description.trim(),
                serde_json::to_string(&input.context_refs)?,
                timestamp
            ],
        )?;
        transaction.execute(
            "UPDATE apps SET name = ?2, description = ?3, updated_at = ?4 WHERE id = ?1",
            params![
                app_id,
                input.name.trim(),
                input.description.trim(),
                timestamp
            ],
        )?;
        transaction.commit()?;
        self.get_app_project(&input.project_id)
    }

    pub fn bind_docket_note_and_put_state(
        &self,
        principal: &AppPrincipal,
        input: &BindDocketNoteStateInput,
        actor_id: &str,
    ) -> Result<(AppProjectDetail, AppStateEntry)> {
        validate_identifier(&input.note_id, "Docket note ID")?;
        validate_text(&input.note_title, 500, "Docket note title")?;
        if input.note_revision < 1 {
            return Err(FoundationError::Validation(
                "Docket note revision must be positive".into(),
            ));
        }
        validate_state_key(&input.state_key)?;
        validate_json_size(&input.state_value, MAX_STATE_BYTES, "app state value")?;
        if principal.user_id != actor_id {
            return Err(FoundationError::Forbidden(
                "the app principal cannot bind knowledge for another actor".into(),
            ));
        }
        self.authorize(principal, CAP_STATE_WRITE, None)?;

        let timestamp = now();
        let grant_id = id("grant");
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure_actor(&transaction, actor_id)?;
        let project = query_project(&transaction, &input.project_id)?;
        if project.status != "active" {
            return Err(FoundationError::Conflict(format!(
                "app project {} is archived",
                input.project_id
            )));
        }
        if project.app_id != principal.app_id {
            return Err(FoundationError::Forbidden(
                "the app principal does not own this project".into(),
            ));
        }
        let app = query_app(&transaction, &project.app_id)?;
        let release = app.active_release.ok_or_else(|| {
            FoundationError::Conflict(format!(
                "app {} cannot bind Docket knowledge before its first release",
                app.id
            ))
        })?;
        if release.id != principal.release_id {
            return Err(FoundationError::Forbidden(
                "the app principal is not for the active release".into(),
            ));
        }
        for capability in [CAP_STATE_WRITE, CAP_DOCKET_KNOWLEDGE_READ] {
            if !release
                .manifest
                .capabilities
                .iter()
                .any(|requested| requested == capability)
            {
                return Err(FoundationError::Validation(format!(
                    "active release {} does not request capability {capability}",
                    release.id
                )));
            }
        }

        let current_state_revision: Option<i64> = transaction
            .query_row(
                "SELECT revision FROM app_state WHERE app_id = ?1 AND key = ?2",
                params![principal.app_id, input.state_key],
                |row| row.get(0),
            )
            .optional()?;
        match (current_state_revision, input.base_state_revision) {
            (None, None) => {}
            (None, Some(_)) => {
                return Err(FoundationError::Conflict(format!(
                    "state key {} does not exist",
                    input.state_key
                )));
            }
            (Some(current), Some(base)) if current == base => {}
            (Some(current), _) => {
                return Err(FoundationError::Conflict(format!(
                    "state key {} is at revision {current}; supply that base revision",
                    input.state_key
                )));
            }
        }

        let mut context_refs = project.context_refs;
        let context = context_refs.as_object_mut().ok_or_else(|| {
            FoundationError::Validation("project context must be a JSON object".into())
        })?;
        context.insert(
            "docket".into(),
            json!({
                "noteId": input.note_id,
                "revision": input.note_revision,
                "title": input.note_title
            }),
        );
        validate_json_size(&context_refs, MAX_CONTEXT_BYTES, "project context")?;
        transaction.execute(
            "UPDATE app_projects
             SET context_refs_json = ?2, revision = revision + 1, updated_at = ?3
             WHERE id = ?1",
            params![
                input.project_id,
                serde_json::to_string(&context_refs)?,
                timestamp
            ],
        )?;
        transaction.execute(
            "UPDATE app_capability_grants
             SET revoked_at = ?3
             WHERE app_id = ?1 AND capability = ?2 AND revoked_at IS NULL",
            params![principal.app_id, CAP_DOCKET_KNOWLEDGE_READ, timestamp],
        )?;
        transaction.execute(
            "INSERT INTO app_capability_grants
             (id, app_id, capability, scope_json, granted_by, granted_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                grant_id,
                principal.app_id,
                CAP_DOCKET_KNOWLEDGE_READ,
                serde_json::to_string(&json!({ "noteIds": [input.note_id] }))?,
                actor_id,
                timestamp
            ],
        )?;
        match current_state_revision {
            None => {
                transaction.execute(
                    "INSERT INTO app_state
                     (app_id, key, value_json, revision, created_at, updated_at)
                     VALUES (?1, ?2, ?3, 1, ?4, ?4)",
                    params![
                        principal.app_id,
                        input.state_key,
                        serde_json::to_string(&input.state_value)?,
                        timestamp
                    ],
                )?;
            }
            Some(_) => {
                transaction.execute(
                    "UPDATE app_state
                     SET value_json = ?3, revision = revision + 1, updated_at = ?4
                     WHERE app_id = ?1 AND key = ?2",
                    params![
                        principal.app_id,
                        input.state_key,
                        serde_json::to_string(&input.state_value)?,
                        timestamp
                    ],
                )?;
            }
        }
        transaction.commit()?;
        let project = self.get_app_project(&input.project_id)?;
        let connection = self.connection()?;
        let state =
            query_state(&connection, &principal.app_id, &input.state_key)?.ok_or_else(|| {
                FoundationError::NotFound(format!(
                    "state key {} for app {}",
                    input.state_key, principal.app_id
                ))
            })?;
        Ok((project, state))
    }

    pub fn archive_app_project(&self, project_id: &str, actor_id: &str) -> Result<()> {
        let timestamp = now();
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure_actor(&transaction, actor_id)?;
        let state: Option<(String, String)> = transaction
            .query_row(
                "SELECT status, app_id FROM app_projects WHERE id = ?1",
                [project_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (status, app_id) =
            state.ok_or_else(|| FoundationError::NotFound(format!("app project {project_id}")))?;
        if status == "archived" {
            transaction.commit()?;
            return Ok(());
        }
        transaction.execute(
            "UPDATE app_projects
             SET status = 'archived', revision = revision + 1,
                 archived_at = ?2, updated_at = ?2
             WHERE id = ?1",
            params![project_id, timestamp],
        )?;
        transaction.execute(
            "UPDATE apps
             SET status = 'archived', archived_at = ?2, updated_at = ?2
             WHERE id = ?1",
            params![app_id, timestamp],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn put_project_file(
        &self,
        input: &PutProjectFileInput,
        actor_id: &str,
    ) -> Result<AppProjectFile> {
        let path = validate_relative_path(&input.path)?;
        validate_media_type(&input.media_type)?;
        if input.content.len() > MAX_PROJECT_FILE_BYTES {
            return Err(FoundationError::Validation(format!(
                "project file {path} exceeds the {} byte limit",
                MAX_PROJECT_FILE_BYTES
            )));
        }
        let timestamp = now();
        let content = input.content.as_bytes();
        let digest = sha256(content);
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure_actor(&transaction, actor_id)?;
        ensure_active_project(&transaction, &input.project_id)?;
        let current_revision: Option<i64> = transaction
            .query_row(
                "SELECT revision FROM app_project_files
                 WHERE project_id = ?1 AND path = ?2",
                params![input.project_id, path],
                |row| row.get(0),
            )
            .optional()?;
        match (current_revision, input.base_revision) {
            (None, None) => {
                transaction.execute(
                    "INSERT INTO app_project_files
                     (project_id, path, content, media_type, revision, sha256, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6, ?6)",
                    params![
                        input.project_id,
                        path,
                        content,
                        input.media_type,
                        digest,
                        timestamp
                    ],
                )?;
            }
            (None, Some(_)) => {
                return Err(FoundationError::Conflict(format!(
                    "project file {path} does not exist"
                )));
            }
            (Some(current), Some(base)) if current == base => {
                transaction.execute(
                    "UPDATE app_project_files
                     SET content = ?3, media_type = ?4, revision = revision + 1,
                         sha256 = ?5, updated_at = ?6
                     WHERE project_id = ?1 AND path = ?2",
                    params![
                        input.project_id,
                        path,
                        content,
                        input.media_type,
                        digest,
                        timestamp
                    ],
                )?;
            }
            (Some(current), _) => {
                return Err(FoundationError::Conflict(format!(
                    "project file {path} is at revision {current}; supply that base revision"
                )));
            }
        }
        transaction.execute(
            "UPDATE app_projects
             SET revision = revision + 1, updated_at = ?2 WHERE id = ?1",
            params![input.project_id, timestamp],
        )?;
        transaction.commit()?;
        let connection = self.connection()?;
        query_project_file(&connection, &input.project_id, &path)
    }

    pub fn delete_project_file(
        &self,
        project_id: &str,
        path: &str,
        base_revision: i64,
        actor_id: &str,
    ) -> Result<()> {
        let path = validate_relative_path(path)?;
        let timestamp = now();
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure_actor(&transaction, actor_id)?;
        ensure_active_project(&transaction, project_id)?;
        let current: Option<i64> = transaction
            .query_row(
                "SELECT revision FROM app_project_files
                 WHERE project_id = ?1 AND path = ?2",
                params![project_id, path],
                |row| row.get(0),
            )
            .optional()?;
        let current = current.ok_or_else(|| {
            FoundationError::NotFound(format!("project file {path} in project {project_id}"))
        })?;
        if current != base_revision {
            return Err(FoundationError::Conflict(format!(
                "project file {path} is at revision {current}, not {base_revision}"
            )));
        }
        transaction.execute(
            "DELETE FROM app_project_files WHERE project_id = ?1 AND path = ?2",
            params![project_id, path],
        )?;
        transaction.execute(
            "UPDATE app_projects
             SET revision = revision + 1, updated_at = ?2 WHERE id = ?1",
            params![project_id, timestamp],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn start_build(
        &self,
        project_id: &str,
        context_snapshot: Value,
        actor_id: &str,
    ) -> Result<AppBuild> {
        validate_json_size(
            &context_snapshot,
            MAX_CONTEXT_BYTES,
            "build context snapshot",
        )?;
        let timestamp = now();
        let build_id = id("build");
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure_actor(&transaction, actor_id)?;
        ensure_active_project(&transaction, project_id)?;
        let files = query_project_files(&transaction, project_id)?;
        if files.is_empty() {
            return Err(FoundationError::Validation(
                "an app build requires at least one source file".into(),
            ));
        }
        let source_sha256 = source_digest(
            files
                .iter()
                .map(|file| (file.path.as_str(), file.sha256.as_str())),
        );
        let sequence: i64 = transaction.query_row(
            "SELECT COALESCE(MAX(sequence), 0) + 1
             FROM app_builds WHERE project_id = ?1",
            [project_id],
            |row| row.get(0),
        )?;
        transaction.execute(
            "INSERT INTO app_builds
             (id, project_id, sequence, status, source_sha256, context_snapshot_json,
              created_by, created_at)
             VALUES (?1, ?2, ?3, 'queued', ?4, ?5, ?6, ?7)",
            params![
                build_id,
                project_id,
                sequence,
                source_sha256,
                serde_json::to_string(&context_snapshot)?,
                actor_id,
                timestamp
            ],
        )?;
        for file in &files {
            transaction.execute(
                "INSERT INTO app_build_files
                 (build_id, path, content, media_type, sha256, byte_size)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    build_id,
                    file.path,
                    file.content.as_bytes(),
                    file.media_type,
                    file.sha256,
                    file.content.len() as i64
                ],
            )?;
        }
        insert_build_event(
            &transaction,
            &build_id,
            "queued",
            "Build queued from an immutable source snapshot.",
            json!({ "sourceSha256": source_sha256 }),
            &timestamp,
        )?;
        transaction.commit()?;
        self.get_build(&build_id)
    }

    pub fn mark_build_running(&self, build_id: &str) -> Result<AppBuild> {
        let timestamp = now();
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = transaction.execute(
            "UPDATE app_builds
             SET status = 'running', started_at = ?2
             WHERE id = ?1 AND status = 'queued'",
            params![build_id, timestamp],
        )?;
        if changed != 1 {
            return build_transition_error(&transaction, build_id, "running");
        }
        insert_build_event(
            &transaction,
            build_id,
            "running",
            "Build started.",
            json!({}),
            &timestamp,
        )?;
        transaction.commit()?;
        self.get_build(build_id)
    }

    pub fn get_build(&self, build_id: &str) -> Result<AppBuild> {
        let connection = self.connection()?;
        query_build(&connection, build_id)
    }

    pub fn list_build_events(&self, build_id: &str) -> Result<Vec<AppBuildEvent>> {
        let connection = self.connection()?;
        query_build_events(&connection, build_id)
    }

    pub fn publish_build(
        &self,
        build_id: &str,
        manifest: &AppManifest,
        actor_id: &str,
    ) -> Result<AppRelease> {
        let connection = self.connection()?;
        ensure_actor(&connection, actor_id)?;
        let build = query_build(&connection, build_id)?;
        if !matches!(build.status.as_str(), "queued" | "running") {
            return Err(FoundationError::Conflict(format!(
                "build {build_id} is {}, so it cannot publish a release",
                build.status
            )));
        }
        let project = query_project(&connection, &build.project_id)?;
        let app = query_app(&connection, &project.app_id)?;
        let build_files = query_build_files(&connection, build_id)?;
        let manifest = normalized_manifest(manifest)?;
        validate_manifest(&manifest, &app.trust_kind, &build_files)?;
        if manifest.app_id != app.id {
            return Err(FoundationError::Validation(format!(
                "manifest app ID {} does not match project app {}",
                manifest.app_id, app.id
            )));
        }
        if !matches!(manifest.runtime, AppRuntime::Static { .. }) {
            return Err(FoundationError::Validation(
                "Canvas builds may publish only static app releases".into(),
            ));
        }
        drop(connection);

        let release_id = id("release");
        let staging_path = self.staging_dir.join(format!("{release_id}.tmp"));
        let release_path = self.releases_dir.join(&release_id);
        secure_private_directory(&staging_path)?;
        let file_metadata = match write_release_files(&staging_path, &build_files) {
            Ok(metadata) => metadata,
            Err(error) => {
                let _ = fs::remove_dir_all(&staging_path);
                return Err(error);
            }
        };
        fs::rename(&staging_path, &release_path)?;
        let manifest_json = canonical_manifest(&manifest)?;
        let manifest_sha256 = sha256(manifest_json.as_bytes());
        let bundle_sha256 = release_digest(&file_metadata);
        let runtime_kind = runtime_kind(&manifest.runtime);
        let entrypoint = runtime_entrypoint(&manifest.runtime);
        let timestamp = now();

        let result = (|| -> Result<AppRelease> {
            let mut connection = self.connection()?;
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            ensure_actor(&transaction, actor_id)?;
            let current = query_build(&transaction, build_id)?;
            if !matches!(current.status.as_str(), "queued" | "running") {
                return Err(FoundationError::Conflict(format!(
                    "build {build_id} changed to {} before publication",
                    current.status
                )));
            }
            let current_project = query_project(&transaction, &current.project_id)?;
            if current_project.app_id != app.id {
                return Err(FoundationError::Conflict(
                    "the build project changed apps before publication".into(),
                ));
            }
            let release_number = next_release_number(&transaction, &app.id)?;
            transaction.execute(
                "INSERT INTO app_releases
                 (id, app_id, release_number, runtime_kind, entrypoint, manifest_json,
                  manifest_sha256, files_json, bundle_sha256, source_build_id,
                  created_by, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    release_id,
                    app.id,
                    release_number,
                    runtime_kind,
                    entrypoint,
                    manifest_json,
                    manifest_sha256,
                    serde_json::to_string(&file_metadata)?,
                    bundle_sha256,
                    build_id,
                    actor_id,
                    timestamp
                ],
            )?;
            transaction.execute(
                "UPDATE app_builds
                 SET status = 'succeeded', release_id = ?2, error = NULL,
                     started_at = COALESCE(started_at, ?3), finished_at = ?3
                 WHERE id = ?1",
                params![build_id, release_id, timestamp],
            )?;
            insert_build_event(
                &transaction,
                build_id,
                "succeeded",
                "Build published as an immutable app release.",
                json!({
                    "releaseId": release_id,
                    "bundleSha256": bundle_sha256
                }),
                &timestamp,
            )?;
            transaction.commit()?;
            let connection = self.connection()?;
            query_release(&connection, &release_id)
        })();

        if result.is_err() {
            let _ = fs::remove_dir_all(&release_path);
        }
        result
    }

    pub fn fail_build(&self, build_id: &str, error: &str) -> Result<AppBuild> {
        validate_text(error, 16_000, "build error")?;
        let timestamp = now();
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = transaction.execute(
            "UPDATE app_builds
             SET status = 'failed', error = ?2,
                 started_at = COALESCE(started_at, ?3), finished_at = ?3
             WHERE id = ?1 AND status IN ('queued', 'running')",
            params![build_id, error.trim(), timestamp],
        )?;
        if changed != 1 {
            return build_transition_error(&transaction, build_id, "failed");
        }
        insert_build_event(
            &transaction,
            build_id,
            "failed",
            "Build failed.",
            json!({ "error": error.trim() }),
            &timestamp,
        )?;
        transaction.commit()?;
        self.get_build(build_id)
    }

    pub fn grant_capability(
        &self,
        app_id: &str,
        capability: &str,
        scope: Value,
        actor_id: &str,
    ) -> Result<CapabilityGrant> {
        validate_capability(capability)?;
        validate_json_size(&scope, 64 * 1024, "capability scope")?;
        if !scope.is_object() {
            return Err(FoundationError::Validation(
                "capability scope must be a JSON object".into(),
            ));
        }
        let timestamp = now();
        let grant_id = id("grant");
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure_actor(&transaction, actor_id)?;
        let app = query_app(&transaction, app_id)?;
        let release = app.active_release.ok_or_else(|| {
            FoundationError::Conflict(format!(
                "app {app_id} cannot receive capabilities before its first release"
            ))
        })?;
        if !release
            .manifest
            .capabilities
            .iter()
            .any(|requested| requested == capability)
        {
            return Err(FoundationError::Validation(format!(
                "active release {} does not request capability {capability}",
                release.id
            )));
        }
        transaction.execute(
            "UPDATE app_capability_grants
             SET revoked_at = ?3
             WHERE app_id = ?1 AND capability = ?2 AND revoked_at IS NULL",
            params![app_id, capability, timestamp],
        )?;
        transaction.execute(
            "INSERT INTO app_capability_grants
             (id, app_id, capability, scope_json, granted_by, granted_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                grant_id,
                app_id,
                capability,
                serde_json::to_string(&scope)?,
                actor_id,
                timestamp
            ],
        )?;
        transaction.commit()?;
        let connection = self.connection()?;
        query_grant(&connection, &grant_id)
    }

    pub fn replace_capability_grants(
        &self,
        app_id: &str,
        grants: &[(String, Value)],
        actor_id: &str,
    ) -> Result<Vec<CapabilityGrant>> {
        let mut capabilities = HashSet::with_capacity(grants.len());
        for (capability, scope) in grants {
            validate_capability(capability)?;
            validate_json_size(scope, 64 * 1024, "capability scope")?;
            if !scope.is_object() {
                return Err(FoundationError::Validation(
                    "capability scope must be a JSON object".into(),
                ));
            }
            if !capabilities.insert(capability.as_str()) {
                return Err(FoundationError::Validation(format!(
                    "capability {capability} was selected more than once"
                )));
            }
        }

        let timestamp = now();
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure_actor(&transaction, actor_id)?;
        let app = query_app(&transaction, app_id)?;
        let release = app.active_release.ok_or_else(|| {
            FoundationError::Conflict(format!(
                "app {app_id} cannot receive capabilities before its first release"
            ))
        })?;
        for (capability, _) in grants {
            if !release
                .manifest
                .capabilities
                .iter()
                .any(|requested| requested == capability)
            {
                return Err(FoundationError::Validation(format!(
                    "active release {} does not request capability {capability}",
                    release.id
                )));
            }
        }

        transaction.execute(
            "UPDATE app_capability_grants
             SET revoked_at = ?2
             WHERE app_id = ?1 AND revoked_at IS NULL",
            params![app_id, timestamp],
        )?;
        let mut grant_ids = Vec::with_capacity(grants.len());
        for (capability, scope) in grants {
            let grant_id = id("grant");
            transaction.execute(
                "INSERT INTO app_capability_grants
                 (id, app_id, capability, scope_json, granted_by, granted_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    grant_id,
                    app_id,
                    capability,
                    serde_json::to_string(scope)?,
                    actor_id,
                    timestamp
                ],
            )?;
            grant_ids.push(grant_id);
        }
        transaction.commit()?;

        let connection = self.connection()?;
        grant_ids
            .iter()
            .map(|grant_id| query_grant(&connection, grant_id))
            .collect()
    }

    pub fn install_app_release(
        &self,
        app_id: &str,
        release_id: &str,
        grants: &[(String, Value)],
        actor_id: &str,
    ) -> Result<AppInstallation> {
        let mut capabilities = HashSet::with_capacity(grants.len());
        for (capability, scope) in grants {
            validate_capability(capability)?;
            validate_json_size(scope, 64 * 1024, "capability scope")?;
            if !scope.is_object() {
                return Err(FoundationError::Validation(
                    "capability scope must be a JSON object".into(),
                ));
            }
            if !capabilities.insert(capability.as_str()) {
                return Err(FoundationError::Validation(format!(
                    "capability {capability} was selected more than once"
                )));
            }
        }

        let candidate = self.get_release(release_id)?;
        verify_release_record(&candidate)?;
        if candidate.runtime_kind == "static" {
            for file in &candidate.files {
                self.read_release_file_for_shell(release_id, &file.path)?;
            }
        }

        let timestamp = now();
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure_actor(&transaction, actor_id)?;
        let app = query_app(&transaction, app_id)?;
        if app.status != "active" {
            return Err(FoundationError::Conflict(format!(
                "app {app_id} is archived"
            )));
        }
        let release = query_release(&transaction, release_id)?;
        if release.app_id != app.id {
            return Err(FoundationError::Validation(format!(
                "release {release_id} does not belong to app {app_id}"
            )));
        }
        verify_release_record(&release)?;
        for (capability, _) in grants {
            if !release
                .manifest
                .capabilities
                .iter()
                .any(|requested| requested == capability)
            {
                return Err(FoundationError::Validation(format!(
                    "release {} does not request capability {capability}",
                    release.id
                )));
            }
        }

        transaction.execute(
            "UPDATE app_capability_grants
             SET revoked_at = ?2
             WHERE app_id = ?1 AND revoked_at IS NULL",
            params![app_id, timestamp],
        )?;
        for (capability, scope) in grants {
            transaction.execute(
                "INSERT INTO app_capability_grants
                 (id, app_id, capability, scope_json, granted_by, granted_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    id("grant"),
                    app_id,
                    capability,
                    serde_json::to_string(scope)?,
                    actor_id,
                    timestamp
                ],
            )?;
        }
        transaction.execute(
            "UPDATE apps
             SET active_release_id = ?2, status = 'active', archived_at = NULL, updated_at = ?3
             WHERE id = ?1",
            params![app_id, release_id, timestamp],
        )?;
        transaction.execute(
            "INSERT INTO app_installations
             (app_id, release_id, installed_by, installed_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?4)
             ON CONFLICT(app_id) DO UPDATE SET
               release_id = excluded.release_id,
               installed_by = excluded.installed_by,
               updated_at = excluded.updated_at",
            params![app_id, release_id, actor_id, timestamp],
        )?;
        let installation = query_installation(&transaction, app_id)?.ok_or_else(|| {
            FoundationError::Integrity(format!(
                "installation for app {app_id} disappeared during activation"
            ))
        })?;
        transaction.commit()?;
        Ok(installation)
    }

    pub fn revoke_capability(&self, app_id: &str, capability: &str, actor_id: &str) -> Result<()> {
        validate_capability(capability)?;
        let timestamp = now();
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure_actor(&transaction, actor_id)?;
        query_app(&transaction, app_id)?;
        let changed = transaction.execute(
            "UPDATE app_capability_grants
             SET revoked_at = ?3
             WHERE app_id = ?1 AND capability = ?2 AND revoked_at IS NULL",
            params![app_id, capability, timestamp],
        )?;
        if changed == 0 {
            return Err(FoundationError::NotFound(format!(
                "active grant {capability} for app {app_id}"
            )));
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn list_active_grants(&self, app_id: &str) -> Result<Vec<CapabilityGrant>> {
        let connection = self.connection()?;
        let app = query_app(&connection, app_id)?;
        if app.status != "active" {
            return Err(FoundationError::Forbidden(format!(
                "app {app_id} is archived"
            )));
        }
        let Some(active_release) = app.active_release else {
            return Ok(Vec::new());
        };
        let requested = active_release.manifest.capabilities;
        let mut statement = connection.prepare(
            "SELECT id FROM app_capability_grants
             WHERE app_id = ?1 AND revoked_at IS NULL
             ORDER BY capability",
        )?;
        let ids = statement
            .query_map([app_id], |row| row.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        ids.iter()
            .map(|grant_id| query_grant(&connection, grant_id))
            .filter_map(|grant| match grant {
                Ok(grant) if requested.contains(&grant.capability) => Some(Ok(grant)),
                Ok(_) => None,
                Err(error) => Some(Err(error)),
            })
            .collect()
    }

    fn list_unrevoked_grants(&self, app_id: &str) -> Result<Vec<CapabilityGrant>> {
        let connection = self.connection()?;
        query_app(&connection, app_id)?;
        let mut statement = connection.prepare(
            "SELECT id FROM app_capability_grants
             WHERE app_id = ?1 AND revoked_at IS NULL
             ORDER BY capability",
        )?;
        let ids = statement
            .query_map([app_id], |row| row.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        ids.iter()
            .map(|grant_id| query_grant(&connection, grant_id))
            .collect()
    }

    pub fn authorize(
        &self,
        principal: &AppPrincipal,
        capability: &str,
        resource: Option<&CapabilityResource>,
    ) -> Result<CapabilityGrant> {
        validate_capability(capability)?;
        let connection = self.connection()?;
        query_principal(&connection, &principal.user_id)?;
        let app = query_app(&connection, &principal.app_id)?;
        if app.status != "active" {
            return Err(FoundationError::Forbidden(format!(
                "app {} is archived",
                app.id
            )));
        }
        let release = query_release(&connection, &principal.release_id)?;
        if release.app_id != app.id {
            return Err(FoundationError::Forbidden(
                "release principal does not belong to the app".into(),
            ));
        }
        ensure_active_release(&app, &release)?;
        if !release
            .manifest
            .capabilities
            .iter()
            .any(|requested| requested == capability)
        {
            return Err(FoundationError::Forbidden(format!(
                "release {} did not request capability {capability}",
                release.id
            )));
        }
        let grant_id: Option<String> = connection
            .query_row(
                "SELECT id FROM app_capability_grants
                 WHERE app_id = ?1 AND capability = ?2 AND revoked_at IS NULL",
                params![app.id, capability],
                |row| row.get(0),
            )
            .optional()?;
        let grant_id = grant_id.ok_or_else(|| {
            FoundationError::Forbidden(format!(
                "app {} has no active grant for {capability}",
                app.id
            ))
        })?;
        let grant = query_grant(&connection, &grant_id)?;
        if let Some(resource) = resource {
            authorize_resource(capability, &grant.scope, resource)?;
        }
        Ok(grant)
    }

    pub fn get_state(&self, principal: &AppPrincipal, key: &str) -> Result<Option<AppStateEntry>> {
        validate_state_key(key)?;
        self.authorize(principal, CAP_STATE_READ, None)?;
        let connection = self.connection()?;
        query_state(&connection, &principal.app_id, key)
    }

    pub fn put_state(
        &self,
        principal: &AppPrincipal,
        key: &str,
        value: Value,
        base_revision: Option<i64>,
    ) -> Result<AppStateEntry> {
        validate_state_key(key)?;
        validate_json_size(&value, MAX_STATE_BYTES, "app state value")?;
        self.authorize(principal, CAP_STATE_WRITE, None)?;
        let timestamp = now();
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current: Option<i64> = transaction
            .query_row(
                "SELECT revision FROM app_state WHERE app_id = ?1 AND key = ?2",
                params![principal.app_id, key],
                |row| row.get(0),
            )
            .optional()?;
        match (current, base_revision) {
            (None, None) => {
                transaction.execute(
                    "INSERT INTO app_state
                     (app_id, key, value_json, revision, created_at, updated_at)
                     VALUES (?1, ?2, ?3, 1, ?4, ?4)",
                    params![
                        principal.app_id,
                        key,
                        serde_json::to_string(&value)?,
                        timestamp
                    ],
                )?;
            }
            (None, Some(_)) => {
                return Err(FoundationError::Conflict(format!(
                    "state key {key} does not exist"
                )));
            }
            (Some(current), Some(base)) if current == base => {
                transaction.execute(
                    "UPDATE app_state
                     SET value_json = ?3, revision = revision + 1, updated_at = ?4
                     WHERE app_id = ?1 AND key = ?2",
                    params![
                        principal.app_id,
                        key,
                        serde_json::to_string(&value)?,
                        timestamp
                    ],
                )?;
            }
            (Some(current), _) => {
                return Err(FoundationError::Conflict(format!(
                    "state key {key} is at revision {current}; supply that base revision"
                )));
            }
        }
        transaction.commit()?;
        let connection = self.connection()?;
        query_state(&connection, &principal.app_id, key)?.ok_or_else(|| {
            FoundationError::NotFound(format!("state key {key} for app {}", principal.app_id))
        })
    }

    pub fn create_artifact_bytes(
        &self,
        principal: &AppPrincipal,
        input: &CreateArtifactInput,
        bytes: &[u8],
    ) -> Result<AppArtifact> {
        if bytes.len() > MAX_INLINE_ARTIFACT_BYTES {
            return Err(FoundationError::Validation(format!(
                "inline artifact exceeds the {} byte limit; register a trusted file instead",
                MAX_INLINE_ARTIFACT_BYTES
            )));
        }
        self.authorize(principal, CAP_ARTIFACTS_WRITE, None)?;
        self.persist_artifact(principal, input, bytes)
    }

    pub fn register_trusted_artifact_file(
        &self,
        principal: &AppPrincipal,
        input: &CreateArtifactInput,
        allowed_root: &Path,
        source: &Path,
    ) -> Result<AppArtifact> {
        self.authorize(principal, CAP_ARTIFACTS_WRITE, None)?;
        validate_artifact_input(input)?;
        let allowed_root = allowed_root.canonicalize()?;
        let source = source.canonicalize()?;
        if !source.starts_with(&allowed_root) {
            return Err(FoundationError::Forbidden(format!(
                "artifact source {} is outside the trusted staging root",
                source.display()
            )));
        }
        let metadata = fs::metadata(&source)?;
        if !metadata.is_file() {
            return Err(FoundationError::Validation(format!(
                "artifact source {} is not a regular file",
                source.display()
            )));
        }
        let artifact_id = id("artifact");
        let directory = self.artifacts_dir.join(&artifact_id);
        secure_private_directory(&directory)?;
        let destination = directory.join(&input.name);
        let copied = copy_and_hash(&source, &destination);
        let (byte_size, digest) = match copied {
            Ok(value) => value,
            Err(error) => {
                let _ = fs::remove_dir_all(&directory);
                return Err(error);
            }
        };
        self.insert_artifact_record(
            principal,
            input,
            &artifact_id,
            byte_size,
            &digest,
            &directory,
        )
    }

    pub fn list_artifacts(&self, principal: &AppPrincipal) -> Result<Vec<AppArtifact>> {
        self.authorize(principal, CAP_ARTIFACTS_READ, None)?;
        let connection = self.connection()?;
        query_artifacts(&connection, &principal.app_id)
    }

    pub fn resolve_artifact_for_shell(&self, artifact_id: &str) -> Result<PathBuf> {
        let connection = self.connection()?;
        let record: Option<(String, String, String, i64)> = connection
            .query_row(
                "SELECT relpath, name, sha256, byte_size FROM artifacts WHERE id = ?1",
                [artifact_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        let (relpath, name, expected_sha256, expected_byte_size) =
            record.ok_or_else(|| FoundationError::NotFound(format!("artifact {artifact_id}")))?;
        let expected_relpath = format!("{artifact_id}/{name}");
        if relpath != expected_relpath {
            return Err(FoundationError::Integrity(format!(
                "artifact {artifact_id} declares unexpected path {relpath:?}"
            )));
        }
        let path = canonical_scoped_file(
            &self.artifacts_dir,
            artifact_id,
            &name,
            &format!("artifact {artifact_id}"),
        )?;
        verify_stored_file(
            &path,
            expected_byte_size,
            &expected_sha256,
            &format!("artifact {artifact_id}"),
        )?;
        Ok(path)
    }

    pub fn release_entrypoint_path_for_shell(&self, release_id: &str) -> Result<PathBuf> {
        let release = self.static_release_for_shell(release_id)?;
        let (path, file) = self.release_file_path(&release, &release.entrypoint)?;
        verify_stored_file(
            &path,
            file.byte_size,
            &file.sha256,
            &format!("release {} file {}", release.id, file.path),
        )?;
        Ok(path)
    }

    pub fn read_release_file_for_shell(
        &self,
        release_id: &str,
        relative_path: &str,
    ) -> Result<Vec<u8>> {
        let release = self.static_release_for_shell(release_id)?;
        let (path, file) = self.release_file_path(&release, relative_path)?;
        read_verified_stored_file(
            &path,
            file.byte_size,
            &file.sha256,
            &format!("release {} file {}", release.id, file.path),
        )
    }

    fn static_release_for_shell(&self, release_id: &str) -> Result<AppRelease> {
        let connection = self.connection()?;
        let release = query_release(&connection, release_id)?;
        if release.runtime_kind != "static" {
            return Err(FoundationError::Validation(format!(
                "release {release_id} is a shell route, not a static bundle"
            )));
        }
        verify_release_record(&release)?;
        Ok(release)
    }

    fn release_file_path<'a>(
        &self,
        release: &'a AppRelease,
        relative_path: &str,
    ) -> Result<(PathBuf, &'a ReleaseFile)> {
        let file = release
            .files
            .iter()
            .find(|file| file.path == relative_path)
            .ok_or_else(|| {
                FoundationError::Integrity(format!(
                    "release {} does not declare file {relative_path:?}",
                    release.id
                ))
            })?;
        let path = canonical_scoped_file(
            &self.releases_dir,
            &release.id,
            &file.path,
            &format!("release {} file {}", release.id, file.path),
        )?;
        Ok((path, file))
    }

    fn persist_artifact(
        &self,
        principal: &AppPrincipal,
        input: &CreateArtifactInput,
        bytes: &[u8],
    ) -> Result<AppArtifact> {
        validate_artifact_input(input)?;
        let artifact_id = id("artifact");
        let directory = self.artifacts_dir.join(&artifact_id);
        secure_private_directory(&directory)?;
        let destination = directory.join(&input.name);
        if let Err(error) = write_new_file(&destination, bytes) {
            let _ = fs::remove_dir_all(&directory);
            return Err(error);
        }
        self.insert_artifact_record(
            principal,
            input,
            &artifact_id,
            bytes.len() as i64,
            &sha256(bytes),
            &directory,
        )
    }

    fn insert_artifact_record(
        &self,
        principal: &AppPrincipal,
        input: &CreateArtifactInput,
        artifact_id: &str,
        byte_size: i64,
        digest: &str,
        directory: &Path,
    ) -> Result<AppArtifact> {
        let relpath = format!("{artifact_id}/{}", input.name);
        let timestamp = now();
        let result = (|| -> Result<AppArtifact> {
            let mut connection = self.connection()?;
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_principal_release(&transaction, principal)?;
            if let Some(build_id) = &input.build_id {
                let project_app_id: Option<String> = transaction
                    .query_row(
                        "SELECT p.app_id
                         FROM app_builds b
                         JOIN app_projects p ON p.id = b.project_id
                         WHERE b.id = ?1",
                        [build_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                if project_app_id.as_deref() != Some(principal.app_id.as_str()) {
                    return Err(FoundationError::Forbidden(
                        "artifact build does not belong to the calling app".into(),
                    ));
                }
            }
            transaction.execute(
                "INSERT INTO artifacts
                 (id, app_id, release_id, build_id, kind, name, media_type, relpath,
                  sha256, byte_size, metadata_json, created_by, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                params![
                    artifact_id,
                    principal.app_id,
                    principal.release_id,
                    input.build_id,
                    input.kind,
                    input.name,
                    input.media_type,
                    relpath,
                    digest,
                    byte_size,
                    serde_json::to_string(&input.metadata)?,
                    principal.user_id,
                    timestamp
                ],
            )?;
            transaction.commit()?;
            let connection = self.connection()?;
            query_artifact(&connection, artifact_id)
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(directory);
        }
        result
    }
}

fn default_first_party_seeds() -> Vec<FirstPartyAppSeed> {
    vec![
        FirstPartyAppSeed {
            id: "app_docket".into(),
            slug: "docket".into(),
            name: "Docket".into(),
            description:
                "Canonical knowledge, revision history, provenance, and reviewable writes.".into(),
            route: "docket".into(),
            capabilities: vec![CAP_IDENTITY_READ.into()],
        },
        FirstPartyAppSeed {
            id: "app_canvas".into(),
            slug: "canvas".into(),
            name: "Canvas".into(),
            description: "Create, build, preview, and publish apps that live in Foundation.".into(),
            route: "canvas".into(),
            capabilities: vec![
                CAP_IDENTITY_READ.into(),
                CAP_STATE_READ.into(),
                CAP_STATE_WRITE.into(),
                CAP_ARTIFACTS_READ.into(),
            ],
        },
    ]
}

fn validate_migration_backup(path: &Path, expected_version: i64) -> Result<()> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY;
    #[cfg(unix)]
    let flags = flags | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let connection = Connection::open_with_flags(path, flags).map_err(|error| {
        FoundationError::Integrity(format!(
            "Foundation migration backup {} cannot be opened: {error}",
            path.display()
        ))
    })?;
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let check: String = connection.pragma_query_value(None, "quick_check", |row| row.get(0))?;
    if version != expected_version || check != "ok" {
        return Err(FoundationError::Integrity(format!(
            "Foundation migration backup {} failed validation",
            path.display()
        )));
    }
    Ok(())
}

fn retire_removed_first_party_apps(transaction: &Transaction<'_>) -> Result<()> {
    let timestamp = now();
    for app_id in RETIRED_FIRST_PARTY_APP_IDS {
        transaction.execute(
            "UPDATE app_capability_grants SET revoked_at = ?2
             WHERE app_id = ?1 AND revoked_at IS NULL",
            params![app_id, timestamp],
        )?;
        transaction.execute(
            "UPDATE app_projects
             SET status = 'archived', archived_at = ?2, revision = revision + 1, updated_at = ?2
             WHERE app_id = ?1 AND status = 'active'",
            params![app_id, timestamp],
        )?;
        transaction.execute(
            "UPDATE apps SET status = 'archived', archived_at = ?2, updated_at = ?2
             WHERE id = ?1 AND status = 'active'",
            params![app_id, timestamp],
        )?;
    }
    Ok(())
}

fn migrate_explicit_installations(transaction: &Transaction<'_>) -> Result<()> {
    let mut statement = transaction.prepare(
        "SELECT id, trust_kind, active_release_id, created_by, updated_at
         FROM apps WHERE active_release_id IS NOT NULL",
    )?;
    let candidates = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(statement);

    for (app_id, trust_kind, active_release_id, installed_by, updated_at) in candidates {
        let selected_release = if trust_kind == "first_party" {
            Some(query_release(transaction, &active_release_id)?)
        } else {
            let mut statement = transaction.prepare(
                "SELECT id FROM app_releases
                 WHERE app_id = ?1 ORDER BY release_number DESC",
            )?;
            let release_ids = statement
                .query_map([&app_id], |row| row.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            drop(statement);
            let mut selected = None;
            for release_id in release_ids {
                let release = query_release(transaction, &release_id)?;
                let mut has_all_grants = true;
                for capability in &release.manifest.capabilities {
                    let granted: bool = transaction.query_row(
                        "SELECT EXISTS(
                           SELECT 1 FROM app_capability_grants
                           WHERE app_id = ?1 AND capability = ?2 AND revoked_at IS NULL
                         )",
                        params![app_id, capability],
                        |row| row.get(0),
                    )?;
                    if !granted {
                        has_all_grants = false;
                        break;
                    }
                }
                if has_all_grants {
                    selected = Some(release);
                    break;
                }
            }
            selected
        };
        if let Some(release) = selected_release {
            transaction.execute(
                "INSERT OR IGNORE INTO app_installations
                 (app_id, release_id, installed_by, installed_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    app_id,
                    release.id,
                    installed_by,
                    release.created_at,
                    updated_at
                ],
            )?;
            if release.id != active_release_id {
                transaction.execute(
                    "UPDATE apps SET active_release_id = ?2 WHERE id = ?1",
                    params![app_id, release.id],
                )?;
            }
        } else {
            transaction.execute(
                "UPDATE apps SET active_release_id = NULL WHERE id = ?1",
                [&app_id],
            )?;
        }
    }
    Ok(())
}

fn query_principal(connection: &Connection, principal_id: &str) -> Result<FoundationPrincipal> {
    connection
        .query_row(
            "SELECT id, kind, display_name, created_at, updated_at
             FROM principals WHERE id = ?1",
            [principal_id],
            |row| {
                Ok(FoundationPrincipal {
                    id: row.get(0)?,
                    kind: row.get(1)?,
                    display_name: row.get(2)?,
                    created_at: row.get(3)?,
                    updated_at: row.get(4)?,
                })
            },
        )
        .optional()?
        .ok_or_else(|| FoundationError::NotFound(format!("principal {principal_id}")))
}

fn query_workspace(
    connection: &Connection,
    workspace_id: &str,
    principal_id: &str,
) -> Result<FoundationWorkspace> {
    connection
        .query_row(
            "SELECT w.id, w.name, m.role, w.created_at, w.updated_at
             FROM workspaces w
             JOIN workspace_memberships m ON m.workspace_id = w.id
             WHERE w.id = ?1 AND m.principal_id = ?2",
            params![workspace_id, principal_id],
            |row| {
                Ok(FoundationWorkspace {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    role: row.get(2)?,
                    created_at: row.get(3)?,
                    updated_at: row.get(4)?,
                })
            },
        )
        .optional()?
        .ok_or_else(|| {
            FoundationError::NotFound(format!(
                "workspace {workspace_id} for principal {principal_id}"
            ))
        })
}

fn query_apps(connection: &Connection, include_archived: bool) -> Result<Vec<FoundationApp>> {
    let mut statement = connection.prepare(
        "SELECT id FROM apps
         WHERE (?1 = 1 OR status = 'active')
         ORDER BY CASE trust_kind WHEN 'first_party' THEN 0 ELSE 1 END, name COLLATE NOCASE",
    )?;
    let ids = statement
        .query_map([include_archived], |row| row.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    ids.iter().map(|id| query_app(connection, id)).collect()
}

fn query_app(connection: &Connection, app_id: &str) -> Result<FoundationApp> {
    let base = connection
        .query_row(
            "SELECT id, workspace_id, slug, name, description, trust_kind, status,
                    active_release_id, created_by, created_at, updated_at, archived_at
             FROM apps WHERE id = ?1",
            [app_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, Option<String>>(7)?,
                    row.get::<_, String>(8)?,
                    row.get::<_, String>(9)?,
                    row.get::<_, String>(10)?,
                    row.get::<_, Option<String>>(11)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| FoundationError::NotFound(format!("app {app_id}")))?;
    let active_release = base
        .7
        .as_deref()
        .map(|release_id| query_release(connection, release_id))
        .transpose()?;
    Ok(FoundationApp {
        id: base.0,
        workspace_id: base.1,
        slug: base.2,
        name: base.3,
        description: base.4,
        trust_kind: base.5,
        status: base.6,
        active_release,
        created_by: base.8,
        created_at: base.9,
        updated_at: base.10,
        archived_at: base.11,
    })
}

fn query_installation(connection: &Connection, app_id: &str) -> Result<Option<AppInstallation>> {
    connection
        .query_row(
            "SELECT app_id, release_id, installed_by, installed_at, updated_at
             FROM app_installations WHERE app_id = ?1",
            [app_id],
            |row| {
                Ok(AppInstallation {
                    app_id: row.get(0)?,
                    release_id: row.get(1)?,
                    installed_by: row.get(2)?,
                    installed_at: row.get(3)?,
                    updated_at: row.get(4)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
}

fn query_release(connection: &Connection, release_id: &str) -> Result<AppRelease> {
    let base = connection
        .query_row(
            "SELECT id, app_id, release_number, runtime_kind, entrypoint,
                    manifest_json, manifest_sha256, files_json, bundle_sha256,
                    source_build_id, created_by, created_at
             FROM app_releases WHERE id = ?1",
            [release_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, String>(8)?,
                    row.get::<_, Option<String>>(9)?,
                    row.get::<_, String>(10)?,
                    row.get::<_, String>(11)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| FoundationError::NotFound(format!("app release {release_id}")))?;
    Ok(AppRelease {
        id: base.0,
        app_id: base.1,
        release_number: base.2,
        runtime_kind: base.3,
        entrypoint: base.4,
        manifest: serde_json::from_str(&base.5)?,
        manifest_sha256: base.6,
        files: serde_json::from_str(&base.7)?,
        bundle_sha256: base.8,
        source_build_id: base.9,
        created_by: base.10,
        created_at: base.11,
    })
}

fn query_projects(connection: &Connection, include_archived: bool) -> Result<Vec<AppProject>> {
    let mut statement = connection.prepare(
        "SELECT id FROM app_projects
         WHERE (?1 = 1 OR status = 'active')
         ORDER BY updated_at DESC",
    )?;
    let ids = statement
        .query_map([include_archived], |row| row.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    ids.iter().map(|id| query_project(connection, id)).collect()
}

fn query_project(connection: &Connection, project_id: &str) -> Result<AppProject> {
    let base = connection
        .query_row(
            "SELECT id, workspace_id, app_id, name, description, status, revision,
                    context_refs_json, created_by, created_at, updated_at, archived_at
             FROM app_projects WHERE id = ?1",
            [project_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, i64>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, String>(8)?,
                    row.get::<_, String>(9)?,
                    row.get::<_, String>(10)?,
                    row.get::<_, Option<String>>(11)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| FoundationError::NotFound(format!("app project {project_id}")))?;
    Ok(AppProject {
        id: base.0,
        workspace_id: base.1,
        app_id: base.2,
        name: base.3,
        description: base.4,
        status: base.5,
        revision: base.6,
        context_refs: serde_json::from_str(&base.7)?,
        created_by: base.8,
        created_at: base.9,
        updated_at: base.10,
        archived_at: base.11,
    })
}

fn query_project_files(connection: &Connection, project_id: &str) -> Result<Vec<AppProjectFile>> {
    let mut statement = connection.prepare(
        "SELECT project_id, path, content, media_type, revision, sha256, created_at, updated_at
         FROM app_project_files WHERE project_id = ?1 ORDER BY path",
    )?;
    let rows = statement.query_map([project_id], project_file_from_row)?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .map_err(Into::into)
}

fn query_project_file(
    connection: &Connection,
    project_id: &str,
    path: &str,
) -> Result<AppProjectFile> {
    connection
        .query_row(
            "SELECT project_id, path, content, media_type, revision, sha256, created_at, updated_at
             FROM app_project_files WHERE project_id = ?1 AND path = ?2",
            params![project_id, path],
            project_file_from_row,
        )
        .optional()?
        .ok_or_else(|| {
            FoundationError::NotFound(format!("project file {path} in project {project_id}"))
        })
}

fn project_file_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AppProjectFile> {
    let content: Vec<u8> = row.get(2)?;
    let content = String::from_utf8(content).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(2, Type::Blob, Box::new(error))
    })?;
    Ok(AppProjectFile {
        project_id: row.get(0)?,
        path: row.get(1)?,
        content,
        media_type: row.get(3)?,
        revision: row.get(4)?,
        sha256: row.get(5)?,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
    })
}

fn query_builds(connection: &Connection, project_id: &str) -> Result<Vec<AppBuild>> {
    let mut statement = connection
        .prepare("SELECT id FROM app_builds WHERE project_id = ?1 ORDER BY sequence DESC")?;
    let ids = statement
        .query_map([project_id], |row| row.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    ids.iter().map(|id| query_build(connection, id)).collect()
}

fn query_build(connection: &Connection, build_id: &str) -> Result<AppBuild> {
    let base = connection
        .query_row(
            "SELECT id, project_id, sequence, status, source_sha256,
                    context_snapshot_json, release_id, error, created_by,
                    created_at, started_at, finished_at
             FROM app_builds WHERE id = ?1",
            [build_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, Option<String>>(7)?,
                    row.get::<_, String>(8)?,
                    row.get::<_, String>(9)?,
                    row.get::<_, Option<String>>(10)?,
                    row.get::<_, Option<String>>(11)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| FoundationError::NotFound(format!("app build {build_id}")))?;
    Ok(AppBuild {
        id: base.0,
        project_id: base.1,
        sequence: base.2,
        status: base.3,
        source_sha256: base.4,
        context_snapshot: serde_json::from_str(&base.5)?,
        release_id: base.6,
        error: base.7,
        created_by: base.8,
        created_at: base.9,
        started_at: base.10,
        finished_at: base.11,
    })
}

fn query_build_files(connection: &Connection, build_id: &str) -> Result<Vec<AppProjectFile>> {
    let mut statement = connection.prepare(
        "SELECT path, content, media_type, sha256
         FROM app_build_files WHERE build_id = ?1 ORDER BY path",
    )?;
    let rows = statement.query_map([build_id], |row| {
        let content: Vec<u8> = row.get(1)?;
        let content = String::from_utf8(content).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(1, Type::Blob, Box::new(error))
        })?;
        Ok(AppProjectFile {
            project_id: String::new(),
            path: row.get(0)?,
            content,
            media_type: row.get(2)?,
            revision: 0,
            sha256: row.get(3)?,
            created_at: String::new(),
            updated_at: String::new(),
        })
    })?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .map_err(Into::into)
}

fn query_build_events(connection: &Connection, build_id: &str) -> Result<Vec<AppBuildEvent>> {
    let mut statement = connection.prepare(
        "SELECT id, build_id, sequence, kind, message, data_json, created_at
         FROM app_build_events WHERE build_id = ?1 ORDER BY sequence",
    )?;
    let rows = statement.query_map([build_id], |row| {
        let data: String = row.get(5)?;
        let data = serde_json::from_str(&data).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(5, Type::Text, Box::new(error))
        })?;
        Ok(AppBuildEvent {
            id: row.get(0)?,
            build_id: row.get(1)?,
            sequence: row.get(2)?,
            kind: row.get(3)?,
            message: row.get(4)?,
            data,
            created_at: row.get(6)?,
        })
    })?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .map_err(Into::into)
}

fn query_grant(connection: &Connection, grant_id: &str) -> Result<CapabilityGrant> {
    let base = connection
        .query_row(
            "SELECT id, app_id, capability, scope_json, granted_by,
                    granted_at, revoked_at
             FROM app_capability_grants WHERE id = ?1",
            [grant_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, Option<String>>(6)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| FoundationError::NotFound(format!("capability grant {grant_id}")))?;
    Ok(CapabilityGrant {
        id: base.0,
        app_id: base.1,
        capability: base.2,
        scope: serde_json::from_str(&base.3)?,
        granted_by: base.4,
        granted_at: base.5,
        revoked_at: base.6,
    })
}

fn query_state(connection: &Connection, app_id: &str, key: &str) -> Result<Option<AppStateEntry>> {
    let base: Option<(String, String, String, i64, String, String)> = connection
        .query_row(
            "SELECT app_id, key, value_json, revision, created_at, updated_at
             FROM app_state WHERE app_id = ?1 AND key = ?2",
            params![app_id, key],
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
        .optional()?;
    base.map(|base| {
        Ok(AppStateEntry {
            app_id: base.0,
            key: base.1,
            value: serde_json::from_str(&base.2)?,
            revision: base.3,
            created_at: base.4,
            updated_at: base.5,
        })
    })
    .transpose()
}

fn query_artifacts(connection: &Connection, app_id: &str) -> Result<Vec<AppArtifact>> {
    let mut statement = connection
        .prepare("SELECT id FROM artifacts WHERE app_id = ?1 ORDER BY created_at DESC")?;
    let ids = statement
        .query_map([app_id], |row| row.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    ids.iter()
        .map(|id| query_artifact(connection, id))
        .collect()
}

fn query_artifact(connection: &Connection, artifact_id: &str) -> Result<AppArtifact> {
    let base = connection
        .query_row(
            "SELECT id, app_id, release_id, build_id, kind, name, media_type,
                    sha256, byte_size, metadata_json, created_by, created_at
             FROM artifacts WHERE id = ?1",
            [artifact_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, i64>(8)?,
                    row.get::<_, String>(9)?,
                    row.get::<_, String>(10)?,
                    row.get::<_, String>(11)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| FoundationError::NotFound(format!("artifact {artifact_id}")))?;
    Ok(AppArtifact {
        id: base.0,
        app_id: base.1,
        release_id: base.2,
        build_id: base.3,
        kind: base.4,
        name: base.5,
        media_type: base.6,
        sha256: base.7,
        byte_size: base.8,
        metadata: serde_json::from_str(&base.9)?,
        created_by: base.10,
        created_at: base.11,
    })
}

fn query_action_run(connection: &Connection, action_id: &str) -> Result<ActionRun> {
    connection
        .query_row(
            "SELECT id, workspace_id, caller_app_id, target_app_id, action,
                    idempotency_key, payload_json, status, result_json, error,
                    created_at, updated_at, completed_at
             FROM action_runs WHERE id = ?1",
            [action_id],
            |row| {
                let payload_json: String = row.get(6)?;
                let result_json: Option<String> = row.get(8)?;
                Ok(ActionRun {
                    id: row.get(0)?,
                    workspace_id: row.get(1)?,
                    caller_app_id: row.get(2)?,
                    target_app_id: row.get(3)?,
                    action: row.get(4)?,
                    idempotency_key: row.get(5)?,
                    payload: serde_json::from_str(&payload_json).map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(6, Type::Text, Box::new(error))
                    })?,
                    status: row.get(7)?,
                    result: result_json
                        .map(|value| {
                            serde_json::from_str(&value).map_err(|error| {
                                rusqlite::Error::FromSqlConversionFailure(
                                    8,
                                    Type::Text,
                                    Box::new(error),
                                )
                            })
                        })
                        .transpose()?,
                    error: row.get(9)?,
                    created_at: row.get(10)?,
                    updated_at: row.get(11)?,
                    completed_at: row.get(12)?,
                })
            },
        )
        .optional()?
        .ok_or_else(|| FoundationError::NotFound(format!("action {action_id}")))
}

fn next_release_number(connection: &Connection, app_id: &str) -> Result<i64> {
    connection
        .query_row(
            "SELECT COALESCE(MAX(release_number), 0) + 1
             FROM app_releases WHERE app_id = ?1",
            [app_id],
            |row| row.get(0),
        )
        .map_err(Into::into)
}

fn insert_build_event(
    transaction: &Transaction<'_>,
    build_id: &str,
    kind: &str,
    message: &str,
    data: Value,
    created_at: &str,
) -> Result<()> {
    let sequence: i64 = transaction.query_row(
        "SELECT COALESCE(MAX(sequence), 0) + 1
         FROM app_build_events WHERE build_id = ?1",
        [build_id],
        |row| row.get(0),
    )?;
    transaction.execute(
        "INSERT INTO app_build_events
         (id, build_id, sequence, kind, message, data_json, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            id("buildevent"),
            build_id,
            sequence,
            kind,
            message,
            serde_json::to_string(&data)?,
            created_at
        ],
    )?;
    Ok(())
}

fn build_transition_error<T>(connection: &Connection, build_id: &str, target: &str) -> Result<T> {
    let status: Option<String> = connection
        .query_row(
            "SELECT status FROM app_builds WHERE id = ?1",
            [build_id],
            |row| row.get(0),
        )
        .optional()?;
    match status {
        Some(status) => Err(FoundationError::Conflict(format!(
            "build {build_id} is {status}, so it cannot transition to {target}"
        ))),
        None => Err(FoundationError::NotFound(format!("app build {build_id}"))),
    }
}

fn ensure_actor(connection: &Connection, actor_id: &str) -> Result<()> {
    let exists: bool = connection.query_row(
        "SELECT EXISTS(
           SELECT 1 FROM workspace_memberships
           WHERE workspace_id = ?1 AND principal_id = ?2
         )",
        params![DEFAULT_WORKSPACE_ID, actor_id],
        |row| row.get(0),
    )?;
    if !exists {
        return Err(FoundationError::Forbidden(format!(
            "principal {actor_id} is not a member of the Foundation workspace"
        )));
    }
    Ok(())
}

fn ensure_active_project(connection: &Connection, project_id: &str) -> Result<()> {
    let status: Option<String> = connection
        .query_row(
            "SELECT status FROM app_projects WHERE id = ?1",
            [project_id],
            |row| row.get(0),
        )
        .optional()?;
    match status.as_deref() {
        Some("active") => Ok(()),
        Some(_) => Err(FoundationError::Conflict(format!(
            "app project {project_id} is archived"
        ))),
        None => Err(FoundationError::NotFound(format!(
            "app project {project_id}"
        ))),
    }
}

fn validate_principal_release(
    connection: &Connection,
    principal: &AppPrincipal,
) -> Result<AppRelease> {
    ensure_actor(connection, &principal.user_id)?;
    let app = query_app(connection, &principal.app_id)?;
    if app.status != "active" {
        return Err(FoundationError::Forbidden(format!(
            "app {} is archived",
            app.id
        )));
    }
    let release = query_release(connection, &principal.release_id)?;
    if release.app_id != app.id {
        return Err(FoundationError::Forbidden(
            "release principal does not belong to the app".into(),
        ));
    }
    ensure_active_release(&app, &release)?;
    Ok(release)
}

fn ensure_active_release(app: &FoundationApp, release: &AppRelease) -> Result<()> {
    if app
        .active_release
        .as_ref()
        .is_none_or(|active| active.id != release.id)
    {
        return Err(FoundationError::Forbidden(format!(
            "release {} is not the active release for app {}",
            release.id, app.id
        )));
    }
    Ok(())
}

fn validate_manifest(
    manifest: &AppManifest,
    trust_kind: &str,
    files: &[AppProjectFile],
) -> Result<()> {
    if manifest.schema_version != 1 {
        return Err(FoundationError::Validation(format!(
            "unsupported app manifest schema version {}",
            manifest.schema_version
        )));
    }
    validate_identifier(&manifest.app_id, "manifest app ID")?;
    validate_name(&manifest.name)?;
    normalize_capabilities(&manifest.capabilities)?;
    match &manifest.runtime {
        AppRuntime::Shell { route } => {
            if trust_kind != "first_party" {
                return Err(FoundationError::Forbidden(
                    "generated apps cannot publish shell runtimes".into(),
                ));
            }
            validate_shell_route(route)?;
            if !files.is_empty() {
                return Err(FoundationError::Validation(
                    "shell releases cannot contain generated bundle files".into(),
                ));
            }
        }
        AppRuntime::Static { entrypoint } => {
            let entrypoint = validate_relative_path(entrypoint)?;
            if !files.iter().any(|file| file.path == entrypoint) {
                return Err(FoundationError::Validation(format!(
                    "static app entrypoint {entrypoint} is missing from the build snapshot"
                )));
            }
        }
    }
    Ok(())
}

fn normalized_manifest(manifest: &AppManifest) -> Result<AppManifest> {
    let mut manifest = manifest.clone();
    manifest.name = manifest.name.trim().to_string();
    manifest.capabilities = normalize_capabilities(&manifest.capabilities)?;
    match &mut manifest.runtime {
        AppRuntime::Shell { route } => *route = route.trim_matches('/').to_string(),
        AppRuntime::Static { entrypoint } => {
            *entrypoint = validate_relative_path(entrypoint)?;
        }
    }
    Ok(manifest)
}

fn canonical_manifest(manifest: &AppManifest) -> Result<String> {
    serde_json::to_string(&normalized_manifest(manifest)?).map_err(Into::into)
}

fn normalize_capabilities(capabilities: &[String]) -> Result<Vec<String>> {
    if capabilities.len() > 32 {
        return Err(FoundationError::Validation(
            "an app manifest may request at most 32 capabilities".into(),
        ));
    }
    let mut normalized = capabilities
        .iter()
        .map(|capability| capability.trim().to_string())
        .collect::<Vec<_>>();
    for capability in &normalized {
        validate_capability(capability)?;
    }
    normalized.sort();
    normalized.dedup();
    Ok(normalized)
}

fn validate_capability(capability: &str) -> Result<()> {
    if !KNOWN_CAPABILITIES.contains(&capability) {
        return Err(FoundationError::Validation(format!(
            "unknown or host-only capability {capability}"
        )));
    }
    Ok(())
}

fn authorize_resource(
    capability: &str,
    scope: &Value,
    resource: &CapabilityResource,
) -> Result<()> {
    if capability == CAP_DOCKET_KNOWLEDGE_READ && resource.kind == "docket_note" {
        let allowed = scope
            .get("allNotes")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || scope
                .get("noteIds")
                .and_then(Value::as_array)
                .is_some_and(|ids| ids.iter().any(|id| id.as_str() == Some(&resource.id)));
        if !allowed {
            return Err(FoundationError::Forbidden(format!(
                "the Docket grant does not include note {}",
                resource.id
            )));
        }
        return Ok(());
    }
    if capability == CAP_JOBS_RUN && resource.kind == "job" {
        let allowed = scope
            .get("jobs")
            .and_then(Value::as_array)
            .is_some_and(|jobs| jobs.iter().any(|job| job.as_str() == Some(&resource.id)));
        if !allowed {
            return Err(FoundationError::Forbidden(format!(
                "the job grant does not include {}",
                resource.id
            )));
        }
        return Ok(());
    }
    if capability == CAP_DISPATCH_ACTIONS_REQUEST && resource.kind == "action" {
        let allowed = scope
            .get("actions")
            .and_then(Value::as_array)
            .is_some_and(|actions| {
                actions
                    .iter()
                    .any(|action| action.as_str() == Some(&resource.id))
            });
        if !allowed {
            return Err(FoundationError::Forbidden(format!(
                "the action grant does not include {}",
                resource.id
            )));
        }
        return Ok(());
    }
    let allowed = scope
        .get("allResources")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || scope
            .get("resourceIds")
            .and_then(Value::as_array)
            .is_some_and(|ids| ids.iter().any(|id| id.as_str() == Some(&resource.id)));
    if allowed {
        Ok(())
    } else {
        Err(FoundationError::Forbidden(format!(
            "capability {capability} does not include {} {}",
            resource.kind, resource.id
        )))
    }
}

fn validate_artifact_input(input: &CreateArtifactInput) -> Result<()> {
    validate_text(&input.kind, 64, "artifact kind")?;
    validate_leaf_name(&input.name)?;
    validate_media_type(&input.media_type)?;
    validate_json_size(&input.metadata, 256 * 1024, "artifact metadata")
}

fn validate_identifier(value: &str, label: &str) -> Result<()> {
    if value.is_empty()
        || value.len() > 96
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(FoundationError::Validation(format!(
            "{label} must contain only ASCII letters, numbers, underscores, and hyphens"
        )));
    }
    Ok(())
}

fn validate_slug(slug: &str) -> Result<()> {
    if slug.len() < 2
        || slug.len() > 64
        || slug.starts_with('-')
        || slug.ends_with('-')
        || !slug
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        return Err(FoundationError::Validation(
            "app slug must be 2-64 lowercase letters, numbers, or internal hyphens".into(),
        ));
    }
    Ok(())
}

fn validate_name(name: &str) -> Result<()> {
    let name = name.trim();
    if name.is_empty() || name.len() > 120 {
        return Err(FoundationError::Validation(
            "name must be between 1 and 120 bytes".into(),
        ));
    }
    Ok(())
}

fn validate_text(value: &str, max: usize, label: &str) -> Result<()> {
    if value.len() > max {
        return Err(FoundationError::Validation(format!(
            "{label} exceeds the {max} byte limit"
        )));
    }
    Ok(())
}

fn validate_action(action: &str) -> Result<()> {
    if action.is_empty()
        || action.len() > 128
        || action.starts_with('.')
        || action.ends_with('.')
        || !action.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
        })
    {
        return Err(FoundationError::Validation(
            "action must use 1-128 lowercase ASCII letters, numbers, dots, underscores, or hyphens"
                .into(),
        ));
    }
    Ok(())
}

fn validate_idempotency_key(key: &str) -> Result<()> {
    if key.trim().is_empty() || key.len() > 256 || key.chars().any(char::is_control) {
        return Err(FoundationError::Validation(
            "idempotency key must be 1-256 printable characters".into(),
        ));
    }
    Ok(())
}

fn validate_json_size(value: &Value, max: usize, label: &str) -> Result<()> {
    let size = serde_json::to_vec(value)?.len();
    if size > max {
        return Err(FoundationError::Validation(format!(
            "{label} exceeds the {max} byte limit"
        )));
    }
    Ok(())
}

fn validate_state_key(key: &str) -> Result<()> {
    if key.is_empty()
        || key.len() > 128
        || !key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b'/'))
    {
        return Err(FoundationError::Validation(
            "state key must use 1-128 ASCII letters, numbers, dots, slashes, underscores, or hyphens"
                .into(),
        ));
    }
    Ok(())
}

fn validate_media_type(media_type: &str) -> Result<()> {
    let media_type = media_type.trim();
    if media_type.is_empty()
        || media_type.len() > 128
        || !media_type.contains('/')
        || media_type.chars().any(char::is_whitespace)
    {
        return Err(FoundationError::Validation(
            "media type must be a bounded MIME type".into(),
        ));
    }
    Ok(())
}

fn validate_leaf_name(name: &str) -> Result<()> {
    let normalized = validate_relative_path(name)?;
    if Path::new(&normalized).components().count() != 1 {
        return Err(FoundationError::Validation(
            "artifact name must be a single file name".into(),
        ));
    }
    Ok(())
}

fn validate_relative_path(value: &str) -> Result<String> {
    let value = value.trim();
    if value.is_empty()
        || value.len() > 512
        || value.contains('\\')
        || value.contains('\0')
        || Path::new(value).is_absolute()
    {
        return Err(FoundationError::Validation(format!(
            "invalid relative path {value:?}"
        )));
    }
    let mut normalized = Vec::new();
    for component in Path::new(value).components() {
        match component {
            Component::Normal(component) => {
                let component = component.to_str().ok_or_else(|| {
                    FoundationError::Validation("paths must be valid UTF-8".into())
                })?;
                if component.is_empty() {
                    return Err(FoundationError::Validation(format!(
                        "invalid relative path {value:?}"
                    )));
                }
                normalized.push(component);
            }
            _ => {
                return Err(FoundationError::Validation(format!(
                    "relative path {value:?} contains traversal or a platform prefix"
                )));
            }
        }
    }
    if normalized.is_empty() {
        return Err(FoundationError::Validation(format!(
            "invalid relative path {value:?}"
        )));
    }
    Ok(normalized.join("/"))
}

fn validate_shell_route(route: &str) -> Result<()> {
    let route = route.trim_matches('/');
    if route.is_empty()
        || route.len() > 96
        || !route.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'/')
        })
        || route.contains("//")
        || route.split('/').any(|segment| segment.is_empty())
    {
        return Err(FoundationError::Validation(
            "shell route must use lowercase path segments".into(),
        ));
    }
    Ok(())
}

fn runtime_kind(runtime: &AppRuntime) -> &'static str {
    match runtime {
        AppRuntime::Shell { .. } => "shell",
        AppRuntime::Static { .. } => "static",
    }
}

fn runtime_entrypoint(runtime: &AppRuntime) -> &str {
    match runtime {
        AppRuntime::Shell { route } => route,
        AppRuntime::Static { entrypoint } => entrypoint,
    }
}

fn verify_release_record(release: &AppRelease) -> Result<()> {
    if runtime_kind(&release.manifest.runtime) != release.runtime_kind {
        return Err(FoundationError::Integrity(format!(
            "release {} runtime metadata does not match its manifest",
            release.id
        )));
    }
    if runtime_entrypoint(&release.manifest.runtime) != release.entrypoint {
        return Err(FoundationError::Integrity(format!(
            "release {} entrypoint metadata does not match its manifest",
            release.id
        )));
    }

    let manifest_json = canonical_manifest(&release.manifest).map_err(|error| {
        FoundationError::Integrity(format!(
            "release {} has invalid manifest metadata: {error}",
            release.id
        ))
    })?;
    let actual_manifest_sha256 = sha256(manifest_json.as_bytes());
    if !valid_sha256(&release.manifest_sha256) || actual_manifest_sha256 != release.manifest_sha256
    {
        return Err(FoundationError::Integrity(format!(
            "release {} manifest digest does not match its immutable record",
            release.id
        )));
    }

    let mut declared_paths = HashSet::with_capacity(release.files.len());
    for file in &release.files {
        let normalized = validate_relative_path(&file.path).map_err(|error| {
            FoundationError::Integrity(format!(
                "release {} declares invalid file path {:?}: {error}",
                release.id, file.path
            ))
        })?;
        if normalized != file.path || !declared_paths.insert(file.path.as_str()) {
            return Err(FoundationError::Integrity(format!(
                "release {} has a non-canonical or duplicate file declaration {:?}",
                release.id, file.path
            )));
        }
        if file.byte_size < 0 || !valid_sha256(&file.sha256) {
            return Err(FoundationError::Integrity(format!(
                "release {} has invalid integrity metadata for file {}",
                release.id, file.path
            )));
        }
    }
    if !valid_sha256(&release.bundle_sha256)
        || release_digest(&release.files) != release.bundle_sha256
    {
        return Err(FoundationError::Integrity(format!(
            "release {} bundle digest does not match its file declarations",
            release.id
        )));
    }
    if matches!(release.manifest.runtime, AppRuntime::Static { .. })
        && !declared_paths.contains(release.entrypoint.as_str())
    {
        return Err(FoundationError::Integrity(format!(
            "release {} entrypoint {:?} is not declared in its bundle",
            release.id, release.entrypoint
        )));
    }
    Ok(())
}

fn canonical_scoped_file(
    store_root: &Path,
    scope: &str,
    relative_path: &str,
    label: &str,
) -> Result<PathBuf> {
    validate_identifier(scope, "stored file scope").map_err(|error| {
        FoundationError::Integrity(format!("{label} has an invalid storage scope: {error}"))
    })?;
    let normalized = validate_relative_path(relative_path).map_err(|error| {
        FoundationError::Integrity(format!("{label} has an invalid stored path: {error}"))
    })?;
    if normalized != relative_path {
        return Err(FoundationError::Integrity(format!(
            "{label} has a non-canonical stored path"
        )));
    }

    let canonical_store = store_root.canonicalize().map_err(|error| {
        FoundationError::Integrity(format!("{label} store is unavailable: {error}"))
    })?;
    let canonical_scope = store_root.join(scope).canonicalize().map_err(|error| {
        FoundationError::Integrity(format!("{label} directory is unavailable: {error}"))
    })?;
    if canonical_scope.parent() != Some(canonical_store.as_path()) {
        return Err(FoundationError::Integrity(format!(
            "{label} directory escaped its immutable store"
        )));
    }
    let path = canonical_scope
        .join(&normalized)
        .canonicalize()
        .map_err(|error| FoundationError::Integrity(format!("{label} is unavailable: {error}")))?;
    if !path.starts_with(&canonical_scope) || !path.is_file() {
        return Err(FoundationError::Integrity(format!(
            "{label} escaped its immutable store"
        )));
    }
    Ok(path)
}

fn verify_stored_file(
    path: &Path,
    expected_byte_size: i64,
    expected_sha256: &str,
    label: &str,
) -> Result<()> {
    let mut file = fs::File::open(path).map_err(|error| {
        FoundationError::Integrity(format!("{label} could not be opened: {error}"))
    })?;
    let mut hasher = Sha256::new();
    let mut byte_size = 0_i64;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|error| {
            FoundationError::Integrity(format!("{label} could not be verified: {error}"))
        })?;
        if read == 0 {
            break;
        }
        byte_size = byte_size
            .checked_add(read as i64)
            .ok_or_else(|| FoundationError::Integrity(format!("{label} is too large to verify")))?;
        hasher.update(&buffer[..read]);
    }
    verify_stored_digest(
        byte_size,
        &format!("{:x}", hasher.finalize()),
        expected_byte_size,
        expected_sha256,
        label,
    )
}

fn read_verified_stored_file(
    path: &Path,
    expected_byte_size: i64,
    expected_sha256: &str,
    label: &str,
) -> Result<Vec<u8>> {
    let bytes = fs::read(path).map_err(|error| {
        FoundationError::Integrity(format!("{label} could not be read: {error}"))
    })?;
    let byte_size = i64::try_from(bytes.len())
        .map_err(|_| FoundationError::Integrity(format!("{label} is too large to verify")))?;
    verify_stored_digest(
        byte_size,
        &sha256(&bytes),
        expected_byte_size,
        expected_sha256,
        label,
    )?;
    Ok(bytes)
}

fn verify_stored_digest(
    actual_byte_size: i64,
    actual_sha256: &str,
    expected_byte_size: i64,
    expected_sha256: &str,
    label: &str,
) -> Result<()> {
    if expected_byte_size < 0 || actual_byte_size != expected_byte_size {
        return Err(FoundationError::Integrity(format!(
            "{label} size changed: expected {expected_byte_size} bytes, found {actual_byte_size}"
        )));
    }
    if !valid_sha256(expected_sha256) || actual_sha256 != expected_sha256 {
        return Err(FoundationError::Integrity(format!(
            "{label} SHA-256 digest changed"
        )));
    }
    Ok(())
}

fn valid_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn source_digest<'a>(files: impl Iterator<Item = (&'a str, &'a str)>) -> String {
    let mut hasher = Sha256::new();
    for (path, digest) in files {
        hasher.update((path.len() as u64).to_le_bytes());
        hasher.update(path.as_bytes());
        hasher.update(digest.as_bytes());
    }
    format!("{:x}", hasher.finalize())
}

fn release_digest(files: &[ReleaseFile]) -> String {
    source_digest(
        files
            .iter()
            .map(|file| (file.path.as_str(), file.sha256.as_str())),
    )
}

fn write_release_files(root: &Path, files: &[AppProjectFile]) -> Result<Vec<ReleaseFile>> {
    let mut metadata = Vec::with_capacity(files.len());
    for file in files {
        let relative = validate_relative_path(&file.path)?;
        let destination = root.join(&relative);
        let parent = destination.parent().ok_or_else(|| {
            FoundationError::Validation(format!("release file {relative} has no parent"))
        })?;
        secure_private_directory(parent)?;
        write_new_file(&destination, file.content.as_bytes())?;
        metadata.push(ReleaseFile {
            path: relative,
            media_type: file.media_type.clone(),
            sha256: file.sha256.clone(),
            byte_size: file.content.len() as i64,
        });
    }
    metadata.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(metadata)
}

fn write_new_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(PRIVATE_FILE_MODE);
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn copy_and_hash(source: &Path, destination: &Path) -> Result<(i64, String)> {
    let mut input = fs::File::open(source)?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(PRIVATE_FILE_MODE);
    let mut output = options.open(destination)?;
    let mut hasher = Sha256::new();
    let mut byte_size = 0_i64;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        output.write_all(&buffer[..read])?;
        hasher.update(&buffer[..read]);
        byte_size += read as i64;
    }
    output.sync_all()?;
    Ok((byte_size, format!("{:x}", hasher.finalize())))
}

fn secure_private_directory(path: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.file_type().is_dir() => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("private storage path {} is not a directory", path.display()),
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            builder.mode(PRIVATE_DIRECTORY_MODE);
            builder.create(path)?;
        }
        Err(error) => return Err(error),
    }

    #[cfg(unix)]
    {
        let mut options = OpenOptions::new();
        options
            .read(true)
            .custom_flags(libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW);
        let directory = options.open(path)?;
        if !directory.metadata()?.is_dir() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("private storage path {} is not a directory", path.display()),
            ));
        }
        directory.set_permissions(fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE))?;
    }
    Ok(())
}

fn prepare_private_sqlite_file(path: &Path) -> std::io::Result<()> {
    match open_existing_private_file(path) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            options
                .mode(PRIVATE_FILE_MODE)
                .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW);
            match options.open(path) {
                Ok(file) => {
                    #[cfg(unix)]
                    file.set_permissions(fs::Permissions::from_mode(PRIVATE_FILE_MODE))?;
                    Ok(())
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    open_existing_private_file(path).map(drop)
                }
                Err(error) => Err(error),
            }
        }
        Err(error) => Err(error),
    }
}

fn open_existing_private_file(path: &Path) -> std::io::Result<fs::File> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "private storage path {} is not a regular file",
                path.display()
            ),
        ));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW);
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "private storage path {} is not a regular file",
                path.display()
            ),
        ));
    }
    #[cfg(unix)]
    file.set_permissions(fs::Permissions::from_mode(PRIVATE_FILE_MODE))?;
    Ok(file)
}

fn harden_existing_private_file(path: &Path) -> std::io::Result<()> {
    open_existing_private_file(path).map(drop)
}

fn harden_existing_sqlite_sidecars(path: &Path) -> std::io::Result<()> {
    let file_name = path.file_name().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("SQLite path {} has no file name", path.display()),
        )
    })?;
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut sidecar_name = file_name.to_os_string();
        sidecar_name.push(suffix);
        let sidecar = path.with_file_name(sidecar_name);
        match open_existing_private_file(&sidecar) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn id(prefix: &str) -> String {
    format!("{prefix}_{}", Uuid::new_v4().simple())
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}
