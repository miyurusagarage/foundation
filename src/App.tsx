import { lazy, Suspense, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type Dispatch, type FormEvent, type KeyboardEvent as ReactKeyboardEvent, type ReactNode, type SetStateAction } from "react";
import { docket, foundation, models, runningInTauri } from "./bridge";
import { Dropdown, type DropdownOption } from "./Dropdown";
import { Icon, type IconName } from "./Icons";
import {
  JournalView,
  KnowledgeView,
  LifeTasksView,
  localDateKey,
  type InboxRouteKind
} from "./DocketDaily";
import { useNowState } from "./NowCanvas";
import {
  CanvasCreateDialog,
  type CanvasCreateProjectInput
} from "./canvas/CanvasCreateDialog";
import {
  FoundationShell,
  GeneratedAppHost
} from "./foundation";
import type {
  CanvasProject,
  CanvasSourceFile,
  FoundationAppDescriptor,
  FoundationDesktopBootstrap,
  GeneratedAppRequestContext,
  KnowledgeBinding
} from "./foundation";
import type {
  BootstrapResponse,
  ClaudeEffort,
  ClaudeCodeStatus,
  GraphData,
  InsightItem,
  InboxItem,
  KnowledgeItem,
  McpInfo,
  ModelProfile,
  ModelProfileInput,
  ModelProviderKind,
  NoteChatMessage,
  NoteDetail,
  NoteSummary,
  OpenAiChatGptStatus,
  Proposal,
  ProposalItem,
  QuickCaptureShortcutInfo,
  ScreenshotAnalysis,
  SearchResult,
  VisionConsent,
  TaskImpact
} from "./types";

const CanvasSurface = lazy(() => import("./canvas/CanvasSurface").then((module) => ({
  default: module.CanvasSurface
})));

type View = "tasks" | "journal" | "notes" | "knowledge" | "graph" | "archive" | "mcp" | "models";
type Toast = { id: number; tone: "success" | "error" | "info"; message: string };
type NoteSaveResult = { note: NoteDetail; complete: boolean };
type NoteSaveConflict = { noteId: string; latest: NoteDetail; localDraft: { title: string; body: string } };

const NAV_ITEMS: Array<{ id: View; label: string; icon: IconName }> = [
  { id: "tasks", label: "Tasks", icon: "check" },
  { id: "journal", label: "Journal", icon: "note" }
];

const LIBRARY_ITEMS: Array<{ id: View; label: string; icon: IconName }> = [
  { id: "notes", label: "Notes", icon: "note" },
  { id: "knowledge", label: "Knowledge", icon: "sparkles" },
  { id: "graph", label: "Connections", icon: "graph" }
];

const SYSTEM_ITEMS: Array<{ id: View; label: string; icon: IconName }> = [
  { id: "archive", label: "Archive", icon: "trash" },
  { id: "mcp", label: "Integrations", icon: "terminal" },
  { id: "models", label: "Models", icon: "sliders" }
];

function isClaudeCodeReady(status: ClaudeCodeStatus | null) {
  return status?.state === "verified" && status.authMethod === "Claude subscription";
}

function profileConnectionHint(profile: ModelProfile, claudeCodeStatus: ClaudeCodeStatus | null) {
  if (profile.providerKind === "openai_chatgpt" && !profile.hasCredential) {
    return "Connect ChatGPT in Models";
  }
  if (profile.providerKind === "claude_code" && !isClaudeCodeReady(claudeCodeStatus)) {
    return "Verify Claude Code in Models";
  }
  return undefined;
}

