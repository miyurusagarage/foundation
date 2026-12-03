import { invoke } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";
import { mockInvoke, type CommandArgs } from "./mock";
import type {
  BootstrapResponse,
  ClaudeCodeStatus,
  DeleteResult,
  ExportResult,
  GraphData,
  ImportResult,
  InboxItem,
  KnowledgeItem,
  KnowledgeStatus,
  McpActivity,
  McpInfo,
  ModelProfile,
  ModelProfileInput,
  ModelProviderKind,
  ModelTestResult,
  NoteChatMessage,
  NoteChatResult,
  NoteDetail,
  NoteLink,
  NoteSummary,
  Proposal,
  ProposalItem,
  QuickCaptureShortcutInfo,
  Relation,
  Revision,
  ScreenshotAnalysis,
  SearchResult,
  SourceAsset,
  SourceAssetData,
  VisionCapability,
  VisionConsent,
  OpenAiChatGptStatus,
  TaskImpact
} from "./types";
import type {
  CanvasProject,
  CanvasSourceFile,
  FoundationAppDescriptor,
  FoundationDesktopBootstrap,
  GeneratedAppRequestContext
} from "./foundation";

export const runningInTauri = typeof window !== "undefined" && Boolean(window.__TAURI_INTERNALS__);

async function command<T>(name: string, args?: CommandArgs): Promise<T> {
  return runningInTauri ? invoke<T>(name, args) : mockInvoke<T>(name, args);
}

const NOW_STATE_EVENT = "foundation:now-state";
// Events reach every window, the sender included; the sender already has the change.
const windowInstanceId = Math.random().toString(36).slice(2);

export function publishNowState(state: unknown) {
  if (!runningInTauri) return;
  void emit(NOW_STATE_EVENT, { source: windowInstanceId, state }).catch(() => undefined);
}

export async function onNowState(callback: (state: unknown) => void) {
  if (!runningInTauri) return () => {};
  return listen<{ source: string; state: unknown }>(NOW_STATE_EVENT, (event) => {
    if (event.payload.source !== windowInstanceId) callback(event.payload.state);
  });
}

function unwrap<T>(value: T | Record<string, T>, key: string): T {
  if (value && typeof value === "object" && key in value) {
    return (value as Record<string, T>)[key];
  }
  return value as T;
}

