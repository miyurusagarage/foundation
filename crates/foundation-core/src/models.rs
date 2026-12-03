use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundationPrincipal {
    pub id: String,
    pub kind: String,
    pub display_name: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundationWorkspace {
    pub id: String,
    pub name: String,
    pub role: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundationBootstrap {
    pub principal: FoundationPrincipal,
    pub workspace: FoundationWorkspace,
    pub apps: Vec<FoundationApp>,
    pub projects: Vec<AppProject>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundationApp {
    pub id: String,
    pub workspace_id: String,
    pub slug: String,
    pub name: String,
    pub description: String,
    pub trust_kind: String,
    pub status: String,
    pub active_release: Option<AppRelease>,
    pub created_by: String,
    pub created_at: String,
    pub updated_at: String,
    pub archived_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppRelease {
    pub id: String,
    pub app_id: String,
    pub release_number: i64,
    pub runtime_kind: String,
    pub entrypoint: String,
    pub manifest: AppManifest,
    pub manifest_sha256: String,
    pub files: Vec<ReleaseFile>,
    pub bundle_sha256: String,
    pub source_build_id: Option<String>,
    pub created_by: String,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseFile {
    pub path: String,
    pub media_type: String,
    pub sha256: String,
    pub byte_size: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppManifest {
    pub schema_version: i64,
    pub app_id: String,
    pub name: String,
    pub runtime: AppRuntime,
    #[serde(default)]
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AppRuntime {
    Shell { route: String },
    Static { entrypoint: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FirstPartyAppSeed {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub description: String,
    pub route: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityGrant {
    pub id: String,
    pub app_id: String,
    pub capability: String,
    pub scope: Value,
    pub granted_by: String,
    pub granted_at: String,
    pub revoked_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInstallation {
    pub app_id: String,
    pub release_id: String,
    pub installed_by: String,
    pub installed_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppPrincipal {
    pub app_id: String,
    pub release_id: String,
    pub user_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityResource {
    pub kind: String,
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppStateEntry {
    pub app_id: String,
    pub key: String,
    pub value: Value,
    pub revision: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateAppProjectInput {
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub context_refs: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateAppProjectInput {
    pub project_id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub context_refs: Value,
    pub base_revision: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BindDocketNoteStateInput {
    pub project_id: String,
    pub note_id: String,
    pub note_title: String,
    pub note_revision: i64,
    pub state_key: String,
    pub state_value: Value,
    pub base_state_revision: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppProject {
    pub id: String,
    pub workspace_id: String,
    pub app_id: String,
    pub name: String,
    pub description: String,
    pub status: String,
    pub revision: i64,
    pub context_refs: Value,
    pub created_by: String,
    pub created_at: String,
    pub updated_at: String,
    pub archived_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppProjectDetail {
    pub project: AppProject,
    pub app: FoundationApp,
    pub files: Vec<AppProjectFile>,
    pub builds: Vec<AppBuild>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PutProjectFileInput {
    pub project_id: String,
    pub path: String,
    pub content: String,
    pub media_type: String,
    pub base_revision: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppProjectFile {
    pub project_id: String,
    pub path: String,
    pub content: String,
    pub media_type: String,
    pub revision: i64,
    pub sha256: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppBuild {
    pub id: String,
    pub project_id: String,
    pub sequence: i64,
    pub status: String,
    pub source_sha256: String,
    pub context_snapshot: Value,
    pub release_id: Option<String>,
    pub error: Option<String>,
    pub created_by: String,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppBuildEvent {
    pub id: String,
    pub build_id: String,
    pub sequence: i64,
    pub kind: String,
    pub message: String,
    pub data: Value,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateArtifactInput {
    pub kind: String,
    pub name: String,
    pub media_type: String,
    #[serde(default)]
    pub metadata: Value,
    pub build_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppArtifact {
    pub id: String,
    pub app_id: String,
    pub release_id: Option<String>,
    pub build_id: Option<String>,
    pub kind: String,
    pub name: String,
    pub media_type: String,
    pub sha256: String,
    pub byte_size: i64,
    pub metadata: Value,
    pub created_by: String,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateActionRunInput {
    pub target_app_id: String,
    pub action: String,
    pub idempotency_key: String,
    pub payload: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionRun {
    pub id: String,
    pub workspace_id: String,
    pub caller_app_id: String,
    pub target_app_id: String,
    pub action: String,
    pub idempotency_key: String,
    pub payload: Value,
    pub status: String,
    pub result: Option<Value>,
    pub error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub completed_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeedProjectFile {
    pub path: String,
    pub content: String,
    pub media_type: String,
}