export function App() {
  const [snapshot, setSnapshot] = useState<BootstrapResponse | null>(null);
  const [claudeCodeStatus, setClaudeCodeStatus] = useState<ClaudeCodeStatus | null>(null);
  const [foundationSnapshot, setFoundationSnapshot] = useState<FoundationDesktopBootstrap | null>(null);
  const [activeFoundationAppId, setActiveFoundationAppId] = useState("app_docket");
  const [foundationLauncherOpen, setFoundationLauncherOpen] = useState(false);
  const [selectedCanvasProject, setSelectedCanvasProject] = useState<CanvasProject | null>(null);
  const [dirtyCanvasProjectId, setDirtyCanvasProjectId] = useState<string | null>(null);
  const [modelProfileDirty, setModelProfileDirty] = useState(false);
  const [canvasCreateOpen, setCanvasCreateOpen] = useState(false);
  const [canvasCreateBusy, setCanvasCreateBusy] = useState(false);
  const [canvasCreateError, setCanvasCreateError] = useState("");
  const [generatedRoute, setGeneratedRoute] = useState("/");
  const [activeView, setActiveView] = useState<View>("tasks");
  const [selectedNoteId, setSelectedNoteId] = useState<string | null>(null);
  const [activeNote, setActiveNote] = useState<NoteDetail | null>(null);
  const [noteDraft, setNoteDraftState] = useState({ title: "", body: "" });
  const noteDraftRef = useRef(noteDraft);
  const setNoteDraft = useCallback<Dispatch<SetStateAction<{ title: string; body: string }>>>((update) => {
    if (typeof update === "function") {
      setNoteDraftState((current) => {
        const next = update(current);
        noteDraftRef.current = next;
        return next;
      });
    } else {
      noteDraftRef.current = update;
      setNoteDraftState(update);
    }
  }, []);
  const [taskFocus, setTaskFocus] = useState<{ id: string; request: number } | null>(null);
  const [noteConflict, setNoteConflict] = useState<NoteSaveConflict | null>(null);
  const [conflictBusy, setConflictBusy] = useState(false);
  const [noteRecoveryVersion, setNoteRecoveryVersion] = useState(0);
  const [search, setSearch] = useState("");
  const [searchable, setSearchable] = useState<Array<{ id: string; objectId: string; kind: string; title: string; meta: string; noteId?: string }>>([]);
  const [searchLoading, setSearchLoading] = useState(false);
  const [loading, setLoading] = useState(true);
  const [startupError, setStartupError] = useState("");
  const [working, setWorking] = useState("");
  const [toasts, setToasts] = useState<Toast[]>([]);
  const [quickCaptureShortcut, setQuickCaptureShortcut] = useState<QuickCaptureShortcutInfo>({
    shortcut: "",
    label: "⌘⇧Space",
    usesRequestedSequence: false
  });
  const [externalRefreshVersion, setExternalRefreshVersion] = useState(0);
  const openRequestRef = useRef(0);
  const canvasProjectRequestRef = useRef(0);
  const initializedRef = useRef(false);
  const searchRequestRef = useRef(0);
  const searchInputRef = useRef<HTMLInputElement>(null);
  const externalSyncRef = useRef(false);
  const externalSyncPendingRef = useRef(false);
  const externalNoteSyncPendingRef = useRef(false);
  const externalSyncTimerRef = useRef<number | null>(null);
  const externalSyncRunnerRef = useRef<() => Promise<void>>(async () => {});
  const externalSyncFailuresRef = useRef(0);
  const activeNoteRef = useRef(activeNote);
  const noteSaveConflictRef = useRef<string | null>(null);
  const workingRef = useRef(working);
  const dirty = Boolean(activeNote) && (noteDraft.title !== activeNote?.title || noteDraft.body !== activeNote?.body);
  const dirtyRef = useRef(dirty);
  activeNoteRef.current = activeNote;
  noteDraftRef.current = noteDraft;
  workingRef.current = working;
  dirtyRef.current = dirty;

  const notify = useCallback((message: string, tone: Toast["tone"] = "success") => {
    const id = Date.now() + Math.random();
    setToasts((current) => [...current, { id, message, tone }]);
    window.setTimeout(() => setToasts((current) => current.filter((toast) => toast.id !== id)), 3600);
  }, []);

  const openQuickCapture = useCallback(() => {
    void docket.showQuickCapture().catch((error) => notify(errorMessage(error), "error"));
  }, [notify]);

  const refresh = useCallback(async () => {
    const next = await docket.bootstrap();
    setSnapshot(next);
    return next;
  }, []);

  const refreshAfterCommit = useCallback(async () => {
    try {
      return await refresh();
    } catch {
      notify("Saved locally, but the view could not refresh yet. Docket will retry.", "info");
      window.setTimeout(() => void refresh().catch(() => undefined), 1_000);
      return null;
    }
  }, [notify, refresh]);

  const openTasks = useMemo(
    () => snapshot?.knowledgeItems.filter((item) => item.kind === "task" && item.status === "open") ?? null,
    [snapshot]
  );
  const now = useNowState(openTasks);
  const nowHasItems = now.state.items.length > 0;
  useEffect(() => {
    void docket.setNowPipAvailable(nowHasItems).catch(() => undefined);
  }, [nowHasItems]);
  useEffect(() => {
    const onVisibilityChange = () => {
      void docket.mainWindowVisibilityChanged(!document.hidden).catch(() => undefined);
    };
    document.addEventListener("visibilitychange", onVisibilityChange);
    return () => document.removeEventListener("visibilitychange", onVisibilityChange);
  }, []);

  const refreshClaudeCodeStatus = useCallback(async () => {
    const status = await models.claudeCodeStatus();
    setClaudeCodeStatus(status);
    await refresh();
    return status;
  }, [refresh]);

  const connectClaudeCode = useCallback(async () => {
    const status = await models.connectClaudeCode();
    setClaudeCodeStatus(status);
    await refresh();
    return status;
  }, [refresh]);

  const verifyClaudeCode = useCallback(async () => {
    const status = await models.verifyClaudeCode();
    setClaudeCodeStatus(status);
    await refresh();
    return status;
  }, [refresh]);

  const refreshFoundation = useCallback(async () => {
    const next = await foundation.bootstrap();
    setFoundationSnapshot(next);
    return next;
  }, []);

  const requestExternalSync = useCallback(() => {
    externalSyncPendingRef.current = true;
    if (
      externalSyncTimerRef.current !== null
      || externalSyncRef.current
      || workingRef.current
      || document.visibilityState !== "visible"
    ) {
      return;
    }
    externalSyncTimerRef.current = window.setTimeout(() => {
      externalSyncTimerRef.current = null;
      void externalSyncRunnerRef.current();
    }, 80);
  }, []);

  const syncExternalWrites = useCallback(async () => {
    if (workingRef.current || externalSyncRef.current || document.visibilityState !== "visible") {
      externalSyncPendingRef.current = true;
      return;
    }

    externalSyncRef.current = true;
    externalSyncPendingRef.current = false;
    try {
      const openRequest = openRequestRef.current;
      const noteAtStart = activeNoteRef.current;
      const next = await refresh();
      setExternalRefreshVersion((version) => version + 1);

      if (dirtyRef.current && noteAtStart) {
        externalNoteSyncPendingRef.current = true;
      } else if (noteAtStart) {
        if (next.notes.some((note) => note.id === noteAtStart.id)) {
          const detail = await docket.getNote(noteAtStart.id);
          if (
            openRequest === openRequestRef.current
            && !dirtyRef.current
            && activeNoteRef.current?.id === noteAtStart.id
          ) {
            externalNoteSyncPendingRef.current = false;
            setActiveNote(detail);
            setNoteDraft({ title: detail.title, body: detail.body });
          }
        } else if (
          openRequest === openRequestRef.current
          && !dirtyRef.current
          && activeNoteRef.current?.id === noteAtStart.id
        ) {
          externalNoteSyncPendingRef.current = false;
          setActiveNote(null);
          setSelectedNoteId(null);
        }
      }
      externalSyncFailuresRef.current = 0;
    } catch (error) {
      externalSyncFailuresRef.current += 1;
      if (externalSyncFailuresRef.current <= 2) {
        externalSyncPendingRef.current = true;
      } else {
        externalSyncFailuresRef.current = 0;
        notify(errorMessage(error), "error");
      }
    } finally {
      externalSyncRef.current = false;
      if (externalSyncPendingRef.current) requestExternalSync();
    }
  }, [notify, refresh, requestExternalSync]);
  externalSyncRunnerRef.current = syncExternalWrites;

  const saveNote = useCallback(async (silent = false, forceConflict = false) => {
    if (!activeNote) return null;
    const noteAtStart = activeNote;
    if (noteSaveConflictRef.current === noteAtStart.id) {
      if (!forceConflict) {
        if (!noteConflict) notify("Choose which version to keep before continuing.", "error");
        return null;
      }
      noteSaveConflictRef.current = null;
    }
    if (!dirty) return { note: activeNote, complete: true } satisfies NoteSaveResult;
    if (working) return null;
    const draftAtStart = noteDraft;
    if (draftAtStart.body.includes("docket-pending://")) {
      notify("Wait for the pasted screenshot to finish staging, or remove it before saving.", "error");
      return null;
    }
    setWorking("Saving note");
    try {
      const updated = await docket.updateNote({
        noteId: noteAtStart.id,
        title: draftAtStart.title.trim() || "Untitled note",
        body: draftAtStart.body,
        baseRevision: noteAtStart.revision
      });
      if (activeNoteRef.current?.id === noteAtStart.id) {
        setActiveNote(updated);
        const currentDraft = noteDraftRef.current;
        const unchangedDuringSave = currentDraft.title === draftAtStart.title && currentDraft.body === draftAtStart.body;
        if (unchangedDuringSave) setNoteDraft({ title: updated.title, body: updated.body });
      }
      await refresh();
      const currentDraft = noteDraftRef.current;
      const complete = activeNoteRef.current?.id === noteAtStart.id
        && currentDraft.title === updated.title
        && currentDraft.body === updated.body;
      if (complete) noteSaveConflictRef.current = null;
      if (!silent && complete) notify("Note saved");
      return { note: updated, complete } satisfies NoteSaveResult;
    } catch (error) {
      const message = errorMessage(error);
      if (message.toLowerCase().includes("revision conflict")) {
        try {
          const latest = await docket.getNote(noteAtStart.id);
          if (activeNoteRef.current?.id === noteAtStart.id) {
            setActiveNote(latest);
            noteSaveConflictRef.current = noteAtStart.id;
            setNoteConflict({ noteId: noteAtStart.id, latest, localDraft: { ...noteDraftRef.current } });
          }
          notify("This entry changed elsewhere. Your draft is intact; review it, then retry saving.", "error");
        } catch {
          notify(message, "error");
        }
      } else {
        notify(message, "error");
      }
      return null;
    } finally {
      setWorking("");
    }
  }, [activeNote, dirty, noteConflict, noteDraft, notify, refresh, working]);

  async function useLatestConflictedNote() {
    if (!noteConflict || conflictBusy) return;
    setConflictBusy(true);
    try {
      const latest = await docket.getNote(noteConflict.noteId);
      if (activeNoteRef.current?.id !== noteConflict.noteId) return;
      setActiveNote(latest);
      setNoteDraft({ title: latest.title, body: latest.body });
      noteSaveConflictRef.current = null;
      setNoteConflict(null);
      setNoteRecoveryVersion((current) => current + 1);
      await refresh();
      notify("Latest saved version loaded", "info");
    } catch (error) {
      notify(errorMessage(error), "error");
    } finally {
      setConflictBusy(false);
    }
  }

  async function keepLocalConflictedNote() {
    if (!noteConflict || conflictBusy) return;
    setConflictBusy(true);
    try {
      const result = await saveNote(true, true);
      if (!result?.complete) return;
      noteSaveConflictRef.current = null;
      setNoteConflict(null);
      setNoteRecoveryVersion((current) => current + 1);
      notify("Your version was saved");
    } finally {
      setConflictBusy(false);
    }
  }

  const openNote = useCallback(async (noteId: string, skipSave = false) => {
    if (working && !skipSave) return;
    const requestId = ++openRequestRef.current;
    if (!skipSave && dirty) {
      const saved = await saveNote();
      if (!saved?.complete || requestId !== openRequestRef.current) return;
    }
    try {
      const detail = await docket.getNote(noteId);
      if (requestId !== openRequestRef.current) return;
      if (detail.noteKind === "system") {
        setSelectedNoteId(null);
        setActiveNote(null);
        setNoteDraft({ title: "", body: "" });
        if (detail.source?.path === "docket://inbox" || detail.source?.path === "docket://tasks") {
          setActiveView("tasks");
        } else {
          setActiveView("tasks");
          notify("That source is managed internally by Docket.", "info");
        }
        return;
      }
      setSelectedNoteId(noteId);
      setActiveView(detail.noteKind === "journal" ? "journal" : "notes");
      setActiveNote(detail);
      setNoteDraft({ title: detail.title, body: detail.body });
    } catch (error) {
      if (requestId === openRequestRef.current) notify(errorMessage(error), "error");
    }
  }, [dirty, notify, saveNote, working]);

  const initialize = useCallback(async () => {
    setLoading(true);
    setStartupError("");
    try {
      const [next, , initialClaudeCodeStatus] = await Promise.all([
        refresh(),
        refreshFoundation(),
        models.claudeCodeStatus().catch(() => null)
      ]);
      if (initialClaudeCodeStatus) setClaudeCodeStatus(initialClaudeCodeStatus);
      const first = next.notes.find((note) => note.noteKind !== "system");
      if (first) {
        const detail = await docket.getNote(first.id);
        setSelectedNoteId(first.id);
        setActiveNote(detail);
        setNoteDraft({ title: detail.title, body: detail.body });
      }
    } catch (error) {
      setStartupError(errorMessage(error));
    } finally {
      setLoading(false);
    }
  }, [refresh, refreshFoundation]);

  useEffect(() => {
    if (initializedRef.current) return;
    initializedRef.current = true;
    void initialize();
  }, [initialize]);

  useEffect(() => {
    if (!dirty && !dirtyCanvasProjectId && !modelProfileDirty) return;
    const warn = (event: BeforeUnloadEvent) => {
      event.preventDefault();
      event.returnValue = "";
    };
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [dirty, dirtyCanvasProjectId, modelProfileDirty]);

  useEffect(() => {
    const onFocus = () => requestExternalSync();
    const onVisibilityChange = () => {
      if (document.visibilityState === "visible") requestExternalSync();
    };
    window.addEventListener("focus", onFocus);
    document.addEventListener("visibilitychange", onVisibilityChange);
    return () => {
      window.removeEventListener("focus", onFocus);
      document.removeEventListener("visibilitychange", onVisibilityChange);
    };
  }, [requestExternalSync]);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void docket.onMcpActivity(() => requestExternalSync())
      .then((nextUnlisten) => {
        if (disposed) nextUnlisten();
        else {
          unlisten = nextUnlisten;
          requestExternalSync();
        }
      })
      .catch((error) => notify(errorMessage(error), "error"));
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [notify, requestExternalSync]);

  useEffect(() => {
    if (activeFoundationAppId !== "app_docket") return;
    const interval = window.setInterval(requestExternalSync, 3_000);
    return () => window.clearInterval(interval);
  }, [activeFoundationAppId, requestExternalSync]);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void docket.quickCaptureShortcutInfo()
      .then((info) => {
        if (!disposed) setQuickCaptureShortcut(info);
      })
      .catch((error) => notify(errorMessage(error), "error"));
    void docket.onQuickCaptureSaved(() => requestExternalSync())
      .then((nextUnlisten) => {
        if (disposed) nextUnlisten();
        else unlisten = nextUnlisten;
      })
      .catch((error) => notify(errorMessage(error), "error"));
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [notify, requestExternalSync]);

  useEffect(() => {
    if (!working && externalSyncPendingRef.current) requestExternalSync();
  }, [requestExternalSync, working]);

  useEffect(() => {
    if (!dirty && externalNoteSyncPendingRef.current) requestExternalSync();
  }, [dirty, requestExternalSync]);

  useEffect(() => () => {
    if (externalSyncTimerRef.current !== null) {
      window.clearTimeout(externalSyncTimerRef.current);
    }
  }, []);

  useEffect(() => {
    if (activeFoundationAppId !== "app_docket") return;
    const onKeyDown = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        searchInputRef.current?.focus();
        searchInputRef.current?.select();
        return;
      }
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "s") {
        event.preventDefault();
        void saveNote();
      }
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "n") {
        event.preventDefault();
        void createNote();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [activeFoundationAppId, createNote, saveNote]);

  async function createNote() {
    if (working) return;
    if (!confirmDiscardModelProfileEdits()) return;
    if (dirty && !(await saveNote())?.complete) return;
    setWorking("Creating note");
    try {
      const created = await docket.createNote("Untitled note", "");
      await refreshAfterCommit();
      await openNote(created.id, true);
      notify("New note created");
    } catch (error) {
      notify(errorMessage(error), "error");
    } finally {
      setWorking("");
    }
  }

  async function openJournalEntry(noteId: string, skipSave = false) {
    if (working && !skipSave) return;
    if (!skipSave && dirty && !(await saveNote(true))?.complete) return;
    const requestId = ++openRequestRef.current;
    try {
      const detail = await docket.getNote(noteId);
      if (requestId !== openRequestRef.current) return;
      setSelectedNoteId(noteId);
      setActiveNote(detail);
      setNoteDraft({ title: detail.title, body: detail.body });
      setActiveView("journal");
    } catch (error) {
      if (requestId === openRequestRef.current) notify(errorMessage(error), "error");
    }
  }

  async function showJournal(skipSave = false) {
    if (!skipSave && dirty && !(await saveNote(true))?.complete) return;
    const today = localDateKey();
    const existing = snapshot?.notes.find((note) => note.noteKind === "journal" && note.entryDate === today);
    setActiveView("journal");
    if (existing) {
      await openJournalEntry(existing.id, true);
    } else {
      ++openRequestRef.current;
      setSelectedNoteId(null);
      setActiveNote(null);
      setNoteDraft({ title: "", body: "" });
    }
  }

  async function startTodayJournal() {
    if (dirty && !(await saveNote(true))?.complete) return;
    setWorking("Opening today’s journal");
    try {
      const entry = await docket.getOrCreateJournalEntry(localDateKey());
      await refreshAfterCommit();
      setSelectedNoteId(entry.id);
      setActiveNote(entry);
      setNoteDraft({ title: entry.title, body: entry.body });
      setActiveView("journal");
    } catch (error) {
      notify(errorMessage(error), "error");
    } finally {
      setWorking("");
    }
  }

  async function createDirectTask(title: string, body = "", dueAt?: string, category?: string, impact?: TaskImpact) {
    await docket.createTask(title, body, dueAt, category, impact);
    await refreshAfterCommit();
    notify("Task added");
  }

  async function updateDirectTask(task: KnowledgeItem, input: { title: string; body: string; dueAt?: string; category?: string; impact?: TaskImpact; status: KnowledgeItem["status"] }, quiet = false) {
    await docket.updateTask({ taskId: task.id, ...input });
    await refreshAfterCommit();
    if (!quiet) notify("Task updated");
  }

  async function reorderTasks(taskIds: string[]) {
    await docket.reorderTasks(taskIds);
    await refreshAfterCommit();
  }

  async function toggleTask(task: KnowledgeItem) {
    try {
      const nextStatus = task.status === "done" || task.status === "dismissed" ? "open" : "done";
      await docket.updateKnowledgeItem(task.id, nextStatus);
      await refreshAfterCommit();
      notify(task.status === "dismissed" ? "Task restored" : task.status === "done" ? "Task reopened" : "Task completed");
    } catch (error) {
      notify(errorMessage(error), "error");
    }
  }

  // The Tasks view confirms inline: the macOS WebView ignores window.confirm and always cancels.
  async function dismissTask(task: KnowledgeItem) {
    await docket.updateKnowledgeItem(task.id, "dismissed");
    await refreshAfterCommit();
    notify("Task removed", "info");
  }

  async function openTask(taskId: string) {
    if (dirty && !(await saveNote(true))?.complete) return;
    setTaskFocus({ id: taskId, request: Date.now() });
    setActiveView("tasks");
  }

  async function captureInbox(body: string) {
    await docket.captureToInbox(body);
    await refreshAfterCommit();
    notify("Captured to Inbox");
  }

  async function routeInboxItem(item: InboxItem, kind: InboxRouteKind) {
    if (kind === "restore") {
      await docket.updateInboxItem({ itemId: item.id, status: "open" });
      await refreshAfterCommit();
      notify("Inbox item restored", "info");
      return;
    }
    if (kind === "journal" && dirty && !(await saveNote(true))?.complete) {
      throw new Error("Save the current journal entry before processing this Inbox item.");
    }
    const result = await docket.routeInboxItem({
      itemId: item.id,
      destinationKind: kind,
      title: kind === "note" ? captureTitle(item.body) : undefined,
      entryDate: kind === "journal" ? localDateKey() : undefined
    });
    await refreshAfterCommit();
    notify(result.replayed ? `Already moved to ${kind}` : kind === "archive" ? "Inbox item archived" : `Moved to ${kind}`);
  }

  async function switchDocketView(view: View) {
    if (view === activeView) return;
    if (!confirmDiscardModelProfileEdits()) return;
    if (dirty && !(await saveNote(true))?.complete) return;
    if (view === "journal") {
      await showJournal(true);
      return;
    }
    if (view === "notes" && activeNote?.noteKind !== "note") {
      const firstNote = snapshot?.notes.find((note) => note.noteKind === "note");
      if (firstNote) {
        await openNote(firstNote.id, true);
      } else {
        ++openRequestRef.current;
        setSelectedNoteId(null);
        setActiveNote(null);
        setNoteDraft({ title: "", body: "" });
        setActiveView("notes");
      }
      return;
    }
    setActiveView(view);
  }

  async function importMarkdown() {
    if (working) return;
    if (dirty && !(await saveNote())?.complete) return;
    setWorking("Importing Markdown");
    try {
      const result = await docket.importMarkdown();
      if (!result.cancelled) {
        await refresh();
        if (result.noteIds[0]) await openNote(result.noteIds[0], true);
        notify(`${result.importedCount} Markdown ${result.importedCount === 1 ? "note" : "notes"} imported`);
      }
    } catch (error) {
      notify(errorMessage(error), "error");
    } finally {
      setWorking("");
    }
  }

  async function exportWorkspace() {
    if (working) return;
    if (dirty && !(await saveNote())?.complete) return;
    setWorking("Exporting workspace");
    try {
      const result = await docket.exportWorkspace();
      if (!result.cancelled) notify(`${result.exportedCount} notes exported${result.path ? ` to ${result.path}` : ""}`);
    } catch (error) {
      notify(errorMessage(error), "error");
    } finally {
      setWorking("");
    }
  }

  async function deleteActiveNote() {
    if (activeNote?.noteKind === "system") {
      notify("Docket-managed sources cannot be archived.", "error");
      return;
    }
    if (!activeNote || !window.confirm(`Archive “${activeNote.title}”? It will leave active views, while its revision history remains recoverable in the local database.`)) return;
    if (dirty && !(await saveNote())?.complete) return;
    setWorking("Archiving note");
    try {
      await docket.archiveNote(activeNote.id);
      const next = await refresh();
      setActiveNote(null);
      setSelectedNoteId(null);
      const nextUserNote = next.notes.find((note) => note.noteKind === "note");
      if (nextUserNote) await openNote(nextUserNote.id, true);
      notify("Note archived", "info");
    } catch (error) {
      notify(errorMessage(error), "error");
    } finally {
      setWorking("");
    }
  }

  async function organizeActiveNote(profileId?: string) {
    if (!activeNote) return;
    if (dirty) {
      const saved = await saveNote();
      if (!saved?.complete) return;
    }
    setWorking("Organizing note");
    try {
      await docket.organizeNote(activeNote.id, profileId);
      await refresh();
      await openNote(activeNote.id, true);
      notify("Proposal ready for review");
    } catch (error) {
      notify(errorMessage(error), "error");
    } finally {
      setWorking("");
    }
  }

  async function proposalChanged() {
    if (!activeNote) return;
    await refresh();
    const detail = await docket.getNote(activeNote.id);
    if (dirty) {
      setActiveNote((current) => current ? { ...current, pendingProposal: detail.pendingProposal } : current);
    } else {
      setActiveNote(detail);
      setNoteDraft({ title: detail.title, body: detail.body });
    }
  }

  async function applyProposal(proposal: Proposal) {
    const itemIds = proposal.items.filter((item) => item.selected).map((item) => item.id);
    if (!itemIds.length) {
      notify("Select at least one proposal item", "info");
      return;
    }
    if (dirty && !(await saveNote())?.complete) return;
    setWorking("Applying proposal");
    try {
      await docket.applyProposal(proposal.id, itemIds);
      await proposalChanged();
      notify(`${itemIds.length} ${itemIds.length === 1 ? "item" : "items"} added to knowledge`);
    } catch (error) {
      notify(errorMessage(error), "error");
    } finally {
      setWorking("");
    }
  }

  async function rejectProposal(proposalId: string) {
    if (dirty && !(await saveNote())?.complete) return;
    setWorking("Rejecting proposal");
    try {
      await docket.rejectProposal(proposalId);
      await proposalChanged();
      notify("Proposal rejected", "info");
    } catch (error) {
      notify(errorMessage(error), "error");
    } finally {
      setWorking("");
    }
  }

  useEffect(() => {
    const query = search.trim();
    const requestId = ++searchRequestRef.current;
    if (!query) {
      setSearchable([]);
      setSearchLoading(false);
      return;
    }
    setSearchable([]);
    setSearchLoading(true);
    const timer = window.setTimeout(() => {
      docket.search(query, 10)
        .then((results) => {
          if (requestId !== searchRequestRef.current) return;
          setSearchable(results.map((result) => ({
            id: `${result.kind}:${result.id}`,
            objectId: result.id,
            kind: result.kind,
            title: result.title,
            meta: snapshot?.knowledgeItems.some((item) => item.id === result.id && item.kind === "task") ? "Task" : titleCase(result.kind),
            noteId: result.noteId || undefined
          })));
        })
        .catch((error) => {
          if (requestId === searchRequestRef.current) notify(errorMessage(error), "error");
        })
        .finally(() => {
          if (requestId === searchRequestRef.current) setSearchLoading(false);
        });
    }, 140);
    return () => window.clearTimeout(timer);
  }, [externalRefreshVersion, notify, search, snapshot?.knowledgeItems]);

  function confirmDiscardCanvasEdits() {
    if (!dirtyCanvasProjectId) return true;
    const projectName = selectedCanvasProject?.name ?? "this Canvas project";
    const confirmed = window.confirm(
      `Discard unsaved changes in ${projectName}? This cannot be undone.`
    );
    if (confirmed) setDirtyCanvasProjectId(null);
    return confirmed;
  }

  function confirmDiscardModelProfileEdits() {
    if (!modelProfileDirty) return true;
    const confirmed = window.confirm(
      "Discard unsaved model profile changes? This cannot be undone."
    );
    if (confirmed) setModelProfileDirty(false);
    return confirmed;
  }

  const canvasDirtyChanged = useCallback((projectId: string, isDirty: boolean) => {
    setDirtyCanvasProjectId((current) => {
      if (isDirty) return projectId;
      return current === projectId ? null : current;
    });
  }, []);

  const modelProfileDirtyChanged = useCallback((isDirty: boolean) => {
    setModelProfileDirty(isDirty);
  }, []);

  async function openFoundationApp(appId: string) {
    const app = foundationSnapshot?.apps.find((candidate) => candidate.id === appId);
    if (!app || !app.installed) {
      notify("This app must be built and installed from Canvas first", "info");
      return false;
    }
    if (appId === activeFoundationAppId) {
      setFoundationLauncherOpen(false);
      return true;
    }
    if (
      activeFoundationAppId === "app_canvas"
      && !confirmDiscardCanvasEdits()
    ) {
      return false;
    }
    if (!confirmDiscardModelProfileEdits()) return false;
    if (dirty && !(await saveNote())?.complete) return false;
    setActiveFoundationAppId(appId);
    setFoundationLauncherOpen(false);
    if (appId === "app_canvas") {
      setSelectedCanvasProject(null);
    } else {
      setGeneratedRoute(app.routes[0]?.path ?? "/");
    }
    return true;
  }

  async function selectCanvasProject(projectId: string | null) {
    if (projectId === selectedCanvasProject?.id) return true;
    if (!confirmDiscardCanvasEdits()) return false;
    const requestId = ++canvasProjectRequestRef.current;
    if (!projectId) {
      setSelectedCanvasProject(null);
      return true;
    }
    try {
      const project = await foundation.getProject(projectId);
      if (requestId !== canvasProjectRequestRef.current) return false;
      setSelectedCanvasProject(project);
      return true;
    } catch (error) {
      if (requestId === canvasProjectRequestRef.current) {
        notify(errorMessage(error), "error");
      }
      return false;
    }
  }

  async function openCanvasProject(projectId: string) {
    if (activeFoundationAppId !== "app_canvas") {
      if (!await openFoundationApp("app_canvas")) return;
    }
    await selectCanvasProject(projectId);
  }

  function openCanvasCreateDialog() {
    setFoundationLauncherOpen(false);
    setCanvasCreateError("");
    setCanvasCreateOpen(true);
  }

  async function createCanvasProject(input: CanvasCreateProjectInput) {
    if (!confirmDiscardCanvasEdits()) return;
    if (!confirmDiscardModelProfileEdits()) return;
    if (activeFoundationAppId === "app_docket" && dirty && !(await saveNote())?.complete) return;
    setCanvasCreateBusy(true);
    setCanvasCreateError("");
    try {
      const project = await foundation.createProject(
        input.name,
        input.description
      );
      setActiveFoundationAppId("app_canvas");
      setSelectedCanvasProject(project);
      setCanvasCreateOpen(false);
      notify("Canvas project created");
      try {
        await refreshFoundation();
      } catch (refreshError) {
        notify(
          `Project created, but the project list could not refresh: ${errorMessage(refreshError)}`,
          "info"
        );
      }
    } catch (error) {
      const message = errorMessage(error);
      setCanvasCreateError(message);
      notify(message, "error");
    } finally {
      setCanvasCreateBusy(false);
    }
  }

  async function saveCanvasFile(projectId: string, file: CanvasSourceFile) {
    const project = await foundation.saveFile(projectId, file);
    setSelectedCanvasProject(project);
    await refreshFoundation();
  }

  async function saveCanvasManifest(
    projectId: string,
    manifest: FoundationAppDescriptor
  ) {
    const project = await foundation.saveManifest(projectId, manifest);
    setSelectedCanvasProject(project);
    await refreshFoundation();
  }

  async function buildCanvasProject(projectId: string) {
    const project = await foundation.buildProject(projectId);
    setSelectedCanvasProject(project);
    await refreshFoundation();
    notify("Immutable app release built");
  }

  async function installCanvasProject(
    projectId: string,
    releaseId: string,
    capabilityIds: string[]
  ) {
    const project = await foundation.installProject(projectId, releaseId, capabilityIds);
    setSelectedCanvasProject(project);
    await refreshFoundation();
    notify(`${project.name} installed in Foundation`);
  }

  async function handleGeneratedRequest(context: GeneratedAppRequestContext) {
    return foundation.generatedRequest(context);
  }

  async function openKnowledgeBinding(binding: KnowledgeBinding) {
    if (binding.provider !== "docket" || binding.objectType !== "note") return;
    if (!await openFoundationApp("app_docket")) return;
    await openNote(binding.objectId);
  }

  if (loading) {
    return <LoadingScreen />;
  }

  if (startupError || !snapshot || !foundationSnapshot) {
    return (
      <StartupFailure
        message={startupError || "Foundation could not open its local stores."}
        retry={() => void initialize()}
      />
    );
  }

  const pendingCount = snapshot.proposals.filter((proposal) => proposal.status === "pending").length;
  const activeFoundationApp = foundationSnapshot.apps.find(
    (app) => app.id === activeFoundationAppId
  ) ?? foundationSnapshot.apps[0];

  const foundationSidebar = activeFoundationAppId === "app_docket" ? (
    <div className="sidebar foundationEmbeddedSidebar">
      <div className="workspaceIdentity" aria-label={`${snapshot.workspace.name}, local workspace`}>
        <span className="workspaceMonogram">D</span>
        <span><strong>{snapshot.workspace.name}</strong><small>Local workspace</small></span>
      </div>

      <nav className="mainNav" aria-label="Docket">
        {NAV_ITEMS.map((item) => (
          <button key={item.id} className={activeView === item.id ? "active" : ""} aria-current={activeView === item.id ? "page" : undefined} onClick={() => void switchDocketView(item.id)}>
            <Icon name={item.icon} /><span>{item.label}</span>
            {item.id === "tasks" && <small>{snapshot.knowledgeItems.filter((entry) => entry.kind === "task" && entry.status === "open").length + snapshot.inboxItems.filter((entry) => entry.status === "open").length}</small>}
          </button>
        ))}
      </nav>

      <p className="navLabel">Library</p>
      <nav className="mainNav" aria-label="Docket library">
        {LIBRARY_ITEMS.map((item) => (
          <button key={item.id} className={activeView === item.id ? "active" : ""} aria-current={activeView === item.id ? "page" : undefined} onClick={() => void switchDocketView(item.id)}>
            <Icon name={item.icon} /><span>{item.label}</span>
          </button>
        ))}
      </nav>

      <p className="navLabel">System</p>
      <nav className="mainNav" aria-label="Docket system">
        {SYSTEM_ITEMS.map((item) => (
          <button key={item.id} className={activeView === item.id ? "active" : ""} aria-current={activeView === item.id ? "page" : undefined} onClick={() => void switchDocketView(item.id)}>
            <Icon name={item.icon} /><span>{item.label}</span>
          </button>
        ))}
      </nav>

      <div className="sidebarFoot">
        <button type="button" onClick={() => void exportWorkspace()}><Icon name="download" /> Export workspace</button>
      </div>
    </div>
  ) : undefined;

  const foundationTopbar = activeFoundationAppId === "app_docket" ? (
    <div className="foundationNativeTopbar">
      <div className="globalSearch">
        <Icon name="search" />
        <input ref={searchInputRef} value={search} onChange={(event) => setSearch(event.target.value)} placeholder="Search everything…" aria-label="Search everything" />
        <kbd>⌘K</kbd>
        {search.trim() && (
          <div className="searchPopover">
            {searchLoading ? <p>Searching…</p> : searchable.length ? searchable.map((result) => (
              <button key={result.id} onClick={() => {
                if (!confirmDiscardModelProfileEdits()) return;
                setSearch("");
                const task = snapshot.knowledgeItems.find((item) => item.id === result.objectId && item.kind === "task");
                if (task) void openTask(task.id);
                else if (result.noteId) void openNote(result.noteId);
              }}>
                <span>{result.title}</span><small>{result.meta}</small>
              </button>
            )) : <p>No matching notes or knowledge.</p>}
          </div>
        )}
      </div>
      <div className="topbarActions">
        {pendingCount > 0 && <button className="reviewIndicator" onClick={() => {
          if (!confirmDiscardModelProfileEdits()) return;
          const proposal = snapshot.proposals.find((candidate) => candidate.status === "pending");
          if (proposal) void openNote(proposal.noteId);
        }}><span>{pendingCount}</span> awaiting review</button>}
        <button className="quickCaptureButton" type="button" onClick={openQuickCapture} title={`Quick capture to Inbox (${quickCaptureShortcut.label})`}>
          <Icon name="plus" /> Quick capture
        </button>
      </div>
    </div>
  ) : undefined;

  let foundationContent: ReactNode;
  if (activeFoundationAppId === "app_docket") {
    foundationContent = (
      <div className="foundationNativeContent">
        {activeView === "journal" && (
          <JournalView
            key={`${activeNote?.id ?? "empty"}:${noteRecoveryVersion}`}
            notes={snapshot.notes}
            activeNote={activeNote}
            draft={noteDraft}
            setDraft={setNoteDraft}
            dirty={dirty}
            working={working}
            conflict={noteConflict?.noteId === activeNote?.id}
            openEntry={openJournalEntry}
            startToday={startTodayJournal}
            save={saveNote}
            renderEditor={({ body, onChange, placeholder, focusRequest }) => (
              <HybridEditor
                body={body}
                onChange={onChange}
                disabled={false}
                placeholder={placeholder}
                focusRequest={focusRequest}
                onPasteImage={() => false}
                renderScreenshot={() => <p className="hybridScreenshotPlaceholder">Screenshot</p>}
              />
            )}
          />
        )}
        {activeView === "notes" && (
          <NotesView
            notes={snapshot.notes.filter((note) => note.noteKind === "note")}
            selectedNoteId={selectedNoteId}
            activeNote={activeNote}
            draft={noteDraft}
            setDraft={setNoteDraft}
            dirty={dirty}
            working={working}
            profiles={snapshot.modelProfiles}
            claudeCodeStatus={claudeCodeStatus}
            createNote={createNote}
            openNote={openNote}
            saveNote={saveNote}
            deleteNote={deleteActiveNote}
            organizeNote={organizeActiveNote}
            importMarkdown={importMarkdown}
            proposalChanged={proposalChanged}
            applyProposal={applyProposal}
            rejectProposal={rejectProposal}
            notify={notify}
          />
        )}
        {activeView === "tasks" && (
          <LifeTasksView
            items={snapshot.knowledgeItems}
            inboxItems={snapshot.inboxItems}
            routeInbox={routeInboxItem}
            createTask={createDirectTask}
            updateTask={updateDirectTask}
            reorderTasks={reorderTasks}
            toggleTask={toggleTask}
            dismissTask={dismissTask}
            focus={taskFocus}
            clearFocus={() => setTaskFocus(null)}
            now={now}
            notify={notify}
          />
        )}
        {activeView === "knowledge" && (
          <KnowledgeView items={snapshot.knowledgeItems} openNote={openNote} />
        )}
        {activeView === "graph" && (
          <GraphView snapshot={snapshot} openNote={openNote} notify={notify} refreshVersion={externalRefreshVersion} />
        )}
        {activeView === "archive" && (
          <ArchiveView refresh={refresh} notify={notify} refreshVersion={externalRefreshVersion} />
        )}
        {activeView === "mcp" && (
          <McpView initial={snapshot.mcp} notify={notify} />
        )}
        {activeView === "models" && (
          <ModelsView
            profiles={snapshot.modelProfiles}
            claudeCodeStatus={claudeCodeStatus}
            refresh={refresh}
            refreshClaudeCodeStatus={refreshClaudeCodeStatus}
            connectClaudeCode={connectClaudeCode}
            verifyClaudeCode={verifyClaudeCode}
            notify={notify}
            onDirtyChange={modelProfileDirtyChanged}
          />
        )}
      </div>
    );
  } else if (activeFoundationAppId === "app_canvas") {
    const previewAppId = selectedCanvasProject?.manifest.id;
    foundationContent = (
      <Suspense fallback={<div className="foundationSurfaceLoading" role="status">Opening Canvas…</div>}>
        <CanvasSurface
          projects={foundationSnapshot.projects}
          selectedProject={selectedCanvasProject}
          previewBundle={selectedCanvasProject?.previewBundle
            ?? (previewAppId ? foundationSnapshot.bundles[previewAppId] : undefined)}
          previewGrants={previewAppId
            && selectedCanvasProject?.latestReleaseId === selectedCanvasProject?.installedReleaseId
            ? foundationSnapshot.grants[previewAppId]
            : []}
          onSelectProject={(projectId) => void selectCanvasProject(projectId)}
          onCreateProject={openCanvasCreateDialog}
          onSaveFile={saveCanvasFile}
          onSaveManifest={saveCanvasManifest}
          onBuild={buildCanvasProject}
          onInstall={installCanvasProject}
          onOpenApp={(appId) => void openFoundationApp(appId)}
          onDirtyChange={canvasDirtyChanged}
          onOpenKnowledgeBinding={(binding) => void openKnowledgeBinding(binding)}
          onPreviewRequest={handleGeneratedRequest}
        />
      </Suspense>
    );
  } else {
    const app = activeFoundationApp;
    const bundle = app ? foundationSnapshot.bundles[app.id] : undefined;
    const grants = app ? foundationSnapshot.grants[app.id] ?? [] : [];
    const installation = app ? foundationSnapshot.installations[app.id] : undefined;
    if (!app || !bundle || !installation) {
      foundationContent = (
        <div className="foundationUnavailableApp">
          <Icon name="shield" />
          <h1>This app is not installed.</h1>
          <p>Open its Canvas project, review the requested capabilities, and install the current release.</p>
          {app?.sourceProjectId && (
            <button className="primaryButton" type="button" onClick={() => {
              void openCanvasProject(app.sourceProjectId!);
            }}>Open in Canvas</button>
          )}
        </div>
      );
    } else {
      foundationContent = (
        <GeneratedAppHost
          app={app}
          installationId={installation.id}
          bundle={bundle}
          grants={grants}
          route={generatedRoute}
          onRequest={handleGeneratedRequest}
          onNavigate={setGeneratedRoute}
        />
      );
    }
  }

  const titlePath = activeFoundationAppId === "app_docket"
    ? ["Docket", snapshot.workspace.name]
    : activeFoundationAppId === "app_canvas"
      ? ["Canvas", selectedCanvasProject?.name ?? "Projects"]
      : [activeFoundationApp?.name ?? "App"];

  return (
    <>
      <FoundationShell
        apps={foundationSnapshot.apps}
        activeAppId={activeFoundationAppId}
        titlePath={titlePath}
        sidebar={foundationSidebar}
        topbar={foundationTopbar}
        launcherOpen={foundationLauncherOpen}
        runtimeLabel={runningInTauri ? "Local desktop" : "Browser preview"}
        runtimeReady={runningInTauri}
        previewTrafficLights={!runningInTauri}
        onOpenApp={(appId) => void openFoundationApp(appId)}
        onOpenLauncher={() => setFoundationLauncherOpen(true)}
        onCloseLauncher={() => setFoundationLauncherOpen(false)}
        onOpenProject={(projectId) => {
          void openCanvasProject(projectId);
        }}
        onCreateApp={() => {
          openCanvasCreateDialog();
        }}
      >
        {foundationContent}
      </FoundationShell>
      <CanvasCreateDialog
        open={canvasCreateOpen}
        busy={canvasCreateBusy}
        error={canvasCreateError}
        onClose={() => {
          if (!canvasCreateBusy) {
            setCanvasCreateOpen(false);
            setCanvasCreateError("");
          }
        }}
        onConfirm={createCanvasProject}
      />
      {noteConflict && (
        <div className="noteConflictBackdrop">
          <section className="noteConflictDialog" role="dialog" aria-modal="true" aria-labelledby="note-conflict-title" aria-describedby="note-conflict-description">
            <header>
              <span><Icon name="clock" /></span>
              <div>
                <p>Save conflict</p>
                <h2 id="note-conflict-title">This entry changed somewhere else</h2>
              </div>
            </header>
            <p id="note-conflict-description">Your writing is still here. Compare the two versions, then choose which one should become current. If you keep yours, the newer saved version remains in revision history.</p>
            <div className="noteConflictVersions">
              <article><strong>Your version</strong><h3>{noteConflict.localDraft.title || "Untitled note"}</h3><p>{noteConflict.localDraft.body.slice(0, 420) || "Empty entry"}</p></article>
              <article><strong>Latest saved version</strong><h3>{noteConflict.latest.title}</h3><p>{noteConflict.latest.body.slice(0, 420) || "Empty entry"}</p></article>
            </div>
            <footer>
              <button type="button" autoFocus disabled={conflictBusy} onClick={() => void useLatestConflictedNote()}>Use latest version</button>
              <button className="primaryButton" type="button" disabled={conflictBusy} onClick={() => void keepLocalConflictedNote()}>{conflictBusy ? "Resolving…" : "Keep my version"}</button>
            </footer>
          </section>
        </div>
      )}
      {working && <div className="workingBar"><span />{working}…</div>}
      <div className="toastStack" role="status">
        {toasts.map((toast) => <div key={toast.id} className={`toast ${toast.tone}`}>{toast.message}</div>)}
      </div>
    </>
  );

}