export const docket = {
  async bootstrap() {
    return normalizeBootstrap(await command<unknown>("bootstrap"));
  },

  async getNote(noteId: string) {
    return normalizeNoteDetail(await command<unknown>("get_note", { input: { noteId } }));
  },

  search: (query: string, limit = 12) =>
    command<SearchResult[]>("search", { input: { query, limit } }),

  async createNote(title: string, body: string) {
    return normalizeNoteDetail(await command<unknown>("create_note", { input: { title, body } }));
  },

  async getOrCreateJournalEntry(entryDate: string) {
    return normalizeNoteDetail(await command<unknown>("get_or_create_journal_entry", { input: { entryDate } }));
  },

  async createTask(title: string, body = "", dueAt?: string, category?: string, impact?: TaskImpact) {
    const response = await command<unknown>("create_task", { input: { title, body, dueAt, category, impact } });
    return normalizeKnowledgeItem(unwrap(response as KnowledgeItem | { task: KnowledgeItem }, "task"));
  },

  async updateTask(input: { taskId: string; title: string; body: string; dueAt?: string; category?: string; impact?: TaskImpact; status: KnowledgeStatus }) {
    const response = await command<unknown>("update_task", { input });
    return normalizeKnowledgeItem(unwrap(response as KnowledgeItem | { task: KnowledgeItem }, "task"));
  },

  async reorderTasks(taskIds: string[]) {
    const response = await command<unknown[]>("reorder_tasks", { input: { taskIds } });
    return response.map((task) => normalizeKnowledgeItem(task));
  },

  async updateInboxItem(input: { itemId: string; status: InboxItem["status"]; routedKind?: InboxItem["routedKind"]; routedId?: string }) {
    const response = await command<unknown>("update_inbox_item", { input });
    return normalizeInboxItem(unwrap(response as InboxItem | { item: InboxItem }, "item"));
  },

  async routeInboxItem(input: { itemId: string; destinationKind: "task" | "note" | "journal" | "archive"; title?: string; body?: string; dueAt?: string; category?: string; entryDate?: string }) {
    const value = record(await command<unknown>("route_inbox_item", { input }));
    return {
      item: normalizeInboxItem(value.item),
      replayed: Boolean(value.replayed)
    };
  },

  async captureToInbox(body: string) {
    return normalizeNoteDetail(await command<unknown>("capture_to_inbox", { input: { body } }));
  },

  quickCaptureShortcutInfo: () =>
    command<QuickCaptureShortcutInfo>("quick_capture_shortcut_info"),

  showQuickCapture: () =>
    command<void>("show_quick_capture_window"),

  hideQuickCapture: () =>
    command<void>("hide_quick_capture_window"),

  // The Now window appears when Foundation is minimized, but only while Now holds something.
  setNowPipAvailable: (available: boolean) =>
    command<void>("set_now_pip_available", { available }),

  mainWindowVisibilityChanged: (visible: boolean) =>
    command<void>("main_window_visibility_changed", { visible }),

  restoreMainWindow: () =>
    command<void>("restore_main_window"),

  async onQuickCapture(callback: () => void) {
    if (!runningInTauri) return () => {};
    return listen("foundation:quick-capture", callback);
  },

  async onQuickCaptureSaved(callback: (noteId: string) => void) {
    if (!runningInTauri) return () => {};
    return listen<string>("docket:quick-capture-saved", (event) => callback(event.payload));
  },

  async updateNote(input: { noteId: string; title: string; body: string; baseRevision: number }) {
    return normalizeNoteDetail(await command<unknown>("update_note", { input }));
  },

  async createSourceAsset(input: { bytes: number[]; mediaType: string; origin: string }) {
    const response = await command<unknown>("create_source_asset", { input });
    return normalizeSourceAsset(unwrap(response as SourceAsset | { asset: SourceAsset }, "asset"));
  },

  async getSourceAssetDataUrl(assetId: string) {
    const response = record(await command<unknown>("get_source_asset_data_url", { input: { assetId } }));
    return {
      asset: normalizeSourceAsset(response.asset),
      dataUrl: stringValue(response.dataUrl)
    } satisfies SourceAssetData;
  },

  async verifyVisionProfile(profileId: string) {
    const response = await command<unknown>("verify_vision_profile", { input: { profileId } });
    return normalizeModelProfile(unwrap(response as ModelProfile | { profile: ModelProfile }, "profile"));
  },

  async analyzeScreenshot(input: {
    assetId: string;
    profileId: string;
    noteId?: string;
    baseRevision?: number;
    surroundingText?: string;
    consent: VisionConsent;
  }) {
    const response = await command<unknown>("analyze_screenshot", { input });
    return normalizeScreenshotAnalysis(unwrap(response as ScreenshotAnalysis | { analysis: ScreenshotAnalysis }, "analysis"));
  },

  async getScreenshotAnalysis(analysisId: string) {
    const response = await command<unknown>("get_screenshot_analysis", { input: { analysisId } });
    return normalizeScreenshotAnalysis(unwrap(response as ScreenshotAnalysis | { analysis: ScreenshotAnalysis }, "analysis"));
  },

  archiveNote: (noteId: string) => command<DeleteResult | null>("archive_note", { input: { noteId } }),

  async listArchivedNotes() {
    return (await command<unknown[]>("list_archived_notes")).map((note) => normalizeNoteSummary(note));
  },

  async restoreNote(noteId: string) {
    return normalizeNoteDetail(await command<unknown>("restore_note", { input: { noteId } }));
  },

  async organizeNote(noteId: string, profileId?: string) {
    return normalizeProposal(await command<unknown>("organize_note", { input: { noteId, profileId } }));
  },

  chatWithNote: (input: { noteId: string; profileId: string; question: string }) =>
    command<NoteChatResult>("chat_with_note", { input }),

  listNoteChatMessages: (noteId: string) =>
    command<NoteChatMessage[]>("list_note_chat_messages", { input: { noteId } }),

  async updateProposalItem(input: { itemId: string; title: string; body: string; selected: boolean }) {
    const response = await command<ProposalItem | { item: ProposalItem }>("update_proposal_item", { input });
    return normalizeProposalItem(unwrap(response, "item"));
  },

  applyProposal: (proposalId: string, itemIds: string[]) =>
    command<unknown>("apply_proposal", { input: { proposalId, itemIds } }),

  rejectProposal: (proposalId: string) =>
    command<unknown>("reject_proposal", { input: { proposalId } }),

  async updateKnowledgeItem(itemId: string, status: KnowledgeStatus) {
    const response = await command<KnowledgeItem | { item: KnowledgeItem }>("update_knowledge_item", { input: { itemId, status } });
    return normalizeKnowledgeItem(unwrap(response, "item"));
  },

  async saveModelProfile(input: ModelProfileInput) {
    const providerKind = (["openai", "lm_studio"] as ModelProviderKind[]).includes(input.providerKind)
      ? "openai_compatible"
      : input.providerKind;
    const response = await command<ModelProfile | { profile: ModelProfile }>("save_model_profile", { input: { ...input, providerKind } });
    return normalizeModelProfile(unwrap(response, "profile"));
  },

  deleteModelProfile: (profileId: string) =>
    command<DeleteResult>("delete_model_profile", { input: { profileId } }),

  testModelProfile: (profileId: string) =>
    command<ModelTestResult>("test_model_profile", { input: { profileId } }),

  getOpenAiChatGptStatus: () =>
    command<OpenAiChatGptStatus>("get_openai_chatgpt_status"),

  connectOpenAiChatGpt: () =>
    command<OpenAiChatGptStatus>("connect_openai_chatgpt"),

  disconnectOpenAiChatGpt: () =>
    command<OpenAiChatGptStatus>("disconnect_openai_chatgpt"),

  async importMarkdown() {
    const raw = await command<unknown>("import_markdown_dialog");
    if (raw == null) return { importedCount: 0, noteIds: [], cancelled: true };
    const value = record(raw);
    return {
      importedCount: numberValue(value.importedCount ?? value.imported),
      noteIds: stringArray(value.noteIds),
      cancelled: Boolean(value.cancelled)
    } satisfies ImportResult;
  },
  async exportWorkspace() {
    const raw = await command<unknown>("export_workspace_dialog");
    if (raw == null) return { exportedCount: 0, cancelled: true };
    const value = record(raw);
    return {
      exportedCount: numberValue(value.exportedCount ?? value.exported),
      path: stringValue(value.path ?? value.directory) || undefined,
      cancelled: Boolean(value.cancelled)
    } satisfies ExportResult;
  },
  async getGraph() {
    return normalizeGraph(await command<unknown>("get_graph"));
  },
  async mcpInfo() {
    return normalizeMcpInfo(await command<unknown>("mcp_info"));
  },
  async startMcpService() {
    return normalizeMcpInfo(await command<unknown>("start_mcp_service"));
  },
  async onMcpActivity(callback: (activity: McpActivity) => void) {
    if (!runningInTauri) return () => {};
    return listen<McpActivity>("docket:mcp-activity", (event) => callback(event.payload));
  }
};

