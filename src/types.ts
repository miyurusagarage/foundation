export type ISODate = string;

export interface McpActivity {
  sequence: number;
  tool: string;
  mutating: boolean;
}

export interface Workspace {
  id: string;
  name: string;
  createdAt: ISODate;
  updatedAt: ISODate;
  dataPath: string;
}

export type ActorKind = "user" | "import" | "model" | "mcp" | "system";

export interface ActorRef {
  id: string;
  kind: ActorKind;
  name: string;
}

export type SourceKind = "manual" | "markdown_import" | "mcp" | "model" | "system";

export interface SourceRef {
  id: string;
  kind: SourceKind;
  title: string;
  path?: string;
  checksum?: string;
  createdAt: ISODate;
}

export type NoteStatus = "active" | "archived";

export interface NoteSummary {
  id: string;
  workspaceId: string;
  title: string;
  excerpt: string;
  revision: number;
  status: NoteStatus;
  tags: string[];
  knowledgeCount: number;
  backlinksCount: number;
  pinned?: boolean;
  sourceKind?: SourceKind;
  noteKind: "note" | "journal" | "system";
  entryDate?: string;
  createdAt: ISODate;
  updatedAt: ISODate;
}

export interface Revision {
  id: string;
  noteId: string;
  number: number;
  title: string;
  body: string;
  actor: ActorRef;
  source?: SourceRef;
  createdAt: ISODate;
}

export type KnowledgeKind =
  | "person"
  | "project"
  | "decision"
  | "task"
  | "claim"
  | "concept"
  | "relation"
  | "organization"
  | "place"
  | "entity"
  | "open_loop"
  | "contradiction";

export type KnowledgeStatus = "active" | "open" | "done" | "stale" | "archived" | "dismissed";

export interface ProvenanceRef {
  actor: ActorRef;
  sourceNoteId?: string;
  sourceRevision?: number;
  sourceExcerpt?: string;
  modelProfileId?: string;
  proposalId?: string;
  createdAt: ISODate;
}

export type TaskImpact = "medium" | "high";

export interface KnowledgeItem {
  id: string;
  workspaceId: string;
  kind: KnowledgeKind;
  title: string;
  body: string;
  status: KnowledgeStatus;
  tags: string[];
  dueAt?: ISODate;
  category?: string;
  /** Task impact; absent means low. */
  impact?: TaskImpact;
  taskSortOrder?: number;
  completedAt?: ISODate;
  confidence?: number;
  provenance: ProvenanceRef;
  createdAt: ISODate;
  updatedAt: ISODate;
}

export interface InboxItem {
  id: string;
  workspaceId: string;
  body: string;
  status: "open" | "routed" | "archived";
  inboxNoteId?: string;
  inboxNoteRevision?: number;
  routedKind?: "task" | "note" | "journal";
  routedId?: string;
  actorKind?: ActorKind;
  actorId?: string;
  provenance?: string;
  createdAt: ISODate;
  updatedAt: ISODate;
}

export type RelationKind =
  | "mentions"
  | "belongs_to"
  | "depends_on"
  | "decided_for"
  | "caused"
  | "supports"
  | "contradicts"
  | "related_to"
  | "follow_up";

export interface Relation {
  id: string;
  workspaceId: string;
  fromId: string;
  fromType: "note" | "knowledge";
  toId: string;
  toType: "note" | "knowledge";
  kind: RelationKind;
  label?: string;
  provenance: ProvenanceRef;
  createdAt: ISODate;
}

export type ProposalStatus = "pending" | "applied" | "rejected";

export interface ProposalItem {
  id: string;
  proposalId: string;
  kind: KnowledgeKind;
  title: string;
  body: string;
  selected: boolean;
  confidence: number;
  status?: KnowledgeStatus;
  dueAt?: ISODate;
  category?: string;
  sourceExcerpt?: string;
  relationTargetIds?: string[];
}

export interface Proposal {
  id: string;
  workspaceId: string;
  noteId: string;
  noteRevision: number;
  profileId?: string;
  profileName?: string;
  summary: string;
  status: ProposalStatus;
  items: ProposalItem[];
  createdAt: ISODate;
  reviewedAt?: ISODate;
}

export interface NoteLink {
  id: string;
  title: string;
  relationKind: RelationKind;
  objectType: "note" | "knowledge";
}

export interface NoteDetail extends Omit<NoteSummary, "excerpt"> {
  body: string;
  source?: SourceRef;
  revisions: Revision[];
  backlinks: NoteLink[];
  outgoingLinks: NoteLink[];
  knowledgeItems: KnowledgeItem[];
  pendingProposal?: Proposal;
}

export interface SearchResult {
  kind: string;
  id: string;
  noteId: string;
  title: string;
  excerpt: string;
  score: number;
  updatedAt: ISODate;
}

export interface QuickCaptureShortcutInfo {
  shortcut: string;
  label: string;
  usesRequestedSequence: boolean;
  detail?: string;
}

export type ModelProviderKind =
  | "local_rules"
  | "openai_compatible"
  | "openai_chatgpt"
  | "claude_code"
  | "openai"
  | "anthropic"
  | "ollama"
  | "lm_studio";

export type ClaudeEffort = "low" | "medium" | "high" | "xhigh" | "max";

export type VisionSupportStatus = "unknown" | "supported" | "unsupported";

export type VisionLocality = "on_device" | "loopback" | "remote" | "unknown";