function LoadingScreen() {
  return (
    <main className="loadingScreen">
      <div className="loadingMark">F</div>
      <h1>Opening Foundation</h1>
      <p>Loading apps and local services…</p>
      <span className="loadingLine" />
    </main>
  );
}

function StartupFailure({ message, retry }: { message: string; retry: () => void }) {
  return (
    <main className="loadingScreen startupFailure" role="alert">
      <div className="loadingMark">!</div>
      <h1>Foundation could not open</h1>
      <p>{message}</p>
      <button className="primaryButton" type="button" onClick={retry}>Try again</button>
      <small>Your local data was not reset or deleted.</small>
    </main>
  );
}

function HomeView({ snapshot, openNote, goTo, openModels, createNote }: {
  snapshot: BootstrapResponse;
  openNote: (id: string) => Promise<void>;
  goTo: (view: View) => void;
  openModels: () => void;
  createNote: () => Promise<void>;
}) {
  const openTasks = snapshot.knowledgeItems.filter((item) => item.kind === "task" && item.status === "open");
  const linkedObjects = snapshot.knowledgeItems.filter((item) => snapshot.relations.some((relation) => relation.fromId === item.id || relation.toId === item.id)).length;
  return (
    <div className="viewScroll homeView">
      <section className="homeHero">
        <div>
          <p className="eyebrow">Your active second brain</p>
          <h1>What needs your attention?</h1>
          <p>Docket keeps the source, proposes structure, and leaves the final call with you.</p>
        </div>
        <button className="primaryButton" onClick={() => void createNote()}><Icon name="plus" /> Capture something</button>
      </section>

      <section className="metricRow">
        <button onClick={() => goTo("notes")}><strong>{snapshot.notes.length}</strong><span>notes</span><small>portable Markdown</small></button>
        <button onClick={() => goTo("tasks")}><strong>{openTasks.length}</strong><span>open loops</span><small>{openTasks.filter((task) => task.dueAt).length} with a date</small></button>
        <button onClick={() => goTo("graph")}><strong>{linkedObjects}</strong><span>linked objects</span><small>{snapshot.relations.length} relationships</small></button>
        <button onClick={openModels}><strong>{snapshot.modelProfiles.length}</strong><span>model profiles</span><small>{snapshot.modelProfiles.some((profile) => profile.isDefault) ? "default configured" : "choose a default"}</small></button>
      </section>

      <div className="homeGrid">
        <section className="sectionCard attentionCard">
          <div className="sectionHeading">
            <div><p className="eyebrow">Signals</p><h2>Worth a look</h2></div>
            <span>{snapshot.insights.openLoops.length + snapshot.insights.staleItems.length + snapshot.insights.contradictions.length}</span>
          </div>
          <InsightGroup label="Open loops" items={snapshot.insights.openLoops} openNote={openNote} />
          <InsightGroup label="Contradictions" items={snapshot.insights.contradictions} openNote={openNote} />
          <InsightGroup label="Stale" items={snapshot.insights.staleItems} openNote={openNote} />
        </section>

        <section className="sectionCard recentCard">
          <div className="sectionHeading"><div><p className="eyebrow">Workspace</p><h2>Recently touched</h2></div><button onClick={() => goTo("notes")}>View all <Icon name="arrow" /></button></div>
          <div className="recentNotes">
            {snapshot.notes.slice(0, 5).map((note) => (
              <button key={note.id} onClick={() => void openNote(note.id)}>
                <span className="noteGlyph"><Icon name="note" /></span>
                <span><strong>{note.title}</strong><small>{note.excerpt}</small></span>
                <time>{relativeTime(note.updatedAt)}</time>
              </button>
            ))}
          </div>
        </section>
      </div>

      <section className="principleStrip">
        <Icon name="shield" />
        <div><strong>Models propose. You decide.</strong><span>AI output stays in review until you accept it. Original sources and revisions remain intact.</span></div>
        <button onClick={openModels}>Model settings <Icon name="chevron" /></button>
      </section>
    </div>
  );
}

function InsightGroup({ label, items, openNote }: { label: string; items: InsightItem[]; openNote: (id: string) => Promise<void> }) {
  if (!items.length) return null;
  return (
    <div className="insightGroup">
      <p>{label}</p>
      {items.slice(0, 2).map((item) => (
        <button key={item.id} onClick={() => item.sourceNoteIds[0] && void openNote(item.sourceNoteIds[0])}>
          <span className={`signalDot ${item.severity}`} />
          <span><strong>{item.title}</strong><small>{item.detail}</small></span>
          <Icon name="chevron" />
        </button>
      ))}
    </div>
  );
}

type ScreenshotUiStatus = "staging" | "consent-needed" | "analyzing" | "suggested" | "failed" | "accepted";

type ScreenshotUiState = {
  noteId: string;
  pendingId?: string;
  assetId?: string;
  analysisId?: string;
  status: ScreenshotUiStatus;
  dataUrl?: string;
  fallbackCaption: string;
  caption: string;
  description: string;
  ocrText: string;
  error?: string;
  busyLabel?: string;
  profileId?: string;
  relatedNotes: SearchResult[];
  aiDraft: boolean;
  manualDetails?: boolean;
  joinOnRemove?: boolean;
  file?: File;
};

type ScreenshotMarkdownBlock = {
  kind: "pending" | "asset";
  key: string;
  assetId?: string;
  analysisId?: string;
  caption: string;
  description: string;
  ocrText: string;
  hasDetails: boolean;
  start: number;
  count: number;
  rawLines: string[];
};

type ScreenshotRenderer = (block: ScreenshotMarkdownBlock, readOnly: boolean) => ReactNode;

const SCREENSHOT_MAX_BYTES = 20 * 1024 * 1024;
const VISION_PROFILE_STORAGE_KEY = "docket.vision.selected-profile.v1";
const VISION_CONSENT_STORAGE_PREFIX = "docket.vision.consent.v1:";

function screenshotStateKey(noteId: string, markerKey: string) {
  return `${noteId}::${markerKey}`;
}

function screenshotFallbackCaption() {
  const stamp = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" }).format(new Date());
  return `Screenshot — ${stamp}`;
}

function screenshotPendingMarker(pendingId: string, caption: string) {
  return `![${escapeMarkdownCaption(caption)}](docket-pending://${pendingId})`;
}

function screenshotAssetMarker(assetId: string, caption: string, analysisId?: string) {
  const title = analysisId ? ` "docket-analysis:${analysisId}"` : "";
  return `![${escapeMarkdownCaption(caption)}](docket-asset://${assetId}${title})`;
}

function escapeMarkdownCaption(value: string) {
  return value.replace(/[\r\n]+/g, " ").replace(/\\/g, "\\\\").replace(/\[/g, "\\[").replace(/\]/g, "\\]").trim().slice(0, 160) || "Screenshot";
}

function unescapeMarkdownCaption(value: string) {
  return value.replace(/\\([\\\[\]])/g, "$1");
}