export const models = {
  claudeCodeStatus: () =>
    command<ClaudeCodeStatus>("claude_code_status"),

  connectClaudeCode: () =>
    command<ClaudeCodeStatus>("connect_claude_code"),

  verifyClaudeCode: () =>
    command<ClaudeCodeStatus>("verify_claude_code")
};

function mediaTypeFor(file: CanvasSourceFile) {
  switch (file.language) {
    case "html": return "text/html";
    case "css": return "text/css";
    case "javascript": return "text/javascript";
    case "typescript": return "text/typescript";
    case "json": return "application/json";
    case "markdown": return "text/markdown";
    default: return "text/plain";
  }
}

export const foundation = {
  bootstrap: () =>
    command<FoundationDesktopBootstrap>("foundation_bootstrap"),

  getProject: (projectId: string) =>
    command<CanvasProject>("foundation_get_project", { projectId }),

  createProject: (name: string, description: string) =>
    command<CanvasProject>("foundation_create_project", {
      input: { name, description }
    }),

  updateProject: (input: {
    projectId: string;
    name: string;
    description: string;
    baseRevision: number;
  }) =>
    command<CanvasProject>("foundation_update_project", { input }),

  saveFile: (projectId: string, file: CanvasSourceFile) =>
    command<CanvasProject>("foundation_put_project_file", {
      input: {
        projectId,
        path: file.path,
        content: file.content,
        mediaType: mediaTypeFor(file),
        baseRevision: file.revision
      }
    }),

  saveManifest: (projectId: string, manifest: FoundationAppDescriptor) =>
    command<CanvasProject>("foundation_save_manifest", {
      input: { projectId, manifest }
    }),

  buildProject: (projectId: string) =>
    command<CanvasProject>("foundation_build_project", {
      input: { projectId }
    }),

  installProject: (
    projectId: string,
    releaseId: string,
    capabilityIds: string[]
  ) =>
    command<CanvasProject>("foundation_install_project", {
      input: { projectId, releaseId, capabilityIds }
    }),

  generatedRequest: (context: GeneratedAppRequestContext) =>
    command<unknown>("foundation_generated_request", {
      input: {
        appId: context.appId,
        method: context.request.method,
        params: context.request.params
      }
    })
};