export interface VisionCapability {
  status: VisionSupportStatus;
  profileFingerprint?: string;
  locality: VisionLocality;
  endpointLabel?: string;
  accountLabel?: string;
  verifiedAt?: ISODate;
  message?: string;
  mediaTypes?: string[];
  maxBytes?: number;
}

export interface SourceAsset {
  id: string;
  mediaType: string;
  byteLength: number;
  sha256: string;
  origin: string;
  createdAt: ISODate;
  width?: number;
  height?: number;
  status?: string;
}

export interface SourceAssetData {
  asset: SourceAsset;
  dataUrl: string;
}

export interface VisionConsent {
  granted: boolean;
  mode?: "once" | "persistent";
  profileFingerprint: string;
  grantedAt: ISODate;
}

export interface ScreenshotAnalysis {
  id: string;
  assetId: string;
  profileId: string;
  status?: string;
  caption: string;
  description: string;
  ocrText: string;
  error?: string;
  createdAt: ISODate;
  completedAt?: ISODate;
  searchTerms?: string[];
  profileFingerprint?: string;
  noteId?: string;
  baseRevision?: number;
}

export interface ModelProfile {
  id: string;
  workspaceId?: string;
  name: string;
  providerKind: ModelProviderKind;
  baseUrl: string;
  model: string;
  apiKeyEnv?: string;
  credentialKind?: "none" | "env" | "keyring" | "legacy_keyring" | "oauth" | "external";
  hasApiKey?: boolean;
  hasCredential?: boolean;
  effort: ClaudeEffort;
  temperature: number;
  maxTokens: number;
  jsonMode: boolean;
  isDefault: boolean;
  systemPrompt?: string;
  vision?: VisionCapability;
  createdAt: ISODate;
  updatedAt: ISODate;
}

export interface ModelProfileInput {
  id?: string;
  name: string;
  providerKind: ModelProviderKind;
  baseUrl: string;
  model: string;
  apiKeyEnv?: string;
  apiKey?: string;
  clearApiKey?: boolean;
  effort: ClaudeEffort;
  temperature: number;
  maxTokens: number;
  jsonMode: boolean;
  isDefault: boolean;
  systemPrompt?: string;
  customHeaders?: Record<string, string>;
}

export interface ModelTestResult {
  ok: boolean;
  profileId: string;
  model?: string;
  latencyMs?: number;
  message: string;
}

export interface NoteChatTurn {
  role: "user" | "assistant";
  content: string;
}

export interface NoteChatMessage extends NoteChatTurn {
  id: string;
  noteId: string;
  noteRevision: number;
  profileId?: string;
  profileName: string;
  model: string;
  createdAt: ISODate;
}

export interface NoteChatResult {
  answer: string;
  noteId: string;
  noteRevision: number;
  profileId: string;
  profileName: string;
  model: string;
  userMessage: NoteChatMessage;
  assistantMessage: NoteChatMessage;
}

export interface OpenAiChatGptStatus {
  state: "disconnected" | "connected" | "expired";
  accountLabel?: string;
  expiresAt?: ISODate;
}

export type ClaudeCodeConnectionState =
  | "unavailable"
  | "signedOut"
  | "signedIn"
  | "verified"
  | "invalid"
  | "error";

export interface ClaudeCodeStatus {
  state: ClaudeCodeConnectionState;
  accountLabel?: string;
  authMethod?: string;
  cliVersion?: string;
  message?: string;
}

export interface InsightItem {
  id: string;
  title: string;
  detail: string;
  severity: "info" | "attention" | "high";
  knowledgeItemIds: string[];
  sourceNoteIds: string[];
  detectedAt: ISODate;
}

export interface Insights {
  openLoops: InsightItem[];
  staleItems: InsightItem[];
  contradictions: InsightItem[];
}

export interface GraphNode {
  id: string;
  objectType: "note" | "knowledge";
  kind: KnowledgeKind | "note";
  title: string;
  status?: KnowledgeStatus | NoteStatus;
  relationCount: number;
}

export interface GraphEdge {
  id: string;
  fromId: string;
  toId: string;
  kind: RelationKind;
  label?: string;
}

export interface GraphData {
  nodes: GraphNode[];
  edges: GraphEdge[];
}

export interface McpToolInfo {
  name: string;
  description: string;
  readOnly: boolean;
}

export interface McpInfo {
  endpointUrl: string;
  dataPath: string;
  installCommand: string;
  configSnippet: string;
  configured: boolean;
  configurationState: "configured" | "legacy_http" | "wrong_command" | "wrong_data" | "disabled" | "invalid" | "unreadable" | "binary_missing" | "unavailable" | "missing";
  running: boolean;
  runtimeError?: string | null;
  serverName?: string;
  version?: string;
  tools?: McpToolInfo[];
}

export interface BootstrapResponse {
  workspace: Workspace;
  notes: NoteSummary[];
  inboxItems: InboxItem[];
  knowledgeItems: KnowledgeItem[];
  relations: Relation[];
  proposals: Proposal[];
  modelProfiles: ModelProfile[];
  insights: Insights;
  mcp: McpInfo;
}

export interface ImportResult {
  importedCount: number;
  noteIds: string[];
  cancelled?: boolean;
}

export interface ExportResult {
  exportedCount: number;
  path?: string;
  cancelled?: boolean;
}

export interface DeleteResult {
  deleted: boolean;
  id: string;
}

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown;
  }
}
