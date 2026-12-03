use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};

pub const CLAUDE_CODE_PROVIDER_KIND: &str = "claude_code";

fn default_note_kind() -> String {
    "note".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub created_at: String,
    pub updated_at: String,
    pub data_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteSummary {
    pub id: String,
    pub workspace_id: String,
    pub title: String,
    pub excerpt: String,
    pub revision: i64,
    pub pinned: bool,
    pub archived: bool,
    pub source_kind: String,
    #[serde(default = "default_note_kind")]
    pub note_kind: String,
    #[serde(default)]
    pub entry_date: Option<String>,
    pub tags: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    #[serde(flatten)]
    pub summary: NoteSummary,
    pub body: String,
    pub source_path: Option<String>,
    pub source_hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceAsset {
    pub id: String,
    pub media_type: String,
    pub byte_length: i64,
    pub sha256: String,
    pub origin: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Revision {
    pub id: String,
    pub note_id: String,
    pub revision: i64,
    pub title: String,
    pub body: String,
    pub actor_kind: String,
    pub actor_id: String,
    pub provenance: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteLink {
    pub id: String,
    pub from_note_id: String,
    pub from_note_title: String,
    pub to_note_id: Option<String>,
    pub target_title: String,
    pub relation_type: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Relation {
    pub id: String,
    pub workspace_id: String,
    pub from_kind: String,
    pub from_id: String,
    pub from_title: String,
    pub to_kind: String,
    pub to_id: Option<String>,
    pub to_title: String,
    pub relation_type: String,
    pub provenance: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgeItem {
    pub id: String,
    pub workspace_id: String,
    pub note_id: String,
    pub kind: String,
    pub title: String,
    pub body: String,
    pub status: String,
    pub confidence: f64,
    pub provenance: String,
    pub source_revision: i64,
    #[serde(default)]
    pub due_at: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    /// Task impact: "medium" or "high"; absent means low.
    #[serde(default)]
    pub impact: Option<String>,
    #[serde(default)]
    pub task_sort_order: Option<i64>,
    #[serde(default)]
    pub completed_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxItem {
    pub id: String,
    pub workspace_id: String,
    pub body: String,
    pub status: String,
    pub inbox_note_id: String,
    pub inbox_note_revision: i64,
    pub routed_to_kind: Option<String>,
    pub routed_to_id: Option<String>,
    pub actor_kind: String,
    pub actor_id: String,
    pub provenance: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteInboxItemInput {
    pub item_id: String,
    pub destination_kind: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub due_at: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub entry_date: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteInboxItemResult {
    pub item: InboxItem,
    pub replayed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProposalItem {
    pub id: String,
    pub proposal_id: String,
    pub kind: String,
    pub title: String,
    pub body: String,
    pub confidence: f64,
    pub metadata: serde_json::Value,
    pub selected: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Proposal {
    pub id: String,
    pub workspace_id: String,
    pub note_id: String,
    pub model_profile_id: String,
    pub source_revision: i64,
    pub status: String,
    pub summary: String,
    pub items: Vec<ProposalItem>,
    pub raw_output: Option<serde_json::Value>,
    pub profile_snapshot: Option<serde_json::Value>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelProfile {
    pub id: String,
    pub name: String,
    pub provider_kind: String,
    pub base_url: String,
    pub model: String,
    pub effort: String,
    pub api_key_env: Option<String>,
    pub credential_kind: String,
    pub temperature: f64,
    pub max_tokens: i64,
    pub json_mode: bool,
    pub is_default: bool,
    pub system_prompt: Option<String>,
    #[serde(skip_serializing)]
    pub custom_headers: serde_json::Value,
    pub has_secret: bool,
    pub vision: ModelVisionCapability,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelVisionCapability {
    pub status: String,
    pub profile_fingerprint: String,
    pub locality: String,
    pub endpoint_label: Option<String>,
    pub account_label: Option<String>,
    pub verified_at: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelProfileInput {
    pub id: Option<String>,
    pub name: String,
    pub provider_kind: String,
    pub base_url: String,
    pub model: String,
    #[serde(default = "default_model_effort")]
    pub effort: String,
    pub api_key_env: Option<String>,
    pub api_key: Option<String>,
    #[serde(default)]
    pub clear_api_key: bool,
    pub temperature: f64,
    pub max_tokens: i64,
    pub json_mode: bool,
    pub is_default: bool,
    pub system_prompt: Option<String>,
    #[serde(default)]
    pub custom_headers: serde_json::Value,
}

fn default_model_effort() -> String {
    "high".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ModelRuntimeSettings {
    pub temperature: f64,
    pub max_tokens: i64,
    pub json_mode: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ModelRuntimeRequest {
    pub provider: String,
    pub model: String,
    pub effort: String,
    pub prompt: String,
    pub system: String,
    pub response_schema: Option<serde_json::Value>,
    pub settings: ModelRuntimeSettings,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModelRuntimeResponse {
    pub text: String,
}

pub trait ModelRuntime: Send + Sync + std::fmt::Debug {
    fn is_ready(&self, provider_kind: &str) -> bool;

    fn invoke(
        &self,
        request: ModelRuntimeRequest,
    ) -> BoxFuture<'static, crate::Result<ModelRuntimeResponse>>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelTestResult {
    pub ok: bool,
    pub profile_id: String,
    pub provider_kind: String,
    pub model: String,
    pub message: String,
    pub latency_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInvocationInput {
    pub profile_id: String,
    pub purpose: String,
    pub source_object_id: Option<String>,
    pub prompt: String,
    pub system_instructions: String,
    pub response_schema: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInvocationResult {
    pub raw_text: String,
    pub profile_id: String,
    pub profile_name: String,
    pub provider_kind: String,
    pub model: String,
    pub model_run_id: String,
    pub profile_snapshot: serde_json::Value,
    pub purpose: String,
    pub source_object_id: Option<String>,
    pub latency_ms: i64,
    pub generated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenshotConsent {
    pub granted: bool,
    pub profile_fingerprint: String,
    pub granted_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalyzeScreenshotInput {
    pub asset_id: String,
    pub profile_id: String,
    pub note_id: Option<String>,
    pub base_revision: Option<i64>,
    pub surrounding_text: Option<String>,
    pub consent: ScreenshotConsent,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenshotModelEvidence {
    pub provider_kind: String,
    pub model: String,
    pub profile_fingerprint: String,
    pub profile_snapshot: serde_json::Value,
    pub model_run_id: String,
    pub vision_verified_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenshotAnalysis {
    pub id: String,
    pub asset_id: String,
    pub profile_id: String,
    pub caption: String,
    pub description: String,
    pub ocr_text: String,
    pub search_terms: Vec<String>,
    pub model: ScreenshotModelEvidence,
    pub created_at: String,
    pub accepted_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateScreenshotAnalysisInput {
    pub analysis_id: String,
    pub caption: String,
    pub description: String,
    pub ocr_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenAiChatGptStatus {
    pub state: String,
    pub account_label: Option<String>,
    pub expires_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub kind: String,
    pub id: String,
    pub note_id: String,
    pub title: String,
    pub excerpt: String,
    pub score: f64,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Insights {
    pub open_loops: Vec<KnowledgeItem>,
    pub stale_items: Vec<KnowledgeItem>,
    pub contradictions: Vec<KnowledgeItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpInfo {
    pub endpoint_url: String,
    pub data_path: String,
    pub install_command: String,
    pub config_snippet: String,
    pub configured: bool,
    pub configuration_state: String,
    pub running: bool,
    pub runtime_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpActivity {
    pub sequence: u64,
    pub tool: String,
    pub mutating: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bootstrap {
    pub workspace: Workspace,
    pub notes: Vec<NoteSummary>,
    pub knowledge_items: Vec<KnowledgeItem>,
    #[serde(default)]
    pub inbox_items: Vec<InboxItem>,
    pub relations: Vec<Relation>,
    pub proposals: Vec<Proposal>,
    pub model_profiles: Vec<ModelProfile>,
    pub insights: Insights,
    pub mcp: McpInfo,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteDetail {
    pub note: Note,
    pub revisions: Vec<Revision>,
    pub backlinks: Vec<NoteLink>,
    pub outgoing_links: Vec<NoteLink>,
    pub knowledge_items: Vec<KnowledgeItem>,
    pub pending_proposal: Option<Proposal>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocketKnowledgeDocument {
    pub note_id: String,
    pub title: String,
    pub body: String,
    pub revision: i64,
    pub source_kind: String,
    pub source_hash: Option<String>,
    pub updated_at: String,
    pub knowledge_items: Vec<KnowledgeItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocketKnowledgeContext {
    pub workspace_id: String,
    pub documents: Vec<DocketKnowledgeDocument>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphNode {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub status: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphEdge {
    pub id: String,
    pub from: String,
    pub to: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GraphData {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    pub imported: usize,
    pub skipped: usize,
    pub note_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportResult {
    pub exported: usize,
    pub directory: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateNoteInput {
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateNoteInput {
    pub note_id: String,
    pub title: String,
    pub body: String,
    pub base_revision: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteIdInput {
    pub note_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrganizeNoteInput {
    pub note_id: String,
    pub profile_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteChatTurn {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteChatInput {
    pub note_id: String,
    pub profile_id: String,
    pub question: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteChatMessage {
    pub id: String,
    pub note_id: String,
    pub role: String,
    pub content: String,
    pub note_revision: i64,
    pub profile_id: Option<String>,
    pub profile_name: String,
    pub model: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteChatResult {
    pub answer: String,
    pub note_id: String,
    pub note_revision: i64,
    pub profile_id: String,
    pub profile_name: String,
    pub model: String,
    pub user_message: NoteChatMessage,
    pub assistant_message: NoteChatMessage,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProposalItemInput {
    pub item_id: String,
    pub title: String,
    pub body: String,
    pub selected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyProposalInput {
    pub proposal_id: String,
    pub item_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProposalIdInput {
    pub proposal_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateKnowledgeItemInput {
    pub item_id: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteModelProfileInput {
    pub profile_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchInput {
    pub query: String,
    pub limit: Option<usize>,
}