function normalizeBootstrap(raw: unknown): BootstrapResponse {
  const value = record(raw);
  const modelProfiles = array(value.modelProfiles).map(normalizeModelProfile);
  const profileNames = new Map(modelProfiles.map((profile) => [profile.id, profile.name]));
  const knowledgeItems = array(value.knowledgeItems).map(normalizeKnowledgeItem);
  const relations = array(value.relations).map(normalizeRelation);
  const proposals = array(value.proposals).map((proposal) => normalizeProposal(proposal, profileNames));
  const notes = array(value.notes).map((entry) => normalizeNoteSummary(entry, knowledgeItems, relations));
  return {
    workspace: value.workspace as BootstrapResponse["workspace"],
    notes,
    inboxItems: array(value.inboxItems).map(normalizeInboxItem),
    knowledgeItems,
    relations,
    proposals,
    modelProfiles,
    insights: normalizeInsights(value.insights),
    mcp: normalizeMcpInfo(value.mcp)
  };
}

function normalizeNoteSummary(raw: unknown, knowledge: KnowledgeItem[] = [], relations: Relation[] = []): NoteSummary {
  const value = record(raw);
  const id = stringValue(value.id);
  if ("knowledgeCount" in value && "status" in value) {
    return {
      ...(value as unknown as NoteSummary),
      noteKind: (stringValue(value.noteKind) || "note") as NoteSummary["noteKind"],
      entryDate: stringValue(value.entryDate) || undefined
    };
  }
  return {
    id,
    workspaceId: stringValue(value.workspaceId),
    title: stringValue(value.title) || "Untitled note",
    excerpt: stringValue(value.excerpt),
    revision: numberValue(value.revision, 1),
    status: Boolean(value.archived) ? "archived" : "active",
    tags: stringArray(value.tags),
    knowledgeCount: knowledge.filter((item) => item.provenance.sourceNoteId === id).length,
    backlinksCount: relations.filter((relation) => relation.toId === id || relation.fromId === id).length,
    pinned: Boolean(value.pinned),
    sourceKind: (stringValue(value.sourceKind) || "manual") as NoteSummary["sourceKind"],
    noteKind: (stringValue(value.noteKind) || "note") as NoteSummary["noteKind"],
    entryDate: stringValue(value.entryDate) || undefined,
    createdAt: stringValue(value.createdAt),
    updatedAt: stringValue(value.updatedAt)
  };
}

function normalizeNoteDetail(raw: unknown): NoteDetail {
  const value = record(raw);
  if (typeof value.body === "string" && Array.isArray(value.revisions)) return value as unknown as NoteDetail;
  const rawNote = record(value.note);
  const rawKnowledge = array(value.knowledgeItems).map(normalizeKnowledgeItem);
  const summary = normalizeNoteSummary(rawNote, rawKnowledge);
  const sourcePath = stringValue(rawNote.sourcePath);
  return {
    ...summary,
    body: stringValue(rawNote.body),
    source: sourcePath ? {
      id: `source_${summary.id}`,
      kind: stringValue(rawNote.sourceKind) === "markdown_import" ? "markdown_import" : "manual",
      title: sourcePath.split(/[\\/]/).pop() || sourcePath,
      path: sourcePath,
      checksum: stringValue(rawNote.sourceHash) || undefined,
      createdAt: summary.createdAt
    } : undefined,
    revisions: array(value.revisions).map(normalizeRevision),
    backlinks: array(value.backlinks).map((link) => normalizeNoteLink(link, "backlink")),
    outgoingLinks: array(value.outgoingLinks).map((link) => normalizeNoteLink(link, "outgoing")),
    knowledgeItems: rawKnowledge,
    pendingProposal: value.pendingProposal ? normalizeProposal(value.pendingProposal) : undefined,
    knowledgeCount: rawKnowledge.length,
    backlinksCount: array(value.backlinks).length
  };
}

