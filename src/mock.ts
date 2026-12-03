import type {
  BootstrapResponse,
  ClaudeCodeStatus,
  DeleteResult,
  ExportResult,
  GraphData,
  ImportResult,
  InboxItem,
  KnowledgeItem,
  McpInfo,
  ModelProfile,
  ModelProfileInput,
  ModelTestResult,
  NoteChatMessage,
  NoteChatResult,
  NoteDetail,
  NoteSummary,
  OpenAiChatGptStatus,
  Proposal,
  Relation,
  ScreenshotAnalysis,
  SourceAsset,
  TaskImpact
} from "./types";
import { mockFoundationCommand } from "./foundation/mock";

const STORAGE_KEY = "docket.desktop.preview.v1";
const INBOX_SOURCE_PATH = "docket://inbox";
const TASKS_SOURCE_PATH = "docket://tasks";

function previewMcpConfigSnippet() {
  return `[mcp_servers.docket]\ncommand = "/Applications/Foundation.app/Contents/MacOS/docket-mcp"\nargs = ["--stdio", "--data-dir", "/Users/you/Library/Application Support/app.foundation.desktop"]`;
}

interface MockState {
  workspace: BootstrapResponse["workspace"];
  notes: Record<string, NoteDetail>;
  inboxItems: InboxItem[];
  knowledgeItems: KnowledgeItem[];
  relations: Relation[];
  proposals: Proposal[];
  modelProfiles: ModelProfile[];
  sourceAssets: Record<string, SourceAsset & { dataUrl: string }>;
  screenshotAnalyses: Record<string, ScreenshotAnalysis>;
  noteChatMessages: Record<string, NoteChatMessage[]>;
  openAiChatGpt: OpenAiChatGptStatus;
  claudeCode: ClaudeCodeStatus;
  insights: BootstrapResponse["insights"];
  mcp: McpInfo;
}

type CommandArgs = { input?: Record<string, unknown> } & Record<string, unknown>;

const daysAgo = (days: number) => new Date(Date.now() - days * 86_400_000).toISOString();
const localDateKey = (date = new Date()) => `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, "0")}-${String(date.getDate()).padStart(2, "0")}`;
const dateOffset = (days: number) => localDateKey(new Date(Date.now() + days * 86_400_000));
const validDateKey = (value: string) => {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(value)) return false;
  const [year, month, day] = value.split("-").map(Number);
  const parsed = new Date(year, month - 1, day);
  return parsed.getFullYear() === year && parsed.getMonth() === month - 1 && parsed.getDate() === day;
};
const taskCategory = (value: unknown) => String(value ?? "").trim() || undefined;
const taskImpact = (value: unknown): TaskImpact | undefined => {
  const impact = String(value ?? "").trim();
  if (!impact || impact === "low") return undefined;
  if (impact === "medium" || impact === "high") return impact;
  throw new Error("Task impact must be low, medium, or high.");
};
const userActor = { id: "actor_local_user", kind: "user" as const, name: "You" };
const modelActor = { id: "actor_model", kind: "model" as const, name: "Local organizer" };

function claudeCodeReady(status: ClaudeCodeStatus) {
  return status.state === "verified" && status.authMethod === "Claude subscription";
}

function modelEffort(value: unknown): ModelProfile["effort"] {
  return ["low", "medium", "high", "xhigh", "max"].includes(String(value))
    ? String(value) as ModelProfile["effort"]
    : "high";
}

function note(
  id: string,
  title: string,
  body: string,
  days: number,
  tags: string[] = []
): NoteDetail {
  const createdAt = daysAgo(days);
  const updatedAt = daysAgo(Math.max(0, days - 1));
  return {
    id,
    workspaceId: "workspace_personal",
    title,
    body,
    revision: 1,
    status: "active",
    tags,
    knowledgeCount: 0,
    backlinksCount: 0,
    noteKind: "note",
    revisions: [{
      id: `revision_${id}_1`,
      noteId: id,
      number: 1,
      title,
      body,
      actor: userActor,
      createdAt
    }],
    backlinks: [],
    outgoingLinks: [],
    knowledgeItems: [],
    createdAt,
    updatedAt
  };
}

