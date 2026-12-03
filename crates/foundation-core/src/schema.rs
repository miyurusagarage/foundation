pub const SCHEMA_VERSION: i64 = 4;

pub const SCHEMA: &str = r#"
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS principals (
  id TEXT PRIMARY KEY,
  kind TEXT NOT NULL CHECK(kind IN ('local_user', 'service')),
  display_name TEXT NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS workspaces (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS workspace_memberships (
  workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE RESTRICT,
  principal_id TEXT NOT NULL REFERENCES principals(id) ON DELETE RESTRICT,
  role TEXT NOT NULL CHECK(role IN ('owner', 'member')),
  created_at TEXT NOT NULL,
  PRIMARY KEY(workspace_id, principal_id)
);

CREATE TABLE IF NOT EXISTS apps (
  id TEXT PRIMARY KEY,
  workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE RESTRICT,
  slug TEXT NOT NULL,
  name TEXT NOT NULL,
  description TEXT NOT NULL DEFAULT '',
  trust_kind TEXT NOT NULL CHECK(trust_kind IN ('first_party', 'generated')),
  status TEXT NOT NULL DEFAULT 'active' CHECK(status IN ('active', 'archived')),
  active_release_id TEXT REFERENCES app_releases(id) ON DELETE RESTRICT,
  created_by TEXT NOT NULL REFERENCES principals(id) ON DELETE RESTRICT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  archived_at TEXT,
  UNIQUE(workspace_id, slug)
);

CREATE TABLE IF NOT EXISTS app_releases (
  id TEXT PRIMARY KEY,
  app_id TEXT NOT NULL REFERENCES apps(id) ON DELETE RESTRICT,
  release_number INTEGER NOT NULL,
  runtime_kind TEXT NOT NULL CHECK(runtime_kind IN ('shell', 'static')),
  entrypoint TEXT NOT NULL,
  manifest_json TEXT NOT NULL,
  manifest_sha256 TEXT NOT NULL,
  files_json TEXT NOT NULL DEFAULT '[]',
  bundle_sha256 TEXT NOT NULL,
  source_build_id TEXT,
  created_by TEXT NOT NULL REFERENCES principals(id) ON DELETE RESTRICT,
  created_at TEXT NOT NULL,
  UNIQUE(app_id, release_number)
);

CREATE TABLE IF NOT EXISTS app_capability_grants (
  id TEXT PRIMARY KEY,
  app_id TEXT NOT NULL REFERENCES apps(id) ON DELETE RESTRICT,
  capability TEXT NOT NULL,
  scope_json TEXT NOT NULL DEFAULT '{}',
  granted_by TEXT NOT NULL REFERENCES principals(id) ON DELETE RESTRICT,
  granted_at TEXT NOT NULL,
  revoked_at TEXT
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_app_capability_active
  ON app_capability_grants(app_id, capability) WHERE revoked_at IS NULL;

CREATE TABLE IF NOT EXISTS app_installations (
  app_id TEXT PRIMARY KEY REFERENCES apps(id) ON DELETE RESTRICT,
  release_id TEXT NOT NULL REFERENCES app_releases(id) ON DELETE RESTRICT,
  installed_by TEXT NOT NULL REFERENCES principals(id) ON DELETE RESTRICT,
  installed_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_app_installations_release
  ON app_installations(release_id);

CREATE TABLE IF NOT EXISTS app_state (
  app_id TEXT NOT NULL REFERENCES apps(id) ON DELETE RESTRICT,
  key TEXT NOT NULL,
  value_json TEXT NOT NULL,
  revision INTEGER NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  PRIMARY KEY(app_id, key)
);

CREATE TABLE IF NOT EXISTS app_projects (
  id TEXT PRIMARY KEY,
  workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE RESTRICT,
  app_id TEXT NOT NULL UNIQUE REFERENCES apps(id) ON DELETE RESTRICT,
  name TEXT NOT NULL,
  description TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL DEFAULT 'active' CHECK(status IN ('active', 'archived')),
  revision INTEGER NOT NULL DEFAULT 1,
  context_refs_json TEXT NOT NULL DEFAULT '{}',
  created_by TEXT NOT NULL REFERENCES principals(id) ON DELETE RESTRICT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  archived_at TEXT
);

CREATE TABLE IF NOT EXISTS app_project_files (
  project_id TEXT NOT NULL REFERENCES app_projects(id) ON DELETE RESTRICT,
  path TEXT NOT NULL,
  content BLOB NOT NULL,
  media_type TEXT NOT NULL,
  revision INTEGER NOT NULL,
  sha256 TEXT NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  PRIMARY KEY(project_id, path)
);

CREATE TABLE IF NOT EXISTS app_builds (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES app_projects(id) ON DELETE RESTRICT,
  sequence INTEGER NOT NULL,
  status TEXT NOT NULL CHECK(status IN ('queued', 'running', 'succeeded', 'failed', 'cancelled')),
  source_sha256 TEXT NOT NULL,
  context_snapshot_json TEXT NOT NULL DEFAULT '{}',
  release_id TEXT REFERENCES app_releases(id) ON DELETE RESTRICT,
  error TEXT,
  created_by TEXT NOT NULL REFERENCES principals(id) ON DELETE RESTRICT,
  created_at TEXT NOT NULL,
  started_at TEXT,
  finished_at TEXT,
  UNIQUE(project_id, sequence)
);

CREATE TABLE IF NOT EXISTS app_build_files (
  build_id TEXT NOT NULL REFERENCES app_builds(id) ON DELETE RESTRICT,
  path TEXT NOT NULL,
  content BLOB NOT NULL,
  media_type TEXT NOT NULL,
  sha256 TEXT NOT NULL,
  byte_size INTEGER NOT NULL,
  PRIMARY KEY(build_id, path)
);

CREATE TABLE IF NOT EXISTS app_build_events (
  id TEXT PRIMARY KEY,
  build_id TEXT NOT NULL REFERENCES app_builds(id) ON DELETE RESTRICT,
  sequence INTEGER NOT NULL,
  kind TEXT NOT NULL,
  message TEXT NOT NULL,
  data_json TEXT NOT NULL DEFAULT '{}',
  created_at TEXT NOT NULL,
  UNIQUE(build_id, sequence)
);

CREATE TABLE IF NOT EXISTS artifacts (
  id TEXT PRIMARY KEY,
  app_id TEXT NOT NULL REFERENCES apps(id) ON DELETE RESTRICT,
  release_id TEXT REFERENCES app_releases(id) ON DELETE RESTRICT,
  build_id TEXT REFERENCES app_builds(id) ON DELETE RESTRICT,
  kind TEXT NOT NULL,
  name TEXT NOT NULL,
  media_type TEXT NOT NULL,
  relpath TEXT NOT NULL UNIQUE,
  sha256 TEXT NOT NULL,
  byte_size INTEGER NOT NULL,
  metadata_json TEXT NOT NULL DEFAULT '{}',
  created_by TEXT NOT NULL REFERENCES principals(id) ON DELETE RESTRICT,
  created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS action_runs (
  id TEXT PRIMARY KEY,
  workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE RESTRICT,
  caller_app_id TEXT NOT NULL REFERENCES apps(id) ON DELETE RESTRICT,
  target_app_id TEXT NOT NULL REFERENCES apps(id) ON DELETE RESTRICT,
  action TEXT NOT NULL,
  idempotency_key TEXT NOT NULL,
  payload_json TEXT NOT NULL,
  status TEXT NOT NULL CHECK(status IN ('accepted', 'running', 'succeeded', 'failed')),
  result_json TEXT,
  error TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  completed_at TEXT,
  UNIQUE(caller_app_id, idempotency_key)
);

CREATE INDEX IF NOT EXISTS idx_apps_workspace_status
  ON apps(workspace_id, status, updated_at DESC);
CREATE INDEX IF NOT EXISTS idx_projects_workspace_status
  ON app_projects(workspace_id, status, updated_at DESC);
CREATE INDEX IF NOT EXISTS idx_builds_project_sequence
  ON app_builds(project_id, sequence DESC);
CREATE INDEX IF NOT EXISTS idx_artifacts_app_created
  ON artifacts(app_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_action_runs_target_created
  ON action_runs(target_app_id, created_at DESC);

CREATE TRIGGER IF NOT EXISTS immutable_release_update
BEFORE UPDATE ON app_releases
BEGIN
  SELECT RAISE(ABORT, 'app releases are immutable');
END;

CREATE TRIGGER IF NOT EXISTS immutable_release_delete
BEFORE DELETE ON app_releases
BEGIN
  SELECT RAISE(ABORT, 'app releases are immutable');
END;

CREATE TRIGGER IF NOT EXISTS immutable_build_file_update
BEFORE UPDATE ON app_build_files
BEGIN
  SELECT RAISE(ABORT, 'build source snapshots are immutable');
END;

CREATE TRIGGER IF NOT EXISTS immutable_build_file_delete
BEFORE DELETE ON app_build_files
BEGIN
  SELECT RAISE(ABORT, 'build source snapshots are immutable');
END;

CREATE TRIGGER IF NOT EXISTS immutable_build_inputs
BEFORE UPDATE OF project_id, sequence, source_sha256, context_snapshot_json, created_by, created_at
ON app_builds
BEGIN
  SELECT RAISE(ABORT, 'build inputs are immutable');
END;

CREATE TRIGGER IF NOT EXISTS immutable_artifact_update
BEFORE UPDATE ON artifacts
BEGIN
  SELECT RAISE(ABORT, 'artifacts are immutable');
END;

CREATE TRIGGER IF NOT EXISTS immutable_artifact_delete
BEFORE DELETE ON artifacts
BEGIN
  SELECT RAISE(ABORT, 'artifacts are immutable');
END;
"#;