function normalizeRevision(raw: unknown): Revision {
  const value = record(raw);
  if (value.actor && typeof value.actor === "object") return value as unknown as Revision;
  const kind = stringValue(value.actorKind) || "system";
  return {
    id: stringValue(value.id),
    noteId: stringValue(value.noteId),
    number: numberValue(value.number ?? value.revision, 1),
    title: stringValue(value.title),
    body: stringValue(value.body),
    actor: {
      id: stringValue(value.actorId) || kind,
      kind: (["user", "import", "model", "mcp", "system"].includes(kind) ? kind : "system") as Revision["actor"]["kind"],
      name: kind === "user" ? "You" : titleFromIdentifier(stringValue(value.actorId) || kind)
    },
    createdAt: stringValue(value.createdAt)
  };
}

function normalizeNoteLink(raw: unknown, direction: "backlink" | "outgoing"): NoteLink {
  const value = record(raw);
  if (value.objectType) return value as unknown as NoteLink;
  const targetId = direction === "backlink"
    ? stringValue(value.fromNoteId) || stringValue(value.id)
    : stringValue(value.toNoteId) || stringValue(value.id);
  return {
    id: targetId,
    title: direction === "backlink"
      ? stringValue(value.fromNoteTitle) || "Linked note"
      : stringValue(value.targetTitle) || "Linked note",
    relationKind: stringValue(value.relationType || "related_to") as NoteLink["relationKind"],
    objectType: "note"
  };
}

function taskImpactValue(kind: unknown, impact: unknown): TaskImpact | undefined {
  return stringValue(kind) === "task" && (impact === "medium" || impact === "high") ? impact : undefined;
}

function normalizeKnowledgeItem(raw: unknown): KnowledgeItem {
  const value = record(raw);
  const dueAt = stringValue(value.dueAt);
  const category = stringValue(value.category).trim();
  const impact = taskImpactValue(value.kind, value.impact);
  const completedAt = stringValue(value.completedAt);
  if (value.provenance && typeof value.provenance === "object") {
    return {
      ...(value as unknown as KnowledgeItem),
      dueAt: dueAt ? dueAt.slice(0, 10) : undefined,
      category: stringValue(value.kind) === "task" && category ? category : undefined,
      impact,
      taskSortOrder: numberValue(value.taskSortOrder, 0),
      completedAt: completedAt || undefined
    };
  }
  const noteId = stringValue(value.noteId);
  const createdAt = stringValue(value.createdAt);
  const rawProvenance = stringValue(value.provenance);
  const userAuthored = rawProvenance.startsWith("desktop:task-");
  return {
    id: stringValue(value.id),
    workspaceId: stringValue(value.workspaceId),
    kind: stringValue(value.kind || "concept") as KnowledgeItem["kind"],
    title: stringValue(value.title),
    body: stringValue(value.body),
    status: stringValue(value.status || "active") as KnowledgeItem["status"],
    tags: stringArray(value.tags),
    dueAt: dueAt ? dueAt.slice(0, 10) : undefined,
    category: stringValue(value.kind) === "task" && category ? category : undefined,
    impact,
    taskSortOrder: numberValue(value.taskSortOrder, 0),
    completedAt: completedAt || undefined,
    confidence: numberValue(value.confidence, 1),
    provenance: {
      actor: userAuthored
        ? { id: "local-user", kind: "user", name: "You" }
        : { id: "accepted-model-output", kind: "model", name: "Accepted model proposal" },
      sourceNoteId: noteId || undefined,
      sourceRevision: numberValue(value.sourceRevision, 1),
      proposalId: stringValue(value.proposalId) || undefined,
      createdAt
    },
    createdAt,
    updatedAt: stringValue(value.updatedAt) || createdAt
  };
}