function createSeedState(): MockState {
  const notes = [
    note(
      "note_principles",
      "Docket product principles",
      "# Docket product principles\n\nDocket owns truth. The knowledge store stays local, inspectable, and portable. Models can propose structure, but they never silently rewrite canonical knowledge.\n\n## Non-negotiables\n\n- Original sources remain available\n- Every accepted change has provenance\n- Search and export work without a model\n- Action belongs to Dispatch, not Docket",
      18,
      ["docket", "principles"]
    ),
    note(
      "note_helios",
      "Helios beta — Sarah call",
      "# Helios beta\n\nCall with Sarah. We are moving the beta to **July 15** and using the first two weeks for onboarding fixes, not new features.\n\nI need to send Sarah the revised timeline by Friday. Tom still needs to confirm legal sign-off. The old launch note says June 28 and should be treated as stale.",
      3,
      ["helios", "meeting"]
    ),
    note(
      "note_models",
      "Local model setup",
      "# Local model setup\n\nOllama is running on the workstation. Use an OpenAI-compatible endpoint where possible so the organizer contract stays provider-neutral. Test structured JSON output before making a profile the default.\n\nThe knowledge workflow must remain usable when the model server is stopped.",
      8,
      ["models", "local-ai"]
    ),
    note(
      "note_maya",
      "Conversation with Maya",
      "# Maya / research review\n\nMaya offered to review the retrieval study next Tuesday. Send her the current findings and the five difficult search examples before the call. She cares most about whether source excerpts remain visible.",
      5,
      ["research", "people"]
    ),
    note(
      "note_weekly",
      "Weekly review — open loops",
      "# Weekly review\n\n- Finish the Markdown export check\n- Decide whether graph labels should be editable\n- Archive the old launch positioning draft\n- Revisit the local embedding choice after the retrieval test",
      1,
      ["review"]
    )
  ];

  const today = localDateKey();
  const journalToday = note(
    "note_journal_today",
    `Journal · ${today}`,
    "This morning I want to finish one meaningful thing before letting the small work take over.",
    0,
    ["journal"]
  );
  journalToday.noteKind = "journal";
  journalToday.entryDate = today;
  notes.unshift(journalToday);

  const knowledgeItems: KnowledgeItem[] = [
    knowledge("knowledge_docket", "project", "Docket v0", "A local-first personal knowledge workspace with reviewed AI organization.", "active", "note_principles", 0),
    knowledge("knowledge_helios", "project", "Helios beta", "Beta launch is now planned for July 15, with onboarding work first.", "active", "note_helios", 3),
    knowledge("knowledge_sarah", "person", "Sarah", "Partner on the Helios beta timeline.", "active", "note_helios", 3),
    knowledge("knowledge_timeline", "decision", "Move Helios beta to July 15", "The previous June 28 target is superseded.", "active", "note_helios", 3),
    knowledge("knowledge_send_timeline", "task", "Send Sarah the revised timeline", "Share the July plan and onboarding-first scope.", "open", "note_helios", 3, dateOffset(0), 0),
    knowledge("knowledge_legal", "task", "Confirm legal sign-off with Tom", "Get explicit approval before beta onboarding begins.", "open", "note_helios", 3, undefined, 1),
    knowledge("knowledge_maya", "person", "Maya", "Research reviewer focused on visible source evidence.", "active", "note_maya", 5),
    knowledge("knowledge_send_research", "task", "Send retrieval findings to Maya", "Include the five difficult search examples before Tuesday.", "open", "note_maya", 5, dateOffset(2), 2),
    knowledge("knowledge_export", "task", "Verify Markdown export", "Open an exported workspace without Docket and confirm notes remain readable.", "open", "note_weekly", 1, undefined, 3)
  ];

  const relations: Relation[] = [
    relation("rel_1", "knowledge_timeline", "knowledge_helios", "decided_for", "note_helios"),
    relation("rel_2", "knowledge_send_timeline", "knowledge_helios", "belongs_to", "note_helios"),
    relation("rel_3", "knowledge_send_timeline", "knowledge_sarah", "follow_up", "note_helios"),
    relation("rel_4", "knowledge_legal", "knowledge_helios", "belongs_to", "note_helios"),
    relation("rel_5", "knowledge_send_research", "knowledge_maya", "follow_up", "note_maya"),
    relation("rel_6", "note_principles", "knowledge_docket", "mentions", "note_principles", "note", "knowledge"),
    relation("rel_7", "note_helios", "knowledge_helios", "mentions", "note_helios", "note", "knowledge")
  ];

  const pendingProposal: Proposal = {
    id: "proposal_helios",
    workspaceId: "workspace_personal",
    noteId: "note_helios",
    noteRevision: 1,
    profileId: "profile_ollama",
    profileName: "Ollama · Qwen local",
    summary: "Found one changed launch decision, two people, and two concrete follow-ups.",
    status: "pending",
    createdAt: daysAgo(0),
    items: [
      {
        id: "proposal_item_launch",
        proposalId: "proposal_helios",
        kind: "decision",
        title: "Move the Helios beta to July 15",
        body: "The July 15 target replaces the earlier June 28 launch date.",
        selected: true,
        confidence: 0.96,
        sourceExcerpt: "We are moving the beta to July 15"
      },
      {
        id: "proposal_item_tom",
        proposalId: "proposal_helios",
        kind: "person",
        title: "Tom",
        body: "Owns confirmation of legal sign-off for the Helios beta.",
        selected: true,
        confidence: 0.91,
        sourceExcerpt: "Tom still needs to confirm legal sign-off"
      },
      {
        id: "proposal_item_stale",
        proposalId: "proposal_helios",
        kind: "claim",
        title: "June 28 launch date is stale",
        body: "An older note still contains the superseded June 28 date.",
        selected: true,
        confidence: 0.88,
        sourceExcerpt: "The old launch note says June 28"
      }
    ]
  };

  for (const item of knowledgeItems) {
    const sourceId = item.provenance.sourceNoteId;
    if (sourceId && notes.find((entry) => entry.id === sourceId)) {
      const sourceNote = notes.find((entry) => entry.id === sourceId)!;
      sourceNote.knowledgeItems.push(item);
      sourceNote.knowledgeCount += 1;
    }
  }

  const noteMap = Object.fromEntries(notes.map((entry) => [entry.id, entry]));
  noteMap.note_helios.pendingProposal = pendingProposal;

  return {
    workspace: {
      id: "workspace_personal",
      name: "Personal Docket",
      createdAt: daysAgo(30),
      updatedAt: daysAgo(0),
      dataPath: "~/Library/Application Support/com.docket.desktop/docket.sqlite3"
    },
    notes: noteMap,
    inboxItems: [{
      id: "inbox_preview_1",
      workspaceId: "workspace_personal",
      body: "Look into the signing issue before the next release build",
      status: "open",
      createdAt: daysAgo(0),
      updatedAt: daysAgo(0)
    }],
    knowledgeItems,
    relations,
    proposals: [pendingProposal],
    modelProfiles: [{
      id: "profile_local_rules",
      name: "Docket local rules",
      providerKind: "local_rules",
      baseUrl: "",
      model: "docket-local-rules",
      temperature: 0,
      maxTokens: 1600,
      jsonMode: true,
      isDefault: true,
      credentialKind: "none",
      hasApiKey: false,
      hasCredential: true,
      effort: "high",
      vision: {
        status: "unsupported",
        locality: "on_device",
        message: "The rules engine cannot inspect images."
      },
      createdAt: daysAgo(30),
      updatedAt: daysAgo(0)
    }, {
      id: "profile_ollama",
      name: "Ollama · Qwen local",
      providerKind: "ollama",
      baseUrl: "http://127.0.0.1:11434",
      model: "qwen3:8b",
      temperature: 0.2,
      maxTokens: 2400,
      jsonMode: true,
      isDefault: false,
      credentialKind: "none",
      hasApiKey: false,
      hasCredential: true,
      effort: "high",
      vision: {
        status: "supported",
        profileFingerprint: "preview-ollama-qwen3-8b-vision-v1",
        locality: "loopback",
        endpointLabel: "Ollama on this Mac",
        verifiedAt: daysAgo(2),
        mediaTypes: ["image/png", "image/jpeg"],
        maxBytes: 20 * 1024 * 1024
      },
      createdAt: daysAgo(9),
      updatedAt: daysAgo(2)
    }],
    sourceAssets: {},
    screenshotAnalyses: {},
    noteChatMessages: {},
    openAiChatGpt: {
      state: "disconnected"
    },
    claudeCode: {
      state: "signedOut",
      cliVersion: "2.1.220",
      message: "Claude Code is installed and ready to connect."
    },
    insights: {
      openLoops: [{
        id: "insight_open_1",
        title: "Two Helios follow-ups are still open",
        detail: "The timeline and legal sign-off both block a clean beta handoff.",
        severity: "attention",
        knowledgeItemIds: ["knowledge_send_timeline", "knowledge_legal"],
        sourceNoteIds: ["note_helios"],
        detectedAt: daysAgo(0)
      }, {
        id: "insight_open_2",
        title: "Maya needs the retrieval findings",
        detail: "Send the findings and five difficult examples before Tuesday.",
        severity: "info",
        knowledgeItemIds: ["knowledge_send_research"],
        sourceNoteIds: ["note_maya"],
        detectedAt: daysAgo(0)
      }],
      staleItems: [{
        id: "insight_stale_1",
        title: "An old Helios date is still in the vault",
        detail: "June 28 conflicts with the accepted July 15 decision.",
        severity: "attention",
        knowledgeItemIds: ["knowledge_timeline"],
        sourceNoteIds: ["note_helios"],
        detectedAt: daysAgo(0)
      }],
      contradictions: [{
        id: "insight_contradiction_1",
        title: "Helios has two launch dates",
        detail: "Review the July 15 proposal before treating the previous date as superseded.",
        severity: "high",
        knowledgeItemIds: ["knowledge_timeline"],
        sourceNoteIds: ["note_helios"],
        detectedAt: daysAgo(0)
      }]
    },
    mcp: {
      endpointUrl: "http://127.0.0.1:43117/mcp",
      dataPath: "~/Library/Application Support/app.foundation.desktop",
      installCommand: "",
      configSnippet: previewMcpConfigSnippet(),
      configured: false,
      configurationState: "missing",
      running: true,
      runtimeError: null,
      serverName: "docket",
      version: "0.1.0",
      tools: [
        { name: "search", description: "Search notes and accepted knowledge.", readOnly: true },
        { name: "get_note", description: "Read a note with provenance and links.", readOnly: true },
        { name: "create_note", description: "Create a Markdown note.", readOnly: false },
        { name: "update_note", description: "Update a note using revision checks.", readOnly: false },
        { name: "organize_note", description: "Create reviewed knowledge proposals.", readOnly: false }
      ]
    }
  };
}

function knowledge(
  id: string,
  kind: KnowledgeItem["kind"],
  title: string,
  body: string,
  status: KnowledgeItem["status"],
  sourceNoteId: string,
  days: number,
  dueAt?: string,
  taskSortOrder?: number,
  category?: string
): KnowledgeItem {
  return {
    id,
    workspaceId: "workspace_personal",
    kind,
    title,
    body,
    status,
    tags: [],
    dueAt,
    category: kind === "task" ? taskCategory(category) : undefined,
    taskSortOrder: kind === "task" ? taskSortOrder ?? 0 : undefined,
    confidence: 1,
    provenance: {
      actor: modelActor,
      sourceNoteId,
      sourceRevision: 1,
      createdAt: daysAgo(days)
    },
    createdAt: daysAgo(days),
    updatedAt: daysAgo(days)
  };
}