function longestBacktickRun(value: string) {
  return [...value.matchAll(/`+/g)].reduce((longest, match) => Math.max(longest, match[0].length), 0);
}

function serializeScreenshotDetails(assetId: string, analysisId: string | undefined, caption: string, description: string, ocrText: string) {
  const owner = analysisId ? `docket-analysis:${analysisId}` : `docket-asset:${assetId}`;
  const cleanDescription = description.replaceAll(`<!-- ${owner}:details:end -->`, "&lt;!-- details end --&gt;").trim().slice(0, 1200);
  const cleanOcr = ocrText.replaceAll(`<!-- ${owner}:details:end -->`, "&lt;!-- details end --&gt;").trim().slice(0, 20_000);
  const fence = "`".repeat(Math.max(3, longestBacktickRun(cleanOcr) + 1));
  const parts = [
    screenshotAssetMarker(assetId, caption, analysisId),
    "",
    `<!-- ${owner}:details:start -->`
  ];
  if (cleanDescription) parts.push(cleanDescription);
  if (cleanOcr) {
    if (cleanDescription) parts.push("");
    parts.push("**Extracted text**", "", `${fence}text`, cleanOcr, fence);
  }
  parts.push(`<!-- ${owner}:details:end -->`);
  return parts.join("\n");
}

function parseScreenshotMarkdownBlock(lines: string[], start: number): ScreenshotMarkdownBlock | null {
  const match = /^!\[(.*)\]\(docket-(pending|asset):\/\/([^\s)\"]+)(?:\s+"docket-analysis:([^"]+)")?\)$/.exec(lines[start] ?? "");
  if (!match) return null;
  const kind = match[2] as ScreenshotMarkdownBlock["kind"];
  const key = match[3];
  const analysisId = match[4] || undefined;
  let count = 1;
  let description = "";
  let ocrText = "";
  let hasDetails = false;
  if (kind === "asset") {
    const owner = analysisId ? `docket-analysis:${analysisId}` : `docket-asset:${key}`;
    const detailsStart = `<!-- ${owner}:details:start -->`;
    const detailsEnd = `<!-- ${owner}:details:end -->`;
    const first = lines[start + 1] === "" ? start + 2 : start + 1;
    if (lines[first] === detailsStart) {
      const end = lines.indexOf(detailsEnd, first + 1);
      if (end >= 0) {
        hasDetails = true;
        count = end - start + 1;
        const owned = lines.slice(first + 1, end);
        const extractedAt = owned.lastIndexOf("**Extracted text**");
        const descriptionLines = extractedAt >= 0 ? owned.slice(0, extractedAt) : owned;
        description = descriptionLines.join("\n").trim();
        if (extractedAt >= 0) {
          const after = owned.slice(extractedAt + 1);
          const fenceAt = after.findIndex((line) => /^(`{3,})text$/.test(line));
          if (fenceAt >= 0) {
            const fence = /^(`{3,})text$/.exec(after[fenceAt])?.[1] ?? "```";
            const closeAt = after.indexOf(fence, fenceAt + 1);
            ocrText = after.slice(fenceAt + 1, closeAt >= 0 ? closeAt : undefined).join("\n").trim();
          }
        }
      }
    }
  }
  return {
    kind,
    key,
    assetId: kind === "asset" ? key : undefined,
    analysisId,
    caption: unescapeMarkdownCaption(match[1]),
    description,
    ocrText,
    hasDetails,
    start,
    count,
    rawLines: lines.slice(start, start + count)
  };
}

function findScreenshotMarkdownBlock(body: string, key: string) {
  const lines = body.split("\n");
  for (let index = 0; index < lines.length; index += 1) {
    const block = parseScreenshotMarkdownBlock(lines, index);
    if (block?.key === key) return block;
    if (block) index += block.count - 1;
  }
  return null;
}

function rewriteScreenshotMarkdownBlock(body: string, key: string, replacement: string) {
  const block = findScreenshotMarkdownBlock(body, key);
  if (!block) return body;
  const lines = body.split("\n");
  const next = [...lines.slice(0, block.start), ...replacement.split("\n"), ...lines.slice(block.start + block.count)];
  return next.join("\n").replace(/^\n{3,}/, "\n\n").replace(/\n{3,}$/, "\n\n");
}

function removeScreenshotMarkdownBlock(body: string, key: string, joinSplitLine = false) {
  const block = findScreenshotMarkdownBlock(body, key);
  if (block && joinSplitLine && block.start > 0 && block.start + block.count < body.split("\n").length) {
    const lines = body.split("\n");
    const joined = `${lines[block.start - 1]}${lines[block.start + block.count]}`;
    return [...lines.slice(0, block.start - 1), joined, ...lines.slice(block.start + block.count + 1)].join("\n").replace(/\n{3,}/g, "\n\n").trimEnd();
  }
  return rewriteScreenshotMarkdownBlock(body, key, "").replace(/\n{3,}/g, "\n\n").trimEnd();
}

function storedVisionConsent(profile: ModelProfile | undefined) {
  const fingerprint = profile?.vision?.profileFingerprint;
  if (!fingerprint) return null;
  try {
    const consent = JSON.parse(localStorage.getItem(`${VISION_CONSENT_STORAGE_PREFIX}${fingerprint}`) || "null") as VisionConsent | null;
    return consent?.granted && consent.profileFingerprint === fingerprint ? consent : null;
  } catch {
    return null;
  }
}

function NotesView(props: {
  notes: NoteSummary[];
  selectedNoteId: string | null;
  activeNote: NoteDetail | null;
  draft: { title: string; body: string };
  setDraft: Dispatch<SetStateAction<{ title: string; body: string }>>;
  dirty: boolean;
  working: string;
  profiles: ModelProfile[];
  claudeCodeStatus: ClaudeCodeStatus | null;
  createNote: () => Promise<void>;
  openNote: (id: string) => Promise<void>;
  saveNote: () => Promise<NoteSaveResult | null>;
  deleteNote: () => Promise<void>;
  organizeNote: (profileId?: string) => Promise<void>;
  importMarkdown: () => Promise<void>;
  proposalChanged: () => Promise<void>;
  applyProposal: (proposal: Proposal) => Promise<void>;
  rejectProposal: (id: string) => Promise<void>;
  notify: (message: string, tone?: Toast["tone"]) => void;
}) {
  const [listQuery, setListQuery] = useState("");
  const [mode, setMode] = useState<"write" | "hybrid" | "read">("hybrid");
  const [showInspector, setShowInspector] = useState(false);
  const [organizerId, setOrganizerId] = useState("");
  const [screenshots, setScreenshots] = useState<Record<string, ScreenshotUiState>>({});
  const [visionProfileOverrides, setVisionProfileOverrides] = useState<Record<string, ModelProfile>>({});
  const [selectedVisionProfileId, setSelectedVisionProfileId] = useState(() => localStorage.getItem(VISION_PROFILE_STORAGE_KEY) || "");
  const [visionConsentRevision, setVisionConsentRevision] = useState(0);
  const hydratingScreenshots = useRef(new Set<string>());
  const latestDraftBody = useRef(props.draft.body);
  const activeNoteIdRef = useRef(props.activeNote?.id ?? "");
  latestDraftBody.current = props.draft.body;
  activeNoteIdRef.current = props.activeNote?.id ?? "";
  const filtered = props.notes.filter((note) => `${note.title} ${note.excerpt} ${note.tags.join(" ")}`.toLowerCase().includes(listQuery.toLowerCase()));
  const proposal = props.activeNote?.pendingProposal;
  const usableProfiles = props.profiles.filter((profile) => !profileConnectionHint(profile, props.claudeCodeStatus));
  const visionProfiles = props.profiles.map((profile) => visionProfileOverrides[profile.id] ?? profile);
  const selectedVisionProfile = visionProfiles.find((profile) => profile.id === selectedVisionProfileId);
  const persistentVisionPermissions = useMemo(
    () => visionProfiles.filter((profile) => Boolean(storedVisionConsent(profile))),
    [visionConsentRevision, visionProfiles]
  );
  const preferredProfile = usableProfiles.find((profile) => profile.isDefault) ?? usableProfiles[0];
  // Fall back to the preferred profile until the user picks one (or if their pick becomes unusable).
  const organizerValue = usableProfiles.some((profile) => profile.id === organizerId) ? organizerId : (preferredProfile?.id ?? "");
  const organizerOptions: DropdownOption[] = props.profiles.length
    ? props.profiles.map((profile) => {
        const hint = profileConnectionHint(profile, props.claudeCodeStatus);
        return { value: profile.id, label: profile.name, disabled: Boolean(hint), hint };
      })
    : [{ value: "", label: "No model profile", disabled: true }];

  const patchScreenshot = (key: string, patch: Partial<ScreenshotUiState>, noteId = activeNoteIdRef.current) => {
    const uiKey = screenshotStateKey(noteId, key);
    setScreenshots((current) => current[uiKey] ? { ...current, [uiKey]: { ...current[uiKey], ...patch } } : current);
  };

  const setDraftBody = (body: string) => {
    latestDraftBody.current = body;
    props.setDraft((current) => current.body === body ? current : { ...current, body });
  };

  const updateDraftBody = (update: (body: string) => string) => {
    latestDraftBody.current = update(latestDraftBody.current);
    props.setDraft((current) => {
      const body = update(current.body);
      latestDraftBody.current = body;
      return body === current.body ? current : { ...current, body };
    });
  };

  const searchRelatedNotes = async (analysis: ScreenshotAnalysis, noteId: string) => {
    const terms = [...(analysis.searchTerms ?? []), analysis.caption, ...analysis.description.split(/\W+/)]
      .map((term) => term.trim())
      .filter((term) => term.length >= 3)
      .slice(0, 4);
    const batches = await Promise.all(terms.map((term) => docket.search(term, 8).catch(() => [])));
    const unique = new Map<string, SearchResult>();
    batches.flat().forEach((result) => {
      if (result.kind === "note" && result.noteId !== noteId) unique.set(result.noteId, result);
    });
    return [...unique.values()].slice(0, 4);
  };

  const runScreenshotAnalysis = async (assetId: string, consent: VisionConsent, explicitProfile?: ModelProfile, noteId = activeNoteIdRef.current) => {
    const profile = explicitProfile ?? visionProfiles.find((entry) => entry.id === selectedVisionProfileId);
    if (!profile || profile.vision?.status !== "supported" || !profile.vision.profileFingerprint) {
      patchScreenshot(assetId, { status: "consent-needed", error: "Select and verify a vision-capable profile." }, noteId);
      return;
    }
    if (profile.vision.profileFingerprint !== consent.profileFingerprint) {
      patchScreenshot(assetId, { status: "consent-needed", error: "This profile changed. Review consent again." }, noteId);
      return;
    }
    patchScreenshot(assetId, { status: "analyzing", profileId: profile.id, error: undefined, busyLabel: "Analyzing only this image…" }, noteId);
    try {
      const analysis = await docket.analyzeScreenshot({
        assetId,
        profileId: profile.id,
        surroundingText: undefined,
        consent
      });
      const relatedNotes = await searchRelatedNotes(analysis, noteId);
      patchScreenshot(assetId, {
        status: "suggested",
        analysisId: analysis.id,
        caption: analysis.caption.slice(0, 160) || screenshots[screenshotStateKey(noteId, assetId)]?.fallbackCaption || "Screenshot",
        description: analysis.description.slice(0, 1200),
        ocrText: analysis.ocrText.slice(0, 20_000),
        relatedNotes,
        aiDraft: true,
        manualDetails: false,
        error: undefined,
        busyLabel: undefined
      }, noteId);
    } catch (error) {
      patchScreenshot(assetId, { status: "failed", error: errorMessage(error), busyLabel: undefined }, noteId);
    }
  };

  const stageScreenshot = async (pendingId: string, file: File, fallbackCaption: string, noteId: string, joinOnRemove = false) => {
    try {
      const bytes = Array.from(new Uint8Array(await file.arrayBuffer()));
      const asset = await docket.createSourceAsset({ bytes, mediaType: file.type, origin: "clipboard" });
      const pendingUiKey = screenshotStateKey(noteId, pendingId);
      const assetUiKey = screenshotStateKey(noteId, asset.id);
      if (activeNoteIdRef.current !== noteId) return;
      if (findScreenshotMarkdownBlock(latestDraftBody.current, asset.id)) {
        updateDraftBody((body) => removeScreenshotMarkdownBlock(body, pendingId, joinOnRemove));
        setScreenshots((current) => {
          const next = { ...current };
          delete next[pendingUiKey];
          return next;
        });
        props.notify("That screenshot is already in this note. The second paste was removed.", "info");
        return;
      }
      updateDraftBody((body) => rewriteScreenshotMarkdownBlock(body, pendingId, screenshotAssetMarker(asset.id, fallbackCaption)));
      setScreenshots((current) => {
        const pending = current[pendingUiKey];
        const next = { ...current };
        delete next[pendingUiKey];
        next[assetUiKey] = {
          ...(pending ?? {
            noteId,
            fallbackCaption,
            caption: fallbackCaption,
            description: "",
            ocrText: "",
            relatedNotes: [],
            aiDraft: false
          }),
          pendingId,
          assetId: asset.id,
          status: "consent-needed",
          error: undefined
        };
        return next;
      });
      docket.getSourceAssetDataUrl(asset.id)
        .then((result) => patchScreenshot(asset.id, { dataUrl: result.dataUrl }, noteId))
        .catch((error) => patchScreenshot(asset.id, { error: errorMessage(error) }, noteId));
      const selected = visionProfiles.find((profile) => profile.id === selectedVisionProfileId);
      const persistentConsent = storedVisionConsent(selected);
      if (selected?.vision?.status === "supported" && persistentConsent) {
        void runScreenshotAnalysis(asset.id, persistentConsent, selected, noteId);
      }
    } catch (error) {
      patchScreenshot(pendingId, { status: "failed", error: errorMessage(error), file }, noteId);
    }
  };

  const pasteScreenshot = (file: File, insert: (marker: string) => { joinOnRemove: boolean }) => {
    if (!["image/png", "image/jpeg"].includes(file.type)) {
      props.notify("Paste a PNG or JPEG screenshot.", "error");
      return false;
    }
    if (file.size > SCREENSHOT_MAX_BYTES) {
      props.notify("Screenshots must be 20 MB or smaller.", "error");
      return false;
    }
    if (!props.activeNote) return false;
    const pendingId = `paste_${globalThis.crypto?.randomUUID?.() ?? Date.now()}`;
    const fallbackCaption = screenshotFallbackCaption();
    const placement = insert(screenshotPendingMarker(pendingId, fallbackCaption));
    const noteId = props.activeNote.id;
    setScreenshots((current) => ({
      ...current,
      [screenshotStateKey(noteId, pendingId)]: {
        noteId,
        pendingId,
        status: "staging",
        fallbackCaption,
        caption: fallbackCaption,
        description: "",
        ocrText: "",
        relatedNotes: [],
        aiDraft: false,
        joinOnRemove: placement.joinOnRemove,
        file
      }
    }));
    void stageScreenshot(pendingId, file, fallbackCaption, noteId, placement.joinOnRemove);
    return true;
  };

  const chooseVisionProfile = (key: string, profileId: string) => {
    setSelectedVisionProfileId(profileId);
    localStorage.setItem(VISION_PROFILE_STORAGE_KEY, profileId);
    patchScreenshot(key, { status: "consent-needed", profileId, error: undefined });
  };

  const verifyVisionProfile = async (key: string, profileId: string) => {
    const noteId = activeNoteIdRef.current;
    patchScreenshot(key, { status: "analyzing", error: undefined, busyLabel: "Verifying vision support…" }, noteId);
    try {
      const profile = await docket.verifyVisionProfile(profileId);
      setVisionProfileOverrides((current) => ({ ...current, [profile.id]: profile }));
      patchScreenshot(key, {
        status: "consent-needed",
        profileId: profile.id,
        error: profile.vision?.status === "unsupported" ? profile.vision.message || "This profile cannot inspect images." : undefined,
        busyLabel: undefined
      }, noteId);
    } catch (error) {
      patchScreenshot(key, { status: "failed", error: errorMessage(error), busyLabel: undefined }, noteId);
    }
  };

  const consentAndAnalyze = (assetId: string, mode: "once" | "persistent") => {
    const profile = visionProfiles.find((entry) => entry.id === selectedVisionProfileId);
    const fingerprint = profile?.vision?.profileFingerprint;
    if (!profile || profile.vision?.status !== "supported" || !fingerprint) return;
    const consent: VisionConsent = { granted: true, mode, profileFingerprint: fingerprint, grantedAt: new Date().toISOString() };
    if (mode === "persistent") {
      localStorage.setItem(`${VISION_CONSENT_STORAGE_PREFIX}${fingerprint}`, JSON.stringify(consent));
      setVisionConsentRevision((revision) => revision + 1);
    }
    void runScreenshotAnalysis(assetId, consent, profile, activeNoteIdRef.current);
  };

  const revokeVisionPermission = (profile: ModelProfile) => {
    const fingerprint = profile.vision?.profileFingerprint;
    if (!fingerprint) return;
    localStorage.removeItem(`${VISION_CONSENT_STORAGE_PREFIX}${fingerprint}`);
    setVisionConsentRevision((revision) => revision + 1);
    props.notify(`Always-allow removed for ${profile.name}`, "info");
  };

  const acceptScreenshotDetails = (key: string) => {
    const state = screenshots[screenshotStateKey(activeNoteIdRef.current, key)];
    if (!state?.assetId) return;
    const replacement = serializeScreenshotDetails(state.assetId, state.analysisId, state.caption, state.description, state.ocrText);
    updateDraftBody((body) => rewriteScreenshotMarkdownBlock(body, key, replacement));
    patchScreenshot(key, { status: "accepted", aiDraft: false, manualDetails: !state.analysisId });
  };

  const dismissScreenshotAnalysis = (key: string) => {
    const state = screenshots[screenshotStateKey(activeNoteIdRef.current, key)];
    if (!state?.assetId) return;
    updateDraftBody((body) => rewriteScreenshotMarkdownBlock(body, key, screenshotAssetMarker(state.assetId!, state.fallbackCaption)));
    patchScreenshot(key, { status: "accepted", analysisId: undefined, caption: state.fallbackCaption, description: "", ocrText: "", aiDraft: false, manualDetails: false });
  };

  const undoScreenshotDetails = (key: string) => {
    const state = screenshots[screenshotStateKey(activeNoteIdRef.current, key)];
    if (!state?.assetId) return;
    updateDraftBody((body) => rewriteScreenshotMarkdownBlock(body, key, screenshotAssetMarker(state.assetId!, state.fallbackCaption)));
    patchScreenshot(key, { status: state.analysisId ? "suggested" : "consent-needed", aiDraft: Boolean(state.analysisId), manualDetails: false });
  };

  const removeScreenshot = (key: string, noteId = activeNoteIdRef.current) => {
    const uiKey = screenshotStateKey(noteId, key);
    const joinOnRemove = Boolean(screenshots[uiKey]?.joinOnRemove);
    if (activeNoteIdRef.current === noteId) {
      updateDraftBody((body) => removeScreenshotMarkdownBlock(body, key, joinOnRemove));
    }
    setScreenshots((current) => {
      const next = { ...current };
      delete next[uiKey];
      return next;
    });
  };

  const hydrateScreenshot = (block: ScreenshotMarkdownBlock) => {
    const noteId = activeNoteIdRef.current;
    const uiKey = screenshotStateKey(noteId, block.key);
    if (block.kind !== "asset" || !block.assetId || hydratingScreenshots.current.has(uiKey)) return;
    hydratingScreenshots.current.add(uiKey);
    setScreenshots((current) => current[uiKey] ? current : {
      ...current,
      [uiKey]: {
        noteId,
        assetId: block.assetId,
        analysisId: block.analysisId,
        status: block.analysisId || block.hasDetails ? "accepted" : "consent-needed",
        fallbackCaption: block.caption || "Screenshot",
        caption: block.caption || "Screenshot",
        description: block.description,
        ocrText: block.ocrText,
        relatedNotes: [],
        aiDraft: false,
        manualDetails: block.hasDetails && !block.analysisId
      }
    });
    void Promise.all([
      docket.getSourceAssetDataUrl(block.assetId),
      block.analysisId ? docket.getScreenshotAnalysis(block.analysisId).catch(() => null) : Promise.resolve(null)
    ]).then(([assetData, analysis]) => {
      patchScreenshot(block.key, {
        dataUrl: assetData.dataUrl,
        profileId: analysis?.profileId,
        caption: block.caption || analysis?.caption || "Screenshot",
        description: block.hasDetails ? block.description : analysis?.description || "",
        ocrText: block.hasDetails ? block.ocrText : analysis?.ocrText || "",
        error: undefined
      }, noteId);
    }).catch((error) => patchScreenshot(block.key, { error: errorMessage(error) }, noteId));
  };

  const retryScreenshot = (key: string) => {
    const state = screenshots[screenshotStateKey(activeNoteIdRef.current, key)];
    if (!state) return;
    if (!state.assetId && state.pendingId && state.file) {
      patchScreenshot(key, { status: "staging", error: undefined });
      void stageScreenshot(state.pendingId, state.file, state.fallbackCaption, state.noteId, Boolean(state.joinOnRemove));
      return;
    }
    if (!state.assetId) return;
    const profile = visionProfiles.find((entry) => entry.id === selectedVisionProfileId);
    const consent = storedVisionConsent(profile);
    if (consent) void runScreenshotAnalysis(state.assetId, consent, profile, state.noteId);
    else patchScreenshot(key, { status: "consent-needed", error: undefined });
  };

  const putScreenshotInNote = async (key: string, destination: SearchResult) => {
    const state = screenshots[screenshotStateKey(activeNoteIdRef.current, key)];
    if (!state?.assetId || !state.analysisId || destination.noteId === props.activeNote?.id) return;
    const noteId = state.noteId;
    patchScreenshot(key, { status: "analyzing", error: undefined, busyLabel: "Adding screenshot to the selected note…" }, noteId);
    try {
      const target = await docket.getNote(destination.noteId);
      const fragment = serializeScreenshotDetails(state.assetId, state.analysisId, state.caption, state.description, state.ocrText);
      await docket.updateNote({
        noteId: target.id,
        title: target.title,
        body: `${target.body.trimEnd()}\n\n${fragment}`.trim(),
        baseRevision: target.revision
      });
      if (activeNoteIdRef.current === noteId) {
        removeScreenshot(key, noteId);
        props.notify(`Screenshot added to “${target.title}”.`);
      } else {
        patchScreenshot(key, { status: "suggested", error: "The destination was updated, but the original remains because you left its note." }, noteId);
        props.notify(`Screenshot added to “${target.title}”; the original was left unchanged.`, "info");
      }
    } catch (error) {
      patchScreenshot(key, { status: "suggested", error: `Nothing moved. ${errorMessage(error)}`, busyLabel: undefined }, noteId);
    }
  };

  const renderScreenshot: ScreenshotRenderer = (block, readOnly) => (
    <ScreenshotBlock
      key={`screenshot_${props.activeNote?.id ?? "none"}_${block.key}`}
      block={block}
      state={screenshots[screenshotStateKey(props.activeNote?.id ?? "", block.key)]}
      profiles={visionProfiles}
      selectedProfileId={selectedVisionProfile?.id ?? ""}
      readOnly={readOnly}
      hydrate={hydrateScreenshot}
      chooseProfile={(profileId) => chooseVisionProfile(block.key, profileId)}
      verifyProfile={(profileId) => void verifyVisionProfile(block.key, profileId)}
      analyze={(mode) => block.assetId && consentAndAnalyze(block.assetId, mode)}
      update={(patch) => patchScreenshot(block.key, patch)}
      accept={() => acceptScreenshotDetails(block.key)}
      dismiss={() => dismissScreenshotAnalysis(block.key)}
      retry={() => retryScreenshot(block.key)}
      undo={() => undoScreenshotDetails(block.key)}
      remove={() => removeScreenshot(block.key)}
      canMove={Boolean(props.activeNote) && !findScreenshotMarkdownBlock(props.activeNote?.body ?? "", block.key)}
      move={(destination) => void putScreenshotInNote(block.key, destination)}
    />
  );

  return (
    <div className={`notesWorkspace ${showInspector ? "withInspector" : ""}`}>
      <aside className="noteListPane">
        <div className="paneHeading">
          <div><p className="eyebrow">Workspace</p><h2>Notes</h2></div>
          <div className="paneHeadingActions">
            <button className="newNoteAction" type="button" onClick={() => void props.createNote()} disabled={Boolean(props.working)} title="New note (Command-N)"><Icon name="plus" /> New note</button>
            <button className="iconButton" type="button" title="Import Markdown" onClick={() => void props.importMarkdown()}><Icon name="upload" /></button>
          </div>
        </div>
        <label className="listSearch"><Icon name="search" /><input aria-label="Filter notes" value={listQuery} onChange={(event) => setListQuery(event.target.value)} placeholder="Filter notes" /></label>
        <div className="noteList">
          {filtered.map((note) => (
            <button key={note.id} className={props.selectedNoteId === note.id ? "active" : ""} onClick={() => void props.openNote(note.id)}>
              <span className="noteListTitle"><strong>{note.title}</strong>{note.knowledgeCount > 0 && <small>{note.knowledgeCount}</small>}</span>
              <span>{note.excerpt || "Empty note"}</span>
              <time>{relativeTime(note.updatedAt)}</time>
            </button>
          ))}
          {!filtered.length && <div className="emptyList"><Icon name="note" /><p>No notes match this filter.</p></div>}
        </div>
      </aside>

      <section className="editorPane">
        {props.activeNote ? (
          <>
            <div className="editorToolbar">
              <div className="segmented">
                <button className={mode === "hybrid" ? "active" : ""} aria-pressed={mode === "hybrid"} onClick={() => setMode("hybrid")}>Edit</button>
                <button className={mode === "write" ? "active" : ""} aria-pressed={mode === "write"} onClick={() => setMode("write")}>Source</button>
                <button className={mode === "read" ? "active" : ""} aria-pressed={mode === "read"} onClick={() => setMode("read")}>Read</button>
              </div>
              <div className="editorMeta">
                <span>{props.dirty ? "Unsaved changes" : `Revision ${props.activeNote.revision}`}</span>
                <button className="ghostButton" title={props.draft.body.includes("docket-pending://") ? "Wait for the screenshot to finish staging" : undefined} onClick={() => void props.saveNote()} disabled={!props.dirty || Boolean(props.working) || props.draft.body.includes("docket-pending://")}>Save <kbd>⌘S</kbd></button>
                <button className={`iconButton ${showInspector ? "active" : ""}`} title="Toggle knowledge inspector" onClick={() => setShowInspector(!showInspector)}><Icon name="sparkles" /></button>
              </div>
            </div>

            <article className="editorDocument">
              {mode === "read" ? (
                <MarkdownPreview title={props.draft.title} body={props.draft.body} renderScreenshot={renderScreenshot} />
              ) : mode === "hybrid" ? (
                <>
                  <TitleField value={props.draft.title} onChange={(title) => props.setDraft((current) => ({ ...current, title }))} disabled={Boolean(props.working)} />
                  <HybridEditor body={props.draft.body} onChange={setDraftBody} disabled={Boolean(props.working)} onPasteImage={pasteScreenshot} renderScreenshot={renderScreenshot} />
                </>
              ) : (
                <>
                  <TitleField value={props.draft.title} onChange={(title) => props.setDraft((current) => ({ ...current, title }))} disabled={Boolean(props.working)} />
                  <textarea className="markdownEditor" value={props.draft.body} onChange={(event) => setDraftBody(event.target.value)} placeholder="Write Markdown source…" spellCheck disabled={Boolean(props.working)} />
                </>
              )}
            </article>

            <NoteChatBar
              key={props.activeNote.id}
              note={props.activeNote}
              dirty={props.dirty}
              working={props.working}
              profiles={usableProfiles}
              profileOptions={organizerOptions}
              preferredProfileId={preferredProfile?.id ?? ""}
              saveNote={props.saveNote}
              notify={props.notify}
            />

            <footer className="editorFooter">
              <span><Icon name="clock" /> Updated {formatDate(props.activeNote.updatedAt)}</span>
              <span><Icon name="link" /> {props.activeNote.backlinks.length} backlinks</span>
              {props.activeNote.source && <span><Icon name="upload" /> {props.activeNote.source.title}</span>}
              <button onClick={() => void props.deleteNote()}><Icon name="trash" /> Archive</button>
            </footer>
          </>
        ) : <EmptyState icon="note" title="No note selected" body="Choose a note from the list or create a new one." />}
      </section>

      {showInspector && (
        <aside className="inspectorPane">
          <div className="inspectorHead"><div><p className="eyebrow">Knowledge</p><h2>Inspector</h2></div><button className="iconButton" type="button" aria-label="Close knowledge inspector" onClick={() => setShowInspector(false)}><Icon name="x" /></button></div>
          {!props.activeNote ? null : proposal ? (
            <ProposalReview
              proposal={proposal}
              working={props.working}
              changed={props.proposalChanged}
              apply={props.applyProposal}
              reject={props.rejectProposal}
              notify={props.notify}
            />
          ) : (
            <>
              <div className="organizePanel">
                <span className="organizeIcon"><Icon name="sparkles" /></span>
                <h3>Turn this note into knowledge<InfoPopover label="How organizing works">Docket will propose useful knowledge and connections based on the selected organizer. Nothing is applied without review.</InfoPopover></h3>
                <Dropdown
                  id="organize-profile"
                  ariaLabel="Organizer model profile"
                  value={organizerValue}
                  onChange={setOrganizerId}
                  options={organizerOptions}
                  disabled={!props.profiles.length}
                />
                <button className="primaryButton full" disabled={!usableProfiles.length || Boolean(props.working)} onClick={() => {
                  void props.organizeNote(organizerValue || undefined);
                }}><Icon name="sparkles" /> Organize for review</button>
                {!usableProfiles.length && <small>Add a ready model profile in Models first.</small>}
              </div>

              <InspectorSection title="Accepted from this note" count={props.activeNote.knowledgeItems.length}>
                {props.activeNote.knowledgeItems.length ? props.activeNote.knowledgeItems.map((item) => <KnowledgeRow key={item.id} item={item} />) : <p className="mutedText">No accepted knowledge yet.</p>}
              </InspectorSection>
              <InspectorSection title="Links" count={props.activeNote.backlinks.length + props.activeNote.outgoingLinks.length}>
                {[...props.activeNote.backlinks, ...props.activeNote.outgoingLinks].map((link) => <div className="linkRow" key={`${link.objectType}_${link.id}`}><Icon name="link" /><span><strong>{link.title}</strong><small>{humanRelation(link.relationKind)}</small></span></div>)}
                {!props.activeNote.backlinks.length && !props.activeNote.outgoingLinks.length && <p className="mutedText">Connections appear after accepted proposals.</p>}
              </InspectorSection>
              <InspectorSection title="Revision history" count={props.activeNote.revisions.length}>
                {props.activeNote.revisions.slice(0, 4).map((revision) => <div className="revisionRow" key={revision.id}><span>v{revision.number}</span><div><strong>{revision.actor.name}</strong><small>{formatDate(revision.createdAt)}</small></div></div>)}
              </InspectorSection>
              <InspectorSection title="Screenshot permissions" count={persistentVisionPermissions.length}>
                {persistentVisionPermissions.length ? persistentVisionPermissions.map((profile) => (
                  <div className="visionPermissionRow" key={profile.vision?.profileFingerprint ?? profile.id}>
                    <Icon name="shield" />
                    <span>
                      <strong>{profile.name}</strong>
                      <small>Future pasted images may be analyzed without another prompt.</small>
                    </span>
                    <button type="button" onClick={() => revokeVisionPermission(profile)}>Revoke</button>
                  </div>
                )) : <p className="mutedText">No persistent image permissions. Each screenshot requires approval.</p>}
              </InspectorSection>
            </>
          )}
        </aside>
      )}
    </div>
  );
}

function ScreenshotBlock({
  block,
  state,
  profiles,
  selectedProfileId,
  readOnly,
  hydrate,
  chooseProfile,
  verifyProfile,
  analyze,
  update,
  accept,
  dismiss,
  retry,
  undo,
  remove,
  canMove,
  move
}: {
  block: ScreenshotMarkdownBlock;
  state?: ScreenshotUiState;
  profiles: ModelProfile[];
  selectedProfileId: string;
  readOnly: boolean;
  hydrate: (block: ScreenshotMarkdownBlock) => void;
  chooseProfile: (profileId: string) => void;
  verifyProfile: (profileId: string) => void;
  analyze: (mode: "once" | "persistent") => void;
  update: (patch: Partial<ScreenshotUiState>) => void;
  accept: () => void;
  dismiss: () => void;
  retry: () => void;
  undo: () => void;
  remove: () => void;
  canMove: boolean;
  move: (destination: SearchResult) => void;
}) {
  useEffect(() => { hydrate(block); }, [block.key]);
  const rawSignature = block.rawLines.join("\n");
  useEffect(() => {
    if (!state) return;
    if (block.hasDetails) update({ caption: block.caption, description: block.description, ocrText: block.ocrText });
    else if (block.analysisId && block.caption !== state.caption) update({ caption: block.caption });
  }, [rawSignature]);
  const profile = profiles.find((entry) => entry.id === selectedProfileId);
  const caption = state?.caption || block.caption || "Screenshot";
  const description = state?.description ?? block.description;
  const ocrText = state?.ocrText ?? block.ocrText;
  const status = state?.status ?? (block.kind === "pending" ? "staging" : block.analysisId ? "accepted" : "consent-needed");
  const providerLabel = profile?.vision?.endpointLabel || profile?.name || "the selected provider";
  const disclosure = profile?.vision?.locality === "remote"
    ? `Only this image will be sent to ${providerLabel}. Docket never sends the rest of this note.`
    : profile?.vision?.locality === "on_device" || profile?.vision?.locality === "loopback"
      ? `Only this image will be sent to ${providerLabel}. The endpoint is on this device. Docket never sends the rest of this note.`
      : `Only this image will be sent to ${providerLabel}. Docket never sends the rest of this note. This profile's endpoint boundary is not verified.`;

  return (
    <figure className={`screenshotBlock screenshot-${status}`} aria-label={`Screenshot: ${caption}`}>
      <div className="screenshotMedia">
        {state?.dataUrl ? <img src={state.dataUrl} alt={caption} /> : (
          <div className="screenshotPlaceholder" role="status"><Icon name="image" /><span>{status === "staging" ? "Saving image locally…" : "Loading screenshot…"}</span></div>
        )}
        {!readOnly && <span className="screenshotStatus">{status === "suggested" ? state?.aiDraft ? "AI draft" : "Manual draft" : status === "accepted" ? "In note" : status.replace("-", " ")}</span>}
      </div>

      {readOnly ? (
        <figcaption className="screenshotReadCaption">
          <strong>{caption}</strong>
          {description && <p>{description}</p>}
          {ocrText && <details><summary>Extracted text</summary><pre>{ocrText}</pre></details>}
        </figcaption>
      ) : (
        <figcaption className="screenshotReview">
          {status === "staging" && <><p className="screenshotNotice"><span className="spinner" /> The image is being stored in Docket. Save is paused until this finishes.</p><div className="screenshotActions"><button type="button" className="textButton danger" onClick={remove}>Remove</button></div></>}

          {status === "consent-needed" && (
            <div className="screenshotConsent">
              <strong>Get details from this screenshot?</strong>
              <p>Choose the exact model profile Docket may use. The image stays in the note if you skip analysis.</p>
              <label>
                Vision profile
                <Dropdown
                  ariaLabel="Vision profile"
                  value={selectedProfileId}
                  placeholder="Choose a profile…"
                  onChange={chooseProfile}
                  options={profiles.map((entry) => ({ value: entry.id, label: entry.name, hint: entry.vision?.status === "unsupported" ? "No vision" : entry.vision?.status === "supported" ? "Verified" : "Not verified" }))}
                />
              </label>
              {profile?.vision?.status === "unknown" || (profile && !profile.vision) ? (
                <button type="button" className="secondaryButton" onClick={() => verifyProfile(profile.id)}>Verify vision support</button>
              ) : profile?.vision?.status === "unsupported" ? (
                <p className="screenshotError">{profile.vision.message || "This profile cannot inspect images."}</p>
              ) : profile?.vision?.status === "supported" ? (
                <>
                  <p className="screenshotDisclosure"><Icon name="shield" /> {disclosure}</p>
                  <div className="screenshotActions">
                    <button type="button" className="primaryButton" onClick={() => analyze("once")}>Analyze once</button>
                    <button type="button" className="secondaryButton" onClick={() => analyze("persistent")}>Always allow this profile</button>
                    <button type="button" className="textButton" onClick={dismiss}>Not now</button>
                  </div>
                </>
              ) : null}
              <div className="screenshotActions screenshotConsentFoot">
                <button type="button" className="secondaryButton" onClick={() => update({ status: "suggested", manualDetails: true, aiDraft: false, error: undefined })}>Add details manually</button>
                {profile?.vision?.status !== "supported" && <button type="button" className="textButton" onClick={dismiss}>Keep image only</button>}
                <button type="button" className="textButton danger" onClick={remove}>Remove</button>
              </div>
            </div>
          )}

          {status === "analyzing" && <p className="screenshotNotice"><span className="spinner" /> {state?.busyLabel || "Working with this screenshot…"}</p>}

          {(status === "suggested" || (status === "accepted" && Boolean(state?.analysisId || state?.manualDetails))) && (
            <div className="screenshotFields">
              <div className="screenshotFieldsHead"><strong>{status === "suggested" ? "Review details" : "Screenshot details"}</strong>{state?.aiDraft && <span>AI draft</span>}</div>
              <label>
                Caption
                <input value={caption} maxLength={160} onChange={(event) => update({ caption: event.target.value.replace(/[\r\n]/g, " ").slice(0, 160) })} />
              </label>
              <label>
                Description
                <textarea value={description} maxLength={1200} rows={3} onChange={(event) => update({ description: event.target.value.slice(0, 1200) })} />
              </label>
              <label>
                Extracted text
                <textarea className="screenshotOcrField" value={ocrText} maxLength={20_000} rows={4} onChange={(event) => update({ ocrText: event.target.value.slice(0, 20_000) })} />
              </label>
              {status === "suggested" && state?.relatedNotes.length ? (
                <div className="screenshotDestinations">
                  <strong>Where should it go?</strong>
                  <p>Keep it at this cursor, or put it in one of these locally matched notes.</p>
                  <div>
                    <button type="button" className="destinationButton active" onClick={accept}>Keep here</button>
                    {canMove && state.relatedNotes.map((note) => <button type="button" className="destinationButton" key={note.noteId} onClick={() => move(note)}>Put in {note.title}</button>)}
                  </div>
                </div>
              ) : null}
              <div className="screenshotActions">
                {(status === "accepted" || !state?.relatedNotes.length) && <button type="button" className="primaryButton" onClick={accept}>{status === "accepted" ? "Update details" : "Insert details"}</button>}
                {status === "accepted" ? <button type="button" className="secondaryButton" onClick={undo}>Undo details</button> : <button type="button" className="secondaryButton" onClick={dismiss}>Keep image only</button>}
                <button type="button" className="textButton danger" onClick={remove}>Remove</button>
              </div>
            </div>
          )}

          {status === "accepted" && !state?.analysisId && !state?.manualDetails && (
            <div className="screenshotImageOnly">
              <strong>{caption}</strong>
              <span>Saved as an image only.</span>
              <div className="screenshotActions">
                <button type="button" className="secondaryButton" onClick={() => update({ status: "consent-needed" })}>Get details</button>
                <button type="button" className="textButton danger" onClick={remove}>Remove</button>
              </div>
            </div>
          )}

          {status === "failed" && (
            <div className="screenshotFailure" role="alert">
              <strong>{state?.assetId ? "Image saved; details failed" : "Could not save this screenshot"}</strong>
              <p>{state?.error || "Something went wrong."}</p>
              <div className="screenshotActions">
                <button type="button" className="secondaryButton" onClick={retry}>Retry</button>
                {state?.assetId && <button type="button" className="textButton" onClick={dismiss}>Keep image only</button>}
                <button type="button" className="textButton danger" onClick={remove}>Remove</button>
              </div>
            </div>
          )}

          {state?.error && status !== "failed" && <p className="screenshotError" role="alert">{state.error}</p>}
        </figcaption>
      )}
    </figure>
  );
}

function NoteChatBar({ note, dirty, working, profiles, profileOptions, preferredProfileId, saveNote, notify }: {
  note: NoteDetail;
  dirty: boolean;
  working: string;
  profiles: ModelProfile[];
  profileOptions: DropdownOption[];
  preferredProfileId: string;
  saveNote: () => Promise<NoteSaveResult | null>;
  notify: (message: string, tone?: Toast["tone"]) => void;
}) {
  const [question, setQuestion] = useState("");
  const [messages, setMessages] = useState<NoteChatMessage[]>([]);
  const [profileId, setProfileId] = useState("");
  const [panelOpen, setPanelOpen] = useState(false);
  const [loadingMessages, setLoadingMessages] = useState(true);
  const [asking, setAsking] = useState(false);
  const [inlineError, setInlineError] = useState("");
  const transcriptRef = useRef<HTMLDivElement>(null);
  const requestRef = useRef(0);
  const selectedProfileId = profiles.some((profile) => profile.id === profileId)
    ? profileId
    : preferredProfileId;

  useEffect(() => {
    let cancelled = false;
    void docket.listNoteChatMessages(note.id)
      .then((persisted) => {
        if (!cancelled) setMessages(persisted);
      })
      .catch((error) => {
        if (!cancelled) setInlineError(errorMessage(error));
      })
      .finally(() => {
        if (!cancelled) setLoadingMessages(false);
      });
    return () => {
      cancelled = true;
      requestRef.current += 1;
    };
  }, [note.id]);

  useEffect(() => {
    const transcript = transcriptRef.current;
    if (transcript) transcript.scrollTop = transcript.scrollHeight;
  }, [messages, asking, inlineError, panelOpen]);

  async function ask(event: FormEvent) {
    event.preventDefault();
    const nextQuestion = question.trim();
    if (!nextQuestion || !selectedProfileId || asking || working) return;
    const requestId = ++requestRef.current;
    setPanelOpen(true);
    setAsking(true);
    setInlineError("");

    try {
      if (dirty && !(await saveNote())?.complete) {
        throw new Error("The note could not be saved, so Docket did not send the question.");
      }
      if (requestRef.current !== requestId) return;

      const selectedProfile = profiles.find((profile) => profile.id === selectedProfileId);
      const optimisticId = `pending_${Date.now()}`;
      const optimisticMessage: NoteChatMessage = {
        id: optimisticId,
        noteId: note.id,
        role: "user",
        content: nextQuestion,
        noteRevision: note.revision,
        profileId: selectedProfileId,
        profileName: selectedProfile?.name ?? "",
        model: selectedProfile?.model ?? "",
        createdAt: new Date().toISOString()
      };
      setMessages((current) => [...current, optimisticMessage]);
      setQuestion("");
      const result = await docket.chatWithNote({
        noteId: note.id,
        profileId: selectedProfileId,
        question: nextQuestion
      });
      if (requestRef.current !== requestId) return;
      setMessages((current) => [
        ...current.filter((message) => message.id !== optimisticId),
        result.userMessage,
        result.assistantMessage
      ]);
    } catch (error) {
      if (requestRef.current !== requestId) return;
      const message = errorMessage(error);
      setMessages((current) => current.filter((entry) => !entry.id.startsWith("pending_")));
      setQuestion((current) => current || nextQuestion);
      setInlineError(message);
      notify(message, "error");
    } finally {
      if (requestRef.current === requestId) setAsking(false);
    }
  }

  return (
    <section className={`noteChat${panelOpen ? " open" : ""}`} aria-label={`Chat with ${note.title}`}>
      {panelOpen && (
        <div className="noteChatPanel" role="dialog" aria-label={`Conversation about ${note.title}`}>
          <div className="noteChatPanelHead">
            <span><Icon name="sparkles" /><strong>Chat with this note</strong></span>
            <span><small>Saved locally</small><button type="button" aria-label="Close note conversation" onClick={() => setPanelOpen(false)}><Icon name="x" /></button></span>
          </div>
          <div className="noteChatTranscript" ref={transcriptRef} aria-live="polite">
            {loadingMessages ? (
              <div className="noteChatEmpty">Loading conversation…</div>
            ) : messages.length ? messages.map((message) => (
              <div key={message.id} className={`noteChatMessage ${message.role}`}>
                <div>{message.content}</div>
                {message.role === "assistant" && (
                  <small>Based on v{message.noteRevision}{message.profileName ? ` · ${message.profileName}` : ""}</small>
                )}
              </div>
            )) : (
              <div className="noteChatEmpty"><strong>Ask about or edit this note</strong><span>Edits use local MCP with revision checks. The conversation stays attached to this note.</span></div>
            )}
            {asking && <div className="noteChatThinking"><span /><span /><span /> Reading this note</div>}
            {inlineError && <p className="noteChatError">{inlineError}</p>}
          </div>
        </div>
      )}
      <form className="noteChatComposer" onClick={() => setPanelOpen(true)} onSubmit={(event) => void ask(event)}>
        <span className="noteChatMark"><Icon name="sparkles" /></span>
        <input
          value={question}
          onChange={(event) => setQuestion(event.target.value)}
          placeholder={profiles.length ? "Ask this note…" : "Add a ready model in Models to chat"}
          aria-label="Ask this note"
          maxLength={4000}
          onKeyDown={(event) => {
            if (event.key === "Escape") {
              event.currentTarget.blur();
              setPanelOpen(false);
            }
          }}
          disabled={!profiles.length || asking || Boolean(working)}
        />
        <div className="noteChatProfile">
          <Dropdown
            id={`note-chat-profile-${note.id}`}
            ariaLabel="Chat model profile"
            value={selectedProfileId}
            onChange={setProfileId}
            options={profileOptions}
            disabled={!profiles.length || asking || Boolean(working)}
          />
        </div>
        <button
          className="noteChatSend"
          type="submit"
          aria-label="Send question"
          title="Send"
          disabled={!question.trim() || !selectedProfileId || asking || Boolean(working)}
        >
          <Icon name="arrow" />
        </button>
      </form>
    </section>
  );
}

function ProposalReview({ proposal, working, changed, apply, reject, notify }: {
  proposal: Proposal;
  working: string;
  changed: () => Promise<void>;
  apply: (proposal: Proposal) => Promise<void>;
  reject: (id: string) => Promise<void>;
  notify: (message: string, tone?: Toast["tone"]) => void;
}) {
  const selected = proposal.items.filter((item) => item.selected).length;
  async function toggle(item: ProposalItem) {
    try {
      await docket.updateProposalItem({ itemId: item.id, title: item.title, body: item.body, selected: !item.selected });
      await changed();
    } catch (error) {
      notify(errorMessage(error), "error");
    }
  }
  return (
    <div className="proposalReview">
      <div className="proposalIntro">
        <span className="proposalReady"><Icon name="sparkles" /> Ready to review</span>
        <h3>{proposal.summary}</h3>
        <p>From revision {proposal.noteRevision}{proposal.profileName ? ` · ${proposal.profileName}` : ""}</p>
      </div>
      <div className="proposalItems">
        {proposal.items.map((item) => (
          <ProposalItemEditor key={item.id} item={item} toggle={toggle} changed={changed} notify={notify} />
        ))}
      </div>
      <div className="proposalActions">
        <button className="primaryButton full" onClick={() => void apply(proposal)} disabled={!selected || Boolean(working)}><Icon name="check" /> Accept {selected} selected</button>
        <button className="ghostButton danger full" onClick={() => void reject(proposal.id)} disabled={Boolean(working)}>Reject proposal</button>
        <small>Accepted items keep their source excerpt, note revision, model profile, and review record.</small>
      </div>
    </div>
  );
}

function ProposalItemEditor({ item, toggle, changed, notify }: {
  item: ProposalItem;
  toggle: (item: ProposalItem) => Promise<void>;
  changed: () => Promise<void>;
  notify: (message: string, tone?: Toast["tone"]) => void;
}) {
  const [editing, setEditing] = useState(false);
  const [title, setTitle] = useState(item.title);
  const [body, setBody] = useState(item.body);
  async function save() {
    try {
      await docket.updateProposalItem({ itemId: item.id, title, body, selected: item.selected });
      setEditing(false);
      await changed();
      notify("Proposal item updated");
    } catch (error) {
      notify(errorMessage(error), "error");
    }
  }
  return (
    <article className={`proposalItem ${item.selected ? "selected" : ""}`}>
      <div className="proposalItemTop">
        <button className={`checkControl ${item.selected ? "checked" : ""}`} onClick={() => void toggle(item)} aria-label={item.selected ? "Deselect proposal" : "Select proposal"}>{item.selected && <Icon name="check" />}</button>
        <span className={`kindBadge kind-${item.kind}`}>{item.kind}</span>
        <span className="confidence">{Math.round(item.confidence * 100)}%</span>
      </div>
      {editing ? <><input value={title} onChange={(event) => setTitle(event.target.value)} /><textarea value={body} onChange={(event) => setBody(event.target.value)} /><div className="inlineActions"><button onClick={() => setEditing(false)}>Cancel</button><button onClick={() => void save()}>Save</button></div></> : <><h4>{item.title}</h4><p>{item.body}</p>{item.kind !== "relation" && <button className="editText" onClick={() => setEditing(true)}>Edit proposal</button>}</>}
      {item.sourceExcerpt && <blockquote>“{item.sourceExcerpt}”</blockquote>}
    </article>
  );
}

function TasksView({ items, openNote, refresh, notify }: {
  items: KnowledgeItem[];
  openNote: (id: string) => Promise<void>;
  refresh: () => Promise<BootstrapResponse>;
  notify: (message: string, tone?: Toast["tone"]) => void;
}) {
  const [filter, setFilter] = useState<"open" | "done" | "all">("open");
  const tasks = items.filter((item) => item.kind === "task" && (filter === "all" || item.status === filter));
  async function toggle(task: KnowledgeItem) {
    try {
      await docket.updateKnowledgeItem(task.id, task.status === "done" ? "open" : "done");
      await refresh();
      notify(task.status === "done" ? "Task reopened" : "Task completed");
    } catch (error) {
      notify(errorMessage(error), "error");
    }
  }
  return (
    <div className="viewScroll tasksView">
      <PageHeading eyebrow="Open loops" title="Tasks" body="Tasks are accepted knowledge with a traceable source—not a separate to-do silo.">
        <div className="segmented large">{(["open", "done", "all"] as const).map((value) => <button key={value} className={filter === value ? "active" : ""} aria-pressed={filter === value} onClick={() => setFilter(value)}>{titleCase(value)}</button>)}</div>
      </PageHeading>
      <div className="taskSummary"><span><strong>{items.filter((item) => item.kind === "task" && item.status === "open").length}</strong> open</span><span><strong>{items.filter((item) => item.kind === "task" && item.status === "done").length}</strong> completed</span><span><strong>{items.filter((item) => item.kind === "task" && item.dueAt).length}</strong> dated</span></div>
      <section className="taskList">
        {tasks.map((task) => (
          <article key={task.id} className={task.status === "done" ? "done" : ""}>
            <button className={`taskCheck ${task.status === "done" ? "checked" : ""}`} type="button" aria-label={`${task.status === "done" ? "Reopen" : "Complete"} ${task.title}`} aria-pressed={task.status === "done"} onClick={() => void toggle(task)}>{task.status === "done" && <Icon name="check" />}</button>
            <div className="taskBody"><h3>{task.title}</h3><p>{task.body}</p><div><span className="kindBadge kind-task">task</span>{task.dueAt && <time className={new Date(task.dueAt) < new Date() && task.status !== "done" ? "overdue" : ""}><Icon name="clock" /> {formatShortDate(task.dueAt)}</time>}</div></div>
            <button className="sourceButton" disabled={!task.provenance.sourceNoteId} onClick={() => task.provenance.sourceNoteId && void openNote(task.provenance.sourceNoteId)}><Icon name="note" /><span>Source note</span><Icon name="chevron" /></button>
          </article>
        ))}
        {!tasks.length && <EmptyState icon="check" title={`No ${filter} tasks`} body="Accepted task proposals appear here with their source intact." />}
      </section>
    </div>
  );
}

function ArchiveView({ refresh, notify, refreshVersion }: {
  refresh: () => Promise<BootstrapResponse>;
  notify: (message: string, tone?: Toast["tone"]) => void;
  refreshVersion: number;
}) {
  const [notes, setNotes] = useState<NoteSummary[]>([]);
  const [loadingArchive, setLoadingArchive] = useState(true);
  const [archiveError, setArchiveError] = useState("");
  const archiveRequestRef = useRef(0);
  const loadArchive = useCallback(async () => {
    const requestId = ++archiveRequestRef.current;
    setLoadingArchive(true);
    setArchiveError("");
    try {
      const nextNotes = await docket.listArchivedNotes();
      if (requestId === archiveRequestRef.current) setNotes(nextNotes);
    } catch (error) {
      if (requestId === archiveRequestRef.current) {
        const message = errorMessage(error);
        setArchiveError(message);
        notify(message, "error");
      }
    } finally {
      if (requestId === archiveRequestRef.current) setLoadingArchive(false);
    }
  }, [notify]);
  useEffect(() => { void loadArchive(); }, [loadArchive, refreshVersion]);

  async function restore(note: NoteSummary) {
    try {
      const restored = await docket.restoreNote(note.id);
      await refresh();
      await loadArchive();
      notify(`“${restored.title}” restored`);
    } catch (error) {
      notify(errorMessage(error), "error");
    }
  }

  return (
    <div className="viewScroll archiveView">
      <PageHeading eyebrow="Recoverable by design" title="Archive" body="Archived notes leave active search, tasks, and connections. Their source and revision history remain local until you restore them." />
      <section className="archiveList">
        {archiveError && (
          <div className="inlineLoadError" role="alert">
            <div><strong>Archive could not be loaded.</strong><span>{archiveError}</span></div>
            <button className="ghostButton" type="button" onClick={() => void loadArchive()}>Try again</button>
          </div>
        )}
        {notes.map((note) => (
          <article key={note.id}>
            <span className="noteGlyph"><Icon name="note" /></span>
            <div><h3>{note.title}</h3><p>{note.excerpt || "Empty note"}</p><small>Archived {formatDate(note.updatedAt)} · revision {note.revision}</small></div>
            <button className="ghostButton" onClick={() => void restore(note)}><Icon name="refresh" /> Restore</button>
          </article>
        ))}
        {!loadingArchive && !archiveError && !notes.length && <EmptyState icon="trash" title="Archive is empty" body="Archived notes remain recoverable here." />}
        {loadingArchive && <p className="mutedText">Loading archive…</p>}
      </section>
    </div>
  );
}

function GraphView({ snapshot, openNote, notify, refreshVersion }: { snapshot: BootstrapResponse; openNote: (id: string) => Promise<void>; notify: (message: string, tone?: Toast["tone"]) => void; refreshVersion: number }) {
  const [graph, setGraph] = useState<GraphData | null>(null);
  const [graphError, setGraphError] = useState("");
  const [selected, setSelected] = useState<string | null>(null);
  const loadGraph = useCallback(() => {
    let disposed = false;
    setGraphError("");
    docket.getGraph()
      .then((nextGraph) => {
        if (!disposed) setGraph(nextGraph);
      })
      .catch((error) => {
        if (!disposed) {
          const message = errorMessage(error);
          setGraphError(message);
          notify(message, "error");
        }
      });
    return () => {
      disposed = true;
    };
  }, [notify]);
  useEffect(() => loadGraph(), [loadGraph, refreshVersion]);
  const selectedNode = graph?.nodes.find((node) => node.id === selected);
  const connectedEdges = graph?.edges.filter((edge) => edge.fromId === selected || edge.toId === selected) ?? [];
  return (
    <div className="graphView">
      <div className="graphHeader"><PageHeading eyebrow="Typed relationships" title="Connections" body="A navigable map of accepted notes and knowledge. Every edge retains its provenance." /><div className="graphLegend"><span><i className="noteNode" />Notes</span><span><i className="projectNode" />Projects</span><span><i className="taskNode" />Tasks</span><span><i className="personNode" />People</span></div></div>
      <div className="graphStage">
        {graph ? <GraphCanvas graph={graph} selected={selected} select={setSelected} /> : graphError ? (
          <div className="graphLoading inlineLoadError" role="alert">
            <div><strong>Connections could not be loaded.</strong><span>{graphError}</span></div>
            <button className="ghostButton" type="button" onClick={loadGraph}>Try again</button>
          </div>
        ) : <div className="graphLoading">Building local graph…</div>}
        <aside className="graphInspector">
          {selectedNode ? <><span className={`kindBadge kind-${selectedNode.kind}`}>{selectedNode.kind}</span><h2>{selectedNode.title}</h2><p>{selectedNode.relationCount} direct {selectedNode.relationCount === 1 ? "connection" : "connections"}</p><div className="connectedList">{connectedEdges.map((edge) => {
            const otherId = edge.fromId === selected ? edge.toId : edge.fromId;
            const other = graph?.nodes.find((node) => node.id === otherId);
            return <button key={edge.id} onClick={() => setSelected(otherId)}><span><small>{humanRelation(edge.kind)}</small><strong>{other?.title ?? "Unknown"}</strong></span><Icon name="chevron" /></button>;
          })}</div>{selectedNode.objectType === "note" && <button className="primaryButton full" onClick={() => void openNote(selectedNode.id)}>Open note</button>}</> : <><Icon name="graph" className="inspectorEmptyIcon" /><h2>Select an object</h2><p>Inspect its accepted relationships and jump back to the source.</p></>}
          <div className="graphStats"><span><strong>{graph?.nodes.length ?? 0}</strong> objects</span><span><strong>{graph?.edges.length ?? snapshot.relations.length}</strong> links</span></div>
        </aside>
      </div>
    </div>
  );
}

function GraphCanvas({ graph, selected, select }: { graph: GraphData; selected: string | null; select: (id: string) => void }) {
  const width = 900;
  const height = 610;
  const centerX = 450;
  const centerY = 292;
  const ringLayout = [
    { radius: 0, capacity: 1 },
    { radius: 105, capacity: 8 },
    { radius: 185, capacity: 12 },
    { radius: 258, capacity: 15 }
  ];
  const visibleNodes = [...graph.nodes]
    .sort((left, right) => right.relationCount - left.relationCount || left.title.localeCompare(right.title))
    .slice(0, ringLayout.reduce((total, ring) => total + ring.capacity, 0));
  const positioned: Array<(typeof visibleNodes)[number] & { x: number; y: number }> = [];
  let nodeOffset = 0;
  ringLayout.forEach((ring, ringIndex) => {
    const entries = visibleNodes.slice(nodeOffset, nodeOffset + ring.capacity);
    entries.forEach((node, index) => {
      const angle = ring.radius === 0
        ? 0
        : (index / Math.max(entries.length, 1)) * Math.PI * 2 - Math.PI / 2 + (ringIndex % 2 ? 0 : Math.PI / Math.max(entries.length, 1));
      positioned.push({
        ...node,
        x: centerX + Math.cos(angle) * ring.radius,
        y: centerY + Math.sin(angle) * ring.radius
      });
    });
    nodeOffset += entries.length;
  });
  const byId = new Map(positioned.map((node) => [node.id, node]));
  const visibleEdges = graph.edges.filter((edge) => byId.has(edge.fromId) && byId.has(edge.toId));
  const omittedCount = graph.nodes.length - positioned.length;
  return (
    <svg className="graphCanvas" viewBox={`0 0 ${width} ${height}`} role="group" aria-label="Knowledge relationship graph">
      <defs><filter id="nodeShadow" x="-40%" y="-40%" width="180%" height="180%"><feDropShadow dx="0" dy="4" stdDeviation="5" floodOpacity=".12" /></filter></defs>
      <g className="graphEdges">{visibleEdges.map((edge) => {
        const from = byId.get(edge.fromId); const to = byId.get(edge.toId);
        if (!from || !to) return null;
        const active = selected === edge.fromId || selected === edge.toId;
        return <g key={edge.id}><line x1={from.x} y1={from.y} x2={to.x} y2={to.y} className={active ? "active" : ""} />{active && <text x={(from.x + to.x) / 2} y={(from.y + to.y) / 2 - 7}>{humanRelation(edge.kind)}</text>}</g>;
      })}</g>
      <g className="graphNodes">{positioned.map((node) => {
        const radius = 23 + Math.min(node.relationCount, 4) * 3;
        return <g key={node.id} transform={`translate(${node.x} ${node.y})`} className={`graphNode kind-${node.kind} ${selected === node.id ? "selected" : ""}`} onClick={() => select(node.id)} onKeyDown={(event) => {
          if (event.key === "Enter" || event.key === " ") {
            event.preventDefault();
            select(node.id);
          }
        }} role="button" tabIndex={0} aria-label={`${node.title}, ${node.kind}, ${node.relationCount} direct ${node.relationCount === 1 ? "connection" : "connections"}`} aria-pressed={selected === node.id} filter="url(#nodeShadow)"><circle r={radius} /><text y={radius + 20}>{truncate(node.title, 24)}</text><title>{node.title}</title></g>;
      })}</g>
      {omittedCount > 0 ? (
        <text className="graphOverflowLabel" x={20} y={height - 18}>
          Showing the {positioned.length} most connected objects · {omittedCount} more available through search
        </text>
      ) : null}
    </svg>
  );
}

function ModelsView({
  profiles,
  claudeCodeStatus,
  refresh,
  refreshClaudeCodeStatus,
  connectClaudeCode: connectClaudeCodeConnection,
  verifyClaudeCode: verifyClaudeCodeConnection,
  notify,
  onDirtyChange
}: {
  profiles: ModelProfile[];
  claudeCodeStatus: ClaudeCodeStatus | null;
  refresh: () => Promise<BootstrapResponse>;
  refreshClaudeCodeStatus: () => Promise<ClaudeCodeStatus>;
  connectClaudeCode: () => Promise<ClaudeCodeStatus>;
  verifyClaudeCode: () => Promise<ClaudeCodeStatus>;
  notify: (message: string, tone?: Toast["tone"]) => void;
  onDirtyChange?: (dirty: boolean) => void;
}) {
  const [selectedId, setSelectedId] = useState<string | "new">(profiles[0]?.id ?? "new");
  const selected = profiles.find((profile) => profile.id === selectedId);
  const [testing, setTesting] = useState<string | null>(null);
  const [testResult, setTestResult] = useState<string>("");
  const [chatGptStatus, setChatGptStatus] = useState<OpenAiChatGptStatus | null>(null);
  const [chatGptBusy, setChatGptBusy] = useState<"connecting" | "disconnecting" | null>(null);
  const [chatGptError, setChatGptError] = useState("");
  const [claudeCodeBusy, setClaudeCodeBusy] = useState<"connecting" | "verifying" | null>(null);
  const [claudeCodeError, setClaudeCodeError] = useState("");
  const [profileDirty, setProfileDirty] = useState(false);

  const profileDirtyChanged = useCallback((isDirty: boolean) => {
    setProfileDirty(isDirty);
    onDirtyChange?.(isDirty);
  }, [onDirtyChange]);

  useEffect(() => {
    let active = true;
    docket.getOpenAiChatGptStatus()
      .then((status) => { if (active) setChatGptStatus(status); })
      .catch((error) => { if (active) setChatGptError(errorMessage(error)); });
    return () => { active = false; };
  }, []);

  useEffect(() => {
    let active = true;
    refreshClaudeCodeStatus()
      .then(() => { if (active) setClaudeCodeError(""); })
      .catch((error) => { if (active) setClaudeCodeError(errorMessage(error)); });
    return () => { active = false; };
  }, [refreshClaudeCodeStatus]);

  const chatGptReady = chatGptStatus?.state === "connected";
  const claudeCodeReady = isClaudeCodeReady(claudeCodeStatus);
  const selectedConnectionHint = selected ? profileConnectionHint(selected, claudeCodeStatus) : undefined;
  const accountTestBlocked = Boolean(selectedConnectionHint);

  async function connectChatGpt() {
    setChatGptBusy("connecting"); setChatGptError("");
    try {
      const status = await docket.connectOpenAiChatGpt();
      setChatGptStatus(status);
      await refresh();
      notify("ChatGPT subscription connected");
    } catch (error) {
      const message = errorMessage(error);
      setChatGptError(message); notify(message, "error");
    } finally { setChatGptBusy(null); }
  }

  async function disconnectChatGpt() {
    const dependentProfiles = profiles.filter((profile) => profile.providerKind === "openai_chatgpt").length;
    const warning = dependentProfiles
      ? `Remove the local ChatGPT connection? ${dependentProfiles} saved ${dependentProfiles === 1 ? "profile" : "profiles"} will remain configured but cannot run until you reconnect. This does not revoke the remote authorization.`
      : "Remove the local ChatGPT connection? This does not revoke the remote authorization.";
    if (!window.confirm(warning)) return;
    setChatGptBusy("disconnecting"); setChatGptError("");
    try {
      const status = await docket.disconnectOpenAiChatGpt();
      setChatGptStatus(status);
      await refresh();
      notify("Local ChatGPT credentials removed", "info");
    } catch (error) {
      const message = errorMessage(error);
      setChatGptError(message); notify(message, "error");
    } finally { setChatGptBusy(null); }
  }

  async function connectClaudeCode() {
    setClaudeCodeBusy("connecting"); setClaudeCodeError("");
    try {
      const status = await connectClaudeCodeConnection();
      const ready = status.state === "verified" && status.authMethod === "Claude subscription";
      notify(
        ready ? "Claude Code connection verified" : status.message ?? "Claude Code login finished",
        ready ? "success" : status.state === "signedIn" ? "info" : "error"
      );
    } catch (error) {
      const message = errorMessage(error);
      setClaudeCodeError(message); notify(message, "error");
    } finally { setClaudeCodeBusy(null); }
  }

  async function verifyClaudeCode() {
    setClaudeCodeBusy("verifying"); setClaudeCodeError("");
    try {
      const status = await verifyClaudeCodeConnection();
      const ready = status.state === "verified" && status.authMethod === "Claude subscription";
      notify(
        ready ? "Claude Code connection verified" : status.message ?? "Claude Code verification failed",
        ready ? "success" : "error"
      );
    } catch (error) {
      const message = errorMessage(error);
      setClaudeCodeError(message); notify(message, "error");
    } finally { setClaudeCodeBusy(null); }
  }

  async function test(profileId: string) {
    const profile = profiles.find((candidate) => candidate.id === profileId);
    if (profile?.providerKind === "openai_chatgpt" && !chatGptReady) {
      setTestResult("Connect a ChatGPT subscription before testing this profile.");
      return;
    }
    if (profile?.providerKind === "claude_code" && !claudeCodeReady) {
      setTestResult("Verify the Claude Code subscription before testing this profile.");
      return;
    }
    setTesting(profileId); setTestResult("");
    try {
      const result = await docket.testModelProfile(profileId);
      setTestResult(result.message + (result.latencyMs ? ` · ${result.latencyMs} ms` : ""));
      notify(result.ok ? "Model connection works" : result.message, result.ok ? "success" : "error");
    } catch (error) {
      setTestResult(errorMessage(error)); notify(errorMessage(error), "error");
    } finally { setTesting(null); }
  }
  async function remove(profile: ModelProfile) {
    if (!window.confirm(`Delete “${profile.name}”?`)) return;
    try { await docket.deleteModelProfile(profile.id); await refresh(); profileDirtyChanged(false); setSelectedId("new"); notify("Model profile deleted", "info"); } catch (error) { notify(errorMessage(error), "error"); }
  }
  function selectProfile(profileId: string | "new") {
    if (profileId === selectedId) return;
    if (
      profileDirty
      && !window.confirm("Discard unsaved model profile changes? This cannot be undone.")
    ) return;
    profileDirtyChanged(false);
    setSelectedId(profileId);
    setTestResult("");
  }
  return (
    <div className="viewScroll modelsView">
      <PageHeading eyebrow="Provider-neutral adapters" title="Model profiles" body="Connect product surfaces to local runtimes or cloud APIs through one provider-neutral adapter contract.">
        <button className="primaryButton" onClick={() => selectProfile("new")}><Icon name="plus" /> Add profile</button>
      </PageHeading>
      <div className="modelsPrinciples"><div><Icon name="database" /><span><strong>Local by default</strong><small>Editing, search, and export never require a model.</small></span></div><div><Icon name="shield" /><span><strong>Secrets stay out of notes</strong><small>Desktop API keys use the OS keychain. Headless environment bindings stay externally managed.</small></span></div><div><Icon name="code" /><span><strong>Adapter based</strong><small>OpenAI-compatible endpoints cover most local runtimes.</small></span></div></div>
      <div className="providerConnections">
        <ChatGptConnectionCard
          status={chatGptStatus}
          busy={chatGptBusy}
          error={chatGptError}
          connect={connectChatGpt}
          disconnect={disconnectChatGpt}
        />
        <ClaudeCodeConnectionCard
          status={claudeCodeStatus}
          busy={claudeCodeBusy}
          error={claudeCodeError}
          connect={connectClaudeCode}
          verify={verifyClaudeCode}
        />
      </div>
      <div className="settingsGrid">
        <aside className="profileList">
          <p className="settingsLabel">Configured profiles</p>
          {profiles.map((profile) => {
            const connectionHint = profileConnectionHint(profile, claudeCodeStatus);
            return <button key={profile.id} className={selectedId === profile.id ? "active" : ""} onClick={() => selectProfile(profile.id)}><span className={`providerMark provider-${profile.providerKind}`}>{providerInitial(profile.providerKind)}</span><span><strong>{profile.name}</strong><small>{profile.model}</small></span>{profile.providerKind === "local_rules" ? <i>Built in</i> : connectionHint ? <i className="needsConnection">{profile.providerKind === "claude_code" ? "Check" : "Sign in"}</i> : profile.isDefault && <i>Default</i>}</button>;
          })}
          {!profiles.length && <p className="mutedText padded">No profiles yet.</p>}
          <button className={`addProfileRow ${selectedId === "new" ? "active" : ""}`} onClick={() => selectProfile("new")}><Icon name="plus" /> New model profile</button>
        </aside>
        <section className="profileEditor">
          {selected?.providerKind === "local_rules"
            ? <LocalRulesProfile profile={selected} />
            : <ProfileForm key={selected?.id ?? "new"} profile={selected} chatGptStatus={chatGptStatus} claudeCodeStatus={claudeCodeStatus} refresh={refresh} notify={notify} onDirtyChange={profileDirtyChanged} onSaved={(id) => { profileDirtyChanged(false); setSelectedId(id); }} />}
          {selected && <div className="profileDangerZone"><div><strong>{selected.providerKind === "local_rules" ? "Built-in readiness check" : "Connection check"}</strong><p>{selected.providerKind === "local_rules" ? "Runs entirely inside Docket. This protected fallback cannot be edited or deleted." : selected.providerKind === "openai_chatgpt" ? "Uses the connected ChatGPT subscription and never exposes OAuth credentials to the profile." : selected.providerKind === "claude_code" ? "Uses the verified machine-level Claude Code subscription. The profile stores no OAuth credential." : "Sends a minimal structured-output request. It does not include workspace knowledge."}</p>{testResult && <small className="testResult">{testResult}</small>}</div><button className="ghostButton" onClick={() => void test(selected.id)} disabled={testing === selected.id || accountTestBlocked} title={accountTestBlocked ? selectedConnectionHint : undefined}><Icon name="refresh" /> {testing ? "Testing…" : "Test profile"}</button>{selected.providerKind !== "local_rules" && <button className="iconButton danger" onClick={() => void remove(selected)} title="Delete profile"><Icon name="trash" /></button>}</div>}
        </section>
      </div>
    </div>
  );
}

function ChatGptConnectionCard({ status, busy, error, connect, disconnect }: {
  status: OpenAiChatGptStatus | null;
  busy: "connecting" | "disconnecting" | null;
  error: string;
  connect: () => Promise<void>;
  disconnect: () => Promise<void>;
}) {
  const connected = status?.state === "connected";
  const expired = status?.state === "expired";
  const statusLabel = !status
    ? error ? "Status unavailable" : "Checking connection…"
    : connected
      ? "Connected"
      : expired
        ? "Stored connection invalid"
        : "Not connected";
  return (
    <section className={`chatGptConnectionCard ${connected ? "connected" : ""} ${expired ? "expired" : ""}`}>
      <span className="chatGptConnectionIcon"><Icon name="shield" /></span>
      <div className="chatGptConnectionCopy">
        <p className="eyebrow">Account connection</p>
        <h2>ChatGPT subscription — experimental</h2>
        <p>Sign in through your browser once, then create model profiles that use this account. Credentials stay in Docket's native credential store. This uses an undocumented Codex route, not a supported third-party OpenAI OAuth API, so it can break upstream.</p>
        {connected && <small>{status.accountLabel ?? "ChatGPT account"}</small>}
        {error && <small className="chatGptConnectionError">{error}</small>}
      </div>
      <div className="chatGptConnectionActions">
        <span className={`connectionBadge ${connected ? "connected" : ""}`}><i />{statusLabel}</span>
        {connected
          ? <button className="ghostButton" type="button" onClick={() => void disconnect()} disabled={Boolean(busy)}>{busy === "disconnecting" ? "Disconnecting…" : "Disconnect"}</button>
          : <button className="primaryButton" type="button" onClick={() => void connect()} disabled={Boolean(busy) || (!status && !error)}>{busy === "connecting" ? "Waiting for browser…" : expired ? "Reconnect ChatGPT" : "Connect ChatGPT"}</button>}
      </div>
    </section>
  );
}

function ClaudeCodeConnectionCard({ status, busy, error, connect, verify }: {
  status: ClaudeCodeStatus | null;
  busy: "connecting" | "verifying" | null;
  error: string;
  connect: () => Promise<void>;
  verify: () => Promise<void>;
}) {
  const unsupportedLogin = Boolean(
    status
      && (status.state === "signedIn" || status.state === "verified")
      && status.authMethod !== "Claude subscription"
  );
  const verified = status?.state === "verified" && !unsupportedLogin;
  const signedIn = status?.state === "signedIn" && !unsupportedLogin;
  const invalid = status?.state === "invalid";
  const unavailable = status?.state === "unavailable";
  const failed = invalid || unsupportedLogin || status?.state === "error";
  const statusLabel = !status
    ? error ? "Status unavailable" : "Checking connection…"
    : unsupportedLogin
      ? "Unsupported login"
      : verified
        ? "Verified"
        : signedIn
          ? "Signed in · not checked"
          : invalid
            ? "Reconnect needed"
            : unavailable
              ? "Claude Code unavailable"
              : status.state === "error"
                ? "Connection error"
                : "Not connected";
  const metadata = [
    status?.accountLabel,
    status?.authMethod,
    status?.cliVersion ? `Claude Code ${status.cliVersion}` : undefined
  ].filter(Boolean).join(" · ");

  return (
    <section className={`claudeCodeConnectionCard ${verified ? "connected" : ""} ${failed ? "invalid" : ""} ${unavailable ? "unavailable" : ""}`}>
      <span className="claudeCodeConnectionIcon"><Icon name="code" /></span>
      <div className="claudeCodeConnectionCopy">
        <p className="eyebrow">Local developer connection</p>
        <h2>Claude Code</h2>
        <p>Uses your existing local Claude Code login. Claude Code owns the browser sign-in and Keychain credential; Docket stores no OAuth token. The desktop currently requires both Claude Code and Node.js to be installed on this computer.</p>
        {metadata && <small>{metadata}</small>}
        {status?.message && <small>{status.message}</small>}
        {error && <small className="claudeCodeConnectionError">{error}</small>}
      </div>
      <div className="claudeCodeConnectionActions">
        <span className={`connectionBadge ${verified ? "connected" : ""} ${failed ? "invalid" : ""}`}><i />{statusLabel}</span>
        {signedIn || verified
          ? <button className="ghostButton" type="button" onClick={() => void verify()} disabled={Boolean(busy)}>{busy === "verifying" ? "Checking…" : verified ? "Recheck" : "Check"}</button>
          : unavailable
            ? null
            : <button className="primaryButton" type="button" onClick={() => void connect()} disabled={Boolean(busy) || (!status && !error)}>{busy === "connecting" ? "Waiting for Claude Code…" : failed ? "Reconnect" : "Connect"}</button>}
      </div>
    </section>
  );
}

function LocalRulesProfile({ profile }: { profile: ModelProfile }) {
  return (
    <section className="localRulesProfile">
      <div className="profileFormHead">
        <div><p className="eyebrow">Protected local fallback</p><h2>{profile.name}</h2></div>
        <span className="secretStored"><Icon name="shield" /> Built in</span>
      </div>
      <div className="localRulesHero">
        <span><Icon name="sparkles" /></span>
        <div><h3>Useful organization without a model server.</h3><p>Local rules recognize explicit tasks, decisions, projects, questions, and claims. They produce the same reviewable proposal shape as external models.</p></div>
      </div>
      <dl className="profileFacts">
        <div><dt>Adapter</dt><dd>local_rules</dd></div>
        <div><dt>Runtime</dt><dd>Inside Docket</dd></div>
        <div><dt>Network</dt><dd>Never used</dd></div>
        <div><dt>Structured review</dt><dd>Always on</dd></div>
      </dl>
      <div className="protectedNote"><Icon name="database" /><p><strong>This profile keeps Docket functional on day one.</strong><span>It is intentionally read-only and cannot be removed. Add another profile when you want deeper model-assisted organization.</span></p></div>
    </section>
  );
}

function modelProfileFormInput(profile?: ModelProfile): ModelProfileInput {
  return {
    id: profile?.id,
    name: profile?.name ?? "",
    providerKind: profile?.providerKind ?? "openai_compatible",
    baseUrl: profile?.baseUrl ?? "http://127.0.0.1:11434/v1",
    model: profile?.model ?? "",
    apiKeyEnv: profile?.apiKeyEnv ?? "",
    apiKey: "",
    clearApiKey: false,
    effort: profile?.effort ?? "high",
    temperature: profile?.temperature ?? 0.2,
    maxTokens: profile?.maxTokens ?? 2400,
    jsonMode: profile?.jsonMode ?? true,
    isDefault: profile?.isDefault ?? false,
    systemPrompt: profile?.systemPrompt ?? ""
  };
}

function ProfileForm({ profile, chatGptStatus, claudeCodeStatus, refresh, notify, onSaved, onDirtyChange }: { profile?: ModelProfile; chatGptStatus: OpenAiChatGptStatus | null; claudeCodeStatus: ClaudeCodeStatus | null; refresh: () => Promise<BootstrapResponse>; notify: (message: string, tone?: Toast["tone"]) => void; onSaved: (id: string) => void; onDirtyChange?: (dirty: boolean) => void }) {
  const [form, setForm] = useState<ModelProfileInput>(() => modelProfileFormInput(profile));
  const [savedFingerprint, setSavedFingerprint] = useState(() => JSON.stringify(modelProfileFormInput(profile)));
  const [saving, setSaving] = useState(false);
  const formFingerprint = JSON.stringify(form);
  const dirty = formFingerprint !== savedFingerprint;

  useEffect(() => {
    onDirtyChange?.(dirty);
  }, [dirty, onDirtyChange]);

  useEffect(() => () => onDirtyChange?.(false), [onDirtyChange]);

  const isChatGpt = form.providerKind === "openai_chatgpt";
  const isClaudeCode = form.providerKind === "claude_code";
  const isAccountBacked = isChatGpt || isClaudeCode;
  const environmentManaged = profile?.credentialKind === "env";
  const claudeCodeReady = isClaudeCodeReady(claudeCodeStatus);
  const claudeCodeStatusClass = claudeCodeReady
    ? "connected"
    : claudeCodeStatus?.state === "invalid" || claudeCodeStatus?.state === "error"
      ? "expired"
      : "disconnected";
  const hasStoredApiKey = profile?.credentialKind === "keyring" || profile?.credentialKind === "legacy_keyring";
  function changeProvider(providerKind: ModelProviderKind) {
    const leavingAccountBacked = isAccountBacked && providerKind !== "openai_chatgpt" && providerKind !== "claude_code";
    setForm({
      ...form,
      providerKind,
      model: providerKind === "openai_chatgpt" && form.providerKind !== "openai_chatgpt"
        ? "gpt-5.4"
        : providerKind === "claude_code" && form.providerKind !== "claude_code"
          ? "claude-opus-4-8"
          : form.model,
      effort: providerKind === "claude_code" && form.providerKind !== "claude_code" ? "high" : form.effort,
      baseUrl: providerKind === "openai_chatgpt" || providerKind === "claude_code"
        ? ""
        : leavingAccountBacked
          ? providerKind === "anthropic" ? "https://api.anthropic.com/v1" : "http://127.0.0.1:11434/v1"
          : form.baseUrl
    });
  }
  async function submit(event: FormEvent) {
    event.preventDefault(); setSaving(true);
    const input = isAccountBacked ? {
      ...form,
      baseUrl: "",
      apiKeyEnv: undefined,
      apiKey: undefined,
      clearApiKey: true,
      customHeaders: {}
    } : form;
    try {
      const saved = await docket.saveModelProfile(input);
      const nextForm = modelProfileFormInput(saved);
      setForm(nextForm);
      setSavedFingerprint(JSON.stringify(nextForm));
      await refresh();
      onSaved(saved.id);
      notify("Model profile saved");
    } catch (error) {
      notify(errorMessage(error), "error");
    } finally {
      setSaving(false);
    }
  }
  if (environmentManaged) {
    return (
      <section className="environmentManagedProfile">
        <div className="profileFormHead">
          <div><p className="eyebrow">Trusted headless profile</p><h2>{profile.name}</h2></div>
          <span className="secretStored"><Icon name="shield" /> Externally managed</span>
        </div>
        <div className="protectedNote">
          <Icon name="terminal" />
          <p>
            <strong>This environment-variable binding is read-only in the desktop app.</strong>
            <span>Create a separate desktop profile to store a key in the OS keychain. Editing this profile here could silently break its headless credential boundary.</span>
          </p>
        </div>
        <dl className="profileFacts">
          <div><dt>Environment variable</dt><dd>{profile.apiKeyEnv ?? "Configured externally"}</dd></div>
          <div><dt>Provider</dt><dd>{profile.providerKind}</dd></div>
          <div><dt>Model</dt><dd>{profile.model}</dd></div>
          <div><dt>Endpoint</dt><dd>{profile.baseUrl}</dd></div>
        </dl>
      </section>
    );
  }
  return (
    <form className="profileForm" onSubmit={(event) => void submit(event)} onKeyDown={(event) => {
      if (!(event.metaKey || event.ctrlKey) || event.key.toLowerCase() !== "s") return;
      event.preventDefault();
      if (dirty && !saving) event.currentTarget.requestSubmit();
    }}>
      <div className="profileFormHead"><div><p className="eyebrow">{profile ? "Edit connection" : "New connection"}</p><h2>{profile?.name ?? "Model profile"}</h2></div>{isChatGpt ? <span className={`secretStored ${chatGptStatus?.state === "connected" ? "" : "needsConnection"}`}><Icon name="shield" /> {chatGptStatus?.state === "connected" ? "ChatGPT connected" : "ChatGPT sign-in required"}</span> : isClaudeCode ? <span className={`secretStored ${claudeCodeReady ? "" : "needsConnection"}`}><Icon name="shield" /> {claudeCodeReady ? "Claude Code verified" : "Claude Code check required"}</span> : profile?.hasApiKey && <span className="secretStored"><Icon name="shield" /> {profile.credentialKind === "env" ? "Environment credential ready" : "Secret stored in keychain"}</span>}</div>
      <div className="fieldGrid two"><label><span>Profile name</span><input required value={form.name} onChange={(event) => setForm({ ...form, name: event.target.value })} placeholder="Workstation model" /></label><label><span>Provider adapter</span><Dropdown id="provider-adapter" ariaLabel="Provider adapter" value={form.providerKind} onChange={(value) => changeProvider(value as ModelProviderKind)} options={providerOptions} /></label></div>
      {isChatGpt ? <div className={`oauthProviderNote ${chatGptStatus?.state ?? "disconnected"}`}><Icon name="shield" /><div><strong>Uses the account connection above</strong><p>This experimental adapter has no profile-level URL, API key, or custom headers. You can save it while disconnected, but it cannot run until ChatGPT is connected.</p></div></div> : isClaudeCode ? <div className={`oauthProviderNote ${claudeCodeStatusClass}`}><Icon name="shield" /><div><strong>Uses the verified Claude Code connection above</strong><p>This profile stores only model and execution settings. Claude Code owns the machine-level subscription credential. You can save before verification, but the profile cannot run until Check succeeds.</p></div></div> : <>
        <label><span>Base URL</span><input required value={form.baseUrl} onChange={(event) => setForm({ ...form, baseUrl: event.target.value })} placeholder="http://127.0.0.1:11434/v1" /><small>Custom endpoints are allowed. Docket does not proxy requests through a cloud service.</small></label>
      </>}
      <label><span>Model identifier</span><input required value={form.model} onChange={(event) => setForm({ ...form, model: event.target.value })} placeholder={isChatGpt ? "gpt-5.4" : isClaudeCode ? "claude-opus-4-8" : "Model name exposed by your provider"} />{isChatGpt && <small>Availability follows your ChatGPT plan. Docket does not maintain a model allowlist.</small>}{isClaudeCode && <small>Passes this identifier directly to the Claude Agent SDK.</small>}</label>
      {isClaudeCode && <label><span>Reasoning effort</span><Dropdown id="claude-code-effort" ariaLabel="Claude Code reasoning effort" value={form.effort} onChange={(value) => setForm({ ...form, effort: value as ClaudeEffort })} options={claudeEffortOptions} /><small>Higher effort can improve difficult work but usually takes longer.</small></label>}
      {!isAccountBacked && <label><span>{hasStoredApiKey ? "Replace stored API key" : "API key"}</span><input type="password" value={form.apiKey} disabled={form.clearApiKey} onChange={(event) => setForm({ ...form, apiKey: event.target.value, clearApiKey: false })} placeholder={form.clearApiKey ? "Stored key will be removed" : hasStoredApiKey ? "Leave blank to keep current" : "Optional for local runtimes"} /><small>Cloud keys are stored in the OS keychain. Local endpoints can leave this blank.</small></label>}
      {!isAccountBacked && <div className="fieldGrid two"><label><span>Temperature <output>{form.temperature.toFixed(1)}</output></span><input type="range" min="0" max="1.5" step="0.1" value={form.temperature} onChange={(event) => setForm({ ...form, temperature: Number(event.target.value) })} /></label><label><span>Maximum output tokens</span><input type="number" min="256" max="32000" value={form.maxTokens} onChange={(event) => setForm({ ...form, maxTokens: Number(event.target.value) })} /></label></div>}
      <label><span>Organizer system prompt <i>optional</i></span><textarea rows={4} value={form.systemPrompt} onChange={(event) => setForm({ ...form, systemPrompt: event.target.value })} placeholder="Add model-specific guidance without changing the output contract." /></label>
      <div className="toggleRows"><label><button type="button" className={`switch ${form.jsonMode ? "on" : ""}`} onClick={() => setForm({ ...form, jsonMode: !form.jsonMode })}><span /></button><span><strong>Structured JSON mode</strong><small>Require the Docket proposal schema.</small></span></label><label><button type="button" className={`switch ${form.isDefault ? "on" : ""}`} onClick={() => setForm({ ...form, isDefault: !form.isDefault })}><span /></button><span><strong>Default organizer</strong><small>Preselect this profile when organizing a note.</small></span></label>{!isAccountBacked && hasStoredApiKey && <label><button type="button" className={`switch ${form.clearApiKey ? "on" : ""}`} onClick={() => setForm({ ...form, clearApiKey: !form.clearApiKey, apiKey: "" })}><span /></button><span><strong>Clear stored API key</strong><small>Remove the key from the OS keychain when this profile is saved.</small></span></label>}</div>
      <div className="formActions"><button className="primaryButton" disabled={saving || !dirty}>{saving ? "Saving…" : dirty ? "Save profile" : "Saved"}</button></div>
    </form>
  );
}

function McpView({ initial, notify }: { initial: McpInfo; notify: (message: string, tone?: Toast["tone"]) => void }) {
  const [info, setInfo] = useState(initial);
  const [starting, setStarting] = useState(false);
  useEffect(() => {
    let active = true;
    const refresh = () => docket.mcpInfo()
      .then((next) => { if (active) setInfo(next); })
      .catch((error) => { if (active) notify(errorMessage(error), "error"); });
    void refresh();
    const interval = window.setInterval(() => void refresh(), 5_000);
    return () => {
      active = false;
      window.clearInterval(interval);
    };
  }, [notify]);
  const configurationNeedsUpdate = [
    "legacy_http", "wrong_command", "wrong_data", "disabled", "invalid", "unreadable"
  ].includes(info.configurationState);
  const connectionLabel = info.configured
    ? "Codex configured"
    : info.configurationState === "binary_missing"
      ? "Setup unavailable"
      : configurationNeedsUpdate
        ? "Configuration update required"
        : "Ready to configure";
  const setupDescription = info.configurationState === "legacy_http"
    ? "Your Codex configuration still exposes the old fixed HTTP endpoint. Replace that Docket block with this private process configuration."
    : configurationNeedsUpdate
      ? "Your existing Docket block does not match this Foundation installation. Replace it with the configuration below."
      : "Add this block to your personal Codex configuration, replacing any existing [mcp_servers.docket] block.";
  async function copy(value: string, label: string) {
    try { await navigator.clipboard.writeText(value); notify(`${label} copied`); } catch { notify("Could not copy to the clipboard", "error"); }
  }
  async function startService() {
    setStarting(true);
    try {
      setInfo(await docket.startMcpService());
      notify("Docket MCP service is running");
    } catch (error) {
      notify(errorMessage(error), "error");
      try { setInfo(await docket.mcpInfo()); } catch { /* Keep the current status. */ }
    } finally {
      setStarting(false);
    }
  }
  return (
    <div className="viewScroll mcpView">
      <PageHeading eyebrow="Drive Docket from Codex" title="Codex & MCP" body="Codex launches a private Docket process for each MCP session. Foundation separately maintains an authenticated loopback service for desktop refresh and note chat."><span className={`connectionBadge ${info.configured ? "connected" : ""}`}><i />{connectionLabel}</span></PageHeading>
      <div className="mcpHero">
        <div className="mcpDiagram"><span className="diagramNode codexNode">Codex</span><span className="diagramLine"><i /><small>MCP · stdio</small></span><span className="diagramNode docketNode">Docket</span><span className="diagramLine short"><i /></span><span className="diagramNode dbNode"><Icon name="database" /> SQLite</span></div>
        <div><h2>Your knowledge, through a private local process.</h2><p>Read tools can search and retrieve context. Write tools create revisions and identify Codex as the actor. No network credential or model credential is placed in the Codex configuration.</p><div className="trustChips"><span><Icon name="shield" /> No listening port</span><span><Icon name="shield" /> Per-session process</span><span><Icon name="code" /> Local data path</span></div></div>
      </div>
      <div className="mcpGrid">
        <section className="setupCard"><div className="stepNumber">1</div><div className="setupContent"><p className="eyebrow">One-time setup</p><h2>Add Docket to Codex</h2><p>{setupDescription}</p>{info.configSnippet ? <CodeBlock value={info.configSnippet} copy={() => copy(info.configSnippet, "Private process configuration")} /> : <p className="errorText">The bundled Docket MCP executable is unavailable. Reinstall Foundation before configuring Codex.</p>}<small className="pathHint"><strong>File:</strong> ~/.codex/config.toml</small>{!info.running && <button className="ghostButton" onClick={() => void startService()} disabled={starting}><Icon name="refresh" /> {starting ? "Starting…" : "Start Foundation service"}</button>}{!info.running && info.runtimeError && <small className="pathHint"><strong>Internal service:</strong> {info.runtimeError}</small>}</div></section>
        <section className="setupCard"><div className="stepNumber">2</div><div className="setupContent"><p className="eyebrow">Activate</p><h2>Restart Codex</h2><p>Restart Codex after saving the configuration. Codex will launch the bundled process only when it needs Docket.</p><small className="pathHint"><strong>Internal service:</strong> {info.running ? "Running" : "Unavailable"}</small></div></section>
      </div>
      <section className="toolSurface"><div className="sectionHeading"><div><p className="eyebrow">Exposed surface</p><h2>What Codex can do</h2></div><span>{info.tools?.length ?? 0} tools</span></div><div className="toolTable"><div className="toolTableHead"><span>Tool</span><span>Purpose</span><span>Policy</span></div>{info.tools?.map((tool) => <div key={tool.name}><code>{tool.name}</code><span>{tool.description}</span><span className={tool.readOnly ? "readOnly" : "writeTool"}>{tool.readOnly ? "Read only" : "Write tool"}</span></div>) ?? <p>No tool metadata returned.</p>}</div></section>
      <section className="mcpFootnote"><Icon name="shield" /><div><strong>Codex does not connect to Foundation's fixed loopback port.</strong><p>It starts the exact bundled executable with stdio and the exact local data path. Foundation's separate loopback service keeps its per-install bearer token private and proves listener identity before internal use. Revision checks still prevent silent overwrites.</p></div><span>{info.serverName ?? "docket"} · v{info.version ?? "0.1.0"}</span></section>
    </div>
  );
}

function CodeBlock({ value, copy }: { value: string; copy: () => Promise<void> }) {
  return <div className="codeBlock"><pre>{value}</pre><button className="iconButton" onClick={() => void copy()} title="Copy"><Icon name="copy" /></button></div>;
}

function TitleField({ value, onChange, disabled }: { value: string; onChange: (value: string) => void; disabled: boolean }) {
  const ref = useRef<HTMLTextAreaElement>(null);
  useLayoutEffect(() => {
    const field = ref.current;
    if (!field) return;
    field.style.height = "auto";
    field.style.height = `${field.scrollHeight}px`;
  }, [value]);
  return (
    <textarea
      ref={ref}
      className="titleInput"
      rows={1}
      value={value}
      onChange={(event) => onChange(event.target.value)}
      onKeyDown={(event) => {
        if (event.key !== "Enter") return;
        event.preventDefault();
        event.currentTarget.parentElement?.querySelector<HTMLTextAreaElement>(".markdownEditor")?.focus();
      }}
      placeholder="Untitled note"
      aria-label="Note title"
      spellCheck={false}
      disabled={disabled}
    />
  );
}

// Small info affordance: reveals reference text in a popover on hover/focus/click,
// so panels stay uncluttered. Fixed-positioned + clamped so it never clips inside a
// scrolling pane. Dismisses on outside-click, Escape, or scroll.
function InfoPopover({ label, children }: { label: string; children: ReactNode }) {
  const [open, setOpen] = useState(false);
  const wrapRef = useRef<HTMLSpanElement>(null);
  const bubbleRef = useRef<HTMLSpanElement>(null);
  const [style, setStyle] = useState<CSSProperties>({});

  const place = useCallback(() => {
    const trigger = wrapRef.current;
    if (!trigger) return;
    const rect = trigger.getBoundingClientRect();
    const margin = 8;
    const width = Math.min(240, window.innerWidth - margin * 2);
    const center = rect.left + rect.width / 2;
    const left = Math.max(margin, Math.min(center - width / 2, window.innerWidth - margin - width));
    setStyle({ position: "fixed", top: Math.round(rect.bottom + 8), left: Math.round(left), width });
  }, []);

  useLayoutEffect(() => { if (open) place(); }, [open, place]);

  useEffect(() => {
    if (!open) return;
    const onDown = (event: MouseEvent) => {
      if (wrapRef.current?.contains(event.target as Node)) return;
      if (bubbleRef.current?.contains(event.target as Node)) return;
      setOpen(false);
    };
    const dismiss = () => setOpen(false);
    document.addEventListener("mousedown", onDown);
    window.addEventListener("scroll", dismiss, true);
    window.addEventListener("resize", dismiss);
    return () => {
      document.removeEventListener("mousedown", onDown);
      window.removeEventListener("scroll", dismiss, true);
      window.removeEventListener("resize", dismiss);
    };
  }, [open]);

  return (
    <span
      className="infoPopover"
      ref={wrapRef}
      onMouseEnter={() => setOpen(true)}
      onMouseLeave={() => setOpen(false)}
    >
      <button
        type="button"
        className="infoTrigger"
        aria-label={label}
        aria-expanded={open}
        onClick={() => setOpen((value) => !value)}
        onFocus={() => setOpen(true)}
        onBlur={() => setOpen(false)}
        onKeyDown={(event) => { if (event.key === "Escape") setOpen(false); }}
      >
        <Icon name="info" />
      </button>
      {open && <span role="tooltip" ref={bubbleRef} className="infoBubble" style={style}>{children}</span>}
    </span>
  );
}

const isTableLine = (line: string) => /^\s*\|/.test(line);

function parseTableRow(line: string) {
  let content = line.trim();
  if (content.startsWith("|")) content = content.slice(1);
  if (content.endsWith("|") && !content.endsWith("\\|")) content = content.slice(0, -1);
  return content.split(/(?<!\\)\|/).map((cell) => cell.trim().replace(/\\\|/g, "|"));
}

const isTableDivider = (line: string) => isTableLine(line) && parseTableRow(line).every((cell) => /^:?-+:?$/.test(cell));
const alignOf = (cell: string | undefined): "center" | "right" | undefined => !cell || !cell.endsWith(":") ? undefined : cell.startsWith(":") ? "center" : "right";

function tableModel(tLines: string[]) {
  const rows = tLines.map(parseTableRow);
  const hasHeader = tLines.length >= 2 && isTableDivider(tLines[1]);
  const header = hasHeader ? rows[0] : null;
  const aligns = hasHeader ? rows[1] : null;
  const body = hasHeader ? rows.slice(2) : rows;
  const cols = Math.max(header?.length ?? 0, ...body.map((row) => row.length), 1);
  const padded = (row: string[]) => Array.from({ length: cols }, (_, i) => row[i] ?? "");
  return { header, aligns, body, cols, padded };
}

function StaticTable({ lines }: { lines: string[] }) {
  const { header, aligns, body, padded } = tableModel(lines);
  const cellStyle = (col: number) => { const align = alignOf(aligns?.[col]); return align ? { textAlign: align } : undefined; };
  return (
    <div className="tableWrap">
      <table>
        {header && <thead><tr>{padded(header).map((cell, col) => <th key={col} style={cellStyle(col)}>{inlineMarkdown(cell)}</th>)}</tr></thead>}
        <tbody>{body.map((row, r) => <tr key={r}>{padded(row).map((cell, col) => <td key={col} style={cellStyle(col)}>{inlineMarkdown(cell)}</td>)}</tr>)}</tbody>
      </table>
    </div>
  );
}

function MarkdownPreview({ title, body, renderScreenshot }: { title: string; body: string; renderScreenshot?: ScreenshotRenderer }) {
  const lines = body.split("\n");
  const blocks: ReactNode[] = [];
  let list: string[] = [];
  let table: string[] = [];
  let skip = 0;
  const flushList = () => { if (list.length) { blocks.push(<ul key={`list_${blocks.length}`}>{list.map((line, index) => {
    const task = /^\[( |x|X)\]\s+/.exec(line);
    if (task) return <li key={index} className="taskItem"><input type="checkbox" checked={task[1] !== " "} disabled /><span>{inlineMarkdown(line.slice(task[0].length))}</span></li>;
    return <li key={index}>{inlineMarkdown(line)}</li>;
  })}</ul>); list = []; } };
  const flushTable = () => { if (table.length) { blocks.push(<StaticTable key={`table_${blocks.length}`} lines={table} />); table = []; } };
  lines.forEach((line, index) => {
    if (skip > 0) { skip--; return; }
    const screenshot = parseScreenshotMarkdownBlock(lines, index);
    if (screenshot && renderScreenshot) {
      flushList();
      flushTable();
      blocks.push(<div key={`screenshot_${screenshot.key}`}>{renderScreenshot(screenshot, true)}</div>);
      skip = screenshot.count - 1;
      return;
    }
    if (isTableLine(line)) { flushList(); table.push(line); return; }
    flushTable();
    if (/^[-*]\s/.test(line)) { list.push(line.replace(/^[-*]\s/, "")); return; }
    flushList();
    if (!line.trim()) return;
    if (line.startsWith("### ")) blocks.push(<h3 key={index}>{inlineMarkdown(line.slice(4))}</h3>);
    else if (line.startsWith("## ")) blocks.push(<h2 key={index}>{inlineMarkdown(line.slice(3))}</h2>);
    else if (line.startsWith("# ")) blocks.push(<h1 key={index}>{inlineMarkdown(line.slice(2))}</h1>);
    else if (line.startsWith("> ")) blocks.push(<blockquote key={index}>{inlineMarkdown(line.slice(2))}</blockquote>);
    else blocks.push(<p key={index}>{inlineMarkdown(line)}</p>);
  });
  flushList();
  flushTable();
  return <div className="markdownPreview"><h1 className="previewTitle">{title}</h1>{blocks}</div>;
}

// Hybrid mode: rendered like Read, but every block is click-to-edit (raw Markdown
// for that line), checkboxes toggle in place, and Enter continues list markers.
// Maps a click inside a rendered block to a caret offset in the raw Markdown line:
// the rendered text before the click point is matched into the raw string as a
// subsequence (skipping syntax like "## ", "**", "`" that the renderer strips).
function caretFromClick(event: { clientX: number; clientY: number; currentTarget: HTMLElement }, raw: string) {
  const range = document.caretRangeFromPoint?.(event.clientX, event.clientY);
  if (!range || !event.currentTarget.contains(range.startContainer)) return raw.length;
  const pre = document.createRange();
  pre.selectNodeContents(event.currentTarget);
  pre.setEnd(range.startContainer, range.startOffset);
  let rawIndex = 0;
  for (const ch of pre.toString()) {
    while (rawIndex < raw.length && raw[rawIndex] !== ch) rawIndex++;
    if (rawIndex < raw.length) rawIndex++;
  }
  return rawIndex;
}

type NavDir = "up" | "down" | "left" | "right";
type NavEntry = "start" | "end" | "above" | "below";

function HybridEditor({ body, onChange, disabled, onPasteImage, renderScreenshot, placeholder, focusRequest }: { body: string; onChange: (next: string) => void; disabled: boolean; onPasteImage: (file: File, insert: (marker: string) => { joinOnRemove: boolean }) => boolean; renderScreenshot: ScreenshotRenderer; placeholder?: string; focusRequest?: number }) {
  const [edit, setEdit] = useState<{ index: number; insert: boolean; seed?: string; span?: number; caret?: number; entry?: NavEntry; caretX?: number } | null>(null);
  // Set when line navigation moves the caret into a table: the table with this
  // start index focuses its top/bottom row. A fresh object each time so the
  // table's focus effect re-fires even when re-entering the same edge.
  const [tableEntry, setTableEntry] = useState<{ start: number; edge: "top" | "bottom" } | null>(null);
  const lines = body ? body.split("\n") : [];

  // A host bumps focusRequest to start typing on a new line at the end of the document.
  useEffect(() => {
    if (focusRequest && !disabled) setEdit({ index: lines.length, insert: true });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [focusRequest]);

  const beginEdit = (index: number, caret?: number) => { if (!disabled) setEdit({ index, insert: false, caret }); };
  const replaceRange = (start: number, count: number, next: string[]) => onChange([...lines.slice(0, start), ...next, ...lines.slice(start + count)].join("\n"));

  // An emptied line only deletes when it had content before; an empty line you
  // merely navigated through survives the commit.
  const commitParts = (text: string) => {
    if (text.trim() !== "") return text.split("\n");
    return edit && !edit.insert && (edit.span ?? 1) === 1 && (lines[edit.index] ?? "").trim() === "" ? [""] : [];
  };

  const applyEdit = (text: string | null, via: "enter" | "blur") => {
    if (!edit) return;
    if (text === null || (edit.insert && text.trim() === (edit.seed ?? "").trim())) { setEdit(null); return; }
    const parts = commitParts(text);
    const next = edit.insert
      ? [...lines.slice(0, edit.index), ...parts, ...lines.slice(edit.index)]
      : [...lines.slice(0, edit.index), ...parts, ...lines.slice(edit.index + (edit.span ?? 1))];
    const nextBody = next.join("\n");
    if (nextBody !== body) onChange(nextBody);
    if (via === "enter" && parts.length) {
      const last = parts[parts.length - 1];
      const marker = /^([-*]\s+)(\[( |x|X)\]\s+)?/.exec(last);
      setEdit({ index: edit.index + parts.length, insert: true, seed: marker ? (marker[2] ? `${marker[1]}[ ] ` : marker[1]) : isTableLine(last) ? "| " : "" });
    } else setEdit(null);
  };

  const applyNav = (text: string, dir: NavDir, caretX?: number) => {
    if (!edit) return;
    const unchanged = edit.insert && text.trim() === (edit.seed ?? "").trim();
    const parts = unchanged ? [] : commitParts(text);
    const committed = unchanged ? lines : edit.insert
      ? [...lines.slice(0, edit.index), ...parts, ...lines.slice(edit.index)]
      : [...lines.slice(0, edit.index), ...parts, ...lines.slice(edit.index + 1)];
    if (committed.join("\n") !== body) onChange(committed.join("\n"));
    const backward = dir === "up" || dir === "left";
    const target = backward ? edit.index - 1 : edit.index + parts.length;
    if (target < 0 || target >= committed.length) { setEdit(null); return; }
    if (isTableLine(committed[target])) {
      let start = target;
      while (start > 0 && isTableLine(committed[start - 1])) start--;
      setEdit(null);
      setTableEntry({ start, edge: backward ? "bottom" : "top" });
      return;
    }
    setEdit({ index: target, insert: false, entry: dir === "down" ? "above" : dir === "up" ? "below" : dir === "left" ? "end" : "start", caretX });
  };

  // Called when a table cell navigates off its top or bottom edge: resume line
  // editing on the neighbouring line (creating one past the end if needed).
  const exitTable = (start: number, count: number, edge: "top" | "bottom") => {
    setTableEntry(null);
    if (edge === "top") {
      if (start - 1 < 0) return;
      setEdit({ index: start - 1, insert: false });
    } else {
      const nextIdx = start + count;
      if (nextIdx >= lines.length) setEdit({ index: nextIdx, insert: true });
      else setEdit({ index: nextIdx, insert: false, entry: "start" });
    }
  };

  // Backspace at column 0: pull this line up onto the previous one (its content
  // appends; an empty line just disappears), caret landing at the join.
  const applyMerge = (text: string) => {
    if (!edit) return;
    const { index, insert } = edit;
    const prevIdx = index - 1;
    if (prevIdx < 0) { if (insert) setEdit(null); return; }
    const prevLine = lines[prevIdx];
    if (isTableLine(prevLine)) return; // can't fold text into a table row
    const tail = insert ? lines.slice(index) : lines.slice(index + 1);
    const next = [...lines.slice(0, prevIdx), prevLine + text, ...tail];
    if (next.join("\n") !== body) onChange(next.join("\n"));
    setEdit({ index: prevIdx, insert: false, caret: prevLine.length });
  };

  const toggleTask = (index: number) => {
    const next = [...lines];
    next[index] = next[index].replace(/^([-*]\s+\[)( |x|X)\]/, (_match, head: string, state: string) => `${head}${state === " " ? "x" : " "}]`);
    onChange(next.join("\n"));
  };

  const editHere = (index: number, insert: boolean) => edit !== null && edit.index === index && edit.insert === insert;
  const pasteImageAt = (file: File, text: string, caret: number, index: number, insert: boolean) => {
    return onPasteImage(file, (marker) => {
      const before = text.slice(0, caret);
      const after = text.slice(caret);
      const replacement = [before, marker, after].filter((part, partIndex) => part !== "" || (partIndex === 1 && !before && !after));
      const next = [...lines.slice(0, index), ...replacement, ...lines.slice(index + (insert ? 0 : 1))];
      onChange(next.join("\n"));
      setEdit(null);
      return { joinOnRemove: Boolean(before && after) };
    });
  };
  const renderEdit = (index: number, insert: boolean) => {
    const span = insert ? 1 : edit?.span ?? 1;
    if (span > 1) return <BlockEdit key={`edit_${index}`} multiline initial={lines.slice(index, index + span).join("\n")} onDone={applyEdit} />;
    return <LineEdit key={`edit_${index}`} initial={insert ? edit?.seed ?? "" : lines[index]} compact={!insert && (lines[index] ?? "").trim() === ""} caret={insert ? undefined : edit?.caret} entry={insert ? undefined : edit?.entry} caretX={insert ? undefined : edit?.caretX} onDone={applyEdit} onNav={applyNav} onMerge={applyMerge} onPasteImage={(file, text, caret) => pasteImageAt(file, text, caret, index, insert)} />;
  };

  const blocks: ReactNode[] = [];
  let list: ReactNode[] = [];
  let table: { start: number; lines: string[] } | null = null;
  let skip = 0;
  const flushList = () => { if (list.length) { blocks.push(<ul key={`list_${blocks.length}`}>{list}</ul>); list = []; } };
  const flushTable = () => {
    if (!table) return;
    const { start, lines: tLines } = table;
    blocks.push(<HybridTable key={`table_${start}`} lines={tLines} disabled={disabled}
      enter={tableEntry && tableEntry.start === start ? tableEntry : null}
      onRewrite={(next) => replaceRange(start, tLines.length, next)}
      onExit={(edge) => exitTable(start, tLines.length, edge)}
      onEditSource={() => setEdit({ index: start, insert: false, span: tLines.length })} />);
    table = null;
  };
  lines.forEach((line, index) => {
    if (skip > 0) { skip--; return; }
    const screenshot = parseScreenshotMarkdownBlock(lines, index);
    if (screenshot) {
      flushList();
      flushTable();
      blocks.push(<div key={`screenshot_${screenshot.key}`}>{renderScreenshot(screenshot, false)}</div>);
      skip = screenshot.count - 1;
      return;
    }
    if (editHere(index, true)) { flushList(); flushTable(); blocks.push(renderEdit(index, true)); }
    if (editHere(index, false)) { flushList(); flushTable(); blocks.push(renderEdit(index, false)); skip = (edit?.span ?? 1) - 1; return; }
    if (isTableLine(line)) { flushList(); if (!table) table = { start: index, lines: [] }; table.lines.push(line); return; }
    flushTable();
    if (/^[-*]\s/.test(line)) {
      const content = line.replace(/^[-*]\s/, "");
      const task = /^\[( |x|X)\]\s+/.exec(content);
      const begin = (event: { clientX: number; clientY: number; currentTarget: HTMLElement }) => beginEdit(index, caretFromClick(event, line));
      if (task) list.push(<li key={index} className="taskItem hyBlock" onClick={begin}><input type="checkbox" checked={task[1] !== " "} disabled={disabled} onClick={(event) => event.stopPropagation()} onChange={() => toggleTask(index)} /><span>{inlineMarkdown(content.slice(task[0].length))}</span></li>);
      else list.push(<li key={index} className="hyBlock" onClick={begin}>{inlineMarkdown(content)}</li>);
      return;
    }
    flushList();
    if (!line.trim()) { blocks.push(<p key={index} className="hyBlock hyBlank" onClick={() => beginEdit(index, 0)} />); return; }
    const begin = (event: { clientX: number; clientY: number; currentTarget: HTMLElement }) => beginEdit(index, caretFromClick(event, line));
    if (line.startsWith("### ")) blocks.push(<h3 key={index} className="hyBlock" onClick={begin}>{inlineMarkdown(line.slice(4))}</h3>);
    else if (line.startsWith("## ")) blocks.push(<h2 key={index} className="hyBlock" onClick={begin}>{inlineMarkdown(line.slice(3))}</h2>);
    else if (line.startsWith("# ")) blocks.push(<h1 key={index} className="hyBlock" onClick={begin}>{inlineMarkdown(line.slice(2))}</h1>);
    else if (line.startsWith("> ")) blocks.push(<blockquote key={index} className="hyBlock" onClick={begin}>{inlineMarkdown(line.slice(2))}</blockquote>);
    else blocks.push(<p key={index} className="hyBlock" onClick={begin}>{inlineMarkdown(line)}</p>);
  });
  flushList();
  flushTable();
  if (editHere(lines.length, true)) blocks.push(renderEdit(lines.length, true));
  else blocks.push(<button key="append" type="button" className="hybridAppend" onClick={() => setEdit({ index: lines.length, insert: true })} disabled={disabled}>{!lines.length && placeholder ? placeholder : "+ Add a line"}</button>);

  return <div className="markdownPreview hybridEditor">{blocks}</div>;
}

// Structured table editing for hybrid mode: click a cell to edit it (Enter moves
// down, Tab/Shift+Tab move across, Escape cancels), hover controls insert/delete
// rows and columns, and the ghost bar below can append or open the raw source.
function HybridTable({ lines, disabled, enter, onRewrite, onExit, onEditSource }: { lines: string[]; disabled: boolean; enter: { edge: "top" | "bottom" } | null; onRewrite: (next: string[]) => void; onExit: (edge: "top" | "bottom") => void; onEditSource: () => void }) {
  const [cell, setCell] = useState<{ row: number; col: number } | null>(null); // row -1 = header row
  const { header, aligns, body, cols, padded } = tableModel(lines);

  // Line navigation moved into this table: focus the entering edge's row.
  useLayoutEffect(() => {
    if (!enter) return;
    if (enter.edge === "top") setCell({ row: header ? -1 : 0, col: 0 });
    else setCell({ row: body.length ? body.length - 1 : (header ? -1 : 0), col: 0 });
  }, [enter]);

  const emit = (h: string[] | null, a: string[] | null, b: string[][]) => {
    const width = Math.max(h?.length ?? 0, ...b.map((row) => row.length), 1);
    const norm = (row: string[], fill: string) => Array.from({ length: width }, (_, i) => (row[i] ?? "").trim() || fill);
    const toLine = (cells: string[]) => `| ${cells.map((value) => value.replace(/\|/g, "\\|")).join(" | ")} |`;
    const out: string[] = [];
    if (h) { out.push(toLine(norm(h, ""))); out.push(`| ${norm(a ?? [], "---").map((value) => /^:?-+:?$/.test(value) ? value : "---").join(" | ")} |`); }
    b.forEach((row) => out.push(toLine(norm(row, ""))));
    return out;
  };
  const copies = () => ({ h: header ? [...header] : null, a: aligns ? [...aligns] : null, b: body.map((row) => [...row]) });

  const addRowAt = (at: number) => { const { h, a, b } = copies(); b.splice(at, 0, Array(cols).fill("")); onRewrite(emit(h, a, b)); setCell({ row: at, col: 0 }); };
  const removeRow = (at: number) => { const { h, a, b } = copies(); b.splice(at, 1); setCell(null); onRewrite(!b.length && !h ? [] : emit(h, a, b)); };
  const addColAt = (at: number) => {
    const { h, a, b } = copies();
    h?.splice(at, 0, "");
    a?.splice(at, 0, "---");
    b.forEach((row) => { while (row.length < at) row.push(""); row.splice(at, 0, ""); });
    onRewrite(emit(h, a, b));
    setCell({ row: h ? -1 : 0, col: at });
  };
  const removeCol = (at: number) => {
    if (cols <= 1) { setCell(null); onRewrite([]); return; }
    const { h, a, b } = copies();
    h?.splice(at, 1);
    a?.splice(at, 1);
    b.forEach((row) => row.splice(at, 1));
    setCell(null);
    onRewrite(emit(h, a, b));
  };

  const handleCellDone = (text: string | null, move: "stay" | "up" | "down" | "right" | "left") => {
    if (!cell) return;
    if (text !== null) {
      const { h, a, b } = copies();
      if (cell.row === -1 && h) h[cell.col] = text;
      else if (cell.row >= 0 && b[cell.row]) { while (b[cell.row].length <= cell.col) b[cell.row].push(""); b[cell.row][cell.col] = text; }
      const next = emit(h, a, b);
      if (next.join("\n") !== lines.join("\n")) onRewrite(next);
    }
    if (text === null || move === "stay") { setCell(null); return; }
    const order = header ? [-1, ...body.map((_, i) => i)] : body.map((_, i) => i);
    const pos = order.indexOf(cell.row);
    let row = cell.row;
    let col = cell.col;
    // Arrowing/tabbing off an edge hands focus back to the surrounding lines.
    if (move === "up") { if (pos - 1 < 0) { setCell(null); onExit("top"); return; } row = order[pos - 1]; }
    else if (move === "down") { if (pos + 1 >= order.length) { setCell(null); onExit("bottom"); return; } row = order[pos + 1]; }
    else if (move === "right") { col += 1; if (col >= cols) { if (pos + 1 >= order.length) { setCell(null); onExit("bottom"); return; } row = order[pos + 1]; col = 0; } }
    else if (move === "left") { col -= 1; if (col < 0) { if (pos - 1 < 0) { setCell(null); onExit("top"); return; } row = order[pos - 1]; col = cols - 1; } }
    setCell({ row, col });
  };

  const renderCell = (row: number, col: number, value: string, Tag: "th" | "td") => {
    const editing = cell !== null && cell.row === row && cell.col === col;
    const align = alignOf(aligns?.[col]);
    return (
      <Tag key={col} className={`hyCell ${editing ? "editing" : ""}`} style={align ? { textAlign: align } : undefined} onClick={() => { if (!disabled && !editing) setCell({ row, col }); }}>
        {editing ? <CellEdit initial={value} onDone={handleCellDone} /> : inlineMarkdown(value)}
      </Tag>
    );
  };

  return (
    <div className="tableWrap hyTableWrap">
      <table>
        <thead>
          {!disabled && (
            <tr className="ctlRow">
              {Array.from({ length: cols }, (_, col) => (
                <td key={col} className="ctlCell">
                  <button type="button" className="ctlBtn" title="Insert column after" onClick={() => addColAt(col + 1)}>+</button>
                  <button type="button" className="ctlBtn danger" title="Delete column" onClick={() => removeCol(col)}>×</button>
                </td>
              ))}
              <td className="ctlCell" />
            </tr>
          )}
          {header && <tr>{padded(header).map((value, col) => renderCell(-1, col, value, "th"))}{!disabled && <td className="ctlCell" />}</tr>}
        </thead>
        <tbody>
          {body.map((row, r) => (
            <tr key={r}>
              {padded(row).map((value, col) => renderCell(r, col, value, "td"))}
              {!disabled && (
                <td className="ctlCell">
                  <button type="button" className="ctlBtn" title="Insert row below" onClick={() => addRowAt(r + 1)}>+</button>
                  <button type="button" className="ctlBtn danger" title="Delete row" onClick={() => removeRow(r)}>×</button>
                </td>
              )}
            </tr>
          ))}
        </tbody>
      </table>
      {!disabled && (
        <div className="tableGhostBar">
          <button type="button" onClick={() => addRowAt(body.length)}>+ Row</button>
          <button type="button" onClick={() => addColAt(cols)}>+ Column</button>
          <button type="button" onClick={onEditSource}>Edit as Markdown</button>
        </div>
      )}
    </div>
  );
}

function CellEdit({ initial, onDone }: { initial: string; onDone: (text: string | null, move: "stay" | "up" | "down" | "right" | "left") => void }) {
  const [text, setText] = useState(initial);
  const ref = useRef<HTMLInputElement>(null);
  const done = useRef(false);
  useLayoutEffect(() => { ref.current?.setSelectionRange(initial.length, initial.length); }, []);
  const finish = (value: string | null, move: "stay" | "up" | "down" | "right" | "left") => { if (done.current) return; done.current = true; onDone(value, move); };
  const atStart = () => { const el = ref.current; return Boolean(el && el.selectionStart === 0 && el.selectionEnd === 0); };
  const atEnd = () => { const el = ref.current; return Boolean(el && el.selectionStart === text.length && el.selectionEnd === text.length); };
  return (
    <input
      ref={ref}
      className="tableCellEdit"
      autoFocus
      value={text}
      onChange={(event) => setText(event.target.value)}
      onKeyDown={(event) => {
        if (event.key === "Escape") { event.preventDefault(); finish(null, "stay"); }
        else if (event.key === "Enter") { event.preventDefault(); finish(text, "down"); }
        else if (event.key === "Tab") { event.preventDefault(); finish(text, event.shiftKey ? "left" : "right"); }
        else if (event.key === "ArrowUp") { event.preventDefault(); finish(text, "up"); }
        else if (event.key === "ArrowDown") { event.preventDefault(); finish(text, "down"); }
        else if (event.key === "ArrowLeft" && atStart()) { event.preventDefault(); finish(text, "left"); }
        else if (event.key === "ArrowRight" && atEnd()) { event.preventDefault(); finish(text, "right"); }
      }}
      onBlur={() => finish(text, "stay")}
      spellCheck={false}
    />
  );
}

// Obsidian-style live line editing: a contentEditable that keeps the block's
// rendered formatting (heading scale, bold, code chips) while revealing the raw
// syntax characters in a faint color. textContent IS the raw Markdown line.
const lineVariant = (line: string) => line.startsWith("### ") ? "v-h3" : line.startsWith("## ") ? "v-h2" : line.startsWith("# ") ? "v-h1" : line.startsWith("> ") ? "v-quote" : /^[-*]\s/.test(line) ? "v-list" : "v-p";
const escapeHtml = (value: string) => value.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");

function styledLineHtml(raw: string) {
  const block = /^(#{1,3}\s|>\s|[-*]\s(?:\[[ xX]\]\s)?)/.exec(raw);
  const prefix = block ? block[0] : "";
  const rest = raw.slice(prefix.length).split(/(\*\*[^*]+\*\*|`[^`]+`)/g).map((part) =>
    part.startsWith("**") && part.endsWith("**") ? `<strong><span class="syn">**</span>${escapeHtml(part.slice(2, -2))}<span class="syn">**</span></strong>`
    : part.startsWith("`") && part.endsWith("`") ? `<code><span class="syn">\`</span>${escapeHtml(part.slice(1, -1))}<span class="syn">\`</span></code>`
    : escapeHtml(part)).join("");
  const html = (prefix ? `<span class="syn">${escapeHtml(prefix)}</span>` : "") + rest;
  // An empty contentEditable line has no caret box; a <br> gives it a real line
  // box so the caret shows at the line's font height.
  return html === "" ? "<br>" : html;
}

function caretOffsetIn(el: HTMLElement) {
  const selection = window.getSelection();
  if (!selection || !selection.rangeCount || !el.contains(selection.anchorNode)) return el.textContent?.length ?? 0;
  const range = selection.getRangeAt(0);
  const pre = document.createRange();
  pre.selectNodeContents(el);
  pre.setEnd(range.startContainer, range.startOffset);
  return pre.toString().length;
}

function placeCaret(el: HTMLElement, offset: number) {
  const selection = window.getSelection();
  if (!selection) return;
  const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
  let remaining = offset;
  let last: Node | null = null;
  let node: Node | null;
  while ((node = walker.nextNode())) {
    last = node;
    const length = node.textContent?.length ?? 0;
    if (remaining <= length) { selection.collapse(node, remaining); return; }
    remaining -= length;
  }
  // No matching text node (empty/<br>-only line, or offset past the end): land at
  // the end of the last text node, or at the very start of an empty line.
  if (last) selection.collapse(last, last.textContent?.length ?? 0);
  else selection.collapse(el, 0);
}

function caretClientRect() {
  const selection = window.getSelection();
  if (!selection || !selection.rangeCount) return null;
  const range = selection.getRangeAt(0).cloneRange();
  range.collapse(true);
  const rects = range.getClientRects();
  const rect = rects.length ? rects[0] : range.getBoundingClientRect();
  return rect.width === 0 && rect.height === 0 && rect.top === 0 ? null : rect;
}

function placeCaretAtX(el: HTMLElement, x: number, entry: "above" | "below") {
  const rect = el.getBoundingClientRect();
  const lineHeight = parseFloat(getComputedStyle(el).lineHeight) || 24;
  const half = Math.min(lineHeight, rect.height) / 2;
  const y = entry === "above" ? rect.top + half : rect.bottom - half;
  const range = document.caretRangeFromPoint?.(Math.min(Math.max(x, rect.left + 1), rect.right - 1), y);
  const selection = window.getSelection();
  if (range && el.contains(range.startContainer) && selection) { selection.removeAllRanges(); selection.addRange(range); return; }
  placeCaret(el, entry === "above" ? 0 : (el.textContent ?? "").length);
}

function LineEdit({ initial, compact = false, caret, entry, caretX, onDone, onNav, onMerge, onPasteImage }: { initial: string; compact?: boolean; caret?: number; entry?: NavEntry; caretX?: number; onDone: (text: string | null, via: "enter" | "blur") => void; onNav: (text: string, dir: NavDir, caretX?: number) => void; onMerge: (text: string) => void; onPasteImage: (file: File, text: string, caret: number) => boolean }) {
  const ref = useRef<HTMLDivElement>(null);
  const done = useRef(false);
  // A pre-existing blank line edits at zero net height (the caret sits in the gap
  // the neighbors' margins already provide); it grows only once real text arrives.
  const variantOf = (text: string) => compact && text.trim() === "" ? "v-blank" : lineVariant(text);
  const [variant, setVariant] = useState(() => variantOf(initial));
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    el.innerHTML = styledLineHtml(initial);
    el.focus();
    if (typeof caret === "number") placeCaret(el, Math.min(caret, initial.length));
    else if (entry === "start") placeCaret(el, 0);
    else if ((entry === "above" || entry === "below") && typeof caretX === "number") placeCaretAtX(el, caretX, entry);
    else placeCaret(el, initial.length);
  }, []);
  const raw = () => (ref.current?.textContent ?? "").replace(/\n/g, "");
  const finish = (value: string | null, via: "enter" | "blur") => { if (done.current) return; done.current = true; onDone(value, via); };
  const navigate = (dir: NavDir, x?: number) => { if (done.current) return; done.current = true; onNav(raw(), dir, x); };
  const merge = () => { if (done.current) return; done.current = true; onMerge(raw()); };
  const rehighlight = () => {
    const el = ref.current;
    if (!el) return;
    const text = raw();
    const at = caretOffsetIn(el);
    el.innerHTML = styledLineHtml(text);
    placeCaret(el, Math.min(at, text.length));
    setVariant(variantOf(text));
  };
  return (
    <div
      ref={ref}
      className={`hybridLineEdit ${variant}`}
      contentEditable={true}
      suppressContentEditableWarning
      onInput={(event) => { if (!(event.nativeEvent as InputEvent).isComposing) rehighlight(); }}
      onCompositionEnd={rehighlight}
      onKeyDown={(event) => {
        if (event.nativeEvent.isComposing) return;
        if (event.key === "Escape") { event.preventDefault(); finish(null, "blur"); return; }
        if (event.key === "Enter") { event.preventDefault(); if (!event.shiftKey) finish(raw(), "enter"); return; }
        const el = ref.current;
        if (!el || event.shiftKey || event.metaKey || event.altKey || event.ctrlKey || !window.getSelection()?.isCollapsed) return;
        if (event.key === "ArrowUp" || event.key === "ArrowDown") {
          const rect = caretClientRect();
          const elRect = el.getBoundingClientRect();
          const lineHeight = parseFloat(getComputedStyle(el).lineHeight) || 24;
          const up = event.key === "ArrowUp";
          const atBoundary = !el.textContent || !rect || (up ? rect.top - elRect.top < lineHeight * 0.9 : elRect.bottom - rect.bottom < lineHeight * 0.9);
          if (atBoundary) { event.preventDefault(); navigate(up ? "up" : "down", rect ? rect.left : elRect.left); }
        } else if (event.key === "ArrowLeft" && caretOffsetIn(el) === 0) { event.preventDefault(); navigate("left"); }
        else if (event.key === "ArrowRight" && caretOffsetIn(el) >= raw().length) { event.preventDefault(); navigate("right"); }
        else if (event.key === "Backspace" && caretOffsetIn(el) === 0) { event.preventDefault(); merge(); }
      }}
      onBlur={() => finish(raw(), "blur")}
      onPaste={(event) => {
        const file = Array.from(event.clipboardData.files).find((entry) => entry.type.startsWith("image/"));
        if (file) {
          event.preventDefault();
          const el = ref.current;
          const accepted = el ? onPasteImage(file, raw(), caretOffsetIn(el)) : false;
          if (accepted) done.current = true;
          return;
        }
        event.preventDefault();
        document.execCommand("insertText", false, event.clipboardData.getData("text/plain").replace(/\n+/g, " "));
      }}
      spellCheck
    />
  );
}

function BlockEdit({ initial, onDone, multiline = false }: { initial: string; onDone: (text: string | null, via: "enter" | "blur") => void; multiline?: boolean }) {
  const [text, setText] = useState(initial);
  const ref = useRef<HTMLTextAreaElement>(null);
  const done = useRef(false);
  useLayoutEffect(() => { ref.current?.setSelectionRange(initial.length, initial.length); }, []);
  useLayoutEffect(() => {
    const field = ref.current;
    if (!field) return;
    field.style.height = "auto";
    field.style.height = `${field.scrollHeight}px`;
  }, [text]);
  const finish = (value: string | null, via: "enter" | "blur") => { if (done.current) return; done.current = true; onDone(value, via); };
  return (
    <textarea
      ref={ref}
      className="hybridBlockEdit"
      rows={1}
      autoFocus
      value={text}
      onChange={(event) => setText(event.target.value)}
      onKeyDown={(event) => {
        if (event.key === "Escape") { event.preventDefault(); finish(null, "blur"); }
        else if (event.key === "Enter" && !event.shiftKey && !multiline) { event.preventDefault(); finish(text, "enter"); }
      }}
      onBlur={() => finish(text, "blur")}
      spellCheck
    />
  );
}

function inlineMarkdown(value: string) {
  const parts = value.split(/(\*\*[^*]+\*\*|`[^`]+`)/g);
  return parts.map((part, index) => part.startsWith("**") && part.endsWith("**") ? <strong key={index}>{part.slice(2, -2)}</strong> : part.startsWith("`") && part.endsWith("`") ? <code key={index}>{part.slice(1, -1)}</code> : part);
}

function InspectorSection({ title, count, children }: { title: string; count: number; children: ReactNode }) {
  return <section className="inspectorSection"><div><h3>{title}</h3><span>{count}</span></div>{children}</section>;
}

function KnowledgeRow({ item }: { item: KnowledgeItem }) {
  return <div className="knowledgeRow"><span className={`kindDot kind-${item.kind}`} /><span><strong>{item.title}</strong><small>{titleCase(item.kind)} · {item.provenance.sourceRevision ? `from v${item.provenance.sourceRevision}` : "sourced"}</small></span></div>;
}

function PageHeading({ eyebrow, title, body, children }: { eyebrow: string; title: string; body: string; children?: ReactNode }) {
  return <header className="pageHeading"><div><p className="eyebrow">{eyebrow}</p><h1>{title}</h1><p>{body}</p></div>{children && <div className="pageHeadingActions">{children}</div>}</header>;
}

function EmptyState({ icon, title, body }: { icon: IconName; title: string; body: string }) {
  return <div className="emptyState"><span><Icon name={icon} /></span><h2>{title}</h2><p>{body}</p></div>;
}

const providerOptions: Array<{ value: ModelProviderKind; label: string }> = [
  { value: "openai_chatgpt", label: "ChatGPT subscription — experimental" },
  { value: "claude_code", label: "Claude Code subscription" },
  { value: "openai_compatible", label: "OpenAI-compatible" },
  { value: "ollama", label: "Ollama" },
  { value: "lm_studio", label: "LM Studio" },
  { value: "anthropic", label: "Anthropic" }
];

const claudeEffortOptions: Array<{ value: ClaudeEffort; label: string }> = [
  { value: "low", label: "Low" },
  { value: "medium", label: "Medium" },
  { value: "high", label: "High" },
  { value: "xhigh", label: "Extra high" },
  { value: "max", label: "Maximum" }
];

function providerInitial(kind: ModelProviderKind) {
  if (kind === "openai_chatgpt") return "CG";
  if (kind === "claude_code") return "CC";
  if (kind === "openai_compatible") return "↔";
  if (kind === "lm_studio") return "LM";
  return kind.slice(0, 2).toUpperCase();
}

function firstCaptureLine(value: string) {
  return value.split(/\r?\n/).map((line) => line.trim()).find(Boolean)?.replace(/^[-*#>\s]+/, "").slice(0, 180) || "Untitled";
}

function captureTitle(value: string) {
  const title = firstCaptureLine(value).replace(/[.!?:;,]+$/, "").trim();
  return truncate(title || "Untitled note", 80);
}

function humanRelation(value: string) { return value.replaceAll("_", " "); }
function titleCase(value: string) { return value.replaceAll("_", " ").replace(/\b\w/g, (letter) => letter.toUpperCase()); }
function truncate(value: string, length: number) { return value.length > length ? `${value.slice(0, length - 1)}…` : value; }
function formatDate(value: string) { return new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", year: "numeric", hour: "numeric", minute: "2-digit" }).format(new Date(value)); }
function formatShortDate(value: string) { return new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric" }).format(new Date(value)); }
function relativeTime(value: string) {
  const days = Math.floor((Date.now() - new Date(value).getTime()) / 86_400_000);
  if (days <= 0) return "Today";
  if (days === 1) return "Yesterday";
  if (days < 7) return `${days}d ago`;
  return formatShortDate(value);
}
function errorMessage(error: unknown) { return error instanceof Error ? error.message : String(error || "Something went wrong."); }