function normalizeInboxItem(raw: unknown): InboxItem {
  const value = record(raw);
  return {
    id: stringValue(value.id),
    workspaceId: stringValue(value.workspaceId),
    body: stringValue(value.body),
    status: (stringValue(value.status) || "open") as InboxItem["status"],
    inboxNoteId: stringValue(value.inboxNoteId) || undefined,
    inboxNoteRevision: value.inboxNoteRevision == null ? undefined : numberValue(value.inboxNoteRevision),
    routedKind: (stringValue(value.routedToKind ?? value.routedKind) as InboxItem["routedKind"]) || undefined,
    routedId: stringValue(value.routedToId ?? value.routedId) || undefined,
    actorKind: (stringValue(value.actorKind) as InboxItem["actorKind"]) || undefined,
    actorId: stringValue(value.actorId) || undefined,
    provenance: stringValue(value.provenance) || undefined,
    createdAt: stringValue(value.createdAt),
    updatedAt: stringValue(value.updatedAt) || stringValue(value.createdAt)
  };
}

function normalizeRelation(raw: unknown): Relation {
  const value = record(raw);
  if (value.fromType && value.toType && value.kind) return value as unknown as Relation;
  const createdAt = stringValue(value.createdAt);
  return {
    id: stringValue(value.id),
    workspaceId: stringValue(value.workspaceId),
    fromId: stringValue(value.fromId),
    fromType: stringValue(value.fromKind) === "note" ? "note" : "knowledge",
    toId: stringValue(value.toId) || stringValue(value.toTitle),
    toType: stringValue(value.toKind) === "note" ? "note" : "knowledge",
    kind: stringValue(value.relationType || "related_to") as Relation["kind"],
    provenance: {
      actor: { id: "accepted-relation", kind: "model", name: "Accepted model proposal" },
      createdAt
    },
    createdAt
  };
}

function normalizeProposal(raw: unknown, profileNames = new Map<string, string>()): Proposal {
  const value = record(raw);
  if ("noteRevision" in value) return value as unknown as Proposal;
  const profileId = stringValue(value.profileId ?? value.modelProfileId);
  return {
    id: stringValue(value.id),
    workspaceId: stringValue(value.workspaceId),
    noteId: stringValue(value.noteId),
    noteRevision: numberValue(value.noteRevision ?? value.sourceRevision, 1),
    profileId: profileId || undefined,
    profileName: profileNames.get(profileId),
    summary: stringValue(value.summary) || "Knowledge proposal ready for review.",
    status: stringValue(value.status || "pending") as Proposal["status"],
    items: array(value.items).map(normalizeProposalItem),
    createdAt: stringValue(value.createdAt),
    reviewedAt: stringValue(value.reviewedAt || value.updatedAt) || undefined
  };
}

function normalizeProposalItem(raw: unknown): ProposalItem {
  const value = record(raw);
  const kind = stringValue(value.kind || "concept") as ProposalItem["kind"];
  const category = stringValue(value.category || record(value.metadata).category).trim();
  return {
    id: stringValue(value.id),
    proposalId: stringValue(value.proposalId),
    kind,
    title: stringValue(value.title),
    body: stringValue(value.body),
    selected: value.selected !== false,
    confidence: numberValue(value.confidence, .5),
    category: kind === "task" && category ? category : undefined,
    sourceExcerpt: stringValue(value.sourceExcerpt) || undefined
  };
}