function relation(
  id: string,
  fromId: string,
  toId: string,
  kind: Relation["kind"],
  sourceNoteId: string,
  fromType: Relation["fromType"] = "knowledge",
  toType: Relation["toType"] = "knowledge"
): Relation {
  return {
    id,
    workspaceId: "workspace_personal",
    fromId,
    fromType,
    toId,
    toType,
    kind,
    provenance: { actor: modelActor, sourceNoteId, sourceRevision: 1, createdAt: daysAgo(0) },
    createdAt: daysAgo(0)
  };
}

function summary(entry: NoteDetail): NoteSummary {
  return {
    id: entry.id,
    workspaceId: entry.workspaceId,
    title: entry.title,
    excerpt: entry.body.replace(/[#*_`>\-\n]/g, " ").replace(/\s+/g, " ").trim().slice(0, 150),
    revision: entry.revision,
    status: entry.status,
    tags: entry.tags,
    knowledgeCount: entry.knowledgeCount,
    backlinksCount: entry.backlinksCount,
    pinned: entry.pinned,
    sourceKind: entry.sourceKind,
    noteKind: entry.noteKind,
    entryDate: entry.entryDate,
    createdAt: entry.createdAt,
    updatedAt: entry.updatedAt
  };
}

function uniqueMockNoteTitle(state: MockState, requested: string) {
  const activeTitles = new Set(Object.values(state.notes)
    .filter((entry) => entry.status !== "archived")
    .map((entry) => entry.title.toLowerCase()));
  if (!activeTitles.has(requested.toLowerCase())) return requested;
  for (let suffix = 2; suffix <= 10_000; suffix += 1) {
    const candidate = `${requested} ${suffix}`;
    if (!activeTitles.has(candidate.toLowerCase())) return candidate;
  }
  throw new Error("Could not allocate a unique note title.");
}

function appendMockTaskSource(state: MockState, title: string, dueAt: string | undefined, createdAt: string) {
  const sourceLine = `- **Task captured:** ${title}${dueAt ? ` (due ${dueAt})` : ""}`;
  let source = Object.values(state.notes).find((candidate) => candidate.noteKind === "system" && candidate.source?.path === TASKS_SOURCE_PATH);
  if (!source) {
    source = note(uid("note"), uniqueMockNoteTitle(state, "Task Inbox"), sourceLine, 0);
    source.noteKind = "system";
    source.sourceKind = "system";
    source.createdAt = createdAt;
    source.updatedAt = createdAt;
    source.revisions[0].createdAt = createdAt;
    source.source = {
      id: `source_${source.id}`,
      kind: "system",
      title: "Docket Tasks",
      path: TASKS_SOURCE_PATH,
      createdAt
    };
    state.notes[source.id] = source;
    return source;
  }
  source.body = `${source.body.trimEnd()}${source.body.trim() ? "\n" : ""}${sourceLine}`;
  source.revision += 1;
  source.updatedAt = createdAt;
  source.revisions.unshift({
    id: uid("revision"),
    noteId: source.id,
    number: source.revision,
    title: source.title,
    body: source.body,
    actor: userActor,
    createdAt
  });
  return source;
}

function readState(): MockState {
  const stored = localStorage.getItem(STORAGE_KEY);
  if (!stored) {
    const seed = createSeedState();
    writeState(seed);
    return seed;
  }
  try {
    const state = JSON.parse(stored) as MockState;
    state.inboxItems ??= [];
    let nextLegacyTaskOrder = Math.max(
      -1,
      ...state.knowledgeItems
        .filter((item) => item.kind === "task" && Number.isFinite(item.taskSortOrder))
        .map((item) => item.taskSortOrder as number)
    ) + 1;
    state.knowledgeItems.forEach((item) => {
      item.category = item.kind === "task" ? taskCategory(item.category) : undefined;
      if (item.kind === "task" && !Number.isFinite(item.taskSortOrder)) {
        item.taskSortOrder = nextLegacyTaskOrder;
        nextLegacyTaskOrder += 1;
      }
    });
    Object.values(state.notes).forEach((entry) => {
      const markedInbox = entry.source?.path === INBOX_SOURCE_PATH;
      if (markedInbox) {
        entry.noteKind = "system";
        entry.sourceKind = "system";
      } else if (entry.noteKind === "system" && entry.title.toLowerCase() === "task inbox") {
        entry.sourceKind = "system";
        entry.source = {
          id: entry.source?.id || `source_${entry.id}`,
          kind: "system",
          title: "Docket Tasks",
          path: TASKS_SOURCE_PATH,
          createdAt: entry.source?.createdAt || entry.createdAt
        };
      } else if (entry.noteKind === "system" && entry.title.toLowerCase() === "inbox") {
        // Older previews guessed system ownership from the title. Restore the
        // note instead of continuing to hide a user's ordinary Inbox note.
        entry.noteKind = "note";
      } else {
        entry.noteKind ??= entry.title.startsWith("Journal · ")
          ? "journal"
          : entry.title.toLowerCase() === "task inbox" ? "system" : "note";
      }
      if (entry.noteKind === "journal") entry.entryDate ??= entry.title.match(/^Journal · (\d{4}-\d{2}-\d{2})$/)?.[1];
    });
    state.noteChatMessages ??= {};
    state.sourceAssets ??= {};
    state.screenshotAnalyses ??= {};
    state.claudeCode ??= {
      state: "signedOut",
      cliVersion: "2.1.220",
      message: "Claude Code is installed and ready to connect."
    };
    state.mcp ??= createSeedState().mcp;
    state.mcp.configSnippet = previewMcpConfigSnippet();
    state.modelProfiles.forEach((profile) => {
      if (profile.providerKind === "openai_chatgpt") {
        profile.hasCredential = state.openAiChatGpt?.state === "connected";
      } else if (profile.providerKind === "claude_code") {
        profile.hasCredential = claudeCodeReady(state.claudeCode);
      }
      profile.effort ??= "high";
      if (profile.id === "profile_local_rules" && !profile.vision) {
        profile.vision = { status: "unsupported", locality: "on_device", message: "The rules engine cannot inspect images." };
      }
      if (profile.id === "profile_ollama" && !profile.vision) {
        profile.vision = {
          status: "supported",
          profileFingerprint: "preview-ollama-qwen3-8b-vision-v1",
          locality: "loopback",
          endpointLabel: "Ollama on this Mac",
          verifiedAt: daysAgo(2),
          mediaTypes: ["image/png", "image/jpeg"],
          maxBytes: 20 * 1024 * 1024
        };
      }
    });
    return state;
  } catch {
    const seed = createSeedState();
    writeState(seed);
    return seed;
  }
}

function writeState(state: MockState) {
  localStorage.setItem(STORAGE_KEY, JSON.stringify(state));
}

function nextTaskSortOrder(state: MockState) {
  const taskOrders = state.knowledgeItems
    .filter((item) => item.kind === "task" && Number.isFinite(item.taskSortOrder))
    .map((item) => item.taskSortOrder as number);
  return taskOrders.length ? Math.min(...taskOrders) - 1 : 0;
}

function uid(prefix: string) {
  const random = globalThis.crypto?.randomUUID?.() ?? Math.random().toString(36).slice(2);
  return `${prefix}_${random}`;
}

function input(args?: CommandArgs) {
  return args?.input ?? args ?? {};
}

export async function mockInvoke<T>(command: string, args?: CommandArgs): Promise<T> {
  const state = readState();
  const values = input(args);
  const foundationResult = mockFoundationCommand(command, values);
  if (foundationResult.handled) {
    if (foundationResult.error) throw new Error(foundationResult.error);
    return clone(foundationResult.value) as T;
  }

  switch (command) {
    case "claude_code_status":
      return clone(state.claudeCode) as T;

    case "connect_claude_code":
      state.claudeCode = {
        state: "signedIn",
        accountLabel: "Local Claude Code account",
        authMethod: "Claude subscription",
        cliVersion: state.claudeCode.cliVersion ?? "2.1.220",
        message: "Claude Code is signed in. Check the connection before using Claude Code profiles."
      };
      state.modelProfiles.forEach((profile) => {
        if (profile.providerKind === "claude_code") profile.hasCredential = false;
      });
      writeState(state);
      return clone(state.claudeCode) as T;

    case "verify_claude_code":
      state.claudeCode = {
        state: "verified",
        accountLabel: state.claudeCode.accountLabel ?? "Local Claude Code account",
        authMethod: state.claudeCode.authMethod ?? "Claude subscription",
        cliVersion: state.claudeCode.cliVersion ?? "2.1.220",
        message: "A real Agent SDK request completed successfully."
      };
      state.modelProfiles.forEach((profile) => {
        if (profile.providerKind === "claude_code") profile.hasCredential = true;
      });
      writeState(state);
      return clone(state.claudeCode) as T;

    case "bootstrap":
      return clone({
        workspace: state.workspace,
        notes: Object.values(state.notes).filter((note) => note.status !== "archived").map(summary).sort((a, b) => b.updatedAt.localeCompare(a.updatedAt)),
        inboxItems: state.inboxItems.filter((item) => item.status !== "routed"),
        knowledgeItems: state.knowledgeItems.filter((item) => state.notes[item.provenance.sourceNoteId ?? ""]?.status !== "archived"),
        relations: state.relations.filter((relation) => state.notes[relation.provenance.sourceNoteId ?? ""]?.status !== "archived"),
        proposals: state.proposals.filter((proposal) => proposal.status === "pending"),
        modelProfiles: state.modelProfiles,
        insights: state.insights,
        mcp: state.mcp
      }) as T;

    case "search": {
      const query = String(values.query ?? "").trim().toLowerCase();
      const limit = Math.min(Math.max(Number(values.limit ?? 12), 1), 100);
      if (!query) return [] as T;
      const noteResults = Object.values(state.notes)
        .filter((entry) => entry.status !== "archived")
        .filter((entry) => entry.source?.path !== INBOX_SOURCE_PATH && entry.source?.path !== TASKS_SOURCE_PATH)
        .filter((entry) => `${entry.title} ${entry.body} ${entry.tags.join(" ")}`.toLowerCase().includes(query))
        .map((entry) => ({
          kind: "note",
          id: entry.id,
          noteId: entry.id,
          title: entry.title,
          excerpt: summary(entry).excerpt,
          score: 1,
          updatedAt: entry.updatedAt
        }));
      const knowledgeResults = state.knowledgeItems
        .filter((entry) => state.notes[entry.provenance.sourceNoteId ?? ""]?.status !== "archived")
        .filter((entry) => entry.status !== "dismissed")
        .filter((entry) => `${entry.title} ${entry.body} ${entry.kind}`.toLowerCase().includes(query))
        .map((entry) => ({
          kind: "knowledge",
          id: entry.id,
          noteId: entry.provenance.sourceNoteId ?? "",
          title: entry.title,
          excerpt: entry.body,
          score: .8,
          updatedAt: entry.updatedAt
        }));
      return [...noteResults, ...knowledgeResults].slice(0, limit) as T;
    }

    case "get_note": {
      const noteId = String(values.noteId ?? "");
      const found = state.notes[noteId];
      if (!found) throw new Error("Note not found.");
      found.pendingProposal = state.proposals.find((proposal) => proposal.noteId === noteId && proposal.status === "pending");
      found.knowledgeItems = state.knowledgeItems.filter((item) => item.provenance.sourceNoteId === noteId);
      return clone(found) as T;
    }

    case "quick_capture_shortcut_info":
      return {
        shortcut: "",
        label: "⌘⇧Space",
        usesRequestedSequence: false,
        detail: "Global shortcuts are available in the native desktop app."
      } as T;

    case "show_quick_capture_window":
    case "hide_quick_capture_window":
    case "set_now_pip_available":
    case "main_window_visibility_changed":
    case "restore_main_window":
      return undefined as T;

    case "capture_to_inbox": {
      const capture = String(values.body ?? "").trim();
      if (!capture) throw new Error("Quick capture cannot be empty.");
      if ([...capture].length > 4_000) throw new Error("Quick capture must be 4000 characters or fewer.");
      const capturedAt = new Date().toISOString();
      const inboxItem: InboxItem = {
        id: uid("inbox"),
        workspaceId: state.workspace.id,
        body: capture,
        status: "open",
        createdAt: capturedAt,
        updatedAt: capturedAt
      };
      const entry = `- ${capture.split("\n").map((line) => line.trimEnd()).join("\n  ")}`;
      const existing = Object.values(state.notes).find((candidate) => (
        candidate.status !== "archived"
        && candidate.noteKind === "system"
        && candidate.source?.path === INBOX_SOURCE_PATH
      ));
      if (!existing) {
        const id = uid("note");
        const created = note(id, uniqueMockNoteTitle(state, "Inbox"), entry, 0);
        created.noteKind = "system";
        created.sourceKind = "system";
        created.source = {
          id: `source_${id}`,
          kind: "system",
          title: "Docket Inbox",
          path: INBOX_SOURCE_PATH,
          createdAt: capturedAt
        };
        created.updatedAt = new Date().toISOString();
        created.createdAt = created.updatedAt;
        state.notes[id] = created;
        state.workspace.updatedAt = created.updatedAt;
        inboxItem.inboxNoteId = id;
        inboxItem.inboxNoteRevision = created.revision;
        state.inboxItems.unshift(inboxItem);
        writeState(state);
        return clone(created) as T;
      }
      existing.body = existing.body.trimEnd()
        ? `${existing.body.trimEnd()}\n${entry}`
        : entry;
      existing.revision += 1;
      existing.updatedAt = new Date().toISOString();
      existing.revisions.unshift({
        id: uid("revision"),
        noteId: existing.id,
        number: existing.revision,
        title: existing.title,
        body: existing.body,
        actor: userActor,
        createdAt: existing.updatedAt
      });
      inboxItem.inboxNoteId = existing.id;
      inboxItem.inboxNoteRevision = existing.revision;
      state.inboxItems.unshift(inboxItem);
      state.workspace.updatedAt = existing.updatedAt;
      writeState(state);
      return clone(existing) as T;
    }

    case "create_note": {
      const id = uid("note");
      const created = note(id, String(values.title || "Untitled note"), String(values.body || ""), 0);
      created.updatedAt = new Date().toISOString();
      created.createdAt = created.updatedAt;
      state.notes[id] = created;
      state.workspace.updatedAt = created.updatedAt;
      writeState(state);
      return clone(created) as T;
    }

    case "get_or_create_journal_entry": {
      const entryDate = String(values.entryDate ?? values.localDate ?? "");
      if (!validDateKey(entryDate)) throw new Error("Journal date must use a valid YYYY-MM-DD date.");
      const datedEntry = Object.values(state.notes).find((candidate) => candidate.noteKind === "journal" && candidate.entryDate === entryDate);
      if (datedEntry?.status === "archived") throw new Error(`The journal entry for ${entryDate} is archived; restore it before editing.`);
      const existing = datedEntry;
      if (existing) return clone(existing) as T;
      const id = uid("journal");
      const created = note(id, `Journal · ${entryDate}`, "", 0, ["journal"]);
      created.noteKind = "journal";
      created.entryDate = entryDate;
      created.createdAt = new Date().toISOString();
      created.updatedAt = created.createdAt;
      state.notes[id] = created;
      writeState(state);
      return clone(created) as T;
    }

    case "create_task": {
      const title = String(values.title ?? "").trim();
      const body = String(values.body ?? values.details ?? "").trim();
      const dueAt = String(values.dueAt ?? values.dueDate ?? "").trim() || undefined;
      const category = taskCategory(values.category);
      if (!title) throw new Error("Task title cannot be empty.");
      if (dueAt && !validDateKey(dueAt)) throw new Error("Task due date must use a valid YYYY-MM-DD date.");
      const source = appendMockTaskSource(state, title, dueAt, new Date().toISOString());
      const task = knowledge(uid("knowledge"), "task", title, body, "open", source.id, 0, dueAt, nextTaskSortOrder(state));
      task.category = category;
      task.impact = taskImpact(values.impact);
      task.provenance.actor = userActor;
      task.provenance.sourceRevision = source.revision;
      state.knowledgeItems.unshift(task);
      writeState(state);
      return clone(task) as T;
    }

    case "update_task": {
      const task = state.knowledgeItems.find((candidate) => candidate.id === String(values.taskId ?? values.itemId ?? "") && candidate.kind === "task");
      if (!task) throw new Error("Task not found.");
      const title = String(values.title ?? task.title).trim();
      if (!title) throw new Error("Task title cannot be empty.");
      task.title = title;
      task.body = String(values.body ?? values.details ?? task.body);
      const nextStatus = String(values.status ?? task.status) as KnowledgeItem["status"];
      const now = new Date().toISOString();
      if (task.status !== "done" && nextStatus === "done") task.completedAt = now;
      if (nextStatus !== "done") task.completedAt = undefined;
      task.status = nextStatus;
      const dueAt = String(values.dueAt ?? values.dueDate ?? "").trim() || undefined;
      if (dueAt && !validDateKey(dueAt)) throw new Error("Task due date must use a valid YYYY-MM-DD date.");
      task.dueAt = dueAt;
      task.category = taskCategory(values.category);
      task.impact = taskImpact(values.impact);
      task.updatedAt = now;
      writeState(state);
      return clone(task) as T;
    }

    case "reorder_tasks": {
      const taskIds = Array.isArray(values.taskIds) ? values.taskIds.map(String) : [];
      if (taskIds.length < 2) throw new Error("Choose at least two tasks to reorder.");
      if (new Set(taskIds).size !== taskIds.length) throw new Error("Task order contains duplicate IDs.");
      const requested = new Set(taskIds);
      for (const taskId of taskIds) {
        const task = state.knowledgeItems.find((item) => item.id === taskId);
        const sourceArchived = state.notes[task?.provenance.sourceNoteId ?? ""]?.status === "archived";
        if (!task || task.kind !== "task" || task.status !== "open" || sourceArchived) {
          throw new Error(`Only visible open tasks can be reordered: ${taskId}`);
        }
      }
      const ordered = state.knowledgeItems
        .filter((item) => item.kind === "task")
        .sort((left, right) => {
          const priority = (left.taskSortOrder ?? Number.MAX_SAFE_INTEGER) - (right.taskSortOrder ?? Number.MAX_SAFE_INTEGER);
          if (priority) return priority;
          const updated = right.updatedAt.localeCompare(left.updatedAt);
          return updated || right.id.localeCompare(left.id);
        });
      const slots = ordered.flatMap((task, index) => requested.has(task.id) ? [index] : []);
      if (slots.length !== taskIds.length) throw new Error("The task list changed; refresh it before reordering.");
      slots.forEach((slot, index) => { ordered[slot] = state.knowledgeItems.find((item) => item.id === taskIds[index])!; });
      ordered.forEach((task, index) => { task.taskSortOrder = index; });
      writeState(state);
      return clone(taskIds.map((taskId) => state.knowledgeItems.find((item) => item.id === taskId)!)) as T;
    }

    case "update_inbox_item": {
      const item = state.inboxItems.find((candidate) => candidate.id === String(values.itemId ?? ""));
      if (!item) throw new Error("Inbox item not found.");
      item.status = String(values.status ?? item.status) as InboxItem["status"];
      item.routedKind = String(values.routedKind ?? "").trim() as InboxItem["routedKind"] || undefined;
      item.routedId = String(values.routedId ?? "").trim() || undefined;
      item.updatedAt = new Date().toISOString();
      writeState(state);
      return clone(item) as T;
    }

    case "route_inbox_item": {
      const item = state.inboxItems.find((candidate) => candidate.id === String(values.itemId ?? ""));
      if (!item) throw new Error("Inbox item not found.");
      const destinationKind = String(values.destinationKind ?? "").toLowerCase() as "task" | "note" | "journal" | "archive";
      if (!["task", "note", "journal", "archive"].includes(destinationKind)) throw new Error("Unsupported Inbox destination.");
      if (item.status !== "open") {
        const sameRoute = (destinationKind === "archive" && item.status === "archived")
          || (item.status === "routed" && item.routedKind === destinationKind && Boolean(item.routedId));
        if (sameRoute) {
          const routeTargetIsActive = destinationKind === "archive"
            || destinationKind === "task" && state.knowledgeItems.some((candidate) => candidate.id === item.routedId && candidate.kind === "task" && state.notes[candidate.provenance.sourceNoteId ?? ""]?.status !== "archived")
            || destinationKind === "note" && state.notes[item.routedId ?? ""]?.status === "active"
            || destinationKind === "journal" && state.notes[item.routedId ?? ""]?.status === "active" && state.notes[item.routedId ?? ""]?.noteKind === "journal";
          if (!routeTargetIsActive) throw new Error("The existing Inbox route destination is no longer active.");
          return clone({ item, replayed: true }) as T;
        }
        throw new Error(`Inbox item is already ${item.status}.`);
      }

      const routedAt = new Date().toISOString();
      let routedId: string | undefined;
      if (destinationKind === "task") {
        const lines = item.body.split(/\r?\n/).map((line) => line.trim()).filter(Boolean);
        const title = String(values.title ?? lines[0] ?? "").trim().slice(0, 180);
        const body = String(values.body ?? lines.slice(1).join("\n")).trim();
        const dueAt = String(values.dueAt ?? "").trim() || undefined;
        const category = taskCategory(values.category);
        if (!title) throw new Error("Task title cannot be empty.");
        if (dueAt && !validDateKey(dueAt)) throw new Error("Task due date must use a valid YYYY-MM-DD date.");
        const source = appendMockTaskSource(state, title, dueAt, routedAt);
        const task = knowledge(uid("knowledge"), "task", title, body, "open", source.id, 0, dueAt, nextTaskSortOrder(state));
        task.category = category;
        task.provenance.actor = userActor;
        task.provenance.sourceRevision = source.revision;
        state.knowledgeItems.unshift(task);
        routedId = task.id;
      } else if (destinationKind === "note") {
        const id = uid("note");
        const fallbackTitle = item.body.split(/\r?\n/).map((line) => line.trim()).find(Boolean) || "Untitled note";
        const created = note(id, uniqueMockNoteTitle(state, String(values.title ?? fallbackTitle).slice(0, 80)), String(values.body ?? item.body), 0);
        created.createdAt = routedAt;
        created.updatedAt = routedAt;
        created.revisions[0].createdAt = routedAt;
        state.notes[id] = created;
        routedId = id;
      } else if (destinationKind === "journal") {
        const entryDate = String(values.entryDate ?? "");
        if (!validDateKey(entryDate)) throw new Error("Journal date must use a valid YYYY-MM-DD date.");
        const datedEntry = Object.values(state.notes).find((candidate) => candidate.noteKind === "journal" && candidate.entryDate === entryDate);
        if (datedEntry?.status === "archived") throw new Error(`The journal entry for ${entryDate} is archived; restore it before editing.`);
        const addition = String(values.body ?? item.body).trim();
        let entry = datedEntry;
        if (!entry) {
          entry = note(uid("journal"), `Journal · ${entryDate}`, addition, 0, ["journal"]);
          entry.noteKind = "journal";
          entry.entryDate = entryDate;
          entry.createdAt = routedAt;
          entry.updatedAt = routedAt;
          entry.revisions[0].createdAt = routedAt;
          state.notes[entry.id] = entry;
        } else {
          entry.body = `${entry.body.trimEnd()}${entry.body.trim() ? "\n\n" : ""}${addition}`;
          entry.revision += 1;
          entry.updatedAt = routedAt;
          entry.revisions.unshift({ id: uid("revision"), noteId: entry.id, number: entry.revision, title: entry.title, body: entry.body, actor: userActor, createdAt: routedAt });
        }
        routedId = entry.id;
      }

      item.status = destinationKind === "archive" ? "archived" : "routed";
      item.routedKind = destinationKind === "archive" ? undefined : destinationKind;
      item.routedId = routedId;
      item.updatedAt = routedAt;
      state.workspace.updatedAt = routedAt;
      writeState(state);
      return clone({ item, replayed: false }) as T;
    }

    case "update_note": {
      const noteId = String(values.noteId ?? "");
      const found = state.notes[noteId];
      if (!found) throw new Error("Note not found.");
      if (found.noteKind === "system" && (found.source?.path === INBOX_SOURCE_PATH || found.source?.path === TASKS_SOURCE_PATH)) {
        throw new Error("Docket-managed system sources cannot be edited directly.");
      }
      const baseRevision = Number(values.baseRevision ?? 0);
      if (baseRevision !== found.revision) {
        throw new Error(`Revision conflict. This note is now at revision ${found.revision}.`);
      }
      found.title = String(values.title || "Untitled note");
      found.body = String(values.body ?? "");
      found.revision += 1;
      found.updatedAt = new Date().toISOString();
      found.revisions.unshift({
        id: uid("revision"),
        noteId,
        number: found.revision,
        title: found.title,
        body: found.body,
        actor: userActor,
        createdAt: found.updatedAt
      });
      state.workspace.updatedAt = found.updatedAt;
      writeState(state);
      return clone(found) as T;
    }

    case "create_source_asset": {
      const mediaType = String(values.mediaType ?? "");
      const bytes = Array.isArray(values.bytes) ? values.bytes.map(Number) : [];
      if (!["image/png", "image/jpeg"].includes(mediaType)) {
        throw new Error("Paste a PNG or JPEG screenshot.");
      }
      if (!bytes.length) throw new Error("The pasted image was empty.");
      if (bytes.length > 20 * 1024 * 1024) throw new Error("Screenshots must be 20 MB or smaller.");
      const sha256 = await sha256Hex(bytes);
      const existing = Object.values(state.sourceAssets).find((asset) => asset.sha256 === sha256 && asset.mediaType === mediaType);
      if (existing) {
        const { dataUrl: _dataUrl, ...result } = existing;
        return clone(result) as T;
      }
      const id = uid("asset");
      const createdAt = new Date().toISOString();
      const asset: SourceAsset & { dataUrl: string } = {
        id,
        mediaType,
        byteLength: bytes.length,
        sha256,
        origin: String(values.origin || "clipboard"),
        createdAt,
        status: "staged",
        dataUrl: await bytesToDataUrl(bytes, mediaType)
      };
      state.sourceAssets[id] = asset;
      writeState(state);
      const { dataUrl: _dataUrl, ...result } = asset;
      return clone(result) as T;
    }

    case "get_source_asset_data_url": {
      const asset = state.sourceAssets[String(values.assetId ?? "")];
      if (!asset) throw new Error("Screenshot asset not found.");
      const { dataUrl, ...metadata } = asset;
      return clone({ asset: metadata, dataUrl }) as T;
    }

    case "verify_vision_profile": {
      const profile = state.modelProfiles.find((entry) => entry.id === String(values.profileId ?? ""));
      if (!profile) throw new Error("Model profile not found.");
      const supported = profile.providerKind !== "local_rules";
      profile.vision = supported
        ? {
            status: "supported",
            profileFingerprint: profile.vision?.profileFingerprint || `preview-${profile.id}-${profile.model || "model"}`,
            locality: profile.providerKind === "ollama" || profile.providerKind === "lm_studio" ? "loopback" : "remote",
            endpointLabel: profile.providerKind === "ollama" ? "Ollama on this Mac" : profile.baseUrl || profile.name,
            verifiedAt: new Date().toISOString(),
            mediaTypes: ["image/png", "image/jpeg"],
            maxBytes: 20 * 1024 * 1024
          }
        : { status: "unsupported", locality: "on_device", message: "This profile cannot inspect images." };
      profile.updatedAt = new Date().toISOString();
      writeState(state);
      return clone(profile) as T;
    }

    case "analyze_screenshot": {
      const asset = state.sourceAssets[String(values.assetId ?? "")];
      const profile = state.modelProfiles.find((entry) => entry.id === String(values.profileId ?? ""));
      const consent = values.consent && typeof values.consent === "object"
        ? values.consent as Record<string, unknown>
        : {};
      if (!asset) throw new Error("Screenshot asset not found.");
      if (!profile || profile.vision?.status !== "supported" || !profile.vision.profileFingerprint) {
        throw new Error("Select and verify a vision-capable model profile.");
      }
      if (consent.granted !== true || consent.profileFingerprint !== profile.vision.profileFingerprint) {
        throw new Error("Screenshot analysis needs consent for this exact model profile.");
      }
      await new Promise((resolve) => window.setTimeout(resolve, 550));
      const id = uid("analysis");
      const createdAt = new Date().toISOString();
      const analysis: ScreenshotAnalysis = {
        id,
        assetId: asset.id,
        profileId: profile.id,
        status: "ready_draft",
        caption: "Screenshot with product notes and interface details",
        description: "A captured Docket workspace screen. Review the draft caption, description, and extracted text before inserting them into the note.",
        ocrText: "Docket\nNotes\nSearch\nReview before saving",
        createdAt,
        completedAt: createdAt,
        profileFingerprint: profile.vision.profileFingerprint,
        noteId: values.noteId ? String(values.noteId) : undefined,
        baseRevision: values.baseRevision == null ? undefined : Number(values.baseRevision),
        searchTerms: ["Docket", "notes", "review"]
      };
      state.screenshotAnalyses[id] = analysis;
      writeState(state);
      return clone(analysis) as T;
    }

    case "get_screenshot_analysis": {
      const analysis = state.screenshotAnalyses[String(values.analysisId ?? "")];
      if (!analysis) throw new Error("Screenshot analysis not found.");
      return clone(analysis) as T;
    }

    case "archive_note": {
      const noteId = String(values.noteId ?? "");
      const found = state.notes[noteId];
      if (!found) throw new Error("Note not found.");
      if (found.noteKind === "system" && (found.source?.path === INBOX_SOURCE_PATH || found.source?.path === TASKS_SOURCE_PATH)) {
        throw new Error("Docket-managed system sources cannot be archived.");
      }
      found.status = "archived";
      found.updatedAt = new Date().toISOString();
      state.proposals = state.proposals.map((proposal) => proposal.noteId === noteId && proposal.status === "pending"
        ? { ...proposal, status: "rejected" as const, reviewedAt: found.updatedAt }
        : proposal);
      writeState(state);
      return { deleted: true, id: noteId } as T;
    }

    case "list_archived_notes":
      return Object.values(state.notes)
        .filter((note) => note.status === "archived")
        .map(summary)
        .sort((a, b) => b.updatedAt.localeCompare(a.updatedAt)) as T;

    case "restore_note": {
      const noteId = String(values.noteId ?? "");
      const found = state.notes[noteId];
      if (!found) throw new Error("Note not found.");
      found.status = "active";
      found.updatedAt = new Date().toISOString();
      writeState(state);
      return clone(found) as T;
    }

    case "organize_note": {
      const noteId = String(values.noteId ?? "");
      const found = state.notes[noteId];
      if (!found) throw new Error("Note not found.");
      state.proposals = state.proposals.map((proposal) => proposal.noteId === noteId && proposal.status === "pending"
        ? { ...proposal, status: "rejected" as const, reviewedAt: new Date().toISOString() }
        : proposal);
      const profile = state.modelProfiles.find((entry) => entry.id === values.profileId)
        ?? state.modelProfiles.find((entry) => entry.isDefault);
      if (profile?.providerKind === "openai_chatgpt" && state.openAiChatGpt?.state !== "connected") {
        throw new Error("Connect a ChatGPT subscription before organizing with this profile.");
      }
      if (profile?.providerKind === "claude_code" && !claudeCodeReady(state.claudeCode)) {
        throw new Error("Verify the Claude Code subscription in Models before organizing with this profile.");
      }
      const proposalId = uid("proposal");
      const created: Proposal = {
        id: proposalId,
        workspaceId: state.workspace.id,
        noteId,
        noteRevision: found.revision,
        profileId: profile?.id,
        profileName: profile?.name,
        summary: "A reviewable set of knowledge was derived from this note. Nothing has been committed yet.",
        status: "pending",
        createdAt: new Date().toISOString(),
        items: [
          {
            id: uid("proposal_item"),
            proposalId,
            kind: "concept",
            title: found.title,
            body: firstParagraph(found.body),
            selected: true,
            confidence: 0.86,
            sourceExcerpt: firstParagraph(found.body).slice(0, 180)
          },
          {
            id: uid("proposal_item"),
            proposalId,
            kind: "task",
            title: `Review next step for ${found.title}`,
            body: "Confirm the next concrete action from this capture.",
            selected: true,
            confidence: 0.72,
            sourceExcerpt: firstParagraph(found.body).slice(0, 180)
          }
        ]
      };
      state.proposals.unshift(created);
      found.pendingProposal = created;
      writeState(state);
      return clone(created) as T;
    }

    case "chat_with_note": {
      const noteId = String(values.noteId ?? "");
      const question = String(values.question ?? "").trim();
      const found = state.notes[noteId];
      if (!found || found.status === "archived") throw new Error("Active note not found.");
      if (!question) throw new Error("Enter a question for this note.");
      const profile = state.modelProfiles.find((entry) => entry.id === values.profileId);
      if (!profile) throw new Error("Model profile not found.");
      if (profile.providerKind === "openai_chatgpt" && state.openAiChatGpt?.state !== "connected") {
        throw new Error("Connect ChatGPT in Models before asking this note.");
      }
      if (profile.providerKind === "claude_code" && !claudeCodeReady(state.claudeCode)) {
        throw new Error("Verify Claude Code in Models before asking this note.");
      }
      const answer = localMockNoteChat(found.body, question);
      const createdAt = new Date().toISOString();
      const userMessage: NoteChatMessage = {
        id: uid("notechat"),
        noteId,
        role: "user",
        content: question,
        noteRevision: found.revision,
        profileId: profile.id,
        profileName: profile.name,
        model: profile.model,
        createdAt
      };
      const assistantMessage: NoteChatMessage = {
        ...userMessage,
        id: uid("notechat"),
        role: "assistant",
        content: answer
      };
      state.noteChatMessages[noteId] = [
        ...(state.noteChatMessages[noteId] ?? []),
        userMessage,
        assistantMessage
      ].slice(-200);
      writeState(state);
      return {
        answer,
        noteId,
        noteRevision: found.revision,
        profileId: profile.id,
        profileName: profile.name,
        model: profile.model,
        userMessage,
        assistantMessage
      } satisfies NoteChatResult as T;
    }

    case "list_note_chat_messages": {
      const noteId = String(values.noteId ?? "");
      if (!state.notes[noteId]) throw new Error("Note not found.");
      return clone(state.noteChatMessages[noteId] ?? []) as T;
    }

    case "update_proposal_item": {
      const itemId = String(values.itemId ?? "");
      for (const proposal of state.proposals) {
        const item = proposal.items.find((entry) => entry.id === itemId);
        if (item) {
          if (typeof values.title === "string") item.title = values.title;
          if (typeof values.body === "string") item.body = values.body;
          if (typeof values.selected === "boolean") item.selected = values.selected;
          writeState(state);
          return clone(item) as T;
        }
      }
      throw new Error("Proposal item not found.");
    }

    case "apply_proposal": {
      const proposalId = String(values.proposalId ?? "");
      const proposal = state.proposals.find((entry) => entry.id === proposalId);
      if (!proposal) throw new Error("Proposal not found.");
      if (proposal.noteRevision !== state.notes[proposal.noteId]?.revision) {
        throw new Error("The note changed after this proposal was created. Organize it again.");
      }
      const requestedIds = Array.isArray(values.itemIds) ? values.itemIds.map(String) : [];
      const accepted = proposal.items.filter((item) => requestedIds.includes(item.id));
      const at = new Date().toISOString();
      for (const item of accepted) {
        const acceptedId = uid("knowledge");
        const knowledgeItem: KnowledgeItem = {
          id: acceptedId,
          workspaceId: state.workspace.id,
          kind: item.kind,
          title: item.title,
          body: item.body,
          status: item.status ?? (item.kind === "task" ? "open" : "active"),
          tags: [],
          dueAt: item.dueAt,
          category: item.kind === "task" ? taskCategory(item.category) : undefined,
          taskSortOrder: item.kind === "task" ? nextTaskSortOrder(state) : undefined,
          confidence: item.confidence,
          provenance: {
            actor: modelActor,
            sourceNoteId: proposal.noteId,
            sourceRevision: proposal.noteRevision,
            sourceExcerpt: item.sourceExcerpt,
            modelProfileId: proposal.profileId,
            proposalId: proposal.id,
            createdAt: at
          },
          createdAt: at,
          updatedAt: at
        };
        state.knowledgeItems.unshift(knowledgeItem);
        state.relations.push(relation(uid("relation"), proposal.noteId, acceptedId, "mentions", proposal.noteId, "note", "knowledge"));
      }
      proposal.status = "applied";
      proposal.reviewedAt = at;
      delete state.notes[proposal.noteId]?.pendingProposal;
      state.notes[proposal.noteId].knowledgeCount = state.knowledgeItems.filter((item) => item.provenance.sourceNoteId === proposal.noteId).length;
      writeState(state);
      return clone(proposal) as T;
    }

    case "reject_proposal": {
      const proposal = state.proposals.find((entry) => entry.id === String(values.proposalId ?? ""));
      if (!proposal) throw new Error("Proposal not found.");
      proposal.status = "rejected";
      proposal.reviewedAt = new Date().toISOString();
      delete state.notes[proposal.noteId]?.pendingProposal;
      writeState(state);
      return clone(proposal) as T;
    }

    case "update_knowledge_item": {
      const item = state.knowledgeItems.find((entry) => entry.id === String(values.itemId ?? ""));
      if (!item) throw new Error("Knowledge item not found.");
      const nextStatus = String(values.status) as KnowledgeItem["status"];
      const now = new Date().toISOString();
      if (item.status !== "done" && nextStatus === "done") item.completedAt = now;
      if (nextStatus !== "done") item.completedAt = undefined;
      item.status = nextStatus;
      item.updatedAt = now;
      writeState(state);
      return clone(item) as T;
    }

    case "get_openai_chatgpt_status":
      return clone(state.openAiChatGpt ?? { state: "disconnected" }) as T;

    case "connect_openai_chatgpt": {
      state.openAiChatGpt = {
        state: "connected",
        accountLabel: "preview@example.com",
        expiresAt: new Date(Date.now() + 60 * 60 * 1000).toISOString()
      };
      state.modelProfiles.forEach((profile) => {
        if (profile.providerKind === "openai_chatgpt") profile.hasCredential = true;
      });
      writeState(state);
      return clone(state.openAiChatGpt) as T;
    }

    case "disconnect_openai_chatgpt":
      state.openAiChatGpt = { state: "disconnected" };
      state.modelProfiles.forEach((profile) => {
        if (profile.providerKind === "openai_chatgpt") profile.hasCredential = false;
      });
      writeState(state);
      return clone(state.openAiChatGpt) as T;

    case "save_model_profile": {
      const id = String(values.id || uid("profile"));
      const existing = state.modelProfiles.find((entry) => entry.id === id);
      const at = new Date().toISOString();
      const providerKind = String(values.providerKind || "openai_compatible") as ModelProfile["providerKind"];
      const isChatGpt = providerKind === "openai_chatgpt";
      const isClaudeCode = providerKind === "claude_code";
      const isAccountBacked = isChatGpt || isClaudeCode;
      const existingCredential = existing?.providerKind === providerKind ? existing.credentialKind : "none";
      if (values.isDefault === true) {
        state.modelProfiles.forEach((entry) => { entry.isDefault = false; });
      }
      const next: ModelProfile = {
        id,
        name: String(values.name || "Model profile"),
        providerKind,
        baseUrl: isChatGpt ? "https://chatgpt.com/backend-api/codex" : isClaudeCode ? "" : String(values.baseUrl || ""),
        model: String(values.model || ""),
        apiKeyEnv: isAccountBacked || !values.apiKeyEnv ? undefined : String(values.apiKeyEnv),
        credentialKind: isChatGpt
          ? "oauth"
          : isClaudeCode
            ? "external"
            : values.apiKey
              ? "keyring"
              : Boolean(values.clearApiKey)
                ? "none"
                : existingCredential,
        hasApiKey: isAccountBacked ? false : Boolean(values.clearApiKey) ? false : Boolean(values.apiKey) || (existing?.providerKind === providerKind && existing.hasApiKey),
        hasCredential: isChatGpt
          ? state.openAiChatGpt?.state === "connected"
          : isClaudeCode
            ? claudeCodeReady(state.claudeCode)
            : true,
        effort: modelEffort(values.effort),
        temperature: Number(values.temperature ?? 0.2),
        maxTokens: Number(values.maxTokens ?? 2400),
        jsonMode: values.jsonMode !== false,
        isDefault: Boolean(values.isDefault),
        systemPrompt: values.systemPrompt ? String(values.systemPrompt) : undefined,
        vision: existing?.vision,
        createdAt: existing?.createdAt ?? at,
        updatedAt: at
      };
      state.modelProfiles = [next, ...state.modelProfiles.filter((entry) => entry.id !== id)];
      writeState(state);
      return clone(next) as T;
    }

    case "delete_model_profile": {
      const profileId = String(values.profileId ?? "");
      state.modelProfiles = state.modelProfiles.filter((entry) => entry.id !== profileId);
      writeState(state);
      return { deleted: true, id: profileId } as T;
    }

    case "test_model_profile": {
      const profileId = String(values.profileId ?? "");
      const profile = state.modelProfiles.find((entry) => entry.id === profileId);
      if (!profile) throw new Error("Model profile not found.");
      if (profile.providerKind === "openai_chatgpt" && state.openAiChatGpt?.state !== "connected") {
        throw new Error("Connect a ChatGPT subscription before testing this profile.");
      }
      if (profile.providerKind === "claude_code" && !claudeCodeReady(state.claudeCode)) {
        throw new Error("Verify the Claude Code subscription before testing this profile.");
      }
      return {
        ok: true,
        profileId,
        model: profile.model,
        latencyMs: 184,
        message: "Connection succeeded and the profile returned valid structured output."
      } satisfies ModelTestResult as T;
    }

    case "import_markdown_dialog": {
      const id = uid("note");
      const imported = note(
        id,
        "Imported Markdown note",
        "# Imported note\n\nBrowser preview mode created this sample because native file dialogs are only available inside Docket desktop.\n\nThe packaged app preserves the original file as a source.",
        0,
        ["imported"]
      );
      imported.source = {
        id: uid("source"),
        kind: "markdown_import",
        title: "Imported Markdown note.md",
        path: "~/Documents/Imported Markdown note.md",
        createdAt: new Date().toISOString()
      };
      state.notes[id] = imported;
      writeState(state);
      return { importedCount: 1, noteIds: [id] } satisfies ImportResult as T;
    }

    case "export_workspace_dialog":
      return {
        exportedCount: Object.keys(state.notes).length,
        path: "~/Documents/Docket Export"
      } satisfies ExportResult as T;

    case "get_graph":
      return buildGraph(state) as T;

    case "mcp_info":
      return clone(state.mcp) as T;

    case "start_mcp_service":
      state.mcp.running = true;
      state.mcp.runtimeError = null;
      writeState(state);
      return clone(state.mcp) as T;

    default:
      throw new Error(`Browser preview does not implement ${command}.`);
  }
}

function buildGraph(state: MockState): GraphData {
  const relatedIds = new Set(state.relations.flatMap((entry) => [entry.fromId, entry.toId]));
  const visibleNotes = Object.values(state.notes)
    .filter((entry) => entry.status === "active")
    .filter((entry) => entry.source?.path !== INBOX_SOURCE_PATH && entry.source?.path !== TASKS_SOURCE_PATH);
  const visibleKnowledge = state.knowledgeItems
    .filter((entry) => entry.status !== "dismissed")
    .filter((entry) => state.notes[entry.provenance.sourceNoteId ?? ""]?.status !== "archived");
  const visibleIds = new Set([...visibleNotes.map((entry) => entry.id), ...visibleKnowledge.map((entry) => entry.id)]);
  const visibleRelations = state.relations.filter((entry) => visibleIds.has(entry.fromId) && visibleIds.has(entry.toId));
  const noteNodes = visibleNotes
    .filter((entry) => relatedIds.has(entry.id))
    .map((entry) => ({
      id: entry.id,
      objectType: "note" as const,
      kind: "note" as const,
      title: entry.title,
      status: entry.status,
      relationCount: visibleRelations.filter((relation) => relation.fromId === entry.id || relation.toId === entry.id).length
    }));
  const knowledgeNodes = visibleKnowledge
    .filter((entry) => relatedIds.has(entry.id))
    .map((entry) => ({
      id: entry.id,
      objectType: "knowledge" as const,
      kind: entry.kind,
      title: entry.title,
      status: entry.status,
      relationCount: visibleRelations.filter((relation) => relation.fromId === entry.id || relation.toId === entry.id).length
    }));
  return {
    nodes: [...noteNodes, ...knowledgeNodes],
    edges: visibleRelations.map((entry) => ({
      id: entry.id,
      fromId: entry.fromId,
      toId: entry.toId,
      kind: entry.kind,
      label: entry.label
    }))
  };
}

function firstParagraph(markdown: string) {
  return markdown
    .split(/\n\s*\n/)
    .map((part) => part.replace(/^#+\s*/, "").trim())
    .find((part) => part && !part.startsWith("-"))
    ?.slice(0, 420) || "Captured knowledge";
}

function localMockNoteChat(markdown: string, question: string) {
  const paragraphs = markdown
    .split(/\n\s*\n/)
    .map((part) => part.split("\n").filter((line) => !line.trimStart().startsWith("#")).join("\n").trim())
    .filter(Boolean);
  if (!paragraphs.length) return "This note is empty, so there is nothing to answer from yet.";
  if (/summar|overview|what is this note about/i.test(question)) {
    return paragraphs.slice(0, 3).join("\n\n");
  }
  const stopWords = new Set(["about", "could", "does", "from", "have", "note", "please", "that", "the", "this", "what", "when", "where", "which", "with", "would"]);
  const keywords = [...new Set(question.toLowerCase().split(/[^a-z0-9]+/).filter((word) => word.length >= 3 && !stopWords.has(word)))];
  const matches = paragraphs
    .map((paragraph) => ({ paragraph, score: keywords.filter((word) => paragraph.toLowerCase().includes(word)).length }))
    .filter((match) => match.score > 0)
    .sort((left, right) => right.score - left.score);
  return matches.length
    ? matches.slice(0, 3).map((match) => match.paragraph).join("\n\n")
    : "I couldn't find that in this note.";
}

function clone<T>(value: T): T {
  return structuredClone(value);
}

function bytesToDataUrl(bytes: number[], mediaType: string) {
  return new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () => reject(reader.error ?? new Error("Could not read the pasted image."));
    reader.onload = () => resolve(String(reader.result ?? ""));
    reader.readAsDataURL(new Blob([Uint8Array.from(bytes)], { type: mediaType }));
  });
}

async function sha256Hex(bytes: number[]) {
  const digest = await globalThis.crypto.subtle.digest("SHA-256", Uint8Array.from(bytes));
  return [...new Uint8Array(digest)].map((byte) => byte.toString(16).padStart(2, "0")).join("");
}

export type { CommandArgs };
