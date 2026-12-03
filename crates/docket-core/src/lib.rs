#[cfg(target_os = "macos")]
mod macos_keychain;
mod mcp_client;
mod model_adapter;
mod models;
mod openai_chatgpt;
mod schema;
mod screenshots;

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};

use chrono::{DateTime, NaiveDate, SecondsFormat, Utc};
use directories::{BaseDirs, ProjectDirs};
use fs2::FileExt;
use hmac::{Hmac, Mac};
use regex::Regex;
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub use models::*;
pub use screenshots::source_asset_marker;

const WORKSPACE_ID: &str = "workspace_default";
const LOCAL_PROFILE_ID: &str = "profile_local_rules";
const INBOX_NOTE_TITLE: &str = "Inbox";
const INBOX_SOURCE_PATH: &str = "docket://inbox";
const TASKS_NOTE_TITLE: &str = "Docket Tasks";
const TASKS_SOURCE_PATH: &str = "docket://tasks";
const MAX_QUICK_CAPTURE_CHARS: usize = 4_000;
#[cfg(not(debug_assertions))]
const KEYRING_SERVICE: &str = "app.foundation.desktop";
#[cfg(debug_assertions)]
const KEYRING_SERVICE: &str = "app.foundation.desktop.dev";
const OPENAI_CHATGPT_KEYRING_ACCOUNT: &str = "openai-chatgpt-oauth:v1";
#[cfg(not(debug_assertions))]
const OPENAI_CHATGPT_CONNECTION_ID: &str = "openai_chatgpt";
#[cfg(debug_assertions)]
const OPENAI_CHATGPT_CONNECTION_ID: &str = "openai_chatgpt_dev";
#[cfg(not(debug_assertions))]
const OPENAI_CHATGPT_LOCK_FILE: &str = ".openai-chatgpt-oauth.lock";
#[cfg(debug_assertions)]
const OPENAI_CHATGPT_LOCK_FILE: &str = ".openai-chatgpt-oauth.dev.lock";
pub const MCP_BIND_HOST: &str = "127.0.0.1";
pub const MCP_PORT: u16 = 43117;
pub const MCP_PATH: &str = "/mcp";
pub const MCP_CHALLENGE_PATH: &str = "/challenge";
pub const MCP_HEALTH_PATH: &str = "/health";
pub const MCP_EVENTS_PATH: &str = "/events";
pub const MCP_SHUTDOWN_PATH: &str = "/shutdown";
pub const MCP_ORIGIN: &str = "http://127.0.0.1:43117";
pub const MCP_ENDPOINT_URL: &str = "http://127.0.0.1:43117/mcp";
pub const MCP_EVENTS_URL: &str = "http://127.0.0.1:43117/events";
pub const MCP_PARENT_WATCHDOG_ENV: &str = "DOCKET_MCP_PARENT_WATCHDOG";
const MCP_AUTH_TOKEN_FILE: &str = ".mcp-auth-token";
const MCP_AUTH_TOKEN_HEX_LENGTH: usize = 64;
const MCP_CHALLENGE_CONTEXT: &[u8] = b"docket-mcp-challenge-v1\0";
#[cfg(unix)]
const PRIVATE_DIRECTORY_MODE: u32 = 0o700;
#[cfg(unix)]
const PRIVATE_FILE_MODE: u32 = 0o600;

type HmacSha256 = Hmac<Sha256>;

pub fn mcp_service_build_id() -> String {
    const INPUTS: &[&[u8]] = &[
        include_bytes!("lib.rs"),
        include_bytes!("mcp_client.rs"),
        include_bytes!("model_adapter.rs"),
        include_bytes!("models.rs"),
        include_bytes!("openai_chatgpt.rs"),
        include_bytes!("schema.rs"),
        include_bytes!("../../docket-mcp/src/main.rs"),
        include_bytes!("../../docket-mcp/Cargo.toml"),
        include_bytes!("../../../Cargo.toml"),
        include_bytes!("../../../Cargo.lock"),
    ];
    let mut hasher = Sha256::new();
    for input in INPUTS {
        hasher.update((input.len() as u64).to_le_bytes());
        hasher.update(input);
    }
    let digest = format!("{:x}", hasher.finalize());
    digest[..16].to_string()
}

pub fn mcp_auth_challenge_proof(auth_token: &str, nonce: &str) -> Option<String> {
    let mac = mcp_challenge_mac(auth_token, nonce)?;
    Some(format!("{:x}", mac.finalize().into_bytes()))
}

pub fn mcp_auth_challenge_is_valid(auth_token: &str, nonce: &str, proof: &str) -> bool {
    let Some(proof) = decode_hex_32(proof) else {
        return false;
    };
    mcp_challenge_mac(auth_token, nonce).is_some_and(|mac| mac.verify_slice(&proof).is_ok())
}

fn mcp_challenge_mac(auth_token: &str, nonce: &str) -> Option<HmacSha256> {
    if nonce.len() != 64 || !nonce.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut mac = HmacSha256::new_from_slice(auth_token.as_bytes()).ok()?;
    mac.update(MCP_CHALLENGE_CONTEXT);
    mac.update(nonce.as_bytes());
    Some(mac)
}

fn decode_hex_32(value: &str) -> Option<[u8; 32]> {
    if value.len() != 64 {
        return None;
    }
    let mut decoded = [0_u8; 32];
    for (index, chunk) in value.as_bytes().chunks_exact(2).enumerate() {
        let high = hex_nibble(chunk[0])?;
        let low = hex_nibble(chunk[1])?;
        decoded[index] = (high << 4) | low;
    }
    Some(decoded)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(crate) fn secure_private_directory(path: &Path) -> std::io::Result<()> {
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

fn create_new_private_file(path: &Path, read_write: bool) -> std::io::Result<fs::File> {
    let mut options = OpenOptions::new();
    options.write(true).read(read_write).create_new(true);
    #[cfg(unix)]
    options
        .mode(PRIVATE_FILE_MODE)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW);
    let file = options.open(path)?;
    #[cfg(unix)]
    file.set_permissions(fs::Permissions::from_mode(PRIVATE_FILE_MODE))?;
    Ok(file)
}

fn open_or_create_private_read_write_file(path: &Path) -> std::io::Result<fs::File> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.file_type().is_file() => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "private storage path {} is not a regular file",
                path.display()
            ),
        )),
        Ok(_) => {
            let mut options = OpenOptions::new();
            options.read(true).write(true);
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
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match create_new_private_file(path, true) {
                Ok(file) => Ok(file),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    open_or_create_private_read_write_file(path)
                }
                Err(error) => Err(error),
            }
        }
        Err(error) => Err(error),
    }
}

fn prepare_private_sqlite_file(path: &Path) -> std::io::Result<()> {
    match open_existing_private_file(path) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match create_new_private_file(path, false) {
                Ok(_) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    open_existing_private_file(path).map(drop)
                }
                Err(error) => Err(error),
            }
        }
        Err(error) => Err(error),
    }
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

fn load_or_create_mcp_auth_token(data_dir: &Path) -> Result<String> {
    let path = data_dir.join(MCP_AUTH_TOKEN_FILE);
    match create_new_private_file(&path, false) {
        Ok(mut file) => {
            let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
            file.write_all(token.as_bytes())?;
            file.sync_all()?;
            Ok(token)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            read_mcp_auth_token(&path)
        }
        Err(error) => Err(error.into()),
    }
}

fn read_mcp_auth_token(path: &Path) -> Result<String> {
    let mut file = open_existing_private_file(path).map_err(|error| {
        DocketError::Secret(format!(
            "Docket MCP credential at {} is not a safe regular file: {error}",
            path.display()
        ))
    })?;
    let metadata = file.metadata()?;

    if metadata.len() != MCP_AUTH_TOKEN_HEX_LENGTH as u64 {
        return Err(DocketError::Secret(format!(
            "Docket MCP credential at {} is malformed",
            path.display()
        )));
    }
    let mut token = String::with_capacity(MCP_AUTH_TOKEN_HEX_LENGTH);
    file.read_to_string(&mut token)?;
    if !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(DocketError::Secret(format!(
            "Docket MCP credential at {} is malformed",
            path.display()
        )));
    }
    Ok(token)
}

#[derive(Debug, thiserror::Error)]
pub enum DocketError {
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("validation failed: {0}")]
    Validation(String),
    #[error("revision conflict: {0}")]
    Conflict(String),
    #[error("model error: {0}")]
    Model(String),
    #[error("secret storage error: {0}")]
    Secret(String),
}

pub type Result<T> = std::result::Result<T, DocketError>;

#[derive(Clone)]
pub struct DocketCore {
    data_dir: PathBuf,
    db_path: PathBuf,
    mcp_auth_token: Arc<str>,
    model_runtime: Option<Arc<dyn ModelRuntime>>,
}

impl fmt::Debug for DocketCore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DocketCore")
            .field("data_dir", &self.data_dir)
            .field("db_path", &self.db_path)
            .field("mcp_auth_token", &"<redacted>")
            .field("model_runtime", &self.model_runtime)
            .finish()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct OrganizerOutput {
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub items: Vec<OrganizerOutputItem>,
    #[serde(default)]
    pub relations: Vec<OrganizerRelation>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrganizerOutputItem {
    pub kind: String,
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default = "default_confidence")]
    pub confidence: f64,
    #[serde(default)]
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrganizerRelation {
    pub from_title: String,
    pub to_title: String,
    pub relation_type: String,
}

fn default_confidence() -> f64 {
    0.5
}

impl DocketCore {
    pub fn open_default() -> Result<Self> {
        Self::open(default_data_dir()?)
    }

    pub fn open(data_dir: impl AsRef<Path>) -> Result<Self> {
        let data_dir = data_dir.as_ref().to_path_buf();
        secure_private_directory(&data_dir)?;
        // SQLite NOFOLLOW rejects a symlink in any ancestor (including macOS's
        // ordinary /var -> /private/var alias). Reject a symlink at the app-owned
        // directory itself, then use its canonical path for all private files.
        #[cfg(unix)]
        let data_dir = fs::canonicalize(data_dir)?;
        let mcp_auth_token = load_or_create_mcp_auth_token(&data_dir)?;
        let core = Self {
            db_path: data_dir.join("docket.sqlite3"),
            data_dir,
            mcp_auth_token: mcp_auth_token.into(),
            model_runtime: None,
        };
        prepare_private_sqlite_file(&core.db_path)?;
        core.initialize()?;
        Ok(core)
    }

    pub fn with_model_runtime(mut self, runtime: Arc<dyn ModelRuntime>) -> Self {
        self.model_runtime = Some(runtime);
        self
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn mcp_auth_token(&self) -> &str {
        &self.mcp_auth_token
    }

    fn connection(&self) -> Result<Connection> {
        prepare_private_sqlite_file(&self.db_path)?;
        harden_existing_sqlite_sidecars(&self.db_path)?;
        let flags = OpenFlags::default();
        #[cfg(unix)]
        let flags = flags | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let connection = Connection::open_with_flags(&self.db_path, flags)?;
        connection.busy_timeout(std::time::Duration::from_secs(5))?;
        connection.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;",
        )?;
        harden_existing_sqlite_sidecars(&self.db_path)?;
        Ok(connection)
    }

    fn initialize(&self) -> Result<()> {
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let schema_version: i64 =
            transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if schema_version > schema::SCHEMA_VERSION {
            return Err(DocketError::Validation(format!(
                "This Docket database uses schema version {schema_version}, but this app supports up to {}",
                schema::SCHEMA_VERSION
            )));
        }
        transaction.execute_batch(schema::SCHEMA)?;
        ensure_column(
            &transaction,
            "notes",
            "note_kind",
            "ALTER TABLE notes ADD COLUMN note_kind TEXT NOT NULL DEFAULT 'note'",
        )?;
        ensure_column(
            &transaction,
            "notes",
            "entry_date",
            "ALTER TABLE notes ADD COLUMN entry_date TEXT",
        )?;
        ensure_column(
            &transaction,
            "knowledge_items",
            "due_at",
            "ALTER TABLE knowledge_items ADD COLUMN due_at TEXT",
        )?;
        ensure_column(
            &transaction,
            "knowledge_items",
            "task_category",
            "ALTER TABLE knowledge_items ADD COLUMN task_category TEXT",
        )?;
        ensure_column(
            &transaction,
            "knowledge_items",
            "task_impact",
            "ALTER TABLE knowledge_items ADD COLUMN task_impact TEXT",
        )?;
        ensure_column(
            &transaction,
            "knowledge_items",
            "task_sort_order",
            "ALTER TABLE knowledge_items ADD COLUMN task_sort_order INTEGER",
        )?;
        transaction.execute(
            "CREATE INDEX IF NOT EXISTS idx_knowledge_task_sort
             ON knowledge_items(workspace_id, kind, task_sort_order)",
            [],
        )?;
        if schema_version > 0 && schema_version < 13 {
            transaction.execute_batch(
                "WITH ranked AS (
                   SELECT id,
                          row_number() OVER (
                            PARTITION BY workspace_id
                            ORDER BY updated_at DESC, created_at DESC, id DESC
                          ) - 1 AS position
                   FROM knowledge_items
                   WHERE kind = 'task'
                 )
                 UPDATE knowledge_items
                 SET task_sort_order = (
                   SELECT position FROM ranked WHERE ranked.id = knowledge_items.id
                 )
                 WHERE id IN (SELECT id FROM ranked);",
            )?;
        }
        ensure_column(
            &transaction,
            "model_profiles",
            "deleted_at",
            "ALTER TABLE model_profiles ADD COLUMN deleted_at TEXT",
        )?;
        ensure_column(
            &transaction,
            "model_profiles",
            "credential_kind",
            "ALTER TABLE model_profiles ADD COLUMN credential_kind TEXT NOT NULL DEFAULT 'legacy_keyring'",
        )?;
        ensure_column(
            &transaction,
            "model_profiles",
            "effort",
            "ALTER TABLE model_profiles ADD COLUMN effort TEXT NOT NULL DEFAULT 'high' CHECK(effort IN ('low', 'medium', 'high', 'xhigh', 'max'))",
        )?;
        ensure_column(
            &transaction,
            "model_profiles",
            "vision_verified_fingerprint",
            "ALTER TABLE model_profiles ADD COLUMN vision_verified_fingerprint TEXT",
        )?;
        ensure_column(
            &transaction,
            "model_profiles",
            "vision_verified_at",
            "ALTER TABLE model_profiles ADD COLUMN vision_verified_at TEXT",
        )?;
        ensure_column(
            &transaction,
            "model_profiles",
            "vision_verification_message",
            "ALTER TABLE model_profiles ADD COLUMN vision_verification_message TEXT",
        )?;
        ensure_column(
            &transaction,
            "auth_connections",
            "account_id",
            "ALTER TABLE auth_connections ADD COLUMN account_id TEXT",
        )?;
        ensure_column(
            &transaction,
            "proposals",
            "profile_snapshot_json",
            "ALTER TABLE proposals ADD COLUMN profile_snapshot_json TEXT NOT NULL DEFAULT '{}'",
        )?;
        if schema_version > 0 && schema_version < 4 {
            transaction.execute(
                "UPDATE model_profiles
                 SET credential_kind = CASE
                   WHEN provider_kind = 'local_rules' THEN 'none'
                   WHEN api_key_env IS NOT NULL AND trim(api_key_env) != '' THEN 'env'
                   ELSE 'legacy_keyring'
                 END",
                [],
            )?;
        }
        ensure_column(
            &transaction,
            "model_runs",
            "profile_snapshot_json",
            "ALTER TABLE model_runs ADD COLUMN profile_snapshot_json TEXT NOT NULL DEFAULT '{}'",
        )?;
        ensure_column(
            &transaction,
            "model_runs",
            "source_object_id",
            "ALTER TABLE model_runs ADD COLUMN source_object_id TEXT",
        )?;
        ensure_column(
            &transaction,
            "screenshot_analyses",
            "parent_analysis_id",
            "ALTER TABLE screenshot_analyses ADD COLUMN parent_analysis_id TEXT REFERENCES screenshot_analyses(id) ON DELETE SET NULL",
        )?;
        if schema_version < schema::SCHEMA_VERSION {
            migrate_legacy_rows(&transaction)?;
        }
        migrate_legacy_due_dates(&transaction)?;
        migrate_legacy_inbox_sources(&transaction)?;
        transaction.execute_batch(schema::UNIQUE_INDEXES)?;
        transaction.pragma_update(None, "user_version", schema::SCHEMA_VERSION)?;
        let now = now();
        transaction.execute(
            "INSERT OR IGNORE INTO workspaces (id, name, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)",
            params![WORKSPACE_ID, "My Docket", now],
        )?;
        transaction.execute(
            "INSERT OR IGNORE INTO model_profiles
             (id, name, provider_kind, base_url, model, temperature, max_tokens, json_mode, is_default, custom_headers_json, created_at, updated_at)
             VALUES (?1, ?2, 'local_rules', '', 'docket-local-rules', 0.0, 1600, 1, 1, '{}', ?3, ?3)",
            params![LOCAL_PROFILE_ID, "Built-in local organizer", now],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn workspace(&self) -> Result<Workspace> {
        let connection = self.connection()?;
        query_workspace(&connection, &self.data_dir)
    }

    pub fn bootstrap(&self) -> Result<Bootstrap> {
        let mut connection = self.connection()?;
        let transaction = connection.transaction()?;
        let knowledge_items = query_knowledge_items(&transaction, None, None)?;
        let mut inbox_items = query_inbox_items(&transaction, Some("open"))?;
        inbox_items.extend(query_inbox_items(&transaction, Some("archived"))?);
        inbox_items.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
        let bootstrap = Bootstrap {
            workspace: query_workspace(&transaction, &self.data_dir)?,
            notes: query_notes(&transaction, false)?,
            inbox_items,
            relations: query_relations(&transaction)?,
            proposals: query_proposals(&transaction, Some("pending"))?,
            model_profiles: self.query_model_profiles(&transaction)?,
            insights: insights_from_items(&knowledge_items),
            knowledge_items,
            mcp: self.mcp_info(),
        };
        transaction.commit()?;
        Ok(bootstrap)
    }

    pub fn list_notes(&self, include_archived: bool) -> Result<Vec<NoteSummary>> {
        let connection = self.connection()?;
        query_notes(&connection, include_archived)
    }

    pub fn get_note(&self, note_id: &str) -> Result<NoteDetail> {
        let mut connection = self.connection()?;
        let transaction = connection.transaction()?;
        let note = transaction
            .query_row(
                "SELECT id, workspace_id, title, body, revision, pinned, archived, source_kind, source_path, source_hash, tags_json, note_kind, entry_date, created_at, updated_at FROM notes WHERE id = ?1",
                [note_id],
                note_from_row,
            )
            .optional()?
            .ok_or_else(|| DocketError::NotFound(format!("note {note_id}")))?;
        let revisions = query_revisions(&transaction, note_id)?;
        let outgoing_links = query_links(&transaction, "from_note_id = ?1", note_id)?;
        let backlinks = query_backlinks(&transaction, note_id, &note.summary.title)?;
        let knowledge_items = query_knowledge_for_note(&transaction, note_id)?;
        let pending_proposal = query_latest_proposal(&transaction, note_id, Some("pending"))?;
        let detail = NoteDetail {
            note,
            revisions,
            backlinks,
            outgoing_links,
            knowledge_items,
            pending_proposal,
        };
        transaction.commit()?;
        Ok(detail)
    }

    pub fn knowledge_context(&self, note_ids: &[String]) -> Result<DocketKnowledgeContext> {
        if note_ids.is_empty() {
            return Err(DocketError::Validation(
                "knowledge context requires at least one note".into(),
            ));
        }
        if note_ids.len() > 32 {
            return Err(DocketError::Validation(
                "knowledge context is limited to 32 notes".into(),
            ));
        }

        let mut seen = BTreeSet::new();
        let mut connection = self.connection()?;
        let transaction = connection.transaction()?;
        let workspace = query_workspace(&transaction, &self.data_dir)?;
        let mut documents = Vec::with_capacity(note_ids.len());

        for note_id in note_ids {
            if !seen.insert(note_id.clone()) {
                continue;
            }
            let note = transaction
                .query_row(
                    "SELECT id, workspace_id, title, body, revision, pinned, archived, source_kind, source_path, source_hash, tags_json, note_kind, entry_date, created_at, updated_at
                     FROM notes WHERE id = ?1",
                    [note_id],
                    note_from_row,
                )
                .optional()?
                .ok_or_else(|| DocketError::NotFound(format!("note {note_id}")))?;
            if note.summary.archived {
                return Err(DocketError::Conflict(format!(
                    "note {note_id} is archived and cannot be granted as active knowledge context"
                )));
            }
            documents.push(DocketKnowledgeDocument {
                note_id: note.summary.id.clone(),
                title: note.summary.title,
                body: note.body,
                revision: note.summary.revision,
                source_kind: note.summary.source_kind,
                source_hash: note.source_hash,
                updated_at: note.summary.updated_at,
                knowledge_items: query_knowledge_for_note(&transaction, &note.summary.id)?,
            });
        }

        transaction.commit()?;
        Ok(DocketKnowledgeContext {
            workspace_id: workspace.id,
            documents,
        })
    }

    pub fn create_note(
        &self,
        title: &str,
        body: &str,
        actor_kind: &str,
        actor_id: &str,
        provenance: &str,
    ) -> Result<NoteDetail> {
        self.create_note_with_source(
            title, body, actor_kind, actor_id, provenance, "manual", None, None,
        )
    }

    pub fn capture_to_inbox(
        &self,
        capture: &str,
        actor_kind: &str,
        actor_id: &str,
        provenance: &str,
    ) -> Result<NoteDetail> {
        let capture = capture.trim();
        if capture.is_empty() {
            return Err(DocketError::Validation(
                "Quick capture cannot be empty".into(),
            ));
        }
        if capture.chars().count() > MAX_QUICK_CAPTURE_CHARS {
            return Err(DocketError::Validation(format!(
                "Quick capture must be {MAX_QUICK_CAPTURE_CHARS} characters or fewer"
            )));
        }

        let entry = inbox_capture_markdown(capture);
        let now = now();
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing: Option<(String, String, String, i64)> = transaction
            .query_row(
                "SELECT id, title, body, revision FROM notes
                 WHERE workspace_id = ?1 AND archived = 0
                   AND note_kind = 'system' AND source_path = ?2
                 ORDER BY created_at, id LIMIT 1",
                params![WORKSPACE_ID, INBOX_SOURCE_PATH],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;

        let (note_id, note_title, body, revision) = if let Some((
            note_id,
            note_title,
            current_body,
            revision,
        )) = existing
        {
            let body = append_inbox_capture(&current_body, &entry);
            let revision = revision + 1;
            let tags = extract_tags(&body);
            transaction.execute(
                    "UPDATE notes SET body = ?2, revision = ?3, tags_json = ?4, updated_at = ?5 WHERE id = ?1",
                    params![note_id, body, revision, serde_json::to_string(&tags)?, now],
                )?;
            (note_id, note_title, body, revision)
        } else {
            let note_id = id("note");
            let note_title = unique_title_for_create(&transaction, INBOX_NOTE_TITLE)?;
            let tags = extract_tags(&entry);
            transaction.execute(
                    "INSERT INTO notes
                     (id, workspace_id, title, body, revision, source_kind, source_path, source_hash, tags_json, note_kind, entry_date, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, 1, 'system', ?5, NULL, ?6, 'system', NULL, ?7, ?7)",
                    params![note_id, WORKSPACE_ID, note_title, entry, INBOX_SOURCE_PATH, serde_json::to_string(&tags)?, now],
                )?;
            (note_id, note_title, entry, 1)
        };

        transaction.execute(
            "INSERT INTO inbox_items
             (id, workspace_id, body, status, inbox_note_id, inbox_note_revision, routed_to_kind, routed_to_id, actor_kind, actor_id, provenance, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'open', ?4, ?5, NULL, NULL, ?6, ?7, ?8, ?9, ?9)",
            params![
                id("inboxitem"),
                WORKSPACE_ID,
                capture,
                note_id,
                revision,
                actor_kind,
                actor_id,
                provenance,
                now
            ],
        )?;

        insert_revision(
            &transaction,
            &note_id,
            revision,
            &note_title,
            &body,
            actor_kind,
            actor_id,
            provenance,
            &now,
        )?;
        rebuild_note_links(&transaction, &note_id, &body, &now)?;
        screenshots::sync_note_assets(&transaction, &note_id, &body, revision, &now)?;
        let searchable_body = screenshots::searchable_note_body(&transaction, &body)?;
        index_object(
            &transaction,
            "note",
            &note_id,
            &note_id,
            &note_title,
            &searchable_body,
        )?;
        resolve_links_to_title(&transaction, &note_id, &note_title)?;
        touch_workspace(&transaction, &now)?;
        transaction.commit()?;
        self.get_note(&note_id)
    }

    pub fn list_inbox_items(&self, status: Option<&str>) -> Result<Vec<InboxItem>> {
        if let Some(status) = status {
            validate_inbox_status(status)?;
        }
        let connection = self.connection()?;
        query_inbox_items(&connection, status)
    }

    pub fn update_inbox_item(
        &self,
        item_id: &str,
        status: &str,
        routed_to_kind: Option<&str>,
        routed_to_id: Option<&str>,
    ) -> Result<InboxItem> {
        validate_inbox_status(status)?;
        let route = normalize_inbox_route(status, routed_to_kind, routed_to_id)?;
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM inbox_items WHERE id = ?1 AND workspace_id = ?2)",
            params![item_id, WORKSPACE_ID],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(DocketError::NotFound(format!("inbox item {item_id}")));
        }
        if let Some((route_kind, route_id)) = route.as_ref() {
            validate_inbox_route_target(&transaction, route_kind, route_id)?;
        }
        let (route_kind, route_id) = route
            .map(|(kind, id)| (Some(kind), Some(id)))
            .unwrap_or((None, None));
        let updated_at = now();
        transaction.execute(
            "UPDATE inbox_items
             SET status = ?2, routed_to_kind = ?3, routed_to_id = ?4, updated_at = ?5
             WHERE id = ?1 AND workspace_id = ?6",
            params![
                item_id,
                status,
                route_kind,
                route_id,
                updated_at,
                WORKSPACE_ID
            ],
        )?;
        touch_workspace(&transaction, &updated_at)?;
        let item = query_inbox_item(&transaction, item_id)?;
        transaction.commit()?;
        Ok(item)
    }