function normalizeModelProfile(raw: unknown): ModelProfile {
  const value = record(raw);
  const providerKind = stringValue(value.providerKind || "openai_compatible") as ModelProfile["providerKind"];
  const accountBacked = providerKind === "openai_chatgpt" || providerKind === "claude_code";
  const effort = stringValue(value.effort);
  const rawVision = value.vision ?? value.visionCapability ?? value.visionSupport;
  const vision = rawVision == null && !value.profileFingerprint && !value.visionLocality
    ? undefined
    : normalizeVisionCapability(rawVision ?? value);
  return {
    id: stringValue(value.id),
    workspaceId: stringValue(value.workspaceId) || undefined,
    name: stringValue(value.name),
    providerKind,
    baseUrl: stringValue(value.baseUrl),
    model: stringValue(value.model),
    apiKeyEnv: stringValue(value.apiKeyEnv) || undefined,
    credentialKind: providerKind === "openai_chatgpt"
      ? "oauth"
      : providerKind === "claude_code"
        ? "external"
        : stringValue(value.credentialKind || "none") as ModelProfile["credentialKind"],
    hasApiKey: accountBacked ? false : Boolean(value.hasApiKey ?? value.hasSecret),
    hasCredential: accountBacked ? Boolean(value.hasCredential ?? value.hasSecret) : true,
    effort: (["low", "medium", "high", "xhigh", "max"] as string[]).includes(effort)
      ? effort as ModelProfile["effort"]
      : "high",
    temperature: numberValue(value.temperature, .2),
    maxTokens: numberValue(value.maxTokens, 2400),
    jsonMode: value.jsonMode !== false,
    isDefault: Boolean(value.isDefault),
    systemPrompt: stringValue(value.systemPrompt) || undefined,
    vision,
    createdAt: stringValue(value.createdAt),
    updatedAt: stringValue(value.updatedAt)
  };
}

function normalizeVisionCapability(raw: unknown): VisionCapability {
  const value = typeof raw === "string" ? { status: raw } : record(raw);
  const status = stringValue(value.status ?? value.support ?? value.visionStatus);
  const locality = stringValue(value.locality ?? value.visionLocality);
  return {
    status: status === "supported" || status === "verified"
      ? "supported"
      : status === "unsupported"
        ? "unsupported"
        : "unknown",
    profileFingerprint: stringValue(value.profileFingerprint ?? value.fingerprint) || undefined,
    locality: locality === "local" ? "loopback" : (["on_device", "loopback", "remote"] as string[]).includes(locality)
      ? locality as VisionCapability["locality"]
      : "unknown",
    endpointLabel: stringValue(value.endpointLabel ?? value.endpoint) || undefined,
    accountLabel: stringValue(value.accountLabel ?? value.account) || undefined,
    verifiedAt: stringValue(value.verifiedAt) || undefined,
    message: stringValue(value.message ?? value.error) || undefined,
    mediaTypes: stringArray(value.mediaTypes ?? value.supportedMediaTypes),
    maxBytes: value.maxBytes == null ? undefined : numberValue(value.maxBytes)
  };
}

function normalizeSourceAsset(raw: unknown): SourceAsset {
  const value = record(raw);
  return {
    id: stringValue(value.id ?? value.assetId),
    mediaType: stringValue(value.mediaType ?? value.mimeType),
    byteLength: numberValue(value.byteLength ?? value.size),
    sha256: stringValue(value.sha256 ?? value.digest),
    origin: stringValue(value.origin || "clipboard"),
    createdAt: stringValue(value.createdAt),
    width: value.width == null ? undefined : numberValue(value.width),
    height: value.height == null ? undefined : numberValue(value.height),
    status: stringValue(value.status) || undefined
  };
}

function normalizeScreenshotAnalysis(raw: unknown): ScreenshotAnalysis {
  const value = record(raw);
  return {
    id: stringValue(value.id ?? value.analysisId),
    assetId: stringValue(value.assetId),
    profileId: stringValue(value.profileId),
    status: stringValue(value.status) || undefined,
    caption: stringValue(value.caption),
    description: stringValue(value.description),
    ocrText: stringValue(value.ocrText ?? value.ocr),
    error: stringValue(value.error ?? value.message) || undefined,
    createdAt: stringValue(value.createdAt),
    completedAt: stringValue(value.completedAt) || undefined,
    searchTerms: stringArray(value.searchTerms),
    profileFingerprint: stringValue(value.profileFingerprint) || undefined,
    noteId: stringValue(value.noteId) || undefined,
    baseRevision: value.baseRevision == null ? undefined : numberValue(value.baseRevision)
  };
}

