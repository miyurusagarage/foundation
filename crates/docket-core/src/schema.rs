pub const SCHEMA_VERSION: i64 = 14;

pub const SCHEMA: &str = r#"
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS workspaces (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS notes (
  id TEXT PRIMARY KEY,
  workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  title TEXT NOT NULL,
  body TEXT NOT NULL,
  revision INTEGER NOT NULL DEFAULT 1,
  pinned INTEGER NOT NULL DEFAULT 0,
  archived INTEGER NOT NULL DEFAULT 0,
  source_kind TEXT NOT NULL DEFAULT 'manual',
  source_path TEXT,
  source_hash TEXT,
  tags_json TEXT NOT NULL DEFAULT '[]',
  note_kind TEXT NOT NULL DEFAULT 'note' CHECK(note_kind IN ('note', 'journal', 'system')),
  entry_date TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_notes_workspace_updated
  ON notes(workspace_id, archived, updated_at DESC);

CREATE TABLE IF NOT EXISTS revisions (
  id TEXT PRIMARY KEY,
  note_id TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
  revision INTEGER NOT NULL,
  title TEXT NOT NULL,
  body TEXT NOT NULL,
  actor_kind TEXT NOT NULL,
  actor_id TEXT NOT NULL,
  provenance TEXT NOT NULL,
  created_at TEXT NOT NULL,
  UNIQUE(note_id, revision)
);

CREATE TABLE IF NOT EXISTS note_links (
  id TEXT PRIMARY KEY,
  workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  from_note_id TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
  to_note_id TEXT REFERENCES notes(id) ON DELETE SET NULL,
  target_title TEXT NOT NULL,
  relation_type TEXT NOT NULL DEFAULT 'links_to',
  created_at TEXT NOT NULL,
  UNIQUE(from_note_id, target_title, relation_type)
);

CREATE INDEX IF NOT EXISTS idx_note_links_target ON note_links(workspace_id, target_title);

CREATE TABLE IF NOT EXISTS knowledge_items (
  id TEXT PRIMARY KEY,
  workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  note_id TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
  kind TEXT NOT NULL,
  title TEXT NOT NULL,
  body TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'active',
  confidence REAL NOT NULL DEFAULT 1.0,
  provenance TEXT NOT NULL,
  source_revision INTEGER NOT NULL,
  due_at TEXT,
  task_category TEXT,
  task_impact TEXT,
  task_sort_order INTEGER,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_knowledge_workspace_kind
  ON knowledge_items(workspace_id, kind, status, updated_at DESC);

CREATE TABLE IF NOT EXISTS knowledge_item_events (
  id TEXT PRIMARY KEY,
  knowledge_item_id TEXT NOT NULL REFERENCES knowledge_items(id) ON DELETE CASCADE,
  event_kind TEXT NOT NULL,
  from_status TEXT,
  to_status TEXT,
  actor_kind TEXT NOT NULL,
  actor_id TEXT NOT NULL,
  provenance TEXT NOT NULL,
  created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_knowledge_item_events_item
  ON knowledge_item_events(knowledge_item_id, created_at DESC);

CREATE TABLE IF NOT EXISTS inbox_items (
  id TEXT PRIMARY KEY,
  workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  body TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'open' CHECK(status IN ('open', 'routed', 'archived')),
  inbox_note_id TEXT NOT NULL REFERENCES notes(id) ON DELETE RESTRICT,
  inbox_note_revision INTEGER NOT NULL,
  routed_to_kind TEXT,
  routed_to_id TEXT,
  actor_kind TEXT NOT NULL,
  actor_id TEXT NOT NULL,
  provenance TEXT NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_inbox_items_workspace_status
  ON inbox_items(workspace_id, status, created_at DESC);

CREATE TABLE IF NOT EXISTS relations (
  id TEXT PRIMARY KEY,
  workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  from_kind TEXT NOT NULL,
  from_id TEXT NOT NULL,
  from_title TEXT NOT NULL,
  to_kind TEXT NOT NULL,
  to_id TEXT,
  to_title TEXT NOT NULL,
  relation_type TEXT NOT NULL,
  provenance TEXT NOT NULL,
  created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS proposals (
  id TEXT PRIMARY KEY,
  workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  note_id TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
  model_profile_id TEXT NOT NULL,
  source_revision INTEGER NOT NULL,
  status TEXT NOT NULL DEFAULT 'pending',
  summary TEXT NOT NULL,
  raw_output_json TEXT,
  profile_snapshot_json TEXT NOT NULL DEFAULT '{}',
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_proposals_note_status
  ON proposals(note_id, status, created_at DESC);

CREATE TABLE IF NOT EXISTS proposal_items (
  id TEXT PRIMARY KEY,
  proposal_id TEXT NOT NULL REFERENCES proposals(id) ON DELETE CASCADE,
  kind TEXT NOT NULL,
  title TEXT NOT NULL,
  body TEXT NOT NULL,
  confidence REAL NOT NULL DEFAULT 0.5,
  metadata_json TEXT NOT NULL DEFAULT '{}',
  selected INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS model_profiles (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  provider_kind TEXT NOT NULL,
  base_url TEXT NOT NULL,
  model TEXT NOT NULL,
  effort TEXT NOT NULL DEFAULT 'high' CHECK(effort IN ('low', 'medium', 'high', 'xhigh', 'max')),
  api_key_env TEXT,
  credential_kind TEXT NOT NULL DEFAULT 'none',
  temperature REAL NOT NULL DEFAULT 0.2,
  max_tokens INTEGER NOT NULL DEFAULT 1600,
  json_mode INTEGER NOT NULL DEFAULT 0,
  is_default INTEGER NOT NULL DEFAULT 0,
  system_prompt TEXT,
  custom_headers_json TEXT NOT NULL DEFAULT '{}',
  vision_verified_fingerprint TEXT,
  vision_verified_at TEXT,
  vision_verification_message TEXT,
  deleted_at TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS source_assets (
  id TEXT PRIMARY KEY,
  workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  sha256 TEXT NOT NULL,
  media_type TEXT NOT NULL CHECK(media_type IN ('image/png', 'image/jpeg', 'image/webp')),
  byte_length INTEGER NOT NULL CHECK(byte_length > 0),
  width INTEGER NOT NULL CHECK(width > 0),
  height INTEGER NOT NULL CHECK(height > 0),
  relative_path TEXT NOT NULL,
  origin TEXT NOT NULL,
  created_at TEXT NOT NULL,
  UNIQUE(workspace_id, sha256),
  UNIQUE(relative_path)
);

CREATE TABLE IF NOT EXISTS screenshot_analyses (
  id TEXT PRIMARY KEY,
  workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  asset_id TEXT NOT NULL REFERENCES source_assets(id) ON DELETE RESTRICT,
  asset_sha256 TEXT NOT NULL,
  profile_id TEXT NOT NULL REFERENCES model_profiles(id) ON DELETE RESTRICT,
  note_id TEXT REFERENCES notes(id) ON DELETE SET NULL,
  base_revision INTEGER,
  model_run_id TEXT REFERENCES model_runs(id) ON DELETE SET NULL,
  profile_snapshot_json TEXT NOT NULL,
  consent_json TEXT NOT NULL,
  result_json TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'proposed' CHECK(status IN ('proposed', 'accepted')),
  accepted_note_id TEXT REFERENCES notes(id) ON DELETE SET NULL,
  accepted_revision INTEGER,
  accepted_at TEXT,
  parent_analysis_id TEXT REFERENCES screenshot_analyses(id) ON DELETE SET NULL,
  created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_screenshot_analyses_asset
  ON screenshot_analyses(asset_id, created_at DESC);

CREATE TABLE IF NOT EXISTS note_assets (
  note_id TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
  asset_id TEXT NOT NULL REFERENCES source_assets(id) ON DELETE RESTRICT,
  analysis_id TEXT REFERENCES screenshot_analyses(id) ON DELETE RESTRICT,
  caption TEXT NOT NULL,
  revision INTEGER NOT NULL,
  created_at TEXT NOT NULL,
  PRIMARY KEY(note_id, asset_id)
);

CREATE TABLE IF NOT EXISTS auth_connections (
  id TEXT PRIMARY KEY,
  state TEXT NOT NULL CHECK(state IN ('connected', 'disconnected', 'expired')),
  account_id TEXT,
  account_label TEXT,
  expires_at TEXT,
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS model_runs (
  id TEXT PRIMARY KEY,
  profile_id TEXT NOT NULL REFERENCES model_profiles(id) ON DELETE RESTRICT,
  note_id TEXT REFERENCES notes(id) ON DELETE SET NULL,
  source_object_id TEXT,
  purpose TEXT NOT NULL,
  status TEXT NOT NULL,
  latency_ms INTEGER,
  error TEXT,
  profile_snapshot_json TEXT NOT NULL DEFAULT '{}',
  created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS note_chat_messages (
  sequence INTEGER PRIMARY KEY AUTOINCREMENT,
  id TEXT NOT NULL UNIQUE,
  workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  note_id TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
  role TEXT NOT NULL CHECK(role IN ('user', 'assistant')),
  content TEXT NOT NULL,
  note_revision INTEGER NOT NULL,
  profile_id TEXT REFERENCES model_profiles(id) ON DELETE SET NULL,
  profile_name TEXT NOT NULL,
  model TEXT NOT NULL,
  created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_note_chat_messages_note
  ON note_chat_messages(note_id, sequence);

CREATE VIRTUAL TABLE IF NOT EXISTS search_fts USING fts5(
  kind UNINDEXED,
  object_id UNINDEXED,
  note_id UNINDEXED,
  title,
  body,
  tokenize = 'unicode61 remove_diacritics 2'
);
"#;

pub const UNIQUE_INDEXES: &str = r#"
CREATE UNIQUE INDEX IF NOT EXISTS idx_notes_workspace_title
  ON notes(workspace_id, title COLLATE NOCASE) WHERE archived = 0;
CREATE UNIQUE INDEX IF NOT EXISTS idx_notes_source_hash
  ON notes(workspace_id, source_hash) WHERE source_hash IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS idx_notes_workspace_journal_date
  ON notes(workspace_id, entry_date) WHERE note_kind = 'journal' AND entry_date IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS idx_knowledge_source_identity
  ON knowledge_items(note_id, source_revision, kind, lower(title));
CREATE UNIQUE INDEX IF NOT EXISTS idx_relations_identity
  ON relations(workspace_id, from_kind, from_id, to_kind, ifnull(to_id, ''), lower(to_title), relation_type);
"#;