    pub fn route_inbox_item(
        &self,
        input: &RouteInboxItemInput,
        actor_kind: &str,
        actor_id: &str,
        provenance: &str,
    ) -> Result<RouteInboxItemResult> {
        let destination_kind = input.destination_kind.trim().to_ascii_lowercase();
        if !["task", "note", "journal", "archive"].contains(&destination_kind.as_str()) {
            return Err(DocketError::Validation(format!(
                "Unsupported inbox destination kind: {destination_kind}"
            )));
        }

        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let item = query_inbox_item(&transaction, input.item_id.trim())?;
        if item.status != "open" {
            let same_route = (destination_kind == "archive" && item.status == "archived")
                || (item.status == "routed"
                    && item.routed_to_kind.as_deref() == Some(destination_kind.as_str())
                    && item.routed_to_id.is_some());
            if same_route {
                if let (Some(route_kind), Some(route_id)) =
                    (item.routed_to_kind.as_deref(), item.routed_to_id.as_deref())
                    && validate_inbox_route_target(&transaction, route_kind, route_id).is_err()
                {
                    return Err(DocketError::Conflict(format!(
                        "Inbox item {} points to a destination that is no longer available",
                        item.id
                    )));
                }
                transaction.commit()?;
                return Ok(RouteInboxItemResult {
                    item,
                    replayed: true,
                });
            }
            return Err(DocketError::Conflict(format!(
                "Inbox item {} is already {}{}",
                item.id,
                item.status,
                item.routed_to_kind
                    .as_deref()
                    .map(|kind| format!(" to {kind}"))
                    .unwrap_or_default()
            )));
        }

        let routed_at = now();
        let destination_id = match destination_kind.as_str() {
            "archive" => None,
            "task" => {
                let title = input
                    .title
                    .as_deref()
                    .map(str::trim)
                    .map(str::to_owned)
                    .unwrap_or_else(|| inbox_route_title(&item.body, 180));
                let title = normalize_task_title(&title)?;
                let body = input
                    .body
                    .as_deref()
                    .map(str::trim)
                    .map(str::to_owned)
                    .unwrap_or_else(|| inbox_route_details(&item.body));
                let due_at = normalize_due_at(input.due_at.as_deref())?;
                let category = normalize_task_category(input.category.as_deref());
                let task = create_task_in_transaction(
                    &transaction,
                    &title,
                    &body,
                    due_at.as_deref(),
                    category.as_deref(),
                    None,
                    actor_kind,
                    actor_id,
                    provenance,
                    &routed_at,
                )?;
                Some(task.id)
            }
            "note" => {
                let default_title = inbox_route_title(&item.body, 80);
                let title = input.title.as_deref().unwrap_or(&default_title);
                let body = input.body.as_deref().unwrap_or(&item.body);
                Some(create_note_in_transaction(
                    &transaction,
                    title,
                    body,
                    actor_kind,
                    actor_id,
                    provenance,
                    &routed_at,
                )?)
            }
            "journal" => {
                let entry_date = input.entry_date.as_deref().ok_or_else(|| {
                    DocketError::Validation(
                        "Routing an Inbox item to the journal requires entryDate".into(),
                    )
                })?;
                let entry_date = normalize_entry_date(entry_date)?;
                let body = input.body.as_deref().unwrap_or(&item.body);
                Some(append_journal_entry_in_transaction(
                    &transaction,
                    &entry_date,
                    body,
                    actor_kind,
                    actor_id,
                    provenance,
                    &routed_at,
                )?)
            }
            _ => unreachable!("validated Inbox destination"),
        };
        let status = if destination_kind == "archive" {
            "archived"
        } else {
            "routed"
        };
        let changed = transaction.execute(
            "UPDATE inbox_items
             SET status = ?2, routed_to_kind = ?3, routed_to_id = ?4, updated_at = ?5
             WHERE id = ?1 AND workspace_id = ?6 AND status = 'open'",
            params![
                item.id,
                status,
                if destination_id.is_some() {
                    Some(destination_kind.as_str())
                } else {
                    None
                },
                destination_id,
                routed_at,
                WORKSPACE_ID
            ],
        )?;
        if changed != 1 {
            return Err(DocketError::Conflict(format!(
                "Inbox item {} changed while it was being routed",
                item.id
            )));
        }
        touch_workspace(&transaction, &routed_at)?;
        let item = query_inbox_item(&transaction, &item.id)?;
        transaction.commit()?;
        Ok(RouteInboxItemResult {
            item,
            replayed: false,
        })
    }