function normalizeInsights(raw: unknown): BootstrapResponse["insights"] {
  const value = record(raw);
  const convert = (entry: unknown, severity: "info" | "attention" | "high") => {
    const item = record(entry);
    if (item.detail && Array.isArray(item.knowledgeItemIds)) return item as unknown as BootstrapResponse["insights"]["openLoops"][number];
    return {
      id: stringValue(item.id),
      title: stringValue(item.title),
      detail: stringValue(item.body) || "Review this accepted knowledge item.",
      severity,
      knowledgeItemIds: [stringValue(item.id)].filter(Boolean),
      sourceNoteIds: [stringValue(item.noteId)].filter(Boolean),
      detectedAt: stringValue(item.updatedAt || item.createdAt)
    };
  };
  return {
    openLoops: array(value.openLoops).map((entry) => convert(entry, "attention")),
    staleItems: array(value.staleItems).map((entry) => convert(entry, "attention")),
    contradictions: array(value.contradictions).map((entry) => convert(entry, "high"))
  };
}

function normalizeGraph(raw: unknown): GraphData {
  const value = record(raw);
  const rawEdges = array(value.edges).map(record);
  const edges = rawEdges.map((edge) => ({
    id: stringValue(edge.id),
    fromId: stringValue(edge.fromId ?? edge.from),
    toId: stringValue(edge.toId ?? edge.to),
    kind: stringValue(edge.kind ?? edge.label ?? "related_to") as GraphData["edges"][number]["kind"],
    label: stringValue(edge.label) || undefined
  }));
  const nodes = array(value.nodes).map((entry) => {
    const node = record(entry);
    if (node.objectType) return node as unknown as GraphData["nodes"][number];
    const id = stringValue(node.id);
    const kind = stringValue(node.kind || "concept");
    return {
      id,
      objectType: kind === "note" ? "note" as const : "knowledge" as const,
      kind: kind as GraphData["nodes"][number]["kind"],
      title: stringValue(node.title ?? node.label),
      status: stringValue(node.status) as GraphData["nodes"][number]["status"],
      relationCount: edges.filter((edge) => edge.fromId === id || edge.toId === id).length
    };
  });
  return { nodes, edges };
}

function normalizeMcpInfo(raw: unknown): McpInfo {
  const value = record(raw);
  if (value.tools && value.configSnippet) return value as unknown as McpInfo;
  const endpointUrl = stringValue(value.endpointUrl) || "http://127.0.0.1:43117/mcp";
  const dataPath = stringValue(value.dataPath);
  return {
    endpointUrl,
    dataPath,
    installCommand: stringValue(value.installCommand),
    configSnippet: stringValue(value.configSnippet) || `[mcp_servers.docket]\nurl = "${endpointUrl}"`,
    configured: Boolean(value.configured),
    configurationState: (stringValue(value.configurationState) || "missing") as McpInfo["configurationState"],
    running: Boolean(value.running),
    runtimeError: stringValue(value.runtimeError) || null,
    serverName: "docket",
    tools: [
      { name: "status", description: "Inspect workspace and model status.", readOnly: true },
      { name: "list", description: "List local notes.", readOnly: true },
      { name: "search", description: "Search notes and accepted knowledge.", readOnly: true },
      { name: "get", description: "Read a note with revisions and links.", readOnly: true },
      { name: "create", description: "Create a Markdown note.", readOnly: false },
      { name: "update", description: "Update a note with revision checks.", readOnly: false },
      { name: "archive", description: "Archive a note while retaining local history.", readOnly: false },
      { name: "restore", description: "Restore an archived note.", readOnly: false },
      { name: "tasks", description: "List accepted task knowledge.", readOnly: true },
      { name: "context", description: "Read graph context.", readOnly: true },
      { name: "organize", description: "Create a reviewable model proposal.", readOnly: false },
      { name: "apply", description: "Accept selected proposal items.", readOnly: false },
      { name: "reject", description: "Reject a pending proposal.", readOnly: false }
    ]
  };
}

function record(value: unknown): Record<string, unknown> {
  return value && typeof value === "object" ? value as Record<string, unknown> : {};
}
function array(value: unknown): unknown[] { return Array.isArray(value) ? value : []; }
function stringArray(value: unknown): string[] { return Array.isArray(value) ? value.map(String) : []; }
function stringValue(value: unknown): string { return typeof value === "string" ? value : value == null ? "" : String(value); }
function numberValue(value: unknown, fallback = 0): number { const parsed = Number(value); return Number.isFinite(parsed) ? parsed : fallback; }
function titleFromIdentifier(value: string) { return value.replaceAll("_", " ").replaceAll("-", " ").replace(/\b\w/g, (letter) => letter.toUpperCase()); }