    pub fn get_or_create_journal_entry(
        &self,
        entry_date: &str,
        actor_kind: &str,
        actor_id: &str,
        provenance: &str,
    ) -> Result<NoteDetail> {
        let entry_date = normalize_entry_date(entry_date)?;
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing: Option<(String, bool)> = transaction
            .query_row(
                "SELECT id, archived FROM notes
                 WHERE workspace_id = ?1 AND note_kind = 'journal' AND entry_date = ?2
                 LIMIT 1",
                params![WORKSPACE_ID, entry_date],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((note_id, archived)) = existing {
            if archived {
                return Err(DocketError::Conflict(format!(
                    "The journal entry for {entry_date} is archived; restore it before editing"
                )));
            }
            transaction.commit()?;
            return self.get_note(&note_id);
        }

        let note_id = id("note");
        let title = unique_title_for_create(&transaction, &format!("Journal · {entry_date}"))?;
        let created_at = now();
        transaction.execute(
            "INSERT INTO notes
             (id, workspace_id, title, body, revision, source_kind, source_path, source_hash, tags_json, note_kind, entry_date, created_at, updated_at)
             VALUES (?1, ?2, ?3, '', 1, 'manual', NULL, NULL, '[]', 'journal', ?4, ?5, ?5)",
            params![note_id, WORKSPACE_ID, title, entry_date, created_at],
        )?;
        insert_revision(
            &transaction,
            &note_id,
            1,
            &title,
            "",
            actor_kind,
            actor_id,
            provenance,
            &created_at,
        )?;
        index_object(&transaction, "note", &note_id, &note_id, &title, "")?;
        touch_workspace(&transaction, &created_at)?;
        transaction.commit()?;
        self.get_note(&note_id)
    }

    #[allow(clippy::too_many_arguments)]
    fn create_note_with_source(
        &self,
        title: &str,
        body: &str,
        actor_kind: &str,
        actor_id: &str,
        provenance: &str,
        source_kind: &str,
        source_path: Option<&str>,
        source_hash: Option<&str>,
    ) -> Result<NoteDetail> {
        let title = normalized_title(title, body);
        let now = now();
        let note_id = id("note");
        let tags = extract_tags(body);
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let title = unique_title_for_create(&transaction, &title)?;
        transaction.execute(
            "INSERT INTO notes
             (id, workspace_id, title, body, revision, source_kind, source_path, source_hash, tags_json, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6, ?7, ?8, ?9, ?9)",
            params![note_id, WORKSPACE_ID, title, body.trim(), source_kind, source_path, source_hash, serde_json::to_string(&tags)?, now],
        )?;
        insert_revision(
            &transaction,
            &note_id,
            1,
            &title,
            body.trim(),
            actor_kind,
            actor_id,
            provenance,
            &now,
        )?;
        rebuild_note_links(&transaction, &note_id, body, &now)?;
        screenshots::sync_note_assets(&transaction, &note_id, body.trim(), 1, &now)?;
        let searchable_body = screenshots::searchable_note_body(&transaction, body.trim())?;
        index_object(
            &transaction,
            "note",
            &note_id,
            &note_id,
            &title,
            &searchable_body,
        )?;
        resolve_links_to_title(&transaction, &note_id, &title)?;
        touch_workspace(&transaction, &now)?;
        transaction.commit()?;
        self.get_note(&note_id)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_note(
        &self,
        note_id: &str,
        title: &str,
        body: &str,
        base_revision: i64,
        actor_kind: &str,
        actor_id: &str,
        provenance: &str,
    ) -> Result<NoteDetail> {
        let title = normalized_title(title, body);
        let now = now();
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current_state: Option<(i64, bool, String, Option<String>)> = transaction
            .query_row(
                "SELECT revision, archived, source_kind, source_path FROM notes WHERE id = ?1",
                [note_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        let (current_revision, archived, source_kind, source_path) =
            current_state.ok_or_else(|| DocketError::NotFound(format!("note {note_id}")))?;
        reject_managed_system_note_mutation(note_id, &source_kind, source_path.as_deref())?;
        if archived {
            return Err(DocketError::Conflict(format!(
                "note {note_id} is archived; restore it before editing"
            )));
        }
        if current_revision != base_revision {
            return Err(DocketError::Conflict(format!(
                "note {note_id} is at revision {current_revision}, not {base_revision}"
            )));
        }
        let duplicate_title: bool = transaction.query_row(
            "SELECT EXISTS(
               SELECT 1 FROM notes
               WHERE workspace_id = ?1 AND id != ?2 AND archived = 0 AND lower(title) = lower(?3)
             )",
            params![WORKSPACE_ID, note_id, title],
            |row| row.get(0),
        )?;
        if duplicate_title {
            return Err(DocketError::Validation(format!(
                "A note named “{title}” already exists; note titles must be unique so wiki links stay unambiguous"
            )));
        }
        let revision = current_revision + 1;
        let tags = extract_tags(body);
        transaction.execute(
            "UPDATE notes SET title = ?2, body = ?3, revision = ?4, tags_json = ?5, updated_at = ?6 WHERE id = ?1",
            params![note_id, title, body.trim(), revision, serde_json::to_string(&tags)?, now],
        )?;
        insert_revision(
            &transaction,
            note_id,
            revision,
            &title,
            body.trim(),
            actor_kind,
            actor_id,
            provenance,
            &now,
        )?;
        rebuild_note_links(&transaction, note_id, body, &now)?;
        screenshots::sync_note_assets(&transaction, note_id, body.trim(), revision, &now)?;
        let searchable_body = screenshots::searchable_note_body(&transaction, body.trim())?;
        index_object(
            &transaction,
            "note",
            note_id,
            note_id,
            &title,
            &searchable_body,
        )?;
        resolve_links_to_title(&transaction, note_id, &title)?;
        touch_workspace(&transaction, &now)?;
        transaction.commit()?;
        self.get_note(note_id)
    }

    pub fn archive_note(&self, note_id: &str, actor_kind: &str, actor_id: &str) -> Result<()> {
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let note = transaction
            .query_row(
                "SELECT id, workspace_id, title, body, revision, pinned, archived, source_kind, source_path, source_hash, tags_json, note_kind, entry_date, created_at, updated_at
                 FROM notes WHERE id = ?1",
                [note_id],
                note_from_row,
            )
            .optional()?
            .ok_or_else(|| DocketError::NotFound(format!("note {note_id}")))?;
        reject_managed_system_note_mutation(
            note_id,
            &note.summary.source_kind,
            note.source_path.as_deref(),
        )?;
        if note.summary.archived {
            return Ok(());
        }
        let revision = note.summary.revision + 1;
        let now = now();
        transaction.execute(
            "UPDATE notes SET archived = 1, revision = ?2, updated_at = ?3 WHERE id = ?1",
            params![note_id, revision, now],
        )?;
        insert_revision(
            &transaction,
            note_id,
            revision,
            &note.summary.title,
            &note.body,
            actor_kind,
            actor_id,
            "archive",
            &now,
        )?;
        transaction.execute(
            "DELETE FROM search_fts WHERE kind = 'note' AND object_id = ?1",
            [note_id],
        )?;
        transaction.execute("DELETE FROM note_links WHERE from_note_id = ?1", [note_id])?;
        transaction.execute(
            "UPDATE note_links SET to_note_id = NULL WHERE to_note_id = ?1",
            [note_id],
        )?;
        transaction.execute(
            "UPDATE proposals SET status = 'superseded', updated_at = ?2 WHERE note_id = ?1 AND status = 'pending'",
            params![note_id, now],
        )?;
        touch_workspace(&transaction, &now)?;
        transaction.commit()?;
        Ok(())
    }

    pub fn restore_note(
        &self,
        note_id: &str,
        actor_kind: &str,
        actor_id: &str,
    ) -> Result<NoteDetail> {
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let note = transaction
            .query_row(
                "SELECT id, workspace_id, title, body, revision, pinned, archived, source_kind, source_path, source_hash, tags_json, note_kind, entry_date, created_at, updated_at
                 FROM notes WHERE id = ?1",
                [note_id],
                note_from_row,
            )
            .optional()?
            .ok_or_else(|| DocketError::NotFound(format!("note {note_id}")))?;
        if !note.summary.archived {
            transaction.commit()?;
            return self.get_note(note_id);
        }
        let title = unique_title_for_create(&transaction, &note.summary.title)?;
        let revision = note.summary.revision + 1;
        let restored_at = now();
        transaction.execute(
            "UPDATE notes SET title = ?2, archived = 0, revision = ?3, updated_at = ?4 WHERE id = ?1",
            params![note_id, title, revision, restored_at],
        )?;
        insert_revision(
            &transaction,
            note_id,
            revision,
            &title,
            &note.body,
            actor_kind,
            actor_id,
            "restore",
            &restored_at,
        )?;
        index_object(&transaction, "note", note_id, note_id, &title, &note.body)?;
        rebuild_note_links(&transaction, note_id, &note.body, &restored_at)?;
        resolve_links_to_title(&transaction, note_id, &title)?;
        touch_workspace(&transaction, &restored_at)?;
        transaction.commit()?;
        self.get_note(note_id)
    }

    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchResult>> {
        let expression = fts_expression(query);
        if expression.is_empty() {
            return Ok(Vec::new());
        }
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT f.kind, f.object_id, f.note_id, f.title,
                    snippet(search_fts, 4, '', '', ' … ', 18),
                    -bm25(search_fts),
                    COALESCE(n.updated_at, '')
             FROM search_fts f
             LEFT JOIN notes n ON n.id = f.note_id
             WHERE search_fts MATCH ?1 AND (n.archived = 0 OR n.archived IS NULL)
               AND NOT (
                 f.kind = 'note' AND n.source_kind = 'system'
                 AND n.source_path IN (?2, ?3)
               )
             ORDER BY bm25(search_fts), COALESCE(n.updated_at, '') DESC
             LIMIT ?4",
        )?;
        let rows = statement.query_map(
            params![
                expression,
                INBOX_SOURCE_PATH,
                TASKS_SOURCE_PATH,
                limit.min(100) as i64
            ],
            |row| {
                Ok(SearchResult {
                    kind: row.get(0)?,
                    id: row.get(1)?,
                    note_id: row.get(2)?,
                    title: row.get(3)?,
                    excerpt: row.get(4)?,
                    score: row.get(5)?,
                    updated_at: row.get(6)?,
                })
            },
        )?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    pub fn list_knowledge_items(
        &self,
        kind: Option<&str>,
        status: Option<&str>,
    ) -> Result<Vec<KnowledgeItem>> {
        let connection = self.connection()?;
        query_knowledge_items(&connection, kind, status)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_task(
        &self,
        title: &str,
        body: &str,
        due_at: Option<&str>,
        category: Option<&str>,
        impact: Option<&str>,
        actor_kind: &str,
        actor_id: &str,
        provenance: &str,
    ) -> Result<KnowledgeItem> {
        let title = normalize_task_title(title)?;
        let body = body.trim();
        let due_at = normalize_due_at(due_at)?;
        let category = normalize_task_category(category);
        let impact = normalize_task_impact(impact)?;
        let created_at = now();
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let task = create_task_in_transaction(
            &transaction,
            &title,
            body,
            due_at.as_deref(),
            category.as_deref(),
            impact,
            actor_kind,
            actor_id,
            provenance,
            &created_at,
        )?;
        touch_workspace(&transaction, &created_at)?;
        transaction.commit()?;
        Ok(task)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_task(
        &self,
        item_id: &str,
        title: &str,
        body: &str,
        status: &str,
        due_at: Option<&str>,
        category: Option<&str>,
        impact: Option<&str>,
        actor_kind: &str,
        actor_id: &str,
        provenance: &str,
    ) -> Result<KnowledgeItem> {
        let title = normalize_task_title(title)?;
        let body = body.trim();
        validate_task_status(status)?;
        let due_at = normalize_due_at(due_at)?;
        let category = normalize_task_category(category);
        let impact = normalize_task_impact(impact)?;
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current: Option<(String, String, String, bool)> = transaction
            .query_row(
                "SELECT k.kind, k.status, k.note_id, n.archived
                 FROM knowledge_items k JOIN notes n ON n.id = k.note_id
                 WHERE k.id = ?1",
                [item_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        let Some((kind, previous_status, source_note_id, source_archived)) = current else {
            return Err(DocketError::NotFound(format!("task {item_id}")));
        };
        if kind != "task" {
            return Err(DocketError::Validation(format!(
                "knowledge item {item_id} is not a task"
            )));
        }
        if source_archived {
            return Err(DocketError::Conflict(
                "Restore the task source note before changing the task".into(),
            ));
        }
        let updated_at = now();
        transaction.execute(
            "UPDATE knowledge_items
             SET title = ?2, body = ?3, status = ?4, due_at = ?5, task_category = ?6, task_impact = ?7, updated_at = ?8
             WHERE id = ?1",
            params![item_id, title, body, status, due_at, category, impact, updated_at],
        )?;
        transaction.execute(
            "INSERT INTO knowledge_item_events
             (id, knowledge_item_id, event_kind, from_status, to_status, actor_kind, actor_id, provenance, created_at)
             VALUES (?1, ?2, 'task_updated', ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                id("knowledgeevent"),
                item_id,
                previous_status,
                status,
                actor_kind,
                actor_id,
                provenance,
                updated_at
            ],
        )?;
        index_object(
            &transaction,
            "knowledge",
            item_id,
            &source_note_id,
            &title,
            body,
        )?;
        touch_workspace(&transaction, &updated_at)?;
        let task = query_knowledge_item(&transaction, item_id)?;
        transaction.commit()?;
        Ok(task)
    }

    pub fn reorder_tasks(
        &self,
        item_ids: &[String],
        actor_kind: &str,
        actor_id: &str,
        provenance: &str,
    ) -> Result<Vec<KnowledgeItem>> {
        if item_ids.len() < 2 {
            return Err(DocketError::Validation(
                "Choose at least two tasks to reorder".into(),
            ));
        }
        let requested = item_ids.iter().cloned().collect::<BTreeSet<_>>();
        if requested.len() != item_ids.len() {
            return Err(DocketError::Validation(
                "Task order contains duplicate IDs".into(),
            ));
        }

        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for item_id in item_ids {
            let task: Option<(String, String, bool)> = transaction
                .query_row(
                    "SELECT k.kind, k.status, n.archived
                     FROM knowledge_items k
                     JOIN notes n ON n.id = k.note_id
                     WHERE k.id = ?1",
                    [item_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((kind, status, archived)) = task else {
                return Err(DocketError::NotFound(format!("task {item_id}")));
            };
            if kind != "task" || status != "open" || archived {
                return Err(DocketError::Validation(format!(
                    "Only visible open tasks can be reordered: {item_id}"
                )));
            }
        }

        let mut statement = transaction.prepare(
            "SELECT id
             FROM knowledge_items
             WHERE kind = 'task'
             ORDER BY task_sort_order IS NULL, task_sort_order ASC,
                      updated_at DESC, created_at DESC, id DESC",
        )?;
        let current = statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(statement);

        let slots = current
            .iter()
            .enumerate()
            .filter_map(|(index, item_id)| requested.contains(item_id).then_some(index))
            .collect::<Vec<_>>();
        if slots.len() != item_ids.len() {
            return Err(DocketError::Conflict(
                "The task list changed; refresh it before reordering".into(),
            ));
        }

        let mut reordered = current;
        for (slot, item_id) in slots.into_iter().zip(item_ids) {
            reordered[slot] = item_id.clone();
        }
        for (position, item_id) in reordered.iter().enumerate() {
            transaction.execute(
                "UPDATE knowledge_items SET task_sort_order = ?2 WHERE id = ?1",
                params![item_id, position as i64],
            )?;
        }

        let changed_at = now();
        for item_id in item_ids {
            transaction.execute(
                "INSERT INTO knowledge_item_events
                 (id, knowledge_item_id, event_kind, from_status, to_status,
                  actor_kind, actor_id, provenance, created_at)
                 VALUES (?1, ?2, 'priority_changed', 'open', 'open', ?3, ?4, ?5, ?6)",
                params![
                    id("knowledgeevent"),
                    item_id,
                    actor_kind,
                    actor_id,
                    provenance,
                    changed_at
                ],
            )?;
        }
        touch_workspace(&transaction, &changed_at)?;
        let tasks = item_ids
            .iter()
            .map(|item_id| query_knowledge_item(&transaction, item_id))
            .collect::<Result<Vec<_>>>()?;
        transaction.commit()?;
        Ok(tasks)
    }

    pub fn update_knowledge_item(
        &self,
        item_id: &str,
        status: &str,
        actor_kind: &str,
        actor_id: &str,
        provenance: &str,
    ) -> Result<KnowledgeItem> {
        let allowed = ["active", "open", "done", "stale", "dismissed"];
        if !allowed.contains(&status) {
            return Err(DocketError::Validation(format!(
                "Unsupported knowledge status: {status}"
            )));
        }
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current: Option<(String, bool, String, String, String)> = transaction
            .query_row(
                "SELECT k.status, n.archived, k.title, k.body, k.note_id
                 FROM knowledge_items k JOIN notes n ON n.id = k.note_id
                 WHERE k.id = ?1",
                [item_id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()?;
        let (from_status, archived, title, body, source_note_id) =
            current.ok_or_else(|| DocketError::NotFound(format!("knowledge item {item_id}")))?;
        if archived {
            return Err(DocketError::Conflict(
                "Restore the source note before changing its accepted knowledge".into(),
            ));
        }
        let now = now();
        transaction.execute(
            "UPDATE knowledge_items SET status = ?2, updated_at = ?3 WHERE id = ?1",
            params![item_id, status, now],
        )?;
        transaction.execute(
            "INSERT INTO knowledge_item_events
             (id, knowledge_item_id, event_kind, from_status, to_status, actor_kind, actor_id, provenance, created_at)
             VALUES (?1, ?2, 'status_changed', ?3, ?4, ?5, ?6, ?7, ?8)",
            params![id("knowledgeevent"), item_id, from_status, status, actor_kind, actor_id, provenance, now],
        )?;
        if status == "dismissed" {
            transaction.execute(
                "DELETE FROM search_fts WHERE kind = 'knowledge' AND object_id = ?1",
                [item_id],
            )?;
        } else {
            index_object(
                &transaction,
                "knowledge",
                item_id,
                &source_note_id,
                &title,
                &body,
            )?;
        }
        transaction.commit()?;
        let connection = self.connection()?;
        connection.query_row(
            "SELECT k.id, k.workspace_id, k.note_id, k.kind, k.title, k.body, k.status, k.confidence, k.provenance, k.source_revision, k.due_at, k.task_category, k.task_sort_order,
                    CASE WHEN k.status = 'done' THEN (
                      SELECT max(e.created_at) FROM knowledge_item_events e
                      WHERE e.knowledge_item_id = k.id AND e.to_status = 'done' AND coalesce(e.from_status, '') != 'done'
                    ) END,
                    k.created_at, k.updated_at, k.task_impact
             FROM knowledge_items k WHERE k.id = ?1",
            [item_id],
            knowledge_item_from_row,
        ).map_err(Into::into)
    }

    pub fn list_relations(&self) -> Result<Vec<Relation>> {
        let connection = self.connection()?;
        query_relations(&connection)
    }

    pub fn list_proposals(&self, status: Option<&str>) -> Result<Vec<Proposal>> {
        let connection = self.connection()?;
        query_proposals(&connection, status)
    }

    pub async fn organize_note(&self, note_id: &str, profile_id: &str) -> Result<Proposal> {
        let detail = self.get_note(note_id)?;
        let profile = self.get_model_profile(profile_id)?;
        let credential = self.model_credential(&profile).await?;
        let started = Instant::now();
        let run_id = id("modelrun");
        let run_created = now();
        let result = model_adapter::organize(
            &profile,
            credential,
            self.model_runtime.as_deref(),
            &detail.note.summary.title,
            &detail.note.body,
            "",
        )
        .await;
        let latency_ms = started.elapsed().as_millis() as i64;

        match result {
            Ok(output) => {
                match self.store_proposal(
                    &detail.note,
                    &profile,
                    output,
                    &run_created,
                    &run_id,
                    latency_ms,
                ) {
                    Ok(proposal) => Ok(proposal),
                    Err(error) => {
                        let _ = self.record_model_run(
                            &run_id,
                            &profile,
                            Some(note_id),
                            "organize",
                            "discarded",
                            Some(latency_ms),
                            Some(&error.to_string()),
                            &run_created,
                        );
                        Err(error)
                    }
                }
            }
            Err(error) => {
                let _ = self.record_model_run(
                    &run_id,
                    &profile,
                    Some(note_id),
                    "organize",
                    "failed",
                    Some(latency_ms),
                    Some(&error.to_string()),
                    &run_created,
                );
                Err(error)
            }
        }
    }

    pub async fn chat_with_note(&self, input: &NoteChatInput) -> Result<NoteChatResult> {
        let note_id = input.note_id.trim();
        let profile_id = input.profile_id.trim();
        let question = input.question.trim();
        if note_id.is_empty() {
            return Err(DocketError::Validation("A note is required.".into()));
        }
        if profile_id.is_empty() {
            return Err(DocketError::Validation(
                "Choose a model profile before asking the note.".into(),
            ));
        }
        if question.is_empty() {
            return Err(DocketError::Validation(
                "Enter a question for this note.".into(),
            ));
        }
        if question.chars().count() > 4_000 {
            return Err(DocketError::Validation(
                "The question cannot exceed 4,000 characters.".into(),
            ));
        }

        let detail = self.get_note(note_id)?;
        if detail.note.summary.archived {
            return Err(DocketError::Conflict(
                "Restore this note before chatting with it.".into(),
            ));
        }
        let profile = self.get_model_profile(profile_id)?;
        let credential = self.model_credential(&profile).await?;
        let history = self.recent_note_chat_turns(note_id, 12)?;
        let started = Instant::now();
        let run_id = id("modelrun");
        let run_created = now();
        let result = model_adapter::chat_note(
            &profile,
            credential,
            self.model_runtime.as_deref(),
            &detail.note.summary.title,
            &detail.note.body,
            detail.note.summary.revision,
            &history,
            question,
        )
        .await;
        let resolved = match result {
            Ok(model_adapter::NoteChatOutput::Reply(answer)) => Ok((answer, detail.note.clone())),
            Ok(model_adapter::NoteChatOutput::UpdateCurrentNote { title, body }) => {
                if !question_requests_note_edit(question) {
                    Err(DocketError::Validation(
                        "The model requested an MCP edit, but the latest message did not explicitly ask to change the note."
                            .into(),
                    ))
                } else if detail.note.body.chars().count() > 100_000 {
                    Err(DocketError::Validation(
                        "This note is too long to edit safely through chat because the model did not receive its complete body."
                            .into(),
                    ))
                } else if title.trim() == detail.note.summary.title
                    && body.trim() == detail.note.body.trim()
                {
                    Ok(("No note changes were needed.".into(), detail.note.clone()))
                } else {
                    match mcp_client::update_current_note(
                        self.mcp_auth_token(),
                        note_id,
                        detail.note.summary.revision,
                        &title,
                        &body,
                    )
                    .await
                    {
                        Ok(receipt) => match self.get_note(note_id) {
                            Ok(updated) if updated.note.summary.revision == receipt.revision => Ok((
                                format!(
                                    "Updated this note through Docket MCP. It is now revision {}.",
                                    receipt.revision
                                ),
                                updated.note,
                            )),
                            Ok(_) => Err(DocketError::Conflict(
                                "Docket MCP updated the note, but the refreshed revision did not match its receipt."
                                    .into(),
                            )),
                            Err(error) => Err(error),
                        },
                        Err(error) => Err(error),
                    }
                }
            }
            Err(error) => Err(error),
        };
        let latency_ms = started.elapsed().as_millis() as i64;

        match resolved {
            Ok((answer, source_note)) => match self.store_note_chat_exchange(
                &source_note,
                &profile,
                question,
                &answer,
                &run_id,
                &run_created,
                latency_ms,
            ) {
                Ok((user_message, assistant_message)) => Ok(NoteChatResult {
                    answer,
                    note_id: note_id.into(),
                    note_revision: source_note.summary.revision,
                    profile_id: profile.id,
                    profile_name: profile.name,
                    model: profile.model,
                    user_message,
                    assistant_message,
                }),
                Err(error) => {
                    let _ = self.record_model_run(
                        &run_id,
                        &profile,
                        Some(note_id),
                        "note_chat",
                        "discarded",
                        Some(latency_ms),
                        Some(&error.to_string()),
                        &run_created,
                    );
                    Err(error)
                }
            },
            Err(error) => {
                let _ = self.record_model_run(
                    &run_id,
                    &profile,
                    Some(note_id),
                    "note_chat",
                    "failed",
                    Some(latency_ms),
                    Some(&error.to_string()),
                    &run_created,
                );
                Err(error)
            }
        }
    }

    pub fn list_note_chat_messages(&self, note_id: &str) -> Result<Vec<NoteChatMessage>> {
        self.get_note(note_id)?;
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT id, note_id, role, content, note_revision, profile_id, profile_name, model, created_at
             FROM (
               SELECT sequence, id, note_id, role, content, note_revision, profile_id, profile_name, model, created_at
               FROM note_chat_messages
               WHERE note_id = ?1
               ORDER BY sequence DESC
               LIMIT 200
             )
             ORDER BY sequence",
        )?;
        let messages = statement
            .query_map([note_id], |row| {
                Ok(NoteChatMessage {
                    id: row.get(0)?,
                    note_id: row.get(1)?,
                    role: row.get(2)?,
                    content: row.get(3)?,
                    note_revision: row.get(4)?,
                    profile_id: row.get(5)?,
                    profile_name: row.get(6)?,
                    model: row.get(7)?,
                    created_at: row.get(8)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(messages)
    }

    fn recent_note_chat_turns(&self, note_id: &str, limit: i64) -> Result<Vec<NoteChatTurn>> {
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT role, content
             FROM (
               SELECT sequence, role, content
               FROM note_chat_messages
               WHERE note_id = ?1
               ORDER BY sequence DESC
               LIMIT ?2
             )
             ORDER BY sequence",
        )?;
        let turns = statement
            .query_map(params![note_id, limit], |row| {
                Ok(NoteChatTurn {
                    role: row.get(0)?,
                    content: row.get(1)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(turns)
    }

    #[allow(clippy::too_many_arguments)]
    fn store_note_chat_exchange(
        &self,
        note: &Note,
        profile: &ModelProfile,
        question: &str,
        answer: &str,
        run_id: &str,
        run_created_at: &str,
        latency_ms: i64,
    ) -> Result<(NoteChatMessage, NoteChatMessage)> {
        let user_id = id("notechat");
        let assistant_id = id("notechat");
        let created_at = now();
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current_note: Option<(i64, bool)> = transaction
            .query_row(
                "SELECT revision, archived FROM notes WHERE id = ?1",
                [&note.summary.id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match current_note {
            None => return Err(DocketError::NotFound(format!("note {}", note.summary.id))),
            Some((_, true)) => {
                return Err(DocketError::Conflict(
                    "The note was archived while the answer was being generated.".into(),
                ));
            }
            Some((revision, false)) if revision != note.summary.revision => {
                return Err(DocketError::Conflict(
                    "The note changed while the answer was being generated. Ask again using the new revision."
                        .into(),
                ));
            }
            Some(_) => {}
        }
        let profile_is_active: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM model_profiles WHERE id = ?1 AND deleted_at IS NULL)",
            [&profile.id],
            |row| row.get(0),
        )?;
        if !profile_is_active {
            return Err(DocketError::Conflict(
                "The selected model profile was deleted while the answer was being generated."
                    .into(),
            ));
        }

        for (message_id, role, content) in [
            (&user_id, "user", question),
            (&assistant_id, "assistant", answer),
        ] {
            transaction.execute(
                "INSERT INTO note_chat_messages
                 (id, workspace_id, note_id, role, content, note_revision, profile_id, profile_name, model, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    message_id,
                    note.summary.workspace_id,
                    note.summary.id,
                    role,
                    content,
                    note.summary.revision,
                    profile.id,
                    profile.name,
                    profile.model,
                    created_at
                ],
            )?;
        }
        transaction.execute(
            "INSERT INTO model_runs
             (id, profile_id, note_id, purpose, status, latency_ms, error, profile_snapshot_json, created_at)
             VALUES (?1, ?2, ?3, 'note_chat', 'completed', ?4, NULL, ?5, ?6)",
            params![
                run_id,
                profile.id,
                note.summary.id,
                latency_ms,
                profile_snapshot(profile).to_string(),
                run_created_at
            ],
        )?;
        transaction.commit()?;

        let message = |id: String, role: &str, content: &str| NoteChatMessage {
            id,
            note_id: note.summary.id.clone(),
            role: role.into(),
            content: content.into(),
            note_revision: note.summary.revision,
            profile_id: Some(profile.id.clone()),
            profile_name: profile.name.clone(),
            model: profile.model.clone(),
            created_at: created_at.clone(),
        };
        Ok((
            message(user_id, "user", question),
            message(assistant_id, "assistant", answer),
        ))
    }

    fn store_proposal(
        &self,
        note: &Note,
        profile: &ModelProfile,
        output: OrganizerOutput,
        run_started_at: &str,
        run_id: &str,
        latency_ms: i64,
    ) -> Result<Proposal> {
        let completed_at = now();
        let proposal_id = id("proposal");
        let raw_output = serde_json::to_value(&output)?;
        let profile_snapshot = profile_snapshot(profile).to_string();
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let profile_is_active: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM model_profiles WHERE id = ?1 AND deleted_at IS NULL)",
            [&profile.id],
            |row| row.get(0),
        )?;
        if !profile_is_active {
            return Err(DocketError::Conflict(
                "The selected model profile was deleted while the organizer was running".into(),
            ));
        }
        let current_note: Option<(i64, bool)> = transaction
            .query_row(
                "SELECT revision, archived FROM notes WHERE id = ?1",
                [&note.summary.id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (current_revision, archived) = current_note
            .ok_or_else(|| DocketError::NotFound(format!("note {}", note.summary.id)))?;
        if archived {
            return Err(DocketError::Conflict(
                "Cannot organize an archived note".into(),
            ));
        }
        if current_revision != note.summary.revision {
            return Err(DocketError::Conflict(format!(
                "note changed from revision {} to {current_revision} while the organizer was running",
                note.summary.revision
            )));
        }
        let newer_proposal_exists: bool = transaction.query_row(
            "SELECT EXISTS(
               SELECT 1 FROM proposals
               WHERE note_id = ?1 AND created_at > ?2
             )",
            params![note.summary.id, run_started_at],
            |row| row.get(0),
        )?;
        if newer_proposal_exists {
            return Err(DocketError::Conflict(
                "A newer organizer run already produced a proposal".into(),
            ));
        }
        transaction.execute(
            "UPDATE proposals
             SET status = 'superseded', updated_at = ?2
             WHERE note_id = ?1 AND status = 'pending' AND created_at <= ?3",
            params![note.summary.id, completed_at, run_started_at],
        )?;
        transaction.execute(
            "INSERT INTO proposals (id, workspace_id, note_id, model_profile_id, source_revision, status, summary, raw_output_json, profile_snapshot_json, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'pending', ?6, ?7, ?8, ?9, ?10)",
            params![proposal_id, WORKSPACE_ID, note.summary.id, profile.id, note.summary.revision, output.summary, raw_output.to_string(), profile_snapshot, run_started_at, completed_at],
        )?;
        let mut proposed_item_ids = BTreeMap::<String, String>::new();
        for item in &output.items {
            let proposal_item_id = id("proposalitem");
            proposed_item_ids
                .entry(item.title.trim().to_lowercase())
                .or_insert_with(|| proposal_item_id.clone());
            transaction.execute(
                "INSERT INTO proposal_items (id, proposal_id, kind, title, body, confidence, metadata_json, selected, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8)",
                params![proposal_item_id, proposal_id, item.kind, item.title.trim(), item.body.trim(), item.confidence.clamp(0.0, 1.0), item.metadata.to_string(), completed_at],
            )?;
        }
        for relation in &output.relations {
            let from_item_id = proposed_item_ids.get(&relation.from_title.trim().to_lowercase());
            let to_item_id = proposed_item_ids.get(&relation.to_title.trim().to_lowercase());
            transaction.execute(
                "INSERT INTO proposal_items (id, proposal_id, kind, title, body, confidence, metadata_json, selected, created_at)
                 VALUES (?1, ?2, 'relation', ?3, ?4, 0.7, ?5, 1, ?6)",
                params![
                    id("proposalitem"),
                    proposal_id,
                    format!("{} → {}", relation.from_title, relation.to_title),
                    relation.relation_type,
                    json!({
                        "fromTitle": relation.from_title,
                        "toTitle": relation.to_title,
                        "relationType": relation.relation_type,
                        "fromItemId": from_item_id,
                        "toItemId": to_item_id
                    }).to_string(),
                    completed_at
                ],
            )?;
        }
        transaction.execute(
            "INSERT INTO model_runs (id, profile_id, note_id, purpose, status, latency_ms, error, profile_snapshot_json, created_at)
             VALUES (?1, ?2, ?3, 'organize', 'completed', ?4, NULL, ?5, ?6)",
            params![run_id, profile.id, note.summary.id, latency_ms, profile_snapshot, run_started_at],
        )?;
        transaction.commit()?;
        let connection = self.connection()?;
        query_proposal(&connection, &proposal_id)
    }

    pub fn update_proposal_item(
        &self,
        item_id: &str,
        title: &str,
        body: &str,
        selected: bool,
    ) -> Result<ProposalItem> {
        if title.trim().is_empty() {
            return Err(DocketError::Validation(
                "Proposal item title is required".into(),
            ));
        }
        let connection = self.connection()?;
        let current: Option<(String, String, String)> = connection
            .query_row(
                "SELECT kind, title, body FROM proposal_items WHERE id = ?1",
                [item_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((kind, current_title, current_body)) = current else {
            return Err(DocketError::NotFound(format!("proposal item {item_id}")));
        };
        if kind == "relation" && (title.trim() != current_title || body.trim() != current_body) {
            return Err(DocketError::Validation(
                "Relation endpoints are reviewed as a unit; deselect the relation instead of editing its label".into(),
            ));
        }
        let changed = connection.execute(
            "UPDATE proposal_items
             SET title = ?2, body = ?3, selected = ?4
             WHERE id = ?1
               AND proposal_id IN (SELECT id FROM proposals WHERE status = 'pending')",
            params![item_id, title.trim(), body.trim(), selected],
        )?;
        if changed == 0 {
            let exists: bool = connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM proposal_items WHERE id = ?1)",
                [item_id],
                |row| row.get(0),
            )?;
            return if exists {
                Err(DocketError::Conflict(
                    "Only pending proposal items can be edited".into(),
                ))
            } else {
                Err(DocketError::NotFound(format!("proposal item {item_id}")))
            };
        }
        connection.query_row(
            "SELECT id, proposal_id, kind, title, body, confidence, metadata_json, selected, created_at FROM proposal_items WHERE id = ?1",
            [item_id],
            proposal_item_from_row,
        ).map_err(Into::into)
    }

    pub fn apply_proposal(
        &self,
        proposal_id: &str,
        item_ids: &[String],
        actor_kind: &str,
        actor_id: &str,
    ) -> Result<NoteDetail> {
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let proposal = query_proposal(&transaction, proposal_id)?;
        if proposal.status != "pending" {
            return Err(DocketError::Conflict(format!(
                "proposal {proposal_id} is {}",
                proposal.status
            )));
        }
        let note = transaction
            .query_row(
                "SELECT id, workspace_id, title, body, revision, pinned, archived, source_kind, source_path, source_hash, tags_json, note_kind, entry_date, created_at, updated_at
                 FROM notes WHERE id = ?1",
                [&proposal.note_id],
                note_from_row,
            )
            .optional()?
            .ok_or_else(|| DocketError::NotFound(format!("note {}", proposal.note_id)))?;
        if note.summary.revision != proposal.source_revision {
            return Err(DocketError::Conflict(format!(
                "note changed from revision {} to {}; organize it again before applying",
                proposal.source_revision, note.summary.revision
            )));
        }
        let selected_ids = item_ids.iter().cloned().collect::<BTreeSet<_>>();
        if selected_ids.is_empty() {
            return Err(DocketError::Validation(
                "Select at least one proposal item".into(),
            ));
        }
        if selected_ids
            .iter()
            .any(|item_id| !proposal.items.iter().any(|item| item.id == *item_id))
        {
            return Err(DocketError::Validation(
                "One or more proposal item IDs do not belong to this proposal".into(),
            ));
        }
        let now = now();
        let mut accepted_by_title = BTreeMap::<String, (String, String, String)>::new();
        let mut accepted_by_item_id = BTreeMap::<String, (String, String, String)>::new();
        for item in proposal
            .items
            .iter()
            .filter(|item| selected_ids.contains(&item.id) && item.kind != "relation")
        {
            let knowledge_id = id("knowledge");
            let status = if matches!(item.kind.as_str(), "task" | "open_loop") {
                "open"
            } else {
                "active"
            };
            let task_sort_order = (item.kind == "task")
                .then(|| next_task_sort_order(&transaction))
                .transpose()?;
            let category = (item.kind == "task")
                .then(|| {
                    normalize_task_category(item.metadata.get("category").and_then(Value::as_str))
                })
                .flatten();
            let provenance = format!("proposal:{proposal_id};actor:{actor_kind}/{actor_id}");
            let stored_id: String = transaction.query_row(
                "INSERT INTO knowledge_items
                 (id, workspace_id, note_id, kind, title, body, status, confidence, provenance,
                  source_revision, task_category, task_sort_order, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13)
                 ON CONFLICT DO UPDATE SET
                   body = excluded.body,
                   confidence = excluded.confidence,
                   provenance = excluded.provenance,
                   task_category = excluded.task_category,
                   updated_at = excluded.updated_at
                 RETURNING id",
                params![
                    knowledge_id,
                    WORKSPACE_ID,
                    note.summary.id,
                    item.kind,
                    item.title,
                    item.body,
                    status,
                    item.confidence,
                    provenance,
                    proposal.source_revision,
                    category,
                    task_sort_order,
                    now
                ],
                |row| row.get(0),
            )?;
            accepted_by_title.insert(
                item.title.trim().to_lowercase(),
                ("knowledge".into(), stored_id.clone(), item.title.clone()),
            );
            accepted_by_item_id.insert(
                item.id.clone(),
                ("knowledge".into(), stored_id.clone(), item.title.clone()),
            );
            index_object(
                &transaction,
                "knowledge",
                &stored_id,
                &note.summary.id,
                &item.title,
                &item.body,
            )?;
        }
        for item in proposal
            .items
            .iter()
            .filter(|item| selected_ids.contains(&item.id) && item.kind == "relation")
        {
            insert_proposed_relation(
                &transaction,
                &note,
                item,
                &accepted_by_title,
                &accepted_by_item_id,
                proposal_id,
                actor_kind,
                actor_id,
                &now,
            )?;
        }
        let changed = transaction.execute(
            "UPDATE proposals SET status = 'applied', updated_at = ?2 WHERE id = ?1 AND status = 'pending'",
            params![proposal_id, now],
        )?;
        if changed != 1 {
            return Err(DocketError::Conflict(format!(
                "proposal {proposal_id} is no longer pending"
            )));
        }
        touch_workspace(&transaction, &now)?;
        transaction.commit()?;
        self.get_note(&proposal.note_id)
    }

    pub fn reject_proposal(&self, proposal_id: &str) -> Result<()> {
        let connection = self.connection()?;
        let changed = connection.execute(
            "UPDATE proposals SET status = 'rejected', updated_at = ?2 WHERE id = ?1 AND status = 'pending'",
            params![proposal_id, now()],
        )?;
        if changed == 0 {
            return Err(DocketError::NotFound(format!(
                "pending proposal {proposal_id}"
            )));
        }
        Ok(())
    }

    pub fn list_model_profiles(&self) -> Result<Vec<ModelProfile>> {
        let connection = self.connection()?;
        self.query_model_profiles(&connection)
    }

    fn query_model_profiles(&self, connection: &Connection) -> Result<Vec<ModelProfile>> {
        let chatgpt_connection: Option<(bool, Option<String>, Option<String>)> = connection
            .query_row(
                "SELECT state = 'connected', account_id, account_label
                 FROM auth_connections WHERE id = ?1",
                [OPENAI_CHATGPT_CONNECTION_ID],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let chatgpt_connected = chatgpt_connection
            .as_ref()
            .is_some_and(|connection| connection.0);
        let chatgpt_account_id = chatgpt_connection
            .as_ref()
            .and_then(|connection| connection.1.clone());
        let chatgpt_account_label = chatgpt_connection.and_then(|connection| connection.2);
        let mut statement = connection.prepare(
            "SELECT id, name, provider_kind, base_url, model, effort, api_key_env, credential_kind, temperature, max_tokens, json_mode, is_default, system_prompt, custom_headers_json,
                    vision_verified_fingerprint, vision_verified_at, vision_verification_message,
                    created_at, updated_at
             FROM model_profiles WHERE deleted_at IS NULL ORDER BY is_default DESC, name COLLATE NOCASE",
        )?;
        let mut profiles = statement
            .query_map([], |row| {
                self.model_profile_from_row(
                    row,
                    chatgpt_account_id.as_deref(),
                    chatgpt_account_label.as_deref(),
                )
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        for profile in &mut profiles {
            profile.has_secret = self.has_model_secret(profile, chatgpt_connected);
        }
        Ok(profiles)
    }

    pub fn get_model_profile(&self, profile_id: &str) -> Result<ModelProfile> {
        self.list_model_profiles()?
            .into_iter()
            .find(|profile| profile.id == profile_id)
            .ok_or_else(|| DocketError::NotFound(format!("model profile {profile_id}")))
    }

    pub fn save_model_profile(&self, input: &ModelProfileInput) -> Result<ModelProfile> {
        if input.id.as_deref() == Some(LOCAL_PROFILE_ID) || input.provider_kind == "local_rules" {
            return Err(DocketError::Validation(
                "The built-in local organizer is managed by Docket and cannot be overwritten"
                    .into(),
            ));
        }
        validate_model_profile(input)?;
        let profile_id = input.id.clone().unwrap_or_else(|| id("profile"));
        let existing = match self.get_model_profile(&profile_id) {
            Ok(profile) => Some(profile),
            Err(DocketError::NotFound(_)) => None,
            Err(error) => return Err(error),
        };
        let created_at = existing
            .as_ref()
            .map(|profile| profile.created_at.clone())
            .unwrap_or_else(now);
        let updated_at = now();
        let base_url = if input.provider_kind == openai_chatgpt::PROVIDER_KIND {
            openai_chatgpt::BASE_URL
        } else if input.provider_kind == CLAUDE_CODE_PROVIDER_KIND {
            ""
        } else {
            input.base_url.trim().trim_end_matches('/')
        };
        let effort = input.effort.trim().to_ascii_lowercase();
        let api_key_env = input
            .api_key_env
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let new_secret = input
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|secret| !secret.is_empty());
        if new_secret.is_some() && api_key_env.is_some() {
            return Err(DocketError::Validation(
                "Choose either a stored API key or an environment-variable binding, not both"
                    .into(),
            ));
        }
        if new_secret.is_some() && input.clear_api_key {
            return Err(DocketError::Validation(
                "A profile cannot replace and clear its stored API key in the same save".into(),
            ));
        }
        let scope_changed = existing.as_ref().is_some_and(|profile| {
            credential_scope(&profile.provider_kind, &profile.base_url)
                != credential_scope(&input.provider_kind, base_url)
        });
        let existing_uses_keyring = existing.as_ref().is_some_and(|profile| {
            matches!(
                profile.credential_kind.as_str(),
                "keyring" | "legacy_keyring"
            )
        });
        if existing_uses_keyring
            && new_secret.is_none()
            && !input.clear_api_key
            && (scope_changed || api_key_env.is_some())
        {
            return Err(DocketError::Validation(
                "The provider or credential binding changed. Re-enter the API key or choose Clear stored key so an old credential cannot follow the profile".into(),
            ));
        }
        let credential_kind = if input.provider_kind == openai_chatgpt::PROVIDER_KIND {
            "oauth"
        } else if input.provider_kind == CLAUDE_CODE_PROVIDER_KIND {
            "external"
        } else if new_secret.is_some() {
            "keyring"
        } else if api_key_env.is_some() {
            "env"
        } else if input.clear_api_key {
            "none"
        } else {
            existing
                .as_ref()
                .map(|profile| profile.credential_kind.as_str())
                .filter(|kind| matches!(*kind, "keyring" | "legacy_keyring"))
                .unwrap_or("none")
        };
        let clear_vision_verification = new_secret.is_some()
            || input.clear_api_key
            || existing.as_ref().is_some_and(|profile| {
                profile.provider_kind != input.provider_kind
                    || profile.base_url != base_url
                    || profile.model != input.model.trim()
                    || profile.credential_kind != credential_kind
                    || profile.api_key_env.as_deref() != api_key_env
            });
        let old_keyring_account = existing.as_ref().and_then(keyring_account_for_profile);
        let new_keyring_account =
            new_secret.map(|_| scoped_keyring_account(&profile_id, &input.provider_kind, base_url));
        let previous_new_account_secret = if let Some(account) = new_keyring_account.as_deref() {
            get_keyring_secret(account)?
        } else {
            None
        };
        if let (Some(secret), Some(account)) = (new_secret, new_keyring_account.as_deref()) {
            set_keyring_secret(account, secret)?;
        }
        let custom_headers = normalized_headers(&input.custom_headers)?;
        let clear_vision_verification = clear_vision_verification
            || existing
                .as_ref()
                .is_some_and(|profile| profile.custom_headers != custom_headers);
        let database_result = (|| -> Result<()> {
            let mut connection = self.connection()?;
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if input.is_default {
                transaction.execute(
                    "UPDATE model_profiles SET is_default = 0 WHERE deleted_at IS NULL",
                    [],
                )?;
            } else if existing.as_ref().is_some_and(|profile| profile.is_default) {
                transaction.execute(
                    "UPDATE model_profiles SET is_default = 1 WHERE id = ?1",
                    [LOCAL_PROFILE_ID],
                )?;
            }
            transaction.execute(
                "INSERT INTO model_profiles
                 (id, name, provider_kind, base_url, model, effort, api_key_env, credential_kind, temperature, max_tokens, json_mode, is_default, system_prompt, custom_headers_json, deleted_at, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, NULL, ?15, ?16)
                 ON CONFLICT(id) DO UPDATE SET
                   name = excluded.name, provider_kind = excluded.provider_kind, base_url = excluded.base_url,
                   model = excluded.model, effort = excluded.effort, api_key_env = excluded.api_key_env, credential_kind = excluded.credential_kind, temperature = excluded.temperature,
                   max_tokens = excluded.max_tokens, json_mode = excluded.json_mode, is_default = excluded.is_default,
                   system_prompt = excluded.system_prompt, custom_headers_json = excluded.custom_headers_json,
                   vision_verified_fingerprint = CASE
                     WHEN model_profiles.provider_kind = excluded.provider_kind
                      AND model_profiles.base_url = excluded.base_url
                      AND model_profiles.model = excluded.model
                     THEN model_profiles.vision_verified_fingerprint ELSE NULL END,
                   vision_verified_at = CASE
                     WHEN model_profiles.provider_kind = excluded.provider_kind
                      AND model_profiles.base_url = excluded.base_url
                      AND model_profiles.model = excluded.model
                     THEN model_profiles.vision_verified_at ELSE NULL END,
                   vision_verification_message = CASE
                     WHEN model_profiles.provider_kind = excluded.provider_kind
                      AND model_profiles.base_url = excluded.base_url
                      AND model_profiles.model = excluded.model
                     THEN model_profiles.vision_verification_message ELSE NULL END,
                   deleted_at = NULL, updated_at = excluded.updated_at",
                params![
                    profile_id,
                    input.name.trim(),
                    input.provider_kind,
                    base_url,
                    input.model.trim(),
                    effort,
                    api_key_env,
                    credential_kind,
                    input.temperature.clamp(0.0, 2.0),
                    input.max_tokens.clamp(64, 128_000),
                    input.json_mode,
                    input.is_default,
                    input.system_prompt.as_deref().map(str::trim).filter(|value| !value.is_empty()),
                    custom_headers.to_string(),
                    created_at,
                    updated_at
                ],
            )?;
            transaction.execute(
                "UPDATE model_profiles SET is_default = 1
                 WHERE id = ?1 AND NOT EXISTS(
                   SELECT 1 FROM model_profiles WHERE is_default = 1 AND deleted_at IS NULL
                 )",
                [LOCAL_PROFILE_ID],
            )?;
            if clear_vision_verification {
                transaction.execute(
                    "UPDATE model_profiles
                     SET vision_verified_fingerprint = NULL,
                         vision_verified_at = NULL,
                         vision_verification_message = NULL
                     WHERE id = ?1",
                    [&profile_id],
                )?;
            }
            transaction.commit()?;
            Ok(())
        })();
        if let Err(error) = database_result {
            if let Some(account) = new_keyring_account.as_deref() {
                match previous_new_account_secret.as_deref() {
                    Some(secret) => {
                        let _ = set_keyring_secret(account, secret);
                    }
                    None => {
                        let _ = delete_keyring_secret(account);
                    }
                }
            }
            return Err(error);
        }
        let retained_keyring_account = match credential_kind {
            "keyring" => new_keyring_account
                .clone()
                .or_else(|| old_keyring_account.clone()),
            "legacy_keyring" => old_keyring_account.clone(),
            _ => None,
        };
        if let Some(old_account) = old_keyring_account
            && retained_keyring_account.as_deref() != Some(old_account.as_str())
        {
            let _ = delete_keyring_secret(&old_account);
        }
        self.get_model_profile(&profile_id)
    }

    pub fn delete_model_profile(&self, profile_id: &str) -> Result<()> {
        if profile_id == LOCAL_PROFILE_ID {
            return Err(DocketError::Validation(
                "The built-in local organizer cannot be deleted.".into(),
            ));
        }
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let profile_state: (bool, String, String, String) = transaction
            .query_row(
                "SELECT is_default, credential_kind, provider_kind, base_url
                 FROM model_profiles WHERE id = ?1 AND deleted_at IS NULL",
                [profile_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?
            .ok_or_else(|| DocketError::NotFound(format!("model profile {profile_id}")))?;
        transaction.execute(
            "UPDATE model_profiles SET deleted_at = ?2, is_default = 0 WHERE id = ?1",
            params![profile_id, now()],
        )?;
        if profile_state.0 {
            transaction.execute(
                "UPDATE model_profiles SET is_default = 1 WHERE id = ?1",
                [LOCAL_PROFILE_ID],
            )?;
        }
        transaction.commit()?;
        if let Some(account) = keyring_account(
            profile_id,
            &profile_state.1,
            &profile_state.2,
            &profile_state.3,
        ) {
            let _ = delete_keyring_secret(&account);
        }
        Ok(())
    }

    pub async fn test_model_profile(&self, profile_id: &str) -> Result<ModelTestResult> {
        let profile = self.get_model_profile(profile_id)?;
        let credential = self.model_credential(&profile).await?;
        model_adapter::test_profile(&profile, credential, self.model_runtime.as_deref()).await
    }

    pub async fn invoke_model(
        &self,
        input: &ModelInvocationInput,
    ) -> Result<ModelInvocationResult> {
        let profile_id = input.profile_id.trim();
        let purpose = input.purpose.trim();
        let prompt = input.prompt.trim();
        let system_instructions = input.system_instructions.trim();
        let source_object_id = input
            .source_object_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);

        if profile_id.is_empty() {
            return Err(DocketError::Validation(
                "A model profile is required for model invocation.".into(),
            ));
        }
        if purpose.is_empty() {
            return Err(DocketError::Validation(
                "A purpose is required for model invocation.".into(),
            ));
        }
        if purpose.chars().count() > 120 {
            return Err(DocketError::Validation(
                "Model invocation purpose is limited to 120 characters.".into(),
            ));
        }
        if source_object_id
            .as_ref()
            .is_some_and(|value| value.chars().count() > 512)
        {
            return Err(DocketError::Validation(
                "Model invocation source object ID is limited to 512 characters.".into(),
            ));
        }
        if prompt.is_empty() {
            return Err(DocketError::Validation(
                "A prompt is required for model invocation.".into(),
            ));
        }
        if system_instructions.is_empty() {
            return Err(DocketError::Validation(
                "System instructions are required for model invocation.".into(),
            ));
        }

        let profile = self.get_model_profile(profile_id)?;
        if profile.provider_kind == "local_rules" {
            return Err(DocketError::Validation(
                "The built-in local rules profile cannot handle a generic model invocation.".into(),
            ));
        }
        let credential = self.model_credential(&profile).await?;
        let run_id = id("modelrun");
        let run_created_at = now();
        let started = Instant::now();
        let invocation = model_adapter::request_text(
            &profile,
            credential,
            self.model_runtime.as_deref(),
            prompt,
            system_instructions,
            input.response_schema.clone(),
        )
        .await;
        let latency_ms = started.elapsed().as_millis() as i64;

        match invocation {
            Ok(raw_text) => {
                self.record_generic_model_run(
                    &run_id,
                    &profile,
                    source_object_id.as_deref(),
                    purpose,
                    "completed",
                    Some(latency_ms),
                    None,
                    &run_created_at,
                )?;
                Ok(ModelInvocationResult {
                    raw_text,
                    profile_id: profile.id.clone(),
                    profile_name: profile.name.clone(),
                    provider_kind: profile.provider_kind.clone(),
                    model: profile.model.clone(),
                    model_run_id: run_id,
                    profile_snapshot: profile_snapshot(&profile),
                    purpose: purpose.to_owned(),
                    source_object_id,
                    latency_ms,
                    generated_at: now(),
                })
            }
            Err(error) => {
                let _ = self.record_generic_model_run(
                    &run_id,
                    &profile,
                    source_object_id.as_deref(),
                    purpose,
                    "failed",
                    Some(latency_ms),
                    Some(&error.to_string()),
                    &run_created_at,
                );
                Err(error)
            }
        }
    }

    pub fn openai_chatgpt_status(&self) -> Result<OpenAiChatGptStatus> {
        let connection = self.connection()?;
        connection
            .query_row(
                "SELECT state, account_label, expires_at
                 FROM auth_connections WHERE id = ?1",
                [OPENAI_CHATGPT_CONNECTION_ID],
                |row| {
                    Ok(OpenAiChatGptStatus {
                        state: row.get(0)?,
                        account_label: row.get(1)?,
                        expires_at: row.get(2)?,
                    })
                },
            )
            .optional()
            .map(|status| status.unwrap_or_else(disconnected_chatgpt_status))
            .map_err(DocketError::from)
    }

    pub async fn connect_openai_chatgpt(&self) -> Result<OpenAiChatGptStatus> {
        let bundle = openai_chatgpt::browser_login().await?;
        let _credential_lock = self.openai_chatgpt_lock().await?;
        set_keyring_secret(OPENAI_CHATGPT_KEYRING_ACCOUNT, &bundle.encode()?)?;
        let status = chatgpt_status(&bundle);
        if let Err(error) = self.store_openai_chatgpt_status(&status, bundle.account_id.as_deref())
        {
            let _ = delete_keyring_secret(OPENAI_CHATGPT_KEYRING_ACCOUNT);
            return Err(error);
        }
        Ok(status)
    }

    pub async fn disconnect_openai_chatgpt(&self) -> Result<OpenAiChatGptStatus> {
        let _credential_lock = self.openai_chatgpt_lock().await?;
        delete_keyring_secret(OPENAI_CHATGPT_KEYRING_ACCOUNT)?;
        let status = disconnected_chatgpt_status();
        self.store_openai_chatgpt_status(&status, None)?;
        Ok(status)
    }

    pub fn graph(&self) -> Result<GraphData> {
        let mut connection = self.connection()?;
        let transaction = connection.transaction()?;
        let managed_note_ids = {
            let mut statement = transaction.prepare(
                "SELECT id FROM notes
                 WHERE source_kind = 'system' AND source_path IN (?1, ?2)",
            )?;
            statement
                .query_map(params![INBOX_SOURCE_PATH, TASKS_SOURCE_PATH], |row| {
                    row.get::<_, String>(0)
                })?
                .collect::<std::result::Result<BTreeSet<_>, _>>()?
        };
        let notes = query_notes(&transaction, false)?;
        let knowledge = query_knowledge_items(&transaction, None, None)?;
        let hidden_knowledge_ids = knowledge
            .iter()
            .filter(|item| item.status == "dismissed")
            .map(|item| item.id.clone())
            .collect::<BTreeSet<_>>();
        let relations = query_relations(&transaction)?;
        let mut graph = GraphData::default();
        for note in notes
            .into_iter()
            .filter(|note| !managed_note_ids.contains(&note.id))
        {
            graph.nodes.push(GraphNode {
                id: note.id,
                kind: "note".into(),
                label: note.title,
                status: None,
            });
        }
        for item in knowledge
            .into_iter()
            .filter(|item| !hidden_knowledge_ids.contains(&item.id))
        {
            graph.nodes.push(GraphNode {
                id: item.id,
                kind: item.kind,
                label: item.title,
                status: Some(item.status),
            });
        }
        let mut statement = transaction.prepare(
            "SELECT l.id, l.from_note_id, l.to_note_id, l.target_title, l.relation_type
             FROM note_links l JOIN notes n ON n.id = l.from_note_id
             WHERE n.archived = 0
               AND NOT (
                 n.source_kind = 'system' AND n.source_path IN (?1, ?2)
               )",
        )?;
        let links = statement.query_map(params![INBOX_SOURCE_PATH, TASKS_SOURCE_PATH], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?;
        for link in links {
            let (id, from, to, target_title, label) = link?;
            if let Some(to) = to {
                if managed_note_ids.contains(&to) {
                    continue;
                }
                graph.edges.push(GraphEdge {
                    id,
                    from,
                    to,
                    label,
                });
            } else {
                let target_id = format!("unresolved:{target_title}");
                graph.nodes.push(GraphNode {
                    id: target_id.clone(),
                    kind: "unresolved".into(),
                    label: target_title,
                    status: None,
                });
                graph.edges.push(GraphEdge {
                    id,
                    from,
                    to: target_id,
                    label,
                });
            }
        }
        for relation in relations {
            if let Some(to) = relation.to_id {
                if managed_note_ids.contains(&relation.from_id) || managed_note_ids.contains(&to) {
                    continue;
                }
                let dismissed_endpoint = (relation.from_kind == "knowledge"
                    && hidden_knowledge_ids.contains(&relation.from_id))
                    || (relation.to_kind == "knowledge" && hidden_knowledge_ids.contains(&to));
                if dismissed_endpoint {
                    continue;
                }
                if !graph.nodes.iter().any(|node| node.id == relation.from_id) {
                    graph.nodes.push(GraphNode {
                        id: relation.from_id.clone(),
                        kind: relation.from_kind.clone(),
                        label: relation.from_title.clone(),
                        status: None,
                    });
                }
                if !graph.nodes.iter().any(|node| node.id == to) {
                    graph.nodes.push(GraphNode {
                        id: to.clone(),
                        kind: relation.to_kind.clone(),
                        label: relation.to_title.clone(),
                        status: None,
                    });
                }
                graph.edges.push(GraphEdge {
                    id: relation.id,
                    from: relation.from_id,
                    to,
                    label: relation.relation_type,
                });
            }
        }
        dedupe_graph(&mut graph);
        drop(statement);
        transaction.commit()?;
        Ok(graph)
    }

    pub fn insights(&self) -> Result<Insights> {
        let items = self.list_knowledge_items(None, None)?;
        Ok(insights_from_items(&items))
    }

    pub fn import_markdown(
        &self,
        paths: &[PathBuf],
        actor_kind: &str,
        actor_id: &str,
    ) -> Result<ImportResult> {
        let mut result = ImportResult {
            imported: 0,
            skipped: 0,
            note_ids: Vec::new(),
        };
        for path in paths {
            if path
                .extension()
                .and_then(|value| value.to_str())
                .is_none_or(|extension| {
                    !extension.eq_ignore_ascii_case("md")
                        && !extension.eq_ignore_ascii_case("markdown")
                })
            {
                result.skipped += 1;
                continue;
            }
            let source_body = fs::read_to_string(path)?;
            let source_hash = hash_text(&source_body);
            let connection = self.connection()?;
            let exists: bool = connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM notes WHERE workspace_id = ?1 AND source_hash = ?2)",
                params![WORKSPACE_ID, source_hash],
                |row| row.get(0),
            )?;
            drop(connection);
            if exists {
                result.skipped += 1;
                continue;
            }
            let title = markdown_title(&source_body).unwrap_or_else(|| {
                path.file_stem()
                    .and_then(|value| value.to_str())
                    .unwrap_or("Imported note")
                    .replace(['-', '_'], " ")
            });
            let body = screenshots::import_relative_assets(self, path, &source_body)?;
            let note = self.create_note_with_source(
                &title,
                &body,
                actor_kind,
                actor_id,
                &format!("import:{}", path.display()),
                "markdown_import",
                Some(&path.display().to_string()),
                Some(&source_hash),
            )?;
            result.note_ids.push(note.note.summary.id);
            result.imported += 1;
        }
        Ok(result)
    }

    pub fn export_workspace(&self, directory: &Path) -> Result<ExportResult> {
        fs::create_dir_all(directory)?;
        let mut connection = self.connection()?;
        let transaction = connection.transaction()?;
        let notes = query_notes(&transaction, true)?;
        let mut note_snapshots = Vec::with_capacity(notes.len());
        let mut knowledge_items = Vec::new();
        for summary in notes {
            let body: String = transaction.query_row(
                "SELECT body FROM notes WHERE id = ?1",
                [&summary.id],
                |row| row.get(0),
            )?;
            knowledge_items.extend(query_knowledge_for_note(&transaction, &summary.id)?);
            note_snapshots.push((summary, body));
        }
        let workspace = query_workspace(&transaction, &self.data_dir)?;
        let mut relation_statement = transaction.prepare(
            "SELECT id, workspace_id, from_kind, from_id, from_title, to_kind, to_id, to_title, relation_type, provenance, created_at
             FROM relations ORDER BY created_at DESC",
        )?;
        let relations = relation_statement
            .query_map([], relation_from_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(relation_statement);
        transaction.commit()?;

        let export_id = Uuid::new_v4().simple().to_string();
        let export_directory = directory.join(format!(
            "docket-export-{}-{}",
            Utc::now().format("%Y%m%d-%H%M%S"),
            export_id.chars().take(8).collect::<String>()
        ));
        let temporary_directory = directory.join(format!(".docket-export-{export_id}.tmp"));
        secure_private_directory(&temporary_directory)?;
        let export_bodies = note_snapshots
            .iter()
            .map(|(_, body)| body.clone())
            .collect::<Vec<_>>();
        let screenshots::ExportScreenshotBundle {
            rewritten_bodies,
            source_assets,
            screenshot_analyses,
        } = screenshots::export_screenshot_bundle(self, &temporary_directory, &export_bodies)?;
        for ((summary, _), body) in note_snapshots.iter().zip(&rewritten_bodies) {
            let filename = format!(
                "{}--{}.md",
                slug(&summary.title),
                summary
                    .id
                    .trim_start_matches("note_")
                    .chars()
                    .take(8)
                    .collect::<String>()
            );
            let content = format!(
                "---\ndocketId: {}\nrevision: {}\narchived: {}\nupdatedAt: {}\nsourceKind: {}\n---\n\n# {}\n\n{}\n",
                summary.id,
                summary.revision,
                summary.archived,
                summary.updated_at,
                summary.source_kind,
                summary.title,
                body
            );
            write_new_file(&temporary_directory.join(filename), content.as_bytes())?;
        }
        let manifest = json!({
            "format": "docket-v0",
            "exportedAt": now(),
            "workspace": {
                "id": workspace.id,
                "name": workspace.name,
                "createdAt": workspace.created_at,
                "updatedAt": workspace.updated_at
            },
            "knowledgeItems": knowledge_items,
            "relations": relations,
            "sourceAssets": source_assets,
            "screenshotAnalyses": screenshot_analyses,
        });
        let manifest = serde_json::to_string_pretty(&manifest)?;
        write_new_file(
            &temporary_directory.join("docket-export.json"),
            manifest.as_bytes(),
        )?;
        fs::rename(&temporary_directory, &export_directory)?;
        Ok(ExportResult {
            exported: note_snapshots.len(),
            directory: export_directory.display().to_string(),
        })
    }

    pub fn mcp_info(&self) -> McpInfo {
        let command_path = std::env::current_exe().ok();
        self.mcp_info_for_command(command_path.as_deref(), false)
    }

    pub fn mcp_setup_info(&self, command_path: &Path) -> McpInfo {
        self.mcp_info_for_command(Some(command_path), true)
    }

    fn mcp_info_for_command(
        &self,
        command_path: Option<&Path>,
        include_configuration: bool,
    ) -> McpInfo {
        let config_path = BaseDirs::new().map(|dirs| dirs.home_dir().join(".codex/config.toml"));
        let configuration_state = match (config_path, command_path) {
            (_, None) => "unavailable".into(),
            (None, Some(_)) => "missing".into(),
            (Some(path), Some(command_path)) => match fs::read_to_string(path) {
                Ok(content) => {
                    docket_mcp_configuration_state(&content, command_path, &self.data_dir)
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => "missing".into(),
                Err(_) => "unreadable".into(),
            },
        };
        let configured = configuration_state == "configured";
        let data_display = self.data_dir.display().to_string();
        let config_snippet = command_path
            .filter(|_| include_configuration)
            .map(|command_path| docket_mcp_config_snippet(command_path, &self.data_dir))
            .unwrap_or_default();
        McpInfo {
            endpoint_url: MCP_ENDPOINT_URL.into(),
            data_path: data_display,
            install_command: String::new(),
            config_snippet,
            configured,
            configuration_state,
            running: false,
            runtime_error: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn record_model_run(
        &self,
        id: &str,
        profile: &ModelProfile,
        note_id: Option<&str>,
        purpose: &str,
        status: &str,
        latency_ms: Option<i64>,
        error: Option<&str>,
        created_at: &str,
    ) -> Result<()> {
        let connection = self.connection()?;
        let snapshot = profile_snapshot(profile).to_string();
        connection.execute(
            "INSERT INTO model_runs (id, profile_id, note_id, purpose, status, latency_ms, error, profile_snapshot_json, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![id, profile.id, note_id, purpose, status, latency_ms, error, snapshot, created_at],
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn record_generic_model_run(
        &self,
        id: &str,
        profile: &ModelProfile,
        source_object_id: Option<&str>,
        purpose: &str,
        status: &str,
        latency_ms: Option<i64>,
        error: Option<&str>,
        created_at: &str,
    ) -> Result<()> {
        let connection = self.connection()?;
        let snapshot = profile_snapshot(profile).to_string();
        connection.execute(
            "INSERT INTO model_runs (id, profile_id, source_object_id, purpose, status, latency_ms, error, profile_snapshot_json, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![id, profile.id, source_object_id, purpose, status, latency_ms, error, snapshot, created_at],
        )?;
        Ok(())
    }

    fn model_profile_from_row(
        &self,
        row: &rusqlite::Row<'_>,
        chatgpt_account_id: Option<&str>,
        chatgpt_account_label: Option<&str>,
    ) -> rusqlite::Result<ModelProfile> {
        let headers: String = row.get(13)?;
        let custom_headers = serde_json::from_str(&headers).unwrap_or_else(|_| json!({}));
        let profile_id: String = row.get(0)?;
        let provider_kind: String = row.get(2)?;
        let base_url: String = row.get(3)?;
        let model: String = row.get(4)?;
        let api_key_env: Option<String> = row.get(6)?;
        let credential_kind: String = row.get(7)?;
        let vision_verified_fingerprint: Option<String> = row.get(14)?;
        let vision_verified_at: Option<String> = row.get(15)?;
        let vision_message: Option<String> = row.get(16)?;
        let profile_updated_at: String = row.get(18)?;
        let vision = screenshots::vision_capability(
            &profile_id,
            &provider_kind,
            &base_url,
            &model,
            &credential_kind,
            api_key_env.as_deref(),
            &custom_headers,
            &profile_updated_at,
            vision_verified_fingerprint.as_deref(),
            vision_verified_at,
            vision_message,
            (provider_kind == openai_chatgpt::PROVIDER_KIND)
                .then(|| chatgpt_account_id.map(str::to_owned))
                .flatten(),
            (provider_kind == openai_chatgpt::PROVIDER_KIND)
                .then(|| chatgpt_account_label.map(str::to_owned))
                .flatten(),
        );
        Ok(ModelProfile {
            id: profile_id,
            name: row.get(1)?,
            provider_kind,
            base_url,
            model,
            effort: row.get(5)?,
            api_key_env,
            credential_kind,
            temperature: row.get(8)?,
            max_tokens: row.get(9)?,
            json_mode: row.get(10)?,
            is_default: row.get(11)?,
            system_prompt: row.get(12)?,
            custom_headers,
            has_secret: false,
            vision,
            created_at: row.get(17)?,
            updated_at: profile_updated_at,
        })
    }

    async fn model_credential(
        &self,
        profile: &ModelProfile,
    ) -> Result<model_adapter::ModelCredential> {
        if profile.provider_kind == CLAUDE_CODE_PROVIDER_KIND {
            if profile.credential_kind != "external" {
                return Err(DocketError::Validation(
                    "This Claude Code profile is not bound to the host model runtime.".into(),
                ));
            }
            let runtime = self.model_runtime.as_deref().ok_or_else(|| {
                DocketError::Secret(
                    "Claude Code is unavailable because no host model runtime is configured."
                        .into(),
                )
            })?;
            if !runtime.is_ready(CLAUDE_CODE_PROVIDER_KIND) {
                return Err(DocketError::Secret(
                    "Claude Code is not ready. Connect and verify it in Models.".into(),
                ));
            }
            return Ok(model_adapter::ModelCredential::ExternalRuntime);
        }
        if profile.provider_kind == openai_chatgpt::PROVIDER_KIND {
            if profile.credential_kind != "oauth" {
                return Err(DocketError::Validation(
                    "This ChatGPT profile is not bound to an OAuth credential.".into(),
                ));
            }
            let access = self.openai_chatgpt_access().await?;
            return Ok(model_adapter::ModelCredential::ChatGptOAuth {
                access_token: access.access_token,
                account_id: access.account_id,
            });
        }
        Ok(match self.model_api_key(profile)? {
            Some(secret) => model_adapter::ModelCredential::ApiKey(secret),
            None => model_adapter::ModelCredential::None,
        })
    }

    fn model_api_key(&self, profile: &ModelProfile) -> Result<Option<String>> {
        if profile.provider_kind == "local_rules" {
            return Ok(None);
        }
        match profile.credential_kind.as_str() {
            "none" => Ok(None),
            "env" => {
                let name = profile.api_key_env.as_deref().ok_or_else(|| {
                    DocketError::Validation(
                        "This profile is marked as environment-authenticated but has no environment variable name".into(),
                    )
                })?;
                let secret = std::env::var(name).map_err(|_| {
                    DocketError::Secret(format!(
                        "Environment variable {name} is configured for this profile but is not set"
                    ))
                })?;
                if secret.trim().is_empty() {
                    return Err(DocketError::Secret(format!(
                        "Environment variable {name} is configured for this profile but is empty"
                    )));
                }
                Ok(Some(secret))
            }
            "keyring" | "legacy_keyring" => {
                let account = keyring_account_for_profile(profile).ok_or_else(|| {
                    DocketError::Validation(
                        "This profile has an invalid keyring credential scope".into(),
                    )
                })?;
                get_keyring_secret(&account)
            }
            "oauth" => Err(DocketError::Validation(
                "OAuth credentials are only valid for the isolated ChatGPT provider.".into(),
            )),
            kind => Err(DocketError::Validation(format!(
                "Unsupported credential kind: {kind}"
            ))),
        }
    }

    async fn openai_chatgpt_access(&self) -> Result<openai_chatgpt::AccessCredential> {
        let _credential_lock = self.openai_chatgpt_lock().await?;
        let encoded = match get_keyring_secret(OPENAI_CHATGPT_KEYRING_ACCOUNT)? {
            Some(encoded) => encoded,
            None => {
                let _ = self.store_openai_chatgpt_status(&disconnected_chatgpt_status(), None);
                return Err(DocketError::Secret(
                    "ChatGPT is not connected. Connect your ChatGPT account in Models.".into(),
                ));
            }
        };
        let mut bundle = match openai_chatgpt::TokenBundle::decode(&encoded) {
            Ok(bundle) => bundle,
            Err(error) => {
                let _ = self.store_openai_chatgpt_status(&expired_chatgpt_status(), None);
                return Err(error);
            }
        };
        if bundle.needs_refresh(Utc::now().timestamp_millis()) {
            bundle = openai_chatgpt::refresh(&bundle).await.map_err(|error| {
                let _ = self.store_openai_chatgpt_status(&expired_chatgpt_status(), None);
                DocketError::Secret(format!(
                    "ChatGPT session refresh failed. Reconnect in Models: {error}"
                ))
            })?;
            set_keyring_secret(OPENAI_CHATGPT_KEYRING_ACCOUNT, &bundle.encode()?)?;
        }
        self.store_openai_chatgpt_status(&chatgpt_status(&bundle), bundle.account_id.as_deref())?;
        Ok(bundle.access())
    }

    async fn openai_chatgpt_lock(&self) -> Result<std::fs::File> {
        let path = openai_chatgpt_global_lock_path()?;
        tokio::task::spawn_blocking(move || -> Result<std::fs::File> {
            let file = open_or_create_private_read_write_file(&path)?;
            file.lock_exclusive()?;
            Ok(file)
        })
        .await
        .map_err(|error| {
            DocketError::Io(std::io::Error::other(format!(
                "ChatGPT credential lock task failed: {error}"
            )))
        })?
    }

    fn store_openai_chatgpt_status(
        &self,
        status: &OpenAiChatGptStatus,
        account_id: Option<&str>,
    ) -> Result<()> {
        let connection = self.connection()?;
        connection.execute(
            "INSERT INTO auth_connections (id, state, account_id, account_label, expires_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET
               state = excluded.state,
               account_id = excluded.account_id,
               account_label = excluded.account_label,
               expires_at = excluded.expires_at,
               updated_at = excluded.updated_at",
            params![
                OPENAI_CHATGPT_CONNECTION_ID,
                status.state,
                account_id,
                status.account_label,
                status.expires_at,
                now()
            ],
        )?;
        Ok(())
    }

    fn has_model_secret(&self, profile: &ModelProfile, chatgpt_connected: bool) -> bool {
        if profile.provider_kind == "local_rules" {
            return true;
        }
        match profile.credential_kind.as_str() {
            "none" => false,
            "env" => profile.api_key_env.as_deref().is_some_and(|name| {
                std::env::var(name).is_ok_and(|value| !value.trim().is_empty())
            }),
            "keyring" | "legacy_keyring" => true,
            "oauth" if profile.provider_kind == openai_chatgpt::PROVIDER_KIND => chatgpt_connected,
            "external" if profile.provider_kind == CLAUDE_CODE_PROVIDER_KIND => self
                .model_runtime
                .as_deref()
                .is_some_and(|runtime| runtime.is_ready(CLAUDE_CODE_PROVIDER_KIND)),
            _ => false,
        }
    }
}

pub fn default_data_dir() -> Result<PathBuf> {
    if let Some(value) = std::env::var_os("FOUNDATION_DATA_DIR") {
        return Ok(PathBuf::from(value));
    }
    ProjectDirs::from("app", "foundation", "desktop")
        .map(|dirs| dirs.data_dir().to_path_buf())
        .ok_or_else(|| {
            DocketError::Validation(
                "Could not determine the operating-system app data directory".into(),
            )
        })
}

fn openai_chatgpt_global_lock_path() -> Result<PathBuf> {
    let directory = ProjectDirs::from("app", "foundation", "desktop")
        .map(|dirs| dirs.data_dir().to_path_buf())
        .ok_or_else(|| {
            DocketError::Validation(
                "Could not determine the operating-system Docket data directory".into(),
            )
        })?;
    secure_private_directory(&directory)?;
    Ok(fs::canonicalize(directory)?.join(OPENAI_CHATGPT_LOCK_FILE))
}

fn disconnected_chatgpt_status() -> OpenAiChatGptStatus {
    OpenAiChatGptStatus {
        state: "disconnected".into(),
        account_label: None,
        expires_at: None,
    }
}

fn expired_chatgpt_status() -> OpenAiChatGptStatus {
    OpenAiChatGptStatus {
        state: "expired".into(),
        account_label: None,
        expires_at: None,
    }
}

fn chatgpt_status(bundle: &openai_chatgpt::TokenBundle) -> OpenAiChatGptStatus {
    OpenAiChatGptStatus {
        state: "connected".into(),
        account_label: bundle.account_label.clone(),
        expires_at: chrono::DateTime::<Utc>::from_timestamp_millis(bundle.expires_at_ms)
            .map(|value| value.to_rfc3339_opts(SecondsFormat::Millis, true)),
    }
}

fn profile_snapshot(profile: &ModelProfile) -> Value {
    let custom_header_names = profile
        .custom_headers
        .as_object()
        .map(|headers| headers.keys().cloned().collect::<Vec<_>>())
        .unwrap_or_default();
    json!({
        "id": profile.id,
        "name": profile.name,
        "providerKind": profile.provider_kind,
        "baseUrl": profile.base_url,
        "model": profile.model,
        "effort": profile.effort,
        "apiKeyEnv": profile.api_key_env,
        "credentialKind": profile.credential_kind,
        "temperature": profile.temperature,
        "maxTokens": profile.max_tokens,
        "jsonMode": profile.json_mode,
        "systemPrompt": profile.system_prompt,
        "customHeaderNames": custom_header_names,
        "vision": profile.vision,
    })
}

fn write_new_file(path: &Path, contents: &[u8]) -> Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options
        .mode(PRIVATE_FILE_MODE)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW);
    let mut file = options.open(path)?;
    file.write_all(contents)?;
    file.sync_all()?;
    Ok(())
}

fn ensure_column(
    connection: &Connection,
    table: &str,
    column: &str,
    migration: &str,
) -> Result<()> {
    let exists: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)",
        params![table, column],
        |row| row.get(0),
    )?;
    if !exists {
        connection.execute(migration, [])?;
    }
    Ok(())
}

fn migrate_legacy_rows(transaction: &Transaction<'_>) -> Result<()> {
    // Earlier development builds did not enforce these identities. Repair them
    // before installing the v3 indexes so desktop and MCP can share one store.
    transaction.execute_batch(
        r#"
        WITH ranked AS (
          SELECT id,
                 row_number() OVER (
                   PARTITION BY workspace_id, lower(title)
                   ORDER BY created_at, id
                 ) AS position
          FROM notes
          WHERE archived = 0
        )
        UPDATE notes
        SET title = title || ' [recovered ' || id || ']'
        WHERE id IN (SELECT id FROM ranked WHERE position > 1);

        UPDATE revisions
        SET title = (SELECT notes.title FROM notes WHERE notes.id = revisions.note_id)
        WHERE EXISTS (
          SELECT 1 FROM notes
          WHERE notes.id = revisions.note_id AND notes.revision = revisions.revision
        );

        UPDATE search_fts
        SET title = (SELECT notes.title FROM notes WHERE notes.id = search_fts.object_id)
        WHERE kind = 'note' AND object_id IN (SELECT id FROM notes);

        WITH ranked AS (
          SELECT id,
                 row_number() OVER (
                   PARTITION BY workspace_id, source_hash
                   ORDER BY created_at, id
                 ) AS position
          FROM notes
          WHERE source_hash IS NOT NULL
        )
        UPDATE notes SET source_hash = NULL
        WHERE id IN (SELECT id FROM ranked WHERE position > 1);

        DROP TABLE IF EXISTS temp._docket_knowledge_dedup;
        CREATE TEMP TABLE _docket_knowledge_dedup AS
        SELECT old_id, keep_id FROM (
          SELECT id AS old_id,
                 first_value(id) OVER (
                   PARTITION BY note_id, source_revision, kind, lower(title)
                   ORDER BY created_at, id
                 ) AS keep_id
          FROM knowledge_items
        ) WHERE old_id != keep_id;

        UPDATE relations
        SET from_id = COALESCE(
          (SELECT keep_id FROM _docket_knowledge_dedup WHERE old_id = relations.from_id),
          from_id
        )
        WHERE from_kind = 'knowledge';

        UPDATE relations
        SET to_id = COALESCE(
          (SELECT keep_id FROM _docket_knowledge_dedup WHERE old_id = relations.to_id),
          to_id
        )
        WHERE to_kind = 'knowledge';

        UPDATE knowledge_item_events
        SET knowledge_item_id = (
          SELECT keep_id FROM _docket_knowledge_dedup
          WHERE old_id = knowledge_item_events.knowledge_item_id
        )
        WHERE knowledge_item_id IN (SELECT old_id FROM _docket_knowledge_dedup);

        DELETE FROM search_fts
        WHERE kind = 'knowledge'
          AND object_id IN (SELECT old_id FROM _docket_knowledge_dedup);
        DELETE FROM knowledge_items
        WHERE id IN (SELECT old_id FROM _docket_knowledge_dedup);
        DROP TABLE _docket_knowledge_dedup;

        WITH ranked AS (
          SELECT id,
                 row_number() OVER (
                   PARTITION BY workspace_id, from_kind, from_id, to_kind,
                                ifnull(to_id, ''), lower(to_title), relation_type
                   ORDER BY created_at, id
                 ) AS position
          FROM relations
        )
        DELETE FROM relations
        WHERE id IN (SELECT id FROM ranked WHERE position > 1);
        "#,
    )?;
    Ok(())
}

#[derive(Debug)]
struct LegacyInboxCapture {
    id: String,
    body: String,
    actor_kind: String,
    actor_id: String,
    provenance: String,
    created_at: String,
    updated_at: String,
}

fn migrate_legacy_inbox_sources(transaction: &Transaction<'_>) -> Result<()> {
    // v11 identified the internal Inbox source by its display title. That could
    // silently turn a user's ordinary note named "Inbox" into a hidden system
    // note. An Inbox item is the durable evidence that a note was used as the
    // quick-capture source; source_path is the identity from v12 onward.
    let commandeered_note_ids = {
        let mut statement = transaction.prepare(
            "SELECT n.id
             FROM notes n JOIN inbox_items i ON i.inbox_note_id = n.id
             WHERE n.workspace_id = ?1 AND n.note_kind = 'system'
               AND n.source_path IS NULL
             GROUP BY n.id
             HAVING min(i.inbox_note_revision) > 1
             ORDER BY n.created_at, n.id",
        )?;
        statement
            .query_map([WORKSPACE_ID], |row| row.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?
    };

    for commandeered_note_id in commandeered_note_ids {
        let captures = {
            let mut statement = transaction.prepare(
                "SELECT id, body, actor_kind, actor_id, provenance, created_at, updated_at
                 FROM inbox_items
                 WHERE inbox_note_id = ?1
                 ORDER BY inbox_note_revision, created_at, id",
            )?;
            statement
                .query_map([&commandeered_note_id], |row| {
                    Ok(LegacyInboxCapture {
                        id: row.get(0)?,
                        body: row.get(1)?,
                        actor_kind: row.get(2)?,
                        actor_id: row.get(3)?,
                        provenance: row.get(4)?,
                        created_at: row.get(5)?,
                        updated_at: row.get(6)?,
                    })
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?
        };
        if captures.is_empty() {
            continue;
        }

        let source_note_id = id("note");
        let source_title = unique_title_for_create(transaction, INBOX_NOTE_TITLE)?;
        let mut source_body = String::new();
        let mut revisions = Vec::with_capacity(captures.len());
        for (index, capture) in captures.iter().enumerate() {
            source_body =
                append_inbox_capture(&source_body, &inbox_capture_markdown(&capture.body));
            revisions.push((index as i64 + 1, source_body.clone()));
        }
        let created_at = captures
            .first()
            .map(|capture| capture.created_at.as_str())
            .unwrap_or_default();
        let updated_at = captures
            .last()
            .map(|capture| capture.updated_at.as_str())
            .unwrap_or(created_at);
        transaction.execute(
            "INSERT INTO notes
             (id, workspace_id, title, body, revision, source_kind, source_path, source_hash,
              tags_json, note_kind, entry_date, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'system', ?6, NULL, ?7, 'system', NULL, ?8, ?9)",
            params![
                source_note_id,
                WORKSPACE_ID,
                source_title,
                source_body,
                captures.len() as i64,
                INBOX_SOURCE_PATH,
                serde_json::to_string(&extract_tags(&source_body))?,
                created_at,
                updated_at
            ],
        )?;
        for ((revision, body), capture) in revisions.iter().zip(&captures) {
            insert_revision(
                transaction,
                &source_note_id,
                *revision,
                &source_title,
                body,
                &capture.actor_kind,
                &capture.actor_id,
                &capture.provenance,
                &capture.created_at,
            )?;
            transaction.execute(
                "UPDATE inbox_items
                 SET inbox_note_id = ?2, inbox_note_revision = ?3
                 WHERE id = ?1",
                params![capture.id, source_note_id, revision],
            )?;
        }
        rebuild_note_links(transaction, &source_note_id, &source_body, updated_at)?;
        screenshots::sync_note_assets(
            transaction,
            &source_note_id,
            &source_body,
            captures.len() as i64,
            updated_at,
        )?;
        let searchable_body = screenshots::searchable_note_body(transaction, &source_body)?;
        index_object(
            transaction,
            "note",
            &source_note_id,
            &source_note_id,
            &source_title,
            &searchable_body,
        )?;
        resolve_links_to_title(transaction, &source_note_id, &source_title)?;

        // Keep every byte and every prior revision of the user's note. Only
        // restore its classification so it remains visible and editable.
        transaction.execute(
            "UPDATE notes SET note_kind = 'note' WHERE id = ?1",
            [&commandeered_note_id],
        )?;
    }

    transaction.execute(
        "UPDATE notes
         SET note_kind = 'system', source_kind = 'system', source_path = ?1
         WHERE source_path IS NULL
           AND EXISTS (SELECT 1 FROM inbox_items i WHERE i.inbox_note_id = notes.id)",
        [INBOX_SOURCE_PATH],
    )?;
    transaction.execute(
        "UPDATE notes
         SET note_kind = 'note'
         WHERE note_kind = 'system' AND source_path IS NULL
           AND lower(title) = lower(?1)
           AND NOT EXISTS (SELECT 1 FROM inbox_items i WHERE i.inbox_note_id = notes.id)",
        [INBOX_NOTE_TITLE],
    )?;
    Ok(())
}

fn migrate_legacy_due_dates(transaction: &Transaction<'_>) -> Result<()> {
    let legacy_values = {
        let mut statement = transaction.prepare(
            "SELECT id, due_at FROM knowledge_items
             WHERE due_at IS NOT NULL
             ORDER BY id",
        )?;
        statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?
    };
    for (item_id, legacy_value) in legacy_values {
        let normalized = normalize_legacy_due_date(&legacy_value);
        transaction.execute(
            "UPDATE knowledge_items SET due_at = ?2 WHERE id = ?1",
            params![item_id, normalized],
        )?;
    }
    Ok(())
}

fn normalize_legacy_due_date(value: &str) -> Option<String> {
    let value = value.trim();
    if let Ok(date) = NaiveDate::parse_from_str(value, "%Y-%m-%d")
        && date.format("%Y-%m-%d").to_string() == value
    {
        return Some(value.into());
    }
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|timestamp| timestamp.date_naive().format("%Y-%m-%d").to_string())
}

fn query_workspace(connection: &Connection, data_dir: &Path) -> Result<Workspace> {
    connection
        .query_row(
            "SELECT id, name, created_at, updated_at FROM workspaces WHERE id = ?1",
            [WORKSPACE_ID],
            |row| {
                Ok(Workspace {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    created_at: row.get(2)?,
                    updated_at: row.get(3)?,
                    data_path: data_dir.display().to_string(),
                })
            },
        )
        .map_err(Into::into)
}

fn query_notes(connection: &Connection, include_archived: bool) -> Result<Vec<NoteSummary>> {
    let sql = if include_archived {
        "SELECT id, workspace_id, title, body, revision, pinned, archived, source_kind, tags_json, note_kind, entry_date, created_at, updated_at
         FROM notes ORDER BY pinned DESC, updated_at DESC"
    } else {
        "SELECT id, workspace_id, title, body, revision, pinned, archived, source_kind, tags_json, note_kind, entry_date, created_at, updated_at
         FROM notes WHERE archived = 0 ORDER BY pinned DESC, updated_at DESC"
    };
    let mut statement = connection.prepare(sql)?;
    let rows = statement.query_map([], note_summary_from_row)?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .map_err(Into::into)
}

fn query_knowledge_items(
    connection: &Connection,
    kind: Option<&str>,
    status: Option<&str>,
) -> Result<Vec<KnowledgeItem>> {
    let mut statement = connection.prepare(
        "SELECT k.id, k.workspace_id, k.note_id, k.kind, k.title, k.body, k.status, k.confidence, k.provenance, k.source_revision, k.due_at, k.task_category, k.task_sort_order,
                CASE WHEN k.status = 'done' THEN (
                  SELECT max(e.created_at) FROM knowledge_item_events e
                  WHERE e.knowledge_item_id = k.id AND e.to_status = 'done' AND coalesce(e.from_status, '') != 'done'
                ) END,
                k.created_at, k.updated_at, k.task_impact
         FROM knowledge_items k
         JOIN notes n ON n.id = k.note_id
         WHERE n.archived = 0
         ORDER BY k.updated_at DESC",
    )?;
    let rows = statement.query_map([], knowledge_item_from_row)?;
    let mut items = rows.collect::<std::result::Result<Vec<_>, _>>()?;
    items.retain(|item| {
        kind.is_none_or(|value| item.kind == value)
            && status.is_none_or(|value| item.status == value)
    });
    Ok(items)
}

fn query_knowledge_item(connection: &Connection, item_id: &str) -> Result<KnowledgeItem> {
    connection
        .query_row(
            "SELECT k.id, k.workspace_id, k.note_id, k.kind, k.title, k.body, k.status, k.confidence, k.provenance, k.source_revision, k.due_at, k.task_category, k.task_sort_order,
                    CASE WHEN k.status = 'done' THEN (
                      SELECT max(e.created_at) FROM knowledge_item_events e
                      WHERE e.knowledge_item_id = k.id AND e.to_status = 'done' AND coalesce(e.from_status, '') != 'done'
                    ) END,
                    k.created_at, k.updated_at, k.task_impact
             FROM knowledge_items k WHERE k.id = ?1",
            [item_id],
            knowledge_item_from_row,
        )
        .optional()?
        .ok_or_else(|| DocketError::NotFound(format!("knowledge item {item_id}")))
}

fn query_inbox_items(connection: &Connection, status: Option<&str>) -> Result<Vec<InboxItem>> {
    let mut statement = connection.prepare(
        "SELECT id, workspace_id, body, status, inbox_note_id, inbox_note_revision,
                routed_to_kind, routed_to_id, actor_kind, actor_id, provenance, created_at, updated_at
         FROM inbox_items
         WHERE workspace_id = ?1 AND (?2 IS NULL OR status = ?2)
         ORDER BY created_at DESC, id DESC",
    )?;
    let rows = statement.query_map(params![WORKSPACE_ID, status], inbox_item_from_row)?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .map_err(Into::into)
}

fn query_inbox_item(connection: &Connection, item_id: &str) -> Result<InboxItem> {
    connection
        .query_row(
            "SELECT id, workspace_id, body, status, inbox_note_id, inbox_note_revision,
                    routed_to_kind, routed_to_id, actor_kind, actor_id, provenance, created_at, updated_at
             FROM inbox_items WHERE id = ?1 AND workspace_id = ?2",
            params![item_id, WORKSPACE_ID],
            inbox_item_from_row,
        )
        .optional()?
        .ok_or_else(|| DocketError::NotFound(format!("inbox item {item_id}")))
}

fn query_relations(connection: &Connection) -> Result<Vec<Relation>> {
    let mut statement = connection.prepare(
        "SELECT r.id, r.workspace_id, r.from_kind, r.from_id, r.from_title, r.to_kind, r.to_id, r.to_title, r.relation_type, r.provenance, r.created_at
         FROM relations r
         LEFT JOIN notes from_note ON r.from_kind = 'note' AND from_note.id = r.from_id
         LEFT JOIN notes to_note ON r.to_kind = 'note' AND to_note.id = r.to_id
         LEFT JOIN knowledge_items from_knowledge ON r.from_kind = 'knowledge' AND from_knowledge.id = r.from_id
         LEFT JOIN notes from_knowledge_note ON from_knowledge_note.id = from_knowledge.note_id
         LEFT JOIN knowledge_items to_knowledge ON r.to_kind = 'knowledge' AND to_knowledge.id = r.to_id
         LEFT JOIN notes to_knowledge_note ON to_knowledge_note.id = to_knowledge.note_id
         WHERE (r.from_kind != 'note' OR from_note.archived = 0)
           AND (r.to_kind != 'note' OR to_note.archived = 0)
           AND (r.from_kind != 'knowledge' OR from_knowledge_note.archived = 0)
           AND (r.to_kind != 'knowledge' OR to_knowledge_note.archived = 0)
         ORDER BY r.created_at DESC",
    )?;
    let rows = statement.query_map([], relation_from_row)?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .map_err(Into::into)
}

fn query_proposals(connection: &Connection, status: Option<&str>) -> Result<Vec<Proposal>> {
    let mut statement = connection.prepare(
        "SELECT id FROM proposals WHERE (?1 IS NULL OR status = ?1) ORDER BY created_at DESC",
    )?;
    let ids = statement
        .query_map([status], |row| row.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    ids.into_iter()
        .map(|id| query_proposal(connection, &id))
        .collect()
}

fn insights_from_items(items: &[KnowledgeItem]) -> Insights {
    Insights {
        open_loops: items
            .iter()
            .filter(|item| {
                matches!(item.kind.as_str(), "task" | "open_loop") && item.status == "open"
            })
            .cloned()
            .collect(),
        stale_items: items
            .iter()
            .filter(|item| item.status == "stale")
            .cloned()
            .collect(),
        contradictions: items
            .iter()
            .filter(|item| item.kind == "contradiction" && item.status != "dismissed")
            .cloned()
            .collect(),
    }
}

fn note_summary_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<NoteSummary> {
    let body: String = row.get(3)?;
    let tags: String = row.get(8)?;
    Ok(NoteSummary {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        title: row.get(2)?,
        excerpt: excerpt(&body),
        revision: row.get(4)?,
        pinned: row.get(5)?,
        archived: row.get(6)?,
        source_kind: row.get(7)?,
        note_kind: row.get(9)?,
        entry_date: row.get(10)?,
        tags: serde_json::from_str(&tags).unwrap_or_default(),
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
    })
}

fn note_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Note> {
    let body: String = row.get(3)?;
    let tags: String = row.get(10)?;
    Ok(Note {
        summary: NoteSummary {
            id: row.get(0)?,
            workspace_id: row.get(1)?,
            title: row.get(2)?,
            excerpt: excerpt(&body),
            revision: row.get(4)?,
            pinned: row.get(5)?,
            archived: row.get(6)?,
            source_kind: row.get(7)?,
            note_kind: row.get(11)?,
            entry_date: row.get(12)?,
            tags: serde_json::from_str(&tags).unwrap_or_default(),
            created_at: row.get(13)?,
            updated_at: row.get(14)?,
        },
        body,
        source_path: row.get(8)?,
        source_hash: row.get(9)?,
    })
}

fn revision_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Revision> {
    Ok(Revision {
        id: row.get(0)?,
        note_id: row.get(1)?,
        revision: row.get(2)?,
        title: row.get(3)?,
        body: row.get(4)?,
        actor_kind: row.get(5)?,
        actor_id: row.get(6)?,
        provenance: row.get(7)?,
        created_at: row.get(8)?,
    })
}

fn note_link_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<NoteLink> {
    Ok(NoteLink {
        id: row.get(0)?,
        from_note_id: row.get(1)?,
        from_note_title: row.get(2)?,
        to_note_id: row.get(3)?,
        target_title: row.get(4)?,
        relation_type: row.get(5)?,
        created_at: row.get(6)?,
    })
}

fn knowledge_item_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<KnowledgeItem> {
    let kind: String = row.get(3)?;
    let category = if kind == "task" { row.get(11)? } else { None };
    let impact = if kind == "task" { row.get(16)? } else { None };
    Ok(KnowledgeItem {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        note_id: row.get(2)?,
        kind,
        title: row.get(4)?,
        body: row.get(5)?,
        status: row.get(6)?,
        confidence: row.get(7)?,
        provenance: row.get(8)?,
        source_revision: row.get(9)?,
        due_at: row.get(10)?,
        category,
        impact,
        task_sort_order: row.get(12)?,
        completed_at: row.get(13)?,
        created_at: row.get(14)?,
        updated_at: row.get(15)?,
    })
}

fn inbox_item_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<InboxItem> {
    Ok(InboxItem {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        body: row.get(2)?,
        status: row.get(3)?,
        inbox_note_id: row.get(4)?,
        inbox_note_revision: row.get(5)?,
        routed_to_kind: row.get(6)?,
        routed_to_id: row.get(7)?,
        actor_kind: row.get(8)?,
        actor_id: row.get(9)?,
        provenance: row.get(10)?,
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
    })
}

fn relation_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Relation> {
    Ok(Relation {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        from_kind: row.get(2)?,
        from_id: row.get(3)?,
        from_title: row.get(4)?,
        to_kind: row.get(5)?,
        to_id: row.get(6)?,
        to_title: row.get(7)?,
        relation_type: row.get(8)?,
        provenance: row.get(9)?,
        created_at: row.get(10)?,
    })
}

fn proposal_item_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ProposalItem> {
    let metadata: String = row.get(6)?;
    Ok(ProposalItem {
        id: row.get(0)?,
        proposal_id: row.get(1)?,
        kind: row.get(2)?,
        title: row.get(3)?,
        body: row.get(4)?,
        confidence: row.get(5)?,
        metadata: serde_json::from_str(&metadata).unwrap_or_else(|_| json!({})),
        selected: row.get(7)?,
        created_at: row.get(8)?,
    })
}

fn query_revisions(connection: &Connection, note_id: &str) -> Result<Vec<Revision>> {
    let mut statement = connection.prepare(
        "SELECT id, note_id, revision, title, body, actor_kind, actor_id, provenance, created_at FROM revisions WHERE note_id = ?1 ORDER BY revision DESC LIMIT 50",
    )?;
    let rows = statement.query_map([note_id], revision_from_row)?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .map_err(Into::into)
}

fn query_links(connection: &Connection, where_clause: &str, value: &str) -> Result<Vec<NoteLink>> {
    let sql = format!(
        "SELECT l.id, l.from_note_id, n.title, l.to_note_id, l.target_title, l.relation_type, l.created_at
         FROM note_links l JOIN notes n ON n.id = l.from_note_id WHERE {where_clause} ORDER BY n.title"
    );
    let mut statement = connection.prepare(&sql)?;
    let rows = statement.query_map([value], note_link_from_row)?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .map_err(Into::into)
}

fn query_backlinks(connection: &Connection, note_id: &str, title: &str) -> Result<Vec<NoteLink>> {
    let mut statement = connection.prepare(
        "SELECT l.id, l.from_note_id, n.title, l.to_note_id, l.target_title, l.relation_type, l.created_at
         FROM note_links l JOIN notes n ON n.id = l.from_note_id
         WHERE l.to_note_id = ?1 OR lower(l.target_title) = lower(?2)
         ORDER BY n.title",
    )?;
    let rows = statement.query_map(params![note_id, title], note_link_from_row)?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .map_err(Into::into)
}

fn query_knowledge_for_note(connection: &Connection, note_id: &str) -> Result<Vec<KnowledgeItem>> {
    let mut statement = connection.prepare(
        "SELECT k.id, k.workspace_id, k.note_id, k.kind, k.title, k.body, k.status, k.confidence, k.provenance, k.source_revision, k.due_at, k.task_category, k.task_sort_order,
                CASE WHEN k.status = 'done' THEN (
                  SELECT max(e.created_at) FROM knowledge_item_events e
                  WHERE e.knowledge_item_id = k.id AND e.to_status = 'done' AND coalesce(e.from_status, '') != 'done'
                ) END,
                k.created_at, k.updated_at, k.task_impact
         FROM knowledge_items k WHERE k.note_id = ?1 ORDER BY k.updated_at DESC",
    )?;
    let rows = statement.query_map([note_id], knowledge_item_from_row)?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .map_err(Into::into)
}

fn query_latest_proposal(
    connection: &Connection,
    note_id: &str,
    status: Option<&str>,
) -> Result<Option<Proposal>> {
    let id: Option<String> = connection
        .query_row(
            "SELECT id FROM proposals WHERE note_id = ?1 AND (?2 IS NULL OR status = ?2) ORDER BY created_at DESC LIMIT 1",
            params![note_id, status],
            |row| row.get(0),
        )
        .optional()?;
    id.map(|id| query_proposal(connection, &id)).transpose()
}

fn query_proposal(connection: &Connection, proposal_id: &str) -> Result<Proposal> {
    let base = connection
        .query_row(
            "SELECT id, workspace_id, note_id, model_profile_id, source_revision, status, summary, raw_output_json, profile_snapshot_json, created_at, updated_at
             FROM proposals WHERE id = ?1",
            [proposal_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?, row.get::<_, String>(5)?, row.get::<_, String>(6)?, row.get::<_, Option<String>>(7)?,
                    row.get::<_, Option<String>>(8)?, row.get::<_, String>(9)?, row.get::<_, String>(10)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| DocketError::NotFound(format!("proposal {proposal_id}")))?;
    let mut statement = connection.prepare(
        "SELECT id, proposal_id, kind, title, body, confidence, metadata_json, selected, created_at FROM proposal_items WHERE proposal_id = ?1 ORDER BY created_at, id",
    )?;
    let items = statement
        .query_map([proposal_id], proposal_item_from_row)?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(Proposal {
        id: base.0,
        workspace_id: base.1,
        note_id: base.2,
        model_profile_id: base.3,
        source_revision: base.4,
        status: base.5,
        summary: base.6,
        items,
        raw_output: base.7.and_then(|value| serde_json::from_str(&value).ok()),
        profile_snapshot: base.8.and_then(|value| serde_json::from_str(&value).ok()),
        created_at: base.9,
        updated_at: base.10,
    })
}

#[allow(clippy::too_many_arguments)]
fn insert_revision(
    transaction: &Transaction<'_>,
    note_id: &str,
    revision: i64,
    title: &str,
    body: &str,
    actor_kind: &str,
    actor_id: &str,
    provenance: &str,
    created_at: &str,
) -> Result<()> {
    transaction.execute(
        "INSERT INTO revisions (id, note_id, revision, title, body, actor_kind, actor_id, provenance, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![id("revision"), note_id, revision, title, body, actor_kind, actor_id, provenance, created_at],
    )?;
    Ok(())
}

fn index_object(
    transaction: &Transaction<'_>,
    kind: &str,
    object_id: &str,
    note_id: &str,
    title: &str,
    body: &str,
) -> Result<()> {
    transaction.execute(
        "DELETE FROM search_fts WHERE kind = ?1 AND object_id = ?2",
        params![kind, object_id],
    )?;
    transaction.execute(
        "INSERT INTO search_fts (kind, object_id, note_id, title, body) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![kind, object_id, note_id, title, body],
    )?;
    Ok(())
}

fn rebuild_note_links(
    transaction: &Transaction<'_>,
    note_id: &str,
    body: &str,
    created_at: &str,
) -> Result<()> {
    transaction.execute("DELETE FROM note_links WHERE from_note_id = ?1", [note_id])?;
    let regex = Regex::new(r"\[\[([^\]|#]+)(?:\|[^\]]+)?\]\]").expect("valid wiki-link regex");
    let mut seen = BTreeSet::new();
    for capture in regex.captures_iter(body) {
        let target = capture
            .get(1)
            .map(|value| value.as_str().trim())
            .unwrap_or_default();
        if target.is_empty() || !seen.insert(target.to_lowercase()) {
            continue;
        }
        let to_note_id: Option<String> = transaction
            .query_row("SELECT id FROM notes WHERE workspace_id = ?1 AND archived = 0 AND lower(title) = lower(?2) LIMIT 1", params![WORKSPACE_ID, target], |row| row.get(0))
            .optional()?;
        transaction.execute(
            "INSERT INTO note_links (id, workspace_id, from_note_id, to_note_id, target_title, relation_type, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'links_to', ?6)",
            params![id("link"), WORKSPACE_ID, note_id, to_note_id, target, created_at],
        )?;
    }
    Ok(())
}

fn resolve_links_to_title(transaction: &Transaction<'_>, note_id: &str, title: &str) -> Result<()> {
    transaction.execute(
        "UPDATE note_links SET to_note_id = ?1 WHERE workspace_id = ?2 AND lower(target_title) = lower(?3)",
        params![note_id, WORKSPACE_ID, title],
    )?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn insert_proposed_relation(
    transaction: &Transaction<'_>,
    note: &Note,
    item: &ProposalItem,
    accepted_by_title: &BTreeMap<String, (String, String, String)>,
    accepted_by_item_id: &BTreeMap<String, (String, String, String)>,
    proposal_id: &str,
    actor_kind: &str,
    actor_id: &str,
    created_at: &str,
) -> Result<()> {
    let from_title = item
        .metadata
        .get("fromTitle")
        .and_then(Value::as_str)
        .unwrap_or(&note.summary.title);
    let to_title = item
        .metadata
        .get("toTitle")
        .and_then(Value::as_str)
        .unwrap_or(&item.title);
    let relation_type = normalize_relation_type(
        item.metadata
            .get("relationType")
            .and_then(Value::as_str)
            .unwrap_or(&item.body),
    );
    let from_item_id = item.metadata.get("fromItemId").and_then(Value::as_str);
    let to_item_id = item.metadata.get("toItemId").and_then(Value::as_str);
    let (from_kind, from_id, resolved_from_title) = from_item_id
        .and_then(|id| accepted_by_item_id.get(id))
        .cloned()
        .map(Ok)
        .unwrap_or_else(|| {
            resolve_relation_endpoint(transaction, note, from_title, accepted_by_title)
        })?;
    let (to_kind, to_id, resolved_to_title) = to_item_id
        .and_then(|id| accepted_by_item_id.get(id))
        .cloned()
        .map(Ok)
        .unwrap_or_else(|| {
            resolve_relation_endpoint(transaction, note, to_title, accepted_by_title)
        })?;
    transaction.execute(
        "INSERT INTO relations (id, workspace_id, from_kind, from_id, from_title, to_kind, to_id, to_title, relation_type, provenance, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT DO NOTHING",
        params![
            id("relation"),
            WORKSPACE_ID,
            from_kind,
            from_id,
            resolved_from_title,
            to_kind,
            to_id,
            resolved_to_title,
            relation_type,
            format!("proposal:{proposal_id};actor:{actor_kind}/{actor_id}"),
            created_at
        ],
    )?;
    Ok(())
}

fn resolve_relation_endpoint(
    transaction: &Transaction<'_>,
    note: &Note,
    title: &str,
    accepted_by_title: &BTreeMap<String, (String, String, String)>,
) -> Result<(String, String, String)> {
    let title = title.trim();
    if title.is_empty() {
        return Err(DocketError::Validation(
            "A relation endpoint title cannot be empty".into(),
        ));
    }
    if title.eq_ignore_ascii_case(&note.summary.title) {
        return Ok((
            "note".into(),
            note.summary.id.clone(),
            note.summary.title.clone(),
        ));
    }
    if let Some(endpoint) = accepted_by_title.get(&title.to_lowercase()) {
        return Ok(endpoint.clone());
    }
    let knowledge: Option<(String, String)> = transaction
        .query_row(
            "SELECT k.id, k.title FROM knowledge_items k
             JOIN notes n ON n.id = k.note_id
             WHERE k.workspace_id = ?1 AND lower(k.title) = lower(?2)
               AND k.status != 'dismissed' AND n.archived = 0
             ORDER BY k.updated_at DESC LIMIT 1",
            params![WORKSPACE_ID, title],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((id, title)) = knowledge {
        return Ok(("knowledge".into(), id, title));
    }
    let existing_note: Option<(String, String)> = transaction
        .query_row(
            "SELECT id, title FROM notes
             WHERE workspace_id = ?1 AND lower(title) = lower(?2) AND archived = 0 LIMIT 1",
            params![WORKSPACE_ID, title],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((id, title)) = existing_note {
        return Ok(("note".into(), id, title));
    }
    Ok((
        "unresolved".into(),
        format!("unresolved:{}", slug(title)),
        title.into(),
    ))
}

fn normalize_relation_type(value: &str) -> String {
    match value.trim().to_ascii_lowercase().replace('-', "_").as_str() {
        "mentions" => "mentions",
        "belongs_to" => "belongs_to",
        "caused_by" => "caused_by",
        "depends_on" => "depends_on",
        "contradicts" => "contradicts",
        "follows_up" | "follow_up" => "follows_up",
        "supports" => "supports",
        _ => "related_to",
    }
    .into()
}

fn touch_workspace(transaction: &Transaction<'_>, updated_at: &str) -> Result<()> {
    transaction.execute(
        "UPDATE workspaces SET updated_at = ?2 WHERE id = ?1",
        params![WORKSPACE_ID, updated_at],
    )?;
    Ok(())
}

fn validate_model_profile(input: &ModelProfileInput) -> Result<()> {
    if input.name.trim().is_empty() {
        return Err(DocketError::Validation("Profile name is required".into()));
    }
    let effort = input.effort.trim().to_ascii_lowercase();
    if !["low", "medium", "high", "xhigh", "max"].contains(&effort.as_str()) {
        return Err(DocketError::Validation(
            "Model effort must be one of: low, medium, high, xhigh, max".into(),
        ));
    }
    if ![
        "local_rules",
        "openai_compatible",
        "ollama",
        "anthropic",
        openai_chatgpt::PROVIDER_KIND,
        CLAUDE_CODE_PROVIDER_KIND,
    ]
    .contains(&input.provider_kind.as_str())
    {
        return Err(DocketError::Validation(format!(
            "Unsupported provider kind: {}",
            input.provider_kind
        )));
    }
    if input.provider_kind == CLAUDE_CODE_PROVIDER_KIND {
        if !input.base_url.trim().is_empty() {
            return Err(DocketError::Validation(
                "Claude Code profiles use the host model runtime and cannot define a base URL"
                    .into(),
            ));
        }
        if input
            .api_key
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty())
            || input
                .api_key_env
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
        {
            return Err(DocketError::Validation(
                "Claude Code profiles use the connected local account, not an API key or environment variable"
                    .into(),
            ));
        }
        if !normalized_headers(&input.custom_headers)?
            .as_object()
            .is_some_and(serde_json::Map::is_empty)
        {
            return Err(DocketError::Validation(
                "Claude Code profiles cannot define custom headers".into(),
            ));
        }
        if input.model.trim().is_empty() {
            return Err(DocketError::Validation(
                "Model identifier is required".into(),
            ));
        }
        return Ok(());
    }
    if input.provider_kind == openai_chatgpt::PROVIDER_KIND {
        let supplied_url = input.base_url.trim().trim_end_matches('/');
        if !supplied_url.is_empty() && supplied_url != openai_chatgpt::BASE_URL {
            return Err(DocketError::Validation(
                "ChatGPT subscription profiles use Docket's fixed ChatGPT endpoint; the base URL cannot be changed".into(),
            ));
        }
        if input
            .api_key
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty())
            || input
                .api_key_env
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
        {
            return Err(DocketError::Validation(
                "ChatGPT subscription profiles use the connected OAuth account, not an API key or environment variable".into(),
            ));
        }
        if !normalized_headers(&input.custom_headers)?
            .as_object()
            .is_some_and(serde_json::Map::is_empty)
        {
            return Err(DocketError::Validation(
                "ChatGPT subscription profiles cannot define custom headers".into(),
            ));
        }
        if input.model.trim().is_empty() {
            return Err(DocketError::Validation(
                "Model identifier is required".into(),
            ));
        }
        return Ok(());
    }
    if input.provider_kind != "local_rules" {
        let url = reqwest::Url::parse(input.base_url.trim()).map_err(|_| {
            DocketError::Validation(
                "Provider base URL must be a valid http:// or https:// URL".into(),
            )
        })?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(DocketError::Validation(
                "Provider base URL must begin with http:// or https://".into(),
            ));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(DocketError::Validation(
                "Provider credentials must use the API key field or an environment variable, not URL userinfo".into(),
            ));
        }
        if url.fragment().is_some() {
            return Err(DocketError::Validation(
                "Provider base URLs cannot contain a fragment".into(),
            ));
        }
        if url.query().is_some() {
            return Err(DocketError::Validation(
                "Provider base URLs cannot contain query parameters; credentials belong in the API key field or an environment variable".into(),
            ));
        }
        if url.scheme() == "http" {
            let host = url.host_str().unwrap_or_default();
            let loopback = host.eq_ignore_ascii_case("localhost")
                || host
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|address| address.is_loopback());
            if !loopback {
                return Err(DocketError::Validation(
                    "Plain HTTP model endpoints are allowed only on localhost; use HTTPS for remote providers".into(),
                ));
            }
        }
        if input.model.trim().is_empty() {
            return Err(DocketError::Validation(
                "Model identifier is required".into(),
            ));
        }
    }
    normalized_headers(&input.custom_headers)?;
    Ok(())
}

fn credential_scope(provider_kind: &str, base_url: &str) -> Option<String> {
    let url = reqwest::Url::parse(base_url).ok()?;
    let host = url.host_str()?.to_ascii_lowercase();
    let port = url.port_or_known_default()?;
    Some(format!(
        "{}|{}://{}:{}",
        provider_kind,
        url.scheme(),
        host,
        port
    ))
}

fn keyring_account_for_profile(profile: &ModelProfile) -> Option<String> {
    keyring_account(
        &profile.id,
        &profile.credential_kind,
        &profile.provider_kind,
        &profile.base_url,
    )
}

fn keyring_account(
    profile_id: &str,
    credential_kind: &str,
    provider_kind: &str,
    base_url: &str,
) -> Option<String> {
    match credential_kind {
        "keyring" => Some(scoped_keyring_account(profile_id, provider_kind, base_url)),
        "legacy_keyring" => Some(profile_id.to_owned()),
        _ => None,
    }
}

fn scoped_keyring_account(profile_id: &str, provider_kind: &str, base_url: &str) -> String {
    let scope = credential_scope(provider_kind, base_url)
        .unwrap_or_else(|| format!("{provider_kind}|{base_url}"));
    let digest = Sha256::digest(scope.as_bytes());
    let scope_hash = digest
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    format!("{profile_id}:scope:{scope_hash}")
}

fn normalized_headers(value: &Value) -> Result<Value> {
    if value.is_null() {
        return Ok(json!({}));
    }
    let object = value
        .as_object()
        .ok_or_else(|| DocketError::Validation("Custom headers must be a JSON object".into()))?;
    if object.values().any(|value| !value.is_string()) {
        return Err(DocketError::Validation(
            "Every custom header value must be a string".into(),
        ));
    }
    if object.len() > 16 {
        return Err(DocketError::Validation(
            "A model profile can define at most 16 custom headers".into(),
        ));
    }
    for name in object.keys() {
        reqwest::header::HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| DocketError::Validation(format!("Invalid custom header name: {name}")))?;
        let normalized = name.to_ascii_lowercase();
        if !matches!(
            normalized.as_str(),
            "anthropic-beta"
                | "openai-organization"
                | "openai-project"
                | "http-referer"
                | "x-title"
        ) {
            return Err(DocketError::Validation(format!(
                "Custom header {name} is not in Docket's non-secret compatibility allowlist"
            )));
        }
        if object[name]
            .as_str()
            .is_some_and(|value| value.len() > 1_024)
        {
            return Err(DocketError::Validation(format!(
                "Custom header {name} exceeds the 1024-byte limit"
            )));
        }
    }
    Ok(Value::Object(object.clone()))
}

fn set_keyring_secret(profile_id: &str, secret: &str) -> Result<()> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, profile_id)
        .map_err(|error| DocketError::Secret(error.to_string()))?;
    entry
        .set_password(secret)
        .map_err(|error| DocketError::Secret(error.to_string()))?;
    #[cfg(target_os = "macos")]
    if let Err(error) = macos_keychain::allow_docket_executables(KEYRING_SERVICE, profile_id) {
        let _ = entry.delete_credential();
        return Err(DocketError::Secret(error));
    }
    Ok(())
}

fn get_keyring_secret(profile_id: &str) -> Result<Option<String>> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, profile_id)
        .map_err(|error| DocketError::Secret(error.to_string()))?;
    match entry.get_password() {
        Ok(secret) => Ok(Some(secret)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(DocketError::Secret(error.to_string())),
    }
}

fn delete_keyring_secret(profile_id: &str) -> Result<()> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, profile_id)
        .map_err(|error| DocketError::Secret(error.to_string()))?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(DocketError::Secret(error.to_string())),
    }
}

fn extract_tags(body: &str) -> Vec<String> {
    let regex = Regex::new(r"(?:^|\s)#([\p{L}\p{N}_/-]+)").expect("valid tag regex");
    let mut tags = regex
        .captures_iter(body)
        .filter_map(|capture| capture.get(1).map(|value| value.as_str().to_lowercase()))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    tags.truncate(32);
    tags
}

fn fts_expression(query: &str) -> String {
    query
        .split_whitespace()
        .map(|token| {
            token
                .chars()
                .filter(|character| character.is_alphanumeric() || matches!(character, '_' | '-'))
                .collect::<String>()
        })
        .filter(|token| !token.is_empty())
        .take(12)
        .map(|token| format!("\"{}\"*", token.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" AND ")
}

fn question_requests_note_edit(question: &str) -> bool {
    const EDIT_WORDS: &[&str] = &[
        "add", "append", "change", "correct", "delete", "edit", "fix", "format", "insert", "make",
        "remove", "rename", "replace", "rewrite", "turn", "update",
    ];
    question
        .to_ascii_lowercase()
        .split(|character: char| !character.is_alphanumeric())
        .any(|word| EDIT_WORDS.contains(&word))
}

fn normalize_entry_date(entry_date: &str) -> Result<String> {
    let entry_date = entry_date.trim();
    let parsed = NaiveDate::parse_from_str(entry_date, "%Y-%m-%d").map_err(|_| {
        DocketError::Validation("Journal dates must use a valid YYYY-MM-DD date".into())
    })?;
    let normalized = parsed.format("%Y-%m-%d").to_string();
    if normalized != entry_date {
        return Err(DocketError::Validation(
            "Journal dates must use a valid YYYY-MM-DD date".into(),
        ));
    }
    Ok(normalized)
}

fn normalize_due_at(due_at: Option<&str>) -> Result<Option<String>> {
    let Some(due_at) = due_at.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let valid_date = NaiveDate::parse_from_str(due_at, "%Y-%m-%d")
        .is_ok_and(|date| date.format("%Y-%m-%d").to_string() == due_at);
    if !valid_date {
        return Err(DocketError::Validation(
            "Task due dates must use a valid YYYY-MM-DD date".into(),
        ));
    }
    Ok(Some(due_at.into()))
}

fn normalize_task_category(category: Option<&str>) -> Option<String> {
    category
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// Low impact is the default and is stored as NULL; only medium and high are recorded.
fn normalize_task_impact(impact: Option<&str>) -> Result<Option<&'static str>> {
    match impact.map(str::trim).filter(|value| !value.is_empty()) {
        None | Some("low") => Ok(None),
        Some("medium") => Ok(Some("medium")),
        Some("high") => Ok(Some("high")),
        Some(other) => Err(DocketError::Validation(format!(
            "Task impact must be low, medium, or high, not {other:?}"
        ))),
    }
}

fn normalize_task_title(title: &str) -> Result<String> {
    let title = title.trim();
    if title.is_empty() {
        return Err(DocketError::Validation(
            "Task titles cannot be empty".into(),
        ));
    }
    if title.chars().count() > 180 {
        return Err(DocketError::Validation(
            "Task titles must be 180 characters or fewer".into(),
        ));
    }
    Ok(title.into())
}

fn validate_task_status(status: &str) -> Result<()> {
    if matches!(status, "open" | "done") {
        Ok(())
    } else {
        Err(DocketError::Validation(format!(
            "Unsupported task status: {status}"
        )))
    }
}

fn validate_inbox_status(status: &str) -> Result<()> {
    if matches!(status, "open" | "routed" | "archived") {
        Ok(())
    } else {
        Err(DocketError::Validation(format!(
            "Unsupported inbox status: {status}"
        )))
    }
}

fn reject_managed_system_note_mutation(
    note_id: &str,
    source_kind: &str,
    source_path: Option<&str>,
) -> Result<()> {
    let managed_source = source_kind == "system"
        && matches!(source_path, Some(INBOX_SOURCE_PATH | TASKS_SOURCE_PATH));
    if managed_source {
        Err(DocketError::Conflict(format!(
            "note {note_id} is managed by Docket and cannot be edited or archived directly"
        )))
    } else {
        Ok(())
    }
}

fn normalize_inbox_route(
    status: &str,
    routed_to_kind: Option<&str>,
    routed_to_id: Option<&str>,
) -> Result<Option<(String, String)>> {
    if status != "routed" {
        if routed_to_kind.is_some() || routed_to_id.is_some() {
            return Err(DocketError::Validation(
                "Only routed inbox items can retain a destination".into(),
            ));
        }
        return Ok(None);
    }
    let kind = routed_to_kind
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            DocketError::Validation("A routed inbox item needs a destination kind".into())
        })?;
    if !matches!(kind, "note" | "journal" | "task" | "knowledge") {
        return Err(DocketError::Validation(format!(
            "Unsupported inbox destination kind: {kind}"
        )));
    }
    let destination_id = routed_to_id
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            DocketError::Validation("A routed inbox item needs a destination ID".into())
        })?;
    Ok(Some((kind.into(), destination_id.into())))
}

fn validate_inbox_route_target(
    transaction: &Transaction<'_>,
    route_kind: &str,
    route_id: &str,
) -> Result<()> {
    let exists: bool = match route_kind {
        "note" => transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM notes WHERE id = ?1 AND archived = 0)",
            [route_id],
            |row| row.get(0),
        )?,
        "journal" => transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM notes WHERE id = ?1 AND archived = 0 AND note_kind = 'journal')",
            [route_id],
            |row| row.get(0),
        )?,
        "task" => transaction.query_row(
            "SELECT EXISTS(
               SELECT 1 FROM knowledge_items k JOIN notes n ON n.id = k.note_id
               WHERE k.id = ?1 AND k.kind = 'task' AND n.archived = 0
             )",
            [route_id],
            |row| row.get(0),
        )?,
        "knowledge" => transaction.query_row(
            "SELECT EXISTS(
               SELECT 1 FROM knowledge_items k JOIN notes n ON n.id = k.note_id
               WHERE k.id = ?1 AND n.archived = 0
             )",
            [route_id],
            |row| row.get(0),
        )?,
        _ => false,
    };
    if exists {
        Ok(())
    } else {
        Err(DocketError::NotFound(format!(
            "{route_kind} destination {route_id}"
        )))
    }
}

#[allow(clippy::too_many_arguments)]
fn create_note_in_transaction(
    transaction: &Transaction<'_>,
    title: &str,
    body: &str,
    actor_kind: &str,
    actor_id: &str,
    provenance: &str,
    created_at: &str,
) -> Result<String> {
    let title = normalized_title(title, body);
    let title = unique_title_for_create(transaction, &title)?;
    let body = body.trim();
    let note_id = id("note");
    transaction.execute(
        "INSERT INTO notes
         (id, workspace_id, title, body, revision, source_kind, source_path, source_hash,
          tags_json, note_kind, entry_date, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, 1, 'manual', NULL, NULL, ?5, 'note', NULL, ?6, ?6)",
        params![
            note_id,
            WORKSPACE_ID,
            title,
            body,
            serde_json::to_string(&extract_tags(body))?,
            created_at
        ],
    )?;
    insert_revision(
        transaction,
        &note_id,
        1,
        &title,
        body,
        actor_kind,
        actor_id,
        provenance,
        created_at,
    )?;
    rebuild_note_links(transaction, &note_id, body, created_at)?;
    screenshots::sync_note_assets(transaction, &note_id, body, 1, created_at)?;
    let searchable_body = screenshots::searchable_note_body(transaction, body)?;
    index_object(
        transaction,
        "note",
        &note_id,
        &note_id,
        &title,
        &searchable_body,
    )?;
    resolve_links_to_title(transaction, &note_id, &title)?;
    Ok(note_id)
}

#[allow(clippy::too_many_arguments)]
fn create_task_in_transaction(
    transaction: &Transaction<'_>,
    title: &str,
    body: &str,
    due_at: Option<&str>,
    category: Option<&str>,
    impact: Option<&str>,
    actor_kind: &str,
    actor_id: &str,
    provenance: &str,
    created_at: &str,
) -> Result<KnowledgeItem> {
    let task_id = id("knowledge");
    let task_sort_order = next_task_sort_order(transaction)?;
    let (source_note_id, source_revision) = append_task_source_entry(
        transaction,
        &task_id,
        title,
        body,
        due_at,
        actor_kind,
        actor_id,
        provenance,
        created_at,
    )?;
    transaction.execute(
        "INSERT INTO knowledge_items
         (id, workspace_id, note_id, kind, title, body, status, confidence, provenance,
          source_revision, due_at, task_category, task_impact, task_sort_order, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'task', ?4, ?5, 'open', 1.0, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?12)",
        params![
            task_id,
            WORKSPACE_ID,
            source_note_id,
            title,
            body,
            provenance,
            source_revision,
            due_at,
            category,
            impact,
            task_sort_order,
            created_at
        ],
    )?;
    transaction.execute(
        "INSERT INTO knowledge_item_events
         (id, knowledge_item_id, event_kind, from_status, to_status, actor_kind, actor_id,
          provenance, created_at)
         VALUES (?1, ?2, 'created', NULL, 'open', ?3, ?4, ?5, ?6)",
        params![
            id("knowledgeevent"),
            task_id,
            actor_kind,
            actor_id,
            provenance,
            created_at
        ],
    )?;
    index_object(
        transaction,
        "knowledge",
        &task_id,
        &source_note_id,
        title,
        body,
    )?;
    query_knowledge_item(transaction, &task_id)
}

fn next_task_sort_order(transaction: &Transaction<'_>) -> Result<i64> {
    transaction
        .query_row(
            "SELECT coalesce(min(task_sort_order) - 1, 0)
             FROM knowledge_items
             WHERE kind = 'task'",
            [],
            |row| row.get(0),
        )
        .map_err(Into::into)
}

#[allow(clippy::too_many_arguments)]
fn append_journal_entry_in_transaction(
    transaction: &Transaction<'_>,
    entry_date: &str,
    content: &str,
    actor_kind: &str,
    actor_id: &str,
    provenance: &str,
    updated_at: &str,
) -> Result<String> {
    let content = content.trim();
    if content.is_empty() {
        return Err(DocketError::Validation(
            "A journal Inbox route cannot be empty".into(),
        ));
    }
    let existing: Option<(String, String, String, i64, bool)> = transaction
        .query_row(
            "SELECT id, title, body, revision, archived FROM notes
             WHERE workspace_id = ?1 AND note_kind = 'journal' AND entry_date = ?2
             LIMIT 1",
            params![WORKSPACE_ID, entry_date],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .optional()?;

    let (note_id, title, body, revision) = if let Some((
        note_id,
        title,
        current_body,
        current_revision,
        archived,
    )) = existing
    {
        if archived {
            return Err(DocketError::Conflict(format!(
                "The journal entry for {entry_date} is archived; restore it before routing to it"
            )));
        }
        let body = if current_body.trim().is_empty() {
            content.to_owned()
        } else {
            format!("{}\n\n{content}", current_body.trim_end())
        };
        let revision = current_revision + 1;
        transaction.execute(
            "UPDATE notes
             SET body = ?2, revision = ?3, tags_json = ?4, updated_at = ?5
             WHERE id = ?1",
            params![
                note_id,
                body,
                revision,
                serde_json::to_string(&extract_tags(&body))?,
                updated_at
            ],
        )?;
        (note_id, title, body, revision)
    } else {
        let note_id = id("note");
        let title = unique_title_for_create(transaction, &format!("Journal · {entry_date}"))?;
        transaction.execute(
            "INSERT INTO notes
             (id, workspace_id, title, body, revision, source_kind, source_path, source_hash,
              tags_json, note_kind, entry_date, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 1, 'manual', NULL, NULL, ?5, 'journal', ?6, ?7, ?7)",
            params![
                note_id,
                WORKSPACE_ID,
                title,
                content,
                serde_json::to_string(&extract_tags(content))?,
                entry_date,
                updated_at
            ],
        )?;
        (note_id, title, content.to_owned(), 1)
    };
    insert_revision(
        transaction,
        &note_id,
        revision,
        &title,
        &body,
        actor_kind,
        actor_id,
        provenance,
        updated_at,
    )?;
    rebuild_note_links(transaction, &note_id, &body, updated_at)?;
    screenshots::sync_note_assets(transaction, &note_id, &body, revision, updated_at)?;
    let searchable_body = screenshots::searchable_note_body(transaction, &body)?;
    index_object(
        transaction,
        "note",
        &note_id,
        &note_id,
        &title,
        &searchable_body,
    )?;
    resolve_links_to_title(transaction, &note_id, &title)?;
    Ok(note_id)
}

#[allow(clippy::too_many_arguments)]
fn append_task_source_entry(
    transaction: &Transaction<'_>,
    task_id: &str,
    title: &str,
    body: &str,
    due_at: Option<&str>,
    actor_kind: &str,
    actor_id: &str,
    provenance: &str,
    created_at: &str,
) -> Result<(String, i64)> {
    let entry = task_source_markdown(task_id, title, body, due_at);
    let existing: Option<(String, String, String, i64)> = transaction
        .query_row(
            "SELECT id, title, body, revision FROM notes
             WHERE workspace_id = ?1 AND archived = 0 AND note_kind = 'system' AND source_path = ?2
             ORDER BY created_at, id LIMIT 1",
            params![WORKSPACE_ID, TASKS_SOURCE_PATH],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let (note_id, note_title, note_body, revision) = if let Some((
        note_id,
        note_title,
        current_body,
        current_revision,
    )) = existing
    {
        let note_body = append_markdown_block(&current_body, &entry);
        let revision = current_revision + 1;
        transaction.execute(
            "UPDATE notes SET body = ?2, revision = ?3, tags_json = ?4, updated_at = ?5 WHERE id = ?1",
            params![
                note_id,
                note_body,
                revision,
                serde_json::to_string(&extract_tags(&note_body))?,
                created_at
            ],
        )?;
        (note_id, note_title, note_body, revision)
    } else {
        let note_id = id("note");
        let note_title = unique_title_for_create(transaction, TASKS_NOTE_TITLE)?;
        transaction.execute(
            "INSERT INTO notes
             (id, workspace_id, title, body, revision, source_kind, source_path, source_hash, tags_json, note_kind, entry_date, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 1, 'system', ?5, NULL, ?6, 'system', NULL, ?7, ?7)",
            params![
                note_id,
                WORKSPACE_ID,
                note_title,
                entry,
                TASKS_SOURCE_PATH,
                serde_json::to_string(&extract_tags(&entry))?,
                created_at
            ],
        )?;
        (note_id, note_title, entry, 1)
    };
    insert_revision(
        transaction,
        &note_id,
        revision,
        &note_title,
        &note_body,
        actor_kind,
        actor_id,
        provenance,
        created_at,
    )?;
    Ok((note_id, revision))
}

fn task_source_markdown(task_id: &str, title: &str, body: &str, due_at: Option<&str>) -> String {
    let mut entry = format!("- [ ] {title} <!-- docket-task:{task_id} -->");
    if let Some(due_at) = due_at {
        entry.push_str("\n  Due: ");
        entry.push_str(due_at);
    }
    for line in body.lines() {
        entry.push_str("\n  ");
        entry.push_str(line.trim_end());
    }
    entry
}

fn append_markdown_block(body: &str, block: &str) -> String {
    let body = body.trim_end();
    if body.is_empty() {
        block.into()
    } else {
        format!("{body}\n{block}")
    }
}

fn normalized_title(title: &str, body: &str) -> String {
    let title = title.trim();
    if !title.is_empty() {
        return title.chars().take(180).collect();
    }
    markdown_title(body)
        .or_else(|| {
            body.lines()
                .find(|line| !line.trim().is_empty())
                .map(|line| line.trim().chars().take(80).collect())
        })
        .unwrap_or_else(|| "Untitled note".into())
}

fn inbox_capture_markdown(capture: &str) -> String {
    let mut lines = capture.lines();
    let first = lines.next().unwrap_or_default().trim_end();
    let mut entry = format!("- {first}");
    for line in lines {
        entry.push_str("\n  ");
        entry.push_str(line.trim_end());
    }
    entry
}

fn append_inbox_capture(body: &str, entry: &str) -> String {
    let body = body.trim_end();
    if body.is_empty() {
        entry.into()
    } else {
        format!("{body}\n{entry}")
    }
}

fn inbox_route_title(capture: &str, limit: usize) -> String {
    let title = capture
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("Untitled")
        .trim_start_matches(|character: char| {
            matches!(character, '-' | '*' | '#' | '>' | ' ' | '\t')
        })
        .trim_end_matches(['.', '!', '?', ':', ';', ','])
        .trim();
    let title = if title.is_empty() { "Untitled" } else { title };
    title.chars().take(limit).collect()
}

fn inbox_route_details(capture: &str) -> String {
    let lines = capture.lines().collect::<Vec<_>>();
    let Some(first_content) = lines.iter().position(|line| !line.trim().is_empty()) else {
        return String::new();
    };
    lines[first_content + 1..].join("\n").trim().to_owned()
}

fn unique_title_for_create(transaction: &Transaction<'_>, requested: &str) -> Result<String> {
    let available = |candidate: &str| -> Result<bool> {
        transaction
            .query_row(
                "SELECT NOT EXISTS(
                   SELECT 1 FROM notes WHERE workspace_id = ?1 AND archived = 0 AND lower(title) = lower(?2)
                 )",
                params![WORKSPACE_ID, candidate],
                |row| row.get(0),
            )
            .map_err(Into::into)
    };
    if available(requested)? {
        return Ok(requested.into());
    }
    for suffix in 2..=10_000 {
        let suffix = format!(" {suffix}");
        let base_limit = 180_usize.saturating_sub(suffix.chars().count());
        let base = requested.chars().take(base_limit).collect::<String>();
        let candidate = format!("{base}{suffix}");
        if available(&candidate)? {
            return Ok(candidate);
        }
    }
    Err(DocketError::Validation(
        "Could not allocate a unique note title".into(),
    ))
}

fn markdown_title(body: &str) -> Option<String> {
    body.lines()
        .map(str::trim)
        .find(|line| line.starts_with("# "))
        .map(|line| line.trim_start_matches("# ").trim().to_string())
        .filter(|title| !title.is_empty())
}

fn excerpt(body: &str) -> String {
    let flattened = body.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut value = flattened.chars().take(180).collect::<String>();
    if flattened.chars().count() > 180 {
        value.push('…');
    }
    value
}

fn hash_text(value: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(value.as_bytes());
    format!("{:x}", hasher.finalize())
}

fn slug(value: &str) -> String {
    let value = value
        .to_lowercase()
        .chars()
        .map(|character| {
            if character.is_alphanumeric() {
                character
            } else {
                '-'
            }
        })
        .collect::<String>();
    let regex = Regex::new(r"-+").expect("valid slug regex");
    let value = regex.replace_all(&value, "-").trim_matches('-').to_string();
    if value.is_empty() {
        "untitled".into()
    } else {
        value.chars().take(80).collect()
    }
}

fn dedupe_graph(graph: &mut GraphData) {
    let mut seen = BTreeSet::new();
    graph.nodes.retain(|node| seen.insert(node.id.clone()));
    let mut edge_seen = BTreeSet::new();
    graph.edges.retain(|edge| edge_seen.insert(edge.id.clone()));
}

fn docket_mcp_config_snippet(command_path: &Path, data_dir: &Path) -> String {
    let command = serde_json::to_string(&command_path.display().to_string())
        .expect("filesystem paths serialize as TOML-compatible strings");
    let data_dir = serde_json::to_string(&data_dir.display().to_string())
        .expect("filesystem paths serialize as TOML-compatible strings");
    format!(
        "[mcp_servers.docket]\ncommand = {command}\nargs = [\"--stdio\", \"--data-dir\", {data_dir}]"
    )
}

fn docket_mcp_configuration_state(
    content: &str,
    expected_command: &Path,
    expected_data_dir: &Path,
) -> String {
    if content.trim().is_empty() {
        return "missing".into();
    }
    let Ok(document) = toml::from_str::<toml::Value>(content) else {
        return "invalid".into();
    };
    let Some(server) = document
        .get("mcp_servers")
        .and_then(|value| value.get("docket"))
        .and_then(toml::Value::as_table)
    else {
        return "missing".into();
    };
    if !server
        .get("enabled")
        .and_then(toml::Value::as_bool)
        .unwrap_or(true)
    {
        return "disabled".into();
    }
    if server.get("url").is_some() || server.get("http_headers").is_some() {
        return "legacy_http".into();
    }

    let Some(command) = server.get("command").and_then(toml::Value::as_str) else {
        return "wrong_command".into();
    };
    if !paths_equivalent(Path::new(command), expected_command) {
        return "wrong_command".into();
    }

    let expected_data = expected_data_dir.display().to_string();
    let Some(args) = server.get("args").and_then(toml::Value::as_array) else {
        return "wrong_data".into();
    };
    let args = args
        .iter()
        .map(toml::Value::as_str)
        .collect::<Option<Vec<_>>>();
    match args.as_deref() {
        Some(["--stdio", "--data-dir", data_dir])
            if paths_equivalent(Path::new(data_dir), Path::new(&expected_data)) =>
        {
            "configured".into()
        }
        _ => "wrong_data".into(),
    }
}

fn paths_equivalent(left: &Path, right: &Path) -> bool {
    match (left.canonicalize(), right.canonicalize()) {
        (Ok(left), Ok(right)) => left == right,
        _ => left == right,
    }
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true)
}

fn id(prefix: &str) -> String {
    format!("{prefix}_{}", Uuid::new_v4())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chatgpt_profile() -> ModelProfileInput {
        ModelProfileInput {
            id: None,
            name: "ChatGPT organizer".into(),
            provider_kind: openai_chatgpt::PROVIDER_KIND.into(),
            base_url: String::new(),
            model: "gpt-5.4".into(),
            effort: "high".into(),
            api_key_env: None,
            api_key: None,
            clear_api_key: true,
            temperature: 0.2,
            max_tokens: 2_400,
            json_mode: true,
            is_default: false,
            system_prompt: None,
            custom_headers: json!({}),
        }
    }

    #[test]
    fn chatgpt_profile_has_no_user_controlled_credential_target() {
        assert!(validate_model_profile(&chatgpt_profile()).is_ok());

        let mut custom_url = chatgpt_profile();
        custom_url.base_url = "https://attacker.example/v1".into();
        assert!(matches!(
            validate_model_profile(&custom_url),
            Err(DocketError::Validation(_))
        ));

        let mut api_key = chatgpt_profile();
        api_key.api_key = Some("not-an-oauth-token".into());
        assert!(matches!(
            validate_model_profile(&api_key),
            Err(DocketError::Validation(_))
        ));

        let mut environment = chatgpt_profile();
        environment.api_key_env = Some("OPENAI_ACCESS_TOKEN".into());
        assert!(matches!(
            validate_model_profile(&environment),
            Err(DocketError::Validation(_))
        ));

        let mut headers = chatgpt_profile();
        headers.custom_headers = json!({"openai-organization": "other"});
        assert!(matches!(
            validate_model_profile(&headers),
            Err(DocketError::Validation(_))
        ));
    }

    #[test]
    fn detects_only_the_exact_private_stdio_mcp_configuration() {
        let command = Path::new("/Applications/Foundation.app/Contents/MacOS/docket-mcp");
        let data_dir =
            Path::new("/Users/example/Library/Application Support/app.foundation.desktop");
        assert_eq!(
            docket_mcp_configuration_state("", command, data_dir),
            "missing"
        );
        assert_eq!(
            docket_mcp_configuration_state(
                "[mcp_servers.docket]\nurl = \"http://127.0.0.1:43117/mcp\"\n",
                command,
                data_dir,
            ),
            "legacy_http"
        );
        assert_eq!(
            docket_mcp_configuration_state(
                "[mcp_servers.docket]\ncommand = \"/Applications/Foundation.app/Contents/MacOS/docket-mcp\"\nargs = [\"--stdio\", \"--data-dir\", \"/Users/example/Library/Application Support/app.foundation.desktop\"]\n",
                command,
                data_dir,
            ),
            "configured"
        );
        assert_eq!(
            docket_mcp_configuration_state(
                "[mcp_servers.docket]\ncommand = \"/tmp/attacker\"\nargs = [\"--stdio\", \"--data-dir\", \"/Users/example/Library/Application Support/app.foundation.desktop\"]\n",
                command,
                data_dir,
            ),
            "wrong_command"
        );
        assert_eq!(
            docket_mcp_configuration_state(
                "[mcp_servers.docket]\ncommand = \"/Applications/Foundation.app/Contents/MacOS/docket-mcp\"\nargs = [\"--stdio\", \"--data-dir\", \"/tmp/other\"]\n",
                command,
                data_dir,
            ),
            "wrong_data"
        );
        assert_eq!(
            docket_mcp_configuration_state(
                "[mcp_servers.docket]\ncommand = \"/Applications/Foundation.app/Contents/MacOS/docket-mcp\"\nargs = [\"--stdio\", \"--data-dir\", \"/Users/example/Library/Application Support/app.foundation.desktop\"]\nenabled = false\n",
                command,
                data_dir,
            ),
            "disabled"
        );
        assert_eq!(
            docket_mcp_configuration_state("not valid toml [", command, data_dir,),
            "invalid"
        );
    }

    #[test]
    fn mcp_auth_token_is_persistent_private_and_redacted_from_bootstrap() {
        let directory = tempfile::tempdir().expect("temporary Docket data");
        let first = DocketCore::open(directory.path()).expect("first Docket open");
        let token = first.mcp_auth_token().to_string();
        assert_eq!(token.len(), MCP_AUTH_TOKEN_HEX_LENGTH);
        assert!(token.bytes().all(|byte| byte.is_ascii_hexdigit()));

        #[cfg(unix)]
        fs::set_permissions(
            directory.path().join(MCP_AUTH_TOKEN_FILE),
            fs::Permissions::from_mode(0o644),
        )
        .expect("make stored MCP token permissive");

        let second = DocketCore::open(directory.path()).expect("second Docket open");
        assert_eq!(second.mcp_auth_token(), token);
        assert_eq!(
            fs::read_to_string(directory.path().join(MCP_AUTH_TOKEN_FILE))
                .expect("stored MCP token"),
            token
        );
        #[cfg(unix)]
        assert_eq!(
            fs::metadata(directory.path().join(MCP_AUTH_TOKEN_FILE))
                .expect("MCP token metadata")
                .permissions()
                .mode()
                & 0o777,
            0o600
        );

        let bootstrap = serde_json::to_string(&second.bootstrap().expect("Docket bootstrap"))
            .expect("serialize Docket bootstrap");
        assert!(!bootstrap.contains(&token));
        assert!(!second.mcp_info().config_snippet.contains(&token));
        let setup = second.mcp_setup_info(Path::new("/Applications/Foundation.app/docket-mcp"));
        assert!(!setup.config_snippet.contains(&token));
        assert!(setup.config_snippet.contains("--stdio"));
        assert!(
            setup
                .config_snippet
                .contains(&directory.path().display().to_string())
        );
    }

    #[test]
    fn malformed_mcp_auth_token_fails_closed() {
        let directory = tempfile::tempdir().expect("temporary Docket data");
        fs::write(directory.path().join(MCP_AUTH_TOKEN_FILE), "not-a-token")
            .expect("write malformed MCP token");
        assert!(matches!(
            DocketCore::open(directory.path()),
            Err(DocketError::Secret(message)) if message.contains("malformed")
        ));
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_mcp_auth_token_fails_closed_without_reading_its_target() {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir().expect("temporary Docket data");
        let outside = directory.path().join("outside-token");
        fs::write(
            &outside,
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        )
        .expect("write outside token");
        symlink(&outside, directory.path().join(MCP_AUTH_TOKEN_FILE)).expect("symlink MCP token");
        assert!(matches!(
            DocketCore::open(directory.path()),
            Err(DocketError::Secret(message)) if message.contains("safe regular file")
        ));
    }

    #[test]
    fn mcp_identity_challenge_is_keyed_and_constant_time_verified() {
        let token = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let nonce = "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789";
        let proof = mcp_auth_challenge_proof(token, nonce).expect("challenge proof");
        assert_eq!(
            proof,
            "67957b4c05d6bc19e767aeb2b1be2406de327db0badafa751441012286710139"
        );
        assert!(mcp_auth_challenge_is_valid(token, nonce, &proof));
        assert!(!mcp_auth_challenge_is_valid(
            "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
            nonce,
            &proof
        ));
        assert!(!mcp_auth_challenge_is_valid(token, "short", &proof));
        assert!(!mcp_auth_challenge_is_valid(token, nonce, "not-a-proof"));
    }

    #[test]
    fn mcp_service_build_identity_is_stable_and_bounded() {
        assert_eq!(mcp_service_build_id(), mcp_service_build_id());
        assert_eq!(mcp_service_build_id().len(), 16);
    }

    #[test]
    fn note_chat_requires_explicit_edit_language_before_mcp_mutation() {
        assert!(question_requests_note_edit(
            "Rewrite this note as a concise brief."
        ));
        assert!(question_requests_note_edit("Fix the final paragraph."));
        assert!(!question_requests_note_edit(
            "What does the final paragraph mean?"
        ));
        assert!(!question_requests_note_edit("Summarize this note."));
    }
}
