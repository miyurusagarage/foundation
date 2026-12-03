import { Fragment, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type Dispatch, type KeyboardEvent as ReactKeyboardEvent, type PointerEvent as ReactPointerEvent, type ReactNode, type SetStateAction } from "react";
import { createPortal, flushSync } from "react-dom";
import { Icon } from "./Icons";
import { NOW_LIMIT, NowCanvas, type NowController } from "./NowCanvas";
import type { InboxItem, TaskImpact, KnowledgeItem, NoteDetail, NoteSummary } from "./types";

export type InboxRouteKind = "task" | "note" | "journal" | "archive" | "restore";

type Notify = (message: string, tone?: "success" | "error" | "info") => void;

export function localDateKey(date = new Date()) {
  const year = date.getFullYear();
  const month = String(date.getMonth() + 1).padStart(2, "0");
  const day = String(date.getDate()).padStart(2, "0");
  return `${year}-${month}-${day}`;
}

function parseLocalDate(value: string) {
  const [year, month, day] = value.slice(0, 10).split("-").map(Number);
  return new Date(year, (month || 1) - 1, day || 1);
}

function dueDateKey(value?: string) {
  return value?.slice(0, 10) ?? "";
}

function fullDate(value: string) {
  return new Intl.DateTimeFormat(undefined, {
    weekday: "long",
    month: "long",
    day: "numeric",
    year: "numeric"
  }).format(parseLocalDate(value));
}

function shortDate(value: string) {
  return new Intl.DateTimeFormat(undefined, {
    month: "short",
    day: "numeric"
  }).format(parseLocalDate(value));
}

function timeAgo(value: string) {
  const elapsed = Date.now() - new Date(value).getTime();
  const minutes = Math.max(0, Math.round(elapsed / 60_000));
  if (minutes < 1) return "now";
  if (minutes < 60) return `${minutes}m`;
  const hours = Math.round(minutes / 60);
  if (hours < 24) return `${hours}h`;
  const days = Math.round(hours / 24);
  if (days < 7) return `${days}d`;
  return shortDate(localDateKey(new Date(value)));
}

function localTimestampDateKey(value?: string) {
  if (!value) return "";
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? "" : localDateKey(date);
}

function firstLine(value: string) {
  return value.split(/\r?\n/).map((line) => line.trim()).find(Boolean) ?? "";
}

function taskDueTone(task: KnowledgeItem, today: string) {
  const dueAt = dueDateKey(task.dueAt);
  if (!dueAt) return "anytime";
  if (dueAt < today) return "overdue";
  if (dueAt === today) return "today";
  return "upcoming";
}

function compareTaskPriority(left: KnowledgeItem, right: KnowledgeItem) {
  const priority = (left.taskSortOrder ?? Number.MAX_SAFE_INTEGER) - (right.taskSortOrder ?? Number.MAX_SAFE_INTEGER);
  if (priority) return priority;
  const updated = right.updatedAt.localeCompare(left.updatedAt);
  return updated || right.id.localeCompare(left.id);
}

function taskCategoryTone(value: string) {
  return [...value].reduce((total, character) => total + character.charCodeAt(0), 0) % 5;
}

function nowCanvasBounds() {
  return document.querySelector<HTMLElement>(".nowCanvas")?.getBoundingClientRect();
}

function sameTaskOrder(left: string[], right: string[]) {
  return left.length === right.length && left.every((taskId, index) => taskId === right[index]);
}

// `tasks` are the sortable rows; `completedTasks` stay visible below them but never join a reorder.
type LifeTaskGroup = { key: string; label: string; tasks: KnowledgeItem[]; completedTasks: KnowledgeItem[] };

const SHOW_COMPLETED_TASKS_STORAGE_KEY = "docket.tasks.showCompleted";
const COLLAPSED_TASK_GROUPS_STORAGE_KEY = "docket.tasks.collapsedGroups";
// Earlier shows this many tasks before its list scrolls.
const EARLIER_VISIBLE_TASKS = 5;

function readCollapsedTaskGroups(): string[] {
  try {
    const value = JSON.parse(localStorage.getItem(COLLAPSED_TASK_GROUPS_STORAGE_KEY) ?? "[]");
    return Array.isArray(value) ? value.filter((key): key is string => typeof key === "string") : [];
  } catch {
    return [];
  }
}

function earlierSeparatorLabel(dateKey: string, today: string) {
  if (!dateKey) return "No date";
  if (dateKey === addDaysKey(-1)) return "Yesterday";
  const date = parseLocalDate(dateKey);
  const sameYear = date.getFullYear() === parseLocalDate(today).getFullYear();
  return new Intl.DateTimeFormat(undefined, { weekday: "short", month: "short", day: "numeric", ...(sameYear ? {} : { year: "numeric" }) }).format(date);
}

const TASK_DESCRIPTION_MAX_LENGTH = 200;

function readShowCompletedTasks() {
  try {
    return localStorage.getItem(SHOW_COMPLETED_TASKS_STORAGE_KEY) !== "false";
  } catch {
    return true;
  }
}

function addDaysKey(days: number) {
  const date = new Date();
  date.setDate(date.getDate() + days);
  return localDateKey(date);
}

function dueLabel(dueAt: string, today: string) {
  const key = dueDateKey(dueAt);
  if (key === today) return "Today";
  if (key === addDaysKey(1)) return "Tomorrow";
  if (key === addDaysKey(-1)) return "Yesterday";
  return shortDate(key);
}

function capturedAgo(value: string) {
  const elapsed = timeAgo(value);
  return elapsed === "now" ? "Just now" : /^\d+[mhd]$/.test(elapsed) ? `${elapsed} ago` : elapsed;
}

const CALENDAR_WIDTH = 272;
const CALENDAR_WEEKDAYS = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];

function shiftDateKey(key: string, days: number) {
  const date = parseLocalDate(key);
  date.setDate(date.getDate() + days);
  return localDateKey(date);
}

function monthStartKey(key: string, offset = 0) {
  const date = parseLocalDate(key);
  return localDateKey(new Date(date.getFullYear(), date.getMonth() + offset, 1));
}

function AnchoredPopover({ anchor, width, label, className, onClose, onKeyDown, children }: {
  anchor: HTMLElement;
  width: number;
  label: string;
  className: string;
  onClose: () => void;
  onKeyDown?: (event: ReactKeyboardEvent<HTMLDivElement>) => void;
  children: ReactNode;
}) {
  const [position, setPosition] = useState<{ left: number; top: number } | null>(null);
  const popoverRef = useRef<HTMLDivElement>(null);

  useLayoutEffect(() => {
    function place() {
      const rect = anchor.getBoundingClientRect();
      const height = popoverRef.current?.offsetHeight ?? 320;
      const above = rect.bottom + 6 + height > window.innerHeight - 8 && rect.top - 6 - height > 8;
      setPosition({
        left: Math.max(8, Math.min(rect.left, window.innerWidth - width - 8)),
        top: above ? rect.top - 6 - height : rect.bottom + 6
      });
    }
    place();
    const observer = new ResizeObserver(place);
    if (popoverRef.current) observer.observe(popoverRef.current);
    window.addEventListener("resize", place);
    window.addEventListener("scroll", place, true);
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", place);
      window.removeEventListener("scroll", place, true);
    };
  }, [anchor, width]);

  useEffect(() => {
    function dismiss(event: PointerEvent) {
      const target = event.target as Node;
      if (!popoverRef.current?.contains(target) && !anchor.contains(target)) onClose();
    }
    document.addEventListener("pointerdown", dismiss, true);
    return () => document.removeEventListener("pointerdown", dismiss, true);
  }, [anchor, onClose]);

  return createPortal(
    <div
      ref={popoverRef}
      className={`taskPopover ${className}`}
      role="dialog"
      aria-label={label}
      style={{ left: position?.left ?? -9999, top: position?.top ?? -9999, width }}
      onKeyDown={(event) => {
        if (event.key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          onClose();
          return;
        }
        onKeyDown?.(event);
      }}
    >
      {children}
    </div>,
    document.body
  );
}

function DeadlineCalendar({ anchor, value, onSelect, onClose }: {
  anchor: HTMLElement;
  value: string;
  onSelect: (value: string) => void;
  onClose: () => void;
}) {
  const today = localDateKey();
  const [month, setMonth] = useState(() => monthStartKey(value || today));
  const [focused, setFocused] = useState(value || today);
  const gridRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    gridRef.current?.querySelector<HTMLButtonElement>(`[data-date="${focused}"]`)?.focus();
  }, [focused, month]);

  const first = parseLocalDate(month);
  const leadingBlanks = (first.getDay() + 6) % 7;
  const daysInMonth = new Date(first.getFullYear(), first.getMonth() + 1, 0).getDate();
  const days = Array.from({ length: daysInMonth }, (_, index) => localDateKey(new Date(first.getFullYear(), first.getMonth(), index + 1)));
  const monthLabel = new Intl.DateTimeFormat(undefined, { month: "long", year: "numeric" }).format(first);

  function moveFocus(next: string) {
    setFocused(next);
    if (monthStartKey(next) !== month) setMonth(monthStartKey(next));
  }

  function changeMonth(offset: number) {
    const nextMonth = monthStartKey(month, offset);
    setMonth(nextMonth);
    const day = Math.min(parseLocalDate(focused).getDate(), new Date(parseLocalDate(nextMonth).getFullYear(), parseLocalDate(nextMonth).getMonth() + 1, 0).getDate());
    setFocused(shiftDateKey(nextMonth, day - 1));
  }

  function handleKey(event: ReactKeyboardEvent<HTMLDivElement>) {
    const steps: Record<string, number> = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -7, ArrowDown: 7 };
    if (event.key in steps) {
      event.preventDefault();
      moveFocus(shiftDateKey(focused, steps[event.key]));
    } else if (event.key === "PageUp" || event.key === "PageDown") {
      event.preventDefault();
      changeMonth(event.key === "PageUp" ? -1 : 1);
    }
  }

  return (
    <AnchoredPopover anchor={anchor} width={CALENDAR_WIDTH} label="Choose a deadline" className="deadlineCalendar" onClose={onClose} onKeyDown={handleKey}>
      <header>
        <strong>{monthLabel}</strong>
        <button type="button" aria-label="Previous month" onClick={() => changeMonth(-1)}><Icon name="chevron" /></button>
        <button type="button" aria-label="Next month" onClick={() => changeMonth(1)}><Icon name="chevron" /></button>
      </header>
      <div className="deadlineCalendarGrid" ref={gridRef} role="grid" aria-label={monthLabel}>
        {CALENDAR_WEEKDAYS.map((day) => <span key={day} className="deadlineCalendarWeekday" aria-hidden="true">{day}</span>)}
        {Array.from({ length: leadingBlanks }, (_, index) => <span key={`blank-${index}`} aria-hidden="true" />)}
        {days.map((day) => (
          <button
            key={day}
            type="button"
            data-date={day}
            className={`${day === today ? "today" : ""} ${day === value ? "selected" : ""} ${day < today ? "past" : ""}`}
            tabIndex={day === focused ? 0 : -1}
            aria-pressed={day === value}
            aria-label={fullDate(day)}
            onClick={() => onSelect(day)}
          >
            {parseLocalDate(day).getDate()}
          </button>
        ))}
      </div>
    </AnchoredPopover>
  );
}

function DeadlinePicker({ value, onChange, disabled }: { value: string; onChange: (value: string) => void; disabled?: boolean }) {
  const [open, setOpen] = useState(false);
  const pickRef = useRef<HTMLButtonElement>(null);
  const today = localDateKey();
  const tomorrow = addDaysKey(1);
  const custom = Boolean(value) && value !== today && value !== tomorrow;
  const customLabel = custom
    ? new Intl.DateTimeFormat(undefined, { weekday: "short", month: "short", day: "numeric", ...(parseLocalDate(value).getFullYear() !== parseLocalDate(today).getFullYear() ? { year: "numeric" } : {}) }).format(parseLocalDate(value))
    : "Pick date";

  function choose(next: string) {
    setOpen(false);
    onChange(value === next ? "" : next);
  }

  function closeCalendar() {
    setOpen(false);
    pickRef.current?.focus();
  }

  return (
    <div className="deadlinePicker" role="group" aria-label="Deadline">
      <button type="button" aria-pressed={value === today} disabled={disabled} onClick={() => choose(today)}>Today</button>
      <button type="button" aria-pressed={value === tomorrow} disabled={disabled} onClick={() => choose(tomorrow)}>Tomorrow</button>
      <button ref={pickRef} type="button" aria-pressed={custom} aria-haspopup="dialog" aria-expanded={open} disabled={disabled} onClick={() => setOpen((current) => !current)}><Icon name="clock" />{customLabel}</button>
      {value && <button className="deadlineClear" type="button" aria-label="Clear deadline" title="Clear deadline" disabled={disabled} onClick={() => choose("")}><Icon name="x" /></button>}
      {open && pickRef.current && (
        <DeadlineCalendar
          anchor={pickRef.current}
          value={value}
          onSelect={(day) => { onChange(day); closeCalendar(); }}
          onClose={closeCalendar}
        />
      )}
    </div>
  );
}
const IMPACT_OPTIONS: Array<{ value: TaskImpact | ""; label: string; hint: string }> = [
  { value: "", label: "Low", hint: "No ring" },
  { value: "medium", label: "Medium", hint: "Yellow ring" },
  { value: "high", label: "High", hint: "Red ring" }
];

// Impact shows as a ring around the task's checkbox: none for low, yellow for medium, red for high.
function ImpactPicker({ value, onChange, disabled }: { value: TaskImpact | ""; onChange: (value: TaskImpact | "") => void; disabled?: boolean }) {
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(0);
  const buttonRef = useRef<HTMLButtonElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const selected = IMPACT_OPTIONS.find((option) => option.value === value) ?? IMPACT_OPTIONS[0];

  useEffect(() => {
    if (!open) return;
    setActive(Math.max(0, IMPACT_OPTIONS.findIndex((option) => option.value === value)));
    listRef.current?.focus();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  function close() {
    setOpen(false);
    buttonRef.current?.focus();
  }

  function select(next: TaskImpact | "") {
    onChange(next);
    close();
  }

  return (
    <div className="categoryPicker">
      <button ref={buttonRef} type="button" className="categoryPickerButton" aria-pressed={Boolean(value)} aria-haspopup="dialog" aria-expanded={open} aria-label={`Impact: ${selected.label}`} disabled={disabled} onClick={() => (open ? close() : setOpen(true))}>
        <span className={`impactRing ${value ? `impact-${value}` : ""}`} aria-hidden="true" />
        <span>{value ? `${selected.label} impact` : "Impact"}</span>
        <svg className="categoryPickerChevron" width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d="m6 9 6 6 6-6" /></svg>
      </button>
      {open && buttonRef.current && (
        <AnchoredPopover
          anchor={buttonRef.current}
          width={200}
          label="Choose impact"
          className="categoryMenu"
          onClose={close}
          onKeyDown={(event) => {
            if (event.key === "ArrowDown" || event.key === "ArrowUp") {
              event.preventDefault();
              setActive((current) => (current + (event.key === "ArrowDown" ? 1 : -1) + IMPACT_OPTIONS.length) % IMPACT_OPTIONS.length);
            } else if (event.key === "Enter") {
              event.preventDefault();
              select(IMPACT_OPTIONS[active].value);
            }
          }}
        >
          <div className="categoryMenuOptions" ref={listRef} role="listbox" aria-label="Impact" tabIndex={-1}>
            {IMPACT_OPTIONS.map((option, index) => (
              <button
                key={option.label}
                type="button"
                role="option"
                aria-selected={index === active}
                className={index === active ? "active" : ""}
                onPointerMove={() => setActive(index)}
                onClick={() => select(option.value)}
              >
                <span className={`impactRing ${option.value ? `impact-${option.value}` : ""}`} aria-hidden="true" />
                <span>{option.label}</span>
                <small>{option.hint}</small>
                {option.value === value && <Icon name="check" />}
              </button>
            ))}
          </div>
        </AnchoredPopover>
      )}
    </div>
  );
}

function GroupChevron() {
  return <svg className="taskGroupChevron" width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.4" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d="m6 9 6 6 6-6" /></svg>;
}

const CATEGORY_MAX_LENGTH = 40;

const sameCategory = (left: string, right: string) => left.localeCompare(right, undefined, { sensitivity: "base" }) === 0;

// "assign" picks or creates a task's category; "filter" narrows the list, where "" means all categories.
function CategoryPicker({ value, options, onChange, disabled, mode = "assign" }: {
  value: string;
  options: string[];
  onChange: (value: string) => void;
  disabled?: boolean;
  mode?: "assign" | "filter";
}) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const buttonRef = useRef<HTMLButtonElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const filtering = mode === "filter";
  const showSearch = !filtering || options.length > 6;
  const trimmed = query.trim();
  // A category typed moments ago may not be saved on any task yet; keep it listed so it shows as selected.
  const known = value && !options.some((option) => sameCategory(option, value)) ? [value, ...options] : options;
  const matches = known.filter((option) => option.toLocaleLowerCase().includes(trimmed.toLocaleLowerCase()));
  const exact = known.some((option) => sameCategory(option, trimmed));
  const choices: Array<{ key: string; value: string; label: string; kind: "option" | "create" | "none" | "all" }> = [
    ...(filtering && !trimmed ? [{ key: "all", value: "", label: "All categories", kind: "all" as const }] : []),
    ...matches.map((option) => ({ key: `option:${option}`, value: option, label: option, kind: "option" as const })),
    ...(!filtering && trimmed && !exact ? [{ key: "create", value: trimmed, label: `Create “${trimmed}”`, kind: "create" as const }] : []),
    ...(!filtering && value && !trimmed ? [{ key: "none", value: "", label: "No category", kind: "none" as const }] : [])
  ];

  useEffect(() => {
    if (!open) return;
    const selected = trimmed ? -1 : choices.findIndex((choice) => (choice.kind === "option" || choice.kind === "all") && (choice.kind === "all" ? !value : sameCategory(choice.value, value)));
    setActive(selected >= 0 ? selected : 0);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [query, open]);

  useEffect(() => {
    if (open && !showSearch) listRef.current?.focus();
  }, [open, showSearch]);

  useEffect(() => {
    listRef.current?.querySelector<HTMLElement>(`[data-index="${active}"]`)?.scrollIntoView({ block: "nearest" });
  }, [active]);

  function close() {
    setOpen(false);
    buttonRef.current?.focus();
  }

  function select(next: string) {
    onChange(next);
    close();
  }

  return (
    <div className="categoryPicker">
      <button ref={buttonRef} type="button" className="categoryPickerButton" aria-pressed={Boolean(value)} aria-haspopup="dialog" aria-expanded={open} disabled={disabled} onClick={() => { if (open) close(); else { setQuery(""); setOpen(true); } }}>
        {value ? <span className={`categoryDot tone${taskCategoryTone(value)}`} aria-hidden="true" /> : <Icon name="folder" />}
        <span>{value || (filtering ? "All categories" : "Category")}</span>
        <svg className="categoryPickerChevron" width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d="m6 9 6 6 6-6" /></svg>
      </button>
      {open && buttonRef.current && (
        <AnchoredPopover
          anchor={buttonRef.current}
          width={240}
          label={filtering ? "Filter by category" : "Choose a category"}
          className="categoryMenu"
          onClose={close}
          onKeyDown={(event) => {
            if (event.key === "ArrowDown" || event.key === "ArrowUp") {
              event.preventDefault();
              if (!choices.length) return;
              setActive((current) => (current + (event.key === "ArrowDown" ? 1 : -1) + choices.length) % choices.length);
            } else if (event.key === "Enter") {
              event.preventDefault();
              const choice = choices[active];
              if (choice) select(choice.value);
            }
          }}
        >
          {showSearch && (
            <input
              value={query}
              autoFocus
              maxLength={CATEGORY_MAX_LENGTH}
              placeholder={filtering ? "Find a category" : options.length ? "Find or create a category" : "Name a category"}
              aria-label={filtering ? "Find a category" : "Find or create a category"}
              aria-controls="category-menu-options"
              onChange={(event) => setQuery(event.target.value)}
            />
          )}
          <div className="categoryMenuOptions" id="category-menu-options" ref={listRef} role="listbox" aria-label="Categories" tabIndex={-1}>
            {choices.map((choice, index) => (
              <button
                key={choice.key}
                type="button"
                role="option"
                data-index={index}
                aria-selected={index === active}
                className={`${index === active ? "active" : ""} ${choice.kind}`}
                onPointerMove={() => setActive(index)}
                onClick={() => select(choice.value)}
              >
                {choice.kind === "option" && <span className={`categoryDot tone${taskCategoryTone(choice.value)}`} aria-hidden="true" />}
                {choice.kind === "create" && <Icon name="plus" />}
                {choice.kind === "none" && <Icon name="x" />}
                {choice.kind === "all" && <Icon name="folder" />}
                <span>{choice.label}</span>
                {((choice.kind === "option" && sameCategory(choice.value, value)) || (choice.kind === "all" && !value)) && <Icon name="check" />}
              </button>
            ))}
            {!choices.length && <p>{filtering ? "No matching categories." : "Type a name to create a category."}</p>}
          </div>
        </AnchoredPopover>
      )}
    </div>
  );
}

type TaskDropTarget = { id: string; edge: "before" | "after" };
type TaskDragGhost = { task: KnowledgeItem; left: number; top: number; width: number; height: number; grabX: number; grabY: number };
type TaskPointerSession = {
  pointerId: number;
  task: KnowledgeItem;
  groupKey: string;
  groupLabel: string;
  originalIds: string[];
  nextIds: string[];
  sourceIndex: number;
  startX: number;
  startY: number;
  currentX: number;
  currentY: number;
  originRect: DOMRect;
  rowRects: Map<string, { top: number; height: number }>;
  groupElement: HTMLElement;
  scrollElement: HTMLElement | null;
  initialScrollTop: number;
  active: boolean;
  finishing: boolean;
  target: TaskDropTarget | null;
  // Cross-group dragging: open task ids per group at pickup, the group under the pointer, and its new order.
  groupTaskIds: Record<string, string[]>;
  dropGroupKey: string;
  targetIds: string[];
  // Over the Now canvas, a drop places the task there instead of reordering it.
  overNow: boolean;
};

// Wells a task can be dragged into from another group, and the due date each implies.
const DATE_DROP_GROUPS = [
  { key: "today", label: "Today", hint: "Drop here to make it due today" },
  { key: "upcoming", label: "Upcoming", hint: "Drop here to make it due tomorrow" },
  { key: "anytime", label: "Anytime", hint: "Drop here to clear its date" }
];
// Display order: open work first, finished past-due work (Earlier) last.
const GROUP_ORDER: Record<string, number> = { overdue: 0, today: 1, upcoming: 2, anytime: 3, earlier: 4 };

const taskDragInteractiveSelector = "button, input, textarea, select, a, [contenteditable='true'], [data-no-task-drag]";

export type JournalEditorProps = { body: string; onChange: (next: string) => void; placeholder: string; focusRequest: number };

export function JournalView({ notes, activeNote, draft, setDraft, dirty, working, conflict, openEntry, startToday, save, renderEditor }: {
  notes: NoteSummary[];
  activeNote: NoteDetail | null;
  draft: { title: string; body: string };
  setDraft: Dispatch<SetStateAction<{ title: string; body: string }>>;
  dirty: boolean;
  working: string;
  conflict: boolean;
  openEntry: (id: string) => Promise<void>;
  startToday: () => Promise<void>;
  save: (silent?: boolean) => Promise<{ note: NoteDetail; complete: boolean } | null>;
  // Live-preview Markdown editor supplied by the host; falls back to a plain textarea.
  renderEditor?: (props: JournalEditorProps) => ReactNode;
}) {
  // Bumped to put the caret on a new line at the end: on open, and after a prompt is added.
  const [focusRequest, setFocusRequest] = useState(() => Date.now());
  const journals = notes.filter((note) => note.noteKind === "journal").sort((left, right) => (right.entryDate ?? "").localeCompare(left.entryDate ?? ""));
  const entry = activeNote?.noteKind === "journal" ? activeNote : null;
  const today = localDateKey();
  const saveRef = useRef(save);
  const failedDraftRef = useRef("");
  const [autosaveFailed, setAutosaveFailed] = useState(false);
  saveRef.current = save;
  const draftKey = `${entry?.id ?? ""}\u0000${draft.title}\u0000${draft.body}`;
  const draftKeyRef = useRef(draftKey);
  draftKeyRef.current = draftKey;

  useEffect(() => {
    failedDraftRef.current = "";
    setAutosaveFailed(false);
  }, [entry?.id]);

  useEffect(() => {
    if (!entry || !dirty || working || conflict || autosaveFailed || failedDraftRef.current) return;
    const timer = window.setTimeout(() => {
      void saveRef.current(true).then((saved) => {
        if (!saved) {
          failedDraftRef.current = draftKeyRef.current;
          setAutosaveFailed(true);
        } else if (saved.complete) {
          failedDraftRef.current = "";
          setAutosaveFailed(false);
        }
      });
    }, 900);
    return () => window.clearTimeout(timer);
  }, [autosaveFailed, conflict, dirty, draftKey, entry?.id, working]);

  async function retrySave() {
    const attemptedDraft = draftKeyRef.current;
    failedDraftRef.current = "";
    setAutosaveFailed(false);
    const saved = await saveRef.current(false);
    if (!saved) {
      failedDraftRef.current = draftKeyRef.current || attemptedDraft;
      setAutosaveFailed(true);
    }
  }

  function addPrompt(prompt: string) {
    setDraft((current) => ({
      ...current,
      body: renderEditor
        ? `${current.body.trimEnd()}${current.body.trim() ? "\n\n" : ""}## ${prompt}`
        : `${current.body.trimEnd()}${current.body.trim() ? "\n\n" : ""}## ${prompt}\n\n`
    }));
    setFocusRequest(Date.now());
  }

  return (
    <div className="journalWorkspace">
      <aside className="journalRail">
        <header><span>Journal</span><button type="button" onClick={() => void startToday()}>Today</button></header>
        <div className="journalDateList">
          {journals.map((note) => (
            <button key={note.id} type="button" className={entry?.id === note.id ? "active" : ""} onClick={() => void openEntry(note.id)}>
              <strong>{note.entryDate ? new Intl.DateTimeFormat(undefined, { weekday: "short" }).format(parseLocalDate(note.entryDate)) : "Entry"}</strong>
              <span>{note.entryDate ? shortDate(note.entryDate) : note.title}</span>
              <small>{note.excerpt || "Empty entry"}</small>
            </button>
          ))}
          {!journals.length && <p>Your daily entries will collect here.</p>}
        </div>
      </aside>
      <section className="journalEditor">
        {entry ? (
          <>
            <header>
              <div><p>{entry.entryDate === today ? "Today" : "Journal entry"}</p><h1>{fullDate(entry.entryDate || today)}</h1></div>
              {conflict ? (
                <span className="journalSaveState failed" role="status" aria-live="assertive">Choose a version</span>
              ) : autosaveFailed ? (
                <button className="journalSaveState failed" type="button" onClick={() => void retrySave()}>Not saved · Retry</button>
              ) : (
                <span className={`journalSaveState ${dirty || working ? "saving" : ""}`} role="status" aria-live="polite">{working ? "Saving…" : dirty ? "Waiting to save…" : "Saved"}</span>
              )}
            </header>
            <div className="journalPromptChips" aria-label="Journal prompts">
              <button type="button" onClick={() => addPrompt("What happened?")}>What happened?</button>
              <button type="button" onClick={() => addPrompt("What mattered?")}>What mattered?</button>
              <button type="button" onClick={() => addPrompt("What do I want to carry forward?")}>Carry forward</button>
            </div>
            {renderEditor ? (
              <div className="journalHybrid" aria-label="Journal entry">
                {renderEditor({
                  body: draft.body,
                  onChange: (body) => setDraft((current) => ({ ...current, body })),
                  placeholder: "Write without organizing. This is your space.",
                  focusRequest
                })}
              </div>
            ) : (
              <textarea
                autoFocus
                value={draft.body}
                placeholder="Write without organizing. This is your space."
                aria-label="Journal entry"
                onChange={(event) => setDraft((current) => ({ ...current, body: event.target.value }))}
              />
            )}
            <footer><span>{draft.body.trim() ? draft.body.trim().split(/\s+/).length : 0} words</span><span>Markdown · saved locally</span></footer>
          </>
        ) : (
          <div className="journalStartState">
            <span><Icon name="note" /></span>
            <p>{fullDate(today)}</p>
            <h1>Give the day somewhere to land.</h1>
            <p>Capture what happened, what you noticed, or what you do not want to lose.</p>
            <button className="primaryButton" type="button" onClick={() => void startToday()}>Start today’s entry <Icon name="arrow" /></button>
          </div>
        )}
      </section>
    </div>
  );
}

export function LifeTasksView({ items, inboxItems, routeInbox, createTask, updateTask, reorderTasks, toggleTask, dismissTask, focus, clearFocus, now, notify }: {
  items: KnowledgeItem[];
  inboxItems: InboxItem[];
  routeInbox: (item: InboxItem, kind: InboxRouteKind) => Promise<void>;
  createTask: (title: string, body?: string, dueAt?: string, category?: string, impact?: TaskImpact) => Promise<void>;
  updateTask: (task: KnowledgeItem, input: { title: string; body: string; dueAt?: string; category?: string; impact?: TaskImpact; status: KnowledgeItem["status"] }, quiet?: boolean) => Promise<void>;
  reorderTasks: (taskIds: string[]) => Promise<void>;
  toggleTask: (task: KnowledgeItem) => Promise<void>;
  dismissTask: (task: KnowledgeItem) => Promise<void>;
  focus: { id: string; request: number } | null;
  clearFocus: () => void;
  now: NowController;
  notify: Notify;
}) {
  const [categoryFilter, setCategoryFilter] = useState("all");
  const [showCompleted, setShowCompleted] = useState(readShowCompletedTasks);
  const [collapsedGroups, setCollapsedGroups] = useState(readCollapsedTaskGroups);
  const earlierRowsRef = useRef<HTMLDivElement>(null);
  const [title, setTitle] = useState("");
  const [description, setDescription] = useState("");
  const [dueAt, setDueAt] = useState("");
  const [category, setCategory] = useState("");
  const [impact, setImpact] = useState<TaskImpact | "">("");
  const [busy, setBusy] = useState(false);
  const [pendingTaskId, setPendingTaskId] = useState("");
  const [inboxBusyId, setInboxBusyId] = useState("");
  const [confirmingDeleteId, setConfirmingDeleteId] = useState("");
  const [autosaveState, setAutosaveState] = useState<"idle" | "saving" | "saved">("idle");
  const savePromiseRef = useRef<Promise<void> | null>(null);
  const [editingId, setEditingId] = useState("");
  const [edit, setEdit] = useState<{ title: string; body: string; dueAt: string; category: string; impact: TaskImpact | "" }>({ title: "", body: "", dueAt: "", category: "", impact: "" });
  const [draggedTask, setDraggedTask] = useState<{ id: string; groupKey: string } | null>(null);
  const [dropTarget, setDropTarget] = useState<TaskDropTarget | null>(null);
  const [dropGroupKey, setDropGroupKey] = useState("");
  const [dragGhost, setDragGhost] = useState<TaskDragGhost | null>(null);
  const [nowDropActive, setNowDropActive] = useState(false);
  const [settlingTaskId, setSettlingTaskId] = useState("");
  const [pendingPriorityGroup, setPendingPriorityGroup] = useState("");
  const [priorityPreview, setPriorityPreview] = useState<Record<string, number>>({});
  const [keyboardReorder, setKeyboardReorder] = useState<{ taskId: string; groupKey: string; originalIds: string[]; currentIds: string[] } | null>(null);
  const [reorderAnnouncement, setReorderAnnouncement] = useState("");
  const titleInputRef = useRef<HTMLInputElement>(null);
  const dragGhostRef = useRef<HTMLDivElement>(null);
  const pointerSessionRef = useRef<TaskPointerSession | null>(null);
  const dragFrameRef = useRef<number | null>(null);
  const settleTimerRef = useRef<number | null>(null);
  // A drag ends with a click on the row; this keeps that click from also opening the editor.
  const suppressRowClickRef = useRef(false);
  const today = localDateKey();
  const taskItems = items.filter((item) => item.kind === "task");
  const allTasks = taskItems.filter((task) => task.status !== "dismissed");
  const taskCategories = useMemo(() => {
    const categories = new Map<string, string>();
    taskItems.forEach((task) => {
      const value = task.category?.trim();
      if (value && !categories.has(value.toLocaleLowerCase())) categories.set(value.toLocaleLowerCase(), value);
    });
    return [...categories.values()].sort((left, right) => left.localeCompare(right, undefined, { sensitivity: "base" }));
  }, [taskItems]);
  const categorySuggestions = useMemo(() => {
    const suggestions = new Map<string, string>();
    ["Work", "Personal", ...taskCategories].forEach((value) => {
      if (!suggestions.has(value.toLocaleLowerCase())) suggestions.set(value.toLocaleLowerCase(), value);
    });
    return [...suggestions.values()];
  }, [taskCategories]);
  const openCount = allTasks.filter((task) => task.status === "open").length;
  const doneTodayCount = allTasks.filter((task) => task.status === "done" && localTimestampDateKey(task.completedAt) === today).length;
  const todayHeading = new Intl.DateTimeFormat(undefined, { weekday: "long", month: "long", day: "numeric" }).format(parseLocalDate(today));
  const summary = [todayHeading, openCount ? `${openCount} to do` : "All caught up", doneTodayCount ? `${doneTodayCount} done today` : ""].filter(Boolean).join(" · ");
  const openInboxItems = inboxItems.filter((item) => item.status === "open");
  const nowColors = new Map(now.state.items.map((item) => [item.taskId, item.color]));
  const statusVisible = taskItems.filter((task) => task.status === "open" || (showCompleted && task.status === "done"));
  const visible = statusVisible.filter((task) => categoryFilter === "all" || task.category?.localeCompare(categoryFilter, undefined, { sensitivity: "base" }) === 0);
  const groups = useMemo(() => {
    const result: LifeTaskGroup[] = [];
    const byCompletion = (left: KnowledgeItem, right: KnowledgeItem) => (right.completedAt ?? right.updatedAt).localeCompare(left.completedAt ?? left.updatedAt);
    const definitions = [
      { key: "overdue", label: "Overdue", match: (task: KnowledgeItem) => Boolean(task.dueAt && dueDateKey(task.dueAt) < today) },
      { key: "today", label: "Today", match: (task: KnowledgeItem) => dueDateKey(task.dueAt) === today },
      { key: "upcoming", label: "Upcoming", match: (task: KnowledgeItem) => Boolean(task.dueAt && dueDateKey(task.dueAt) > today) },
      { key: "anytime", label: "Anytime", match: (task: KnowledgeItem) => !task.dueAt }
    ];
    definitions.forEach((definition) => {
      const matching = visible.filter(definition.match);
      const tasks = matching.filter((task) => task.status === "open").sort((left, right) => {
        const leftPriority = priorityPreview[left.id] ?? left.taskSortOrder ?? Number.MAX_SAFE_INTEGER;
        const rightPriority = priorityPreview[right.id] ?? right.taskSortOrder ?? Number.MAX_SAFE_INTEGER;
        const priority = leftPriority - rightPriority;
        return priority || compareTaskPriority(left, right);
      });
      const completedTasks = matching.filter((task) => task.status === "done").sort((left, right) => (
        definition.key === "overdue" && dueDateKey(right.dueAt) !== dueDateKey(left.dueAt)
          ? dueDateKey(right.dueAt).localeCompare(dueDateKey(left.dueAt))
          : byCompletion(left, right)
      ));
      if (definition.key === "overdue") {
        // Finished tasks are never overdue: past-due work splits into Overdue (open) and Earlier (finished).
        if (tasks.length) result.push({ key: "overdue", label: "Overdue", tasks, completedTasks: [] });
        if (completedTasks.length) result.push({ key: "earlier", label: "Earlier", tasks: [], completedTasks });
        return;
      }
      if (tasks.length || completedTasks.length) result.push({ key: definition.key, label: definition.label, tasks, completedTasks });
    });
    return result;
  }, [priorityPreview, today, visible]);

  function toggleGroup(key: string) {
    setCollapsedGroups((current) => {
      const next = current.includes(key) ? current.filter((value) => value !== key) : [...current, key];
      try {
        localStorage.setItem(COLLAPSED_TASK_GROUPS_STORAGE_KEY, JSON.stringify(next));
      } catch { /* The choice still applies for this session. */ }
      return next;
    });
  }

  // Cap Earlier at exactly five tasks tall (rows vary in height), and scroll for the rest.
  useLayoutEffect(() => {
    const container = earlierRowsRef.current;
    if (!container) return;
    const rows = container.querySelectorAll<HTMLElement>(":scope > .lifeTaskRow, :scope > .taskEditRow");
    const last = rows[EARLIER_VISIBLE_TASKS - 1];
    container.style.maxHeight = rows.length > EARLIER_VISIBLE_TASKS && last ? `${last.offsetTop + last.offsetHeight}px` : "";
  });

  function changeShowCompleted(value: boolean) {
    setShowCompleted(value);
    try {
      localStorage.setItem(SHOW_COMPLETED_TASKS_STORAGE_KEY, String(value));
    } catch { /* The preference still applies for this session. */ }
  }

  useEffect(() => {
    if (!focus) return;
    const task = items.find((item) => item.id === focus.id && item.kind === "task" && item.status !== "dismissed");
    if (!task) return;
    if (task.status === "done") setShowCompleted(true);
    setCategoryFilter("all");
    setEditingId(task.id);
    setEdit({ title: task.title, body: task.body, dueAt: dueDateKey(task.dueAt), category: task.category ?? "", impact: task.impact ?? "" });
    clearFocus();
  }, [focus]);

  useEffect(() => {
    clearTaskRowShifts();
    pointerSessionRef.current = null;
    if (dragFrameRef.current !== null) cancelAnimationFrame(dragFrameRef.current);
    dragFrameRef.current = null;
    document.body.classList.remove("taskPointerDragging");
    setDraggedTask(null);
    setDropTarget(null);
    setDragGhost(null);
    setKeyboardReorder(null);
    setPriorityPreview({});
  }, [categoryFilter, showCompleted]);

  useEffect(() => () => {
    if (dragFrameRef.current !== null) cancelAnimationFrame(dragFrameRef.current);
    if (settleTimerRef.current !== null) window.clearTimeout(settleTimerRef.current);
    document.body.classList.remove("taskPointerDragging");
  }, []);

  useEffect(() => {
    if (categoryFilter !== "all" && !taskCategories.some((value) => value.localeCompare(categoryFilter, undefined, { sensitivity: "base" }) === 0)) {
      setCategoryFilter("all");
    }
  }, [categoryFilter, taskCategories]);

  async function addTask() {
    const value = title.trim();
    if (!value || busy) return;
    setBusy(true);
    try {
      await createTask(value, description.trim(), dueAt || undefined, category.trim() || undefined, impact || undefined);
      setTitle("");
      setDescription("");
      setDueAt("");
      setCategory("");
      setImpact("");
      titleInputRef.current?.focus();
    } catch (error) {
      notify(error instanceof Error ? error.message : String(error), "error");
    } finally {
      setBusy(false);
    }
  }

  function editDiffers(task: KnowledgeItem, draft: typeof edit) {
    return draft.title.trim() !== task.title
      || draft.body !== task.body
      || draft.dueAt !== dueDateKey(task.dueAt)
      || draft.category.trim() !== (task.category ?? "")
      || draft.impact !== (task.impact ?? "");
  }

  // Edits save themselves. Saves are chained so an older snapshot never lands after a newer one.
  function persistEdit(task: KnowledgeItem, draft: typeof edit) {
    const run = async () => {
      setAutosaveState("saving");
      await updateTask(task, { title: draft.title.trim(), body: draft.body, dueAt: draft.dueAt || undefined, category: draft.category.trim() || undefined, impact: draft.impact || undefined, status: task.status }, true);
      setAutosaveState("saved");
    };
    const next = (savePromiseRef.current ?? Promise.resolve())
      .then(run)
      .catch((error) => {
        setAutosaveState("idle");
        notify(error instanceof Error ? error.message : String(error), "error");
      });
    savePromiseRef.current = next;
    return next;
  }

  // Leaving the editor (Enter, Escape, or a click outside) flushes any unsaved change.
  // An emptied title is never saved; the task keeps its previous title.
  function closeEditor() {
    const task = items.find((item) => item.id === editingId);
    if (task && edit.title.trim() && editDiffers(task, edit)) void persistEdit(task, edit);
    setConfirmingDeleteId("");
    setEditingId("");
  }

  useEffect(() => {
    if (!editingId) return;
    const task = items.find((item) => item.id === editingId);
    if (!task || !edit.title.trim() || !editDiffers(task, edit)) return;
    const timer = window.setTimeout(() => void persistEdit(task, edit), 600);
    return () => window.clearTimeout(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [editingId, edit, items]);

  async function toggleOne(task: KnowledgeItem) {
    if (pendingTaskId) return;
    setPendingTaskId(task.id);
    try {
      await toggleTask(task);
    } finally {
      setPendingTaskId("");
    }
  }

  async function routeInboxOne(item: InboxItem, kind: InboxRouteKind) {
    if (inboxBusyId) return;
    setInboxBusyId(item.id);
    try {
      await routeInbox(item, kind);
    } catch (error) {
      notify(error instanceof Error ? error.message : String(error), "error");
    } finally {
      setInboxBusyId("");
    }
  }

  // The Delete button that asked unmounts when the confirm appears, so move focus onto the confirm explicitly.
  useEffect(() => {
    if (confirmingDeleteId) document.querySelector<HTMLButtonElement>(".taskEditRow .taskDeleteConfirm")?.focus();
  }, [confirmingDeleteId]);

  // Clicking anywhere outside the open editor returns it to view mode, saving any changes first.
  // Calendar and category popovers are portaled to <body>, so they count as inside.
  useEffect(() => {
    if (!editingId) return;
    function leaveEditor(event: PointerEvent) {
      const target = event.target as HTMLElement | null;
      if (!target || target.closest(".taskEditRow, .taskPopover")) return;
      closeEditor();
    }
    document.addEventListener("pointerdown", leaveEditor, true);
    return () => document.removeEventListener("pointerdown", leaveEditor, true);
  });

  // Empty wells render once a drag starts and can shift rows; re-measure the source group so drop positions stay accurate.
  useLayoutEffect(() => {
    const session = pointerSessionRef.current;
    if (!session?.active || !draggedTask) return;
    clearTaskRowShifts(session.groupKey);
    session.rowRects = new Map(taskRowsForGroup(session.groupKey).map((row) => {
      const bounds = row.getBoundingClientRect();
      return [row.dataset.taskId!, { top: bounds.top, height: bounds.height }];
    }));
    session.initialScrollTop = session.scrollElement?.scrollTop ?? 0;
    updatePointerTarget(session);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [draggedTask]);

  function startEdit(task: KnowledgeItem) {
    setConfirmingDeleteId("");
    setAutosaveState("idle");
    setEditingId(task.id);
    setEdit({ title: task.title, body: task.body, dueAt: dueDateKey(task.dueAt), category: task.category ?? "", impact: task.impact ?? "" });
  }

  async function removeOne(task: KnowledgeItem) {
    if (pendingTaskId) return;
    setPendingTaskId(task.id);
    try {
      await dismissTask(task);
      setConfirmingDeleteId("");
      setEditingId("");
    } catch (error) {
      notify(error instanceof Error ? error.message : String(error), "error");
    } finally {
      setPendingTaskId("");
    }
  }

  function previewPriority(taskIds: string[]) {
    setPriorityPreview(Object.fromEntries(taskIds.map((taskId, index) => [taskId, index])));
  }

  function taskRowsForGroup(groupKey: string) {
    return [...document.querySelectorAll<HTMLElement>(".lifeTaskRow[data-task-id][data-task-group]")]
      .filter((row) => row.dataset.taskGroup === groupKey);
  }

  function clearTaskRowShifts(groupKey?: string) {
    const rows = groupKey ? taskRowsForGroup(groupKey) : [...document.querySelectorAll<HTMLElement>(".lifeTaskRow.dragShifted")];
    rows.forEach((row) => {
      row.classList.remove("dragShifted");
      row.style.removeProperty("--task-shift");
    });
  }

  function animatePriorityPreview(groupKey: string, taskIds: string[]) {
    const before = new Map(taskRowsForGroup(groupKey).map((row) => [row.dataset.taskId!, row.getBoundingClientRect().top]));
    previewPriority(taskIds);
    if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    requestAnimationFrame(() => {
      taskRowsForGroup(groupKey).forEach((row) => {
        const previousTop = before.get(row.dataset.taskId!);
        if (previousTop === undefined) return;
        const delta = previousTop - row.getBoundingClientRect().top;
        if (Math.abs(delta) < 1) return;
        row.animate(
          [{ transform: `translateY(${delta}px)` }, { transform: "translateY(0)" }],
          { duration: 180, easing: "cubic-bezier(.2,.8,.2,1)" }
        );
      });
    });
  }

  function showTaskSettle(taskId: string) {
    if (settleTimerRef.current !== null) window.clearTimeout(settleTimerRef.current);
    setSettlingTaskId(taskId);
    settleTimerRef.current = window.setTimeout(() => {
      setSettlingTaskId("");
      settleTimerRef.current = null;
    }, 420);
  }

  async function persistPriority(groupKey: string, groupLabel: string, taskIds: string[], previewApplied = false, movedTaskId = "") {
    if (pendingPriorityGroup || taskIds.length < 2) return;
    if (!previewApplied) animatePriorityPreview(groupKey, taskIds);
    if (movedTaskId) showTaskSettle(movedTaskId);
    setPendingPriorityGroup(groupKey);
    try {
      await reorderTasks(taskIds);
      setReorderAnnouncement(`${groupLabel} priority saved.`);
    } catch {
      setReorderAnnouncement("Could not save task priority. The previous order was restored.");
      notify("Couldn’t save task order.", "error");
    } finally {
      setPriorityPreview({});
      setPendingPriorityGroup("");
    }
  }

  function applyPointerRowShifts(session: TaskPointerSession, nextIds: string[]) {
    taskRowsForGroup(session.groupKey).forEach((row) => {
      const taskId = row.dataset.taskId!;
      if (taskId === session.task.id) return;
      const originalIndex = session.originalIds.indexOf(taskId);
      const nextIndex = nextIds.indexOf(taskId);
      const crossesSource = originalIndex !== nextIndex;
      if (!crossesSource) {
        row.classList.remove("dragShifted");
        row.style.removeProperty("--task-shift");
        return;
      }
      const direction = nextIndex > originalIndex ? 1 : -1;
      row.style.setProperty("--task-shift", `${direction * session.originRect.height}px`);
      row.classList.add("dragShifted");
    });
  }

  function hoveredDropGroup(session: TaskPointerSession) {
    const droppable = new Set([session.groupKey, ...DATE_DROP_GROUPS.map((group) => group.key)]);
    for (const element of document.querySelectorAll<HTMLElement>(".taskGroup[data-drop-key]")) {
      const key = element.dataset.dropKey ?? "";
      if (!droppable.has(key)) continue;
      const bounds = element.getBoundingClientRect();
      if (session.currentX >= bounds.left && session.currentX <= bounds.right
        && session.currentY >= bounds.top - 8 && session.currentY <= bounds.bottom + 8) return key;
    }
    return "";
  }

  function updatePointerTarget(session: TaskPointerSession) {
    const nowBounds = nowCanvasBounds();
    const overNow = Boolean(nowBounds && session.currentX >= nowBounds.left && session.currentX <= nowBounds.right
      && session.currentY >= nowBounds.top && session.currentY <= nowBounds.bottom);
    if (overNow !== session.overNow) {
      session.overNow = overNow;
      setNowDropActive(overNow);
    }
    if (overNow) {
      if (session.dropGroupKey) {
        session.dropGroupKey = "";
        setDropGroupKey("");
      }
      session.nextIds = session.originalIds;
      session.targetIds = [];
      session.target = null;
      clearTaskRowShifts(session.groupKey);
      setDropTarget(null);
      return;
    }
    const hovered = hoveredDropGroup(session);
    if (hovered !== session.dropGroupKey) {
      session.dropGroupKey = hovered;
      setDropGroupKey(hovered);
    }
    if (!hovered) {
      session.nextIds = session.originalIds;
      session.targetIds = [];
      session.target = null;
      clearTaskRowShifts(session.groupKey);
      setDropTarget(null);
      return;
    }
    if (hovered !== session.groupKey) {
      updateCrossGroupTarget(session, hovered);
      return;
    }
    session.targetIds = [];
    const scrollDelta = session.scrollElement ? session.scrollElement.scrollTop - session.initialScrollTop : 0;
    const candidates = session.originalIds
      .filter((taskId) => taskId !== session.task.id)
      .map((taskId) => ({ taskId, rect: session.rowRects.get(taskId)! }))
      .filter((candidate) => candidate.rect);
    if (!candidates.length) return;

    const beforeCandidate = candidates.find((candidate) => session.currentY < candidate.rect.top - scrollDelta + candidate.rect.height / 2);
    const target: TaskDropTarget = beforeCandidate
      ? { id: beforeCandidate.taskId, edge: "before" }
      : { id: candidates[candidates.length - 1].taskId, edge: "after" };
    const withoutSource = session.originalIds.filter((taskId) => taskId !== session.task.id);
    let insertionIndex = target.edge === "before" ? withoutSource.indexOf(target.id) : withoutSource.indexOf(target.id) + 1;
    insertionIndex = Math.max(0, Math.min(withoutSource.length, insertionIndex));
    const nextIds = [...withoutSource];
    nextIds.splice(insertionIndex, 0, session.task.id);
    session.nextIds = nextIds;
    applyPointerRowShifts(session, nextIds);
    if (session.target?.id !== target.id || session.target.edge !== target.edge) {
      session.target = target;
      setDropTarget(target);
    }
  }

  // Over another well: rows there stay still and a drop line marks where the task will land.
  function updateCrossGroupTarget(session: TaskPointerSession, groupKey: string) {
    session.nextIds = session.originalIds;
    clearTaskRowShifts(session.groupKey);
    const ids = (session.groupTaskIds[groupKey] ?? []).filter((taskId) => taskId !== session.task.id);
    const candidates = ids
      .map((taskId) => ({ taskId, rect: document.querySelector<HTMLElement>(`.lifeTaskRow[data-task-id="${taskId}"]`)?.getBoundingClientRect() }))
      .filter((candidate): candidate is { taskId: string; rect: DOMRect } => Boolean(candidate.rect));
    if (!candidates.length) {
      session.targetIds = [session.task.id];
      session.target = null;
      setDropTarget(null);
      return;
    }
    const before = candidates.find((candidate) => session.currentY < candidate.rect.top + candidate.rect.height / 2);
    const target: TaskDropTarget = before
      ? { id: before.taskId, edge: "before" }
      : { id: candidates[candidates.length - 1].taskId, edge: "after" };
    const insertion = target.edge === "before" ? ids.indexOf(target.id) : ids.indexOf(target.id) + 1;
    session.targetIds = [...ids.slice(0, insertion), session.task.id, ...ids.slice(insertion)];
    if (session.target?.id !== target.id || session.target.edge !== target.edge) {
      session.target = target;
      setDropTarget(target);
    }
  }

  // Dropping into another well changes the due date, then places the task at the drop position.
  async function moveTaskToGroup(task: KnowledgeItem, groupKey: string, orderedIds: string[]) {
    const today = localDateKey();
    const current = dueDateKey(task.dueAt);
    const dueAt = groupKey === "today" ? today
      : groupKey === "upcoming" ? (current > today ? current : addDaysKey(1))
        : groupKey === "anytime" ? "" : current;
    const label = DATE_DROP_GROUPS.find((group) => group.key === groupKey)?.label ?? groupKey;
    setPendingPriorityGroup(groupKey);
    showTaskSettle(task.id);
    try {
      await updateTask(task, { title: task.title, body: task.body, dueAt: dueAt || undefined, category: task.category, impact: task.impact, status: task.status }, true);
      if (orderedIds.length > 1) await reorderTasks(orderedIds);
      setReorderAnnouncement(`${task.title} moved to ${label}.`);
    } catch (error) {
      notify(error instanceof Error ? error.message : String(error), "error");
    } finally {
      setPendingPriorityGroup("");
    }
  }

  function scrollPointerEdge(session: TaskPointerSession) {
    const scroller = session.scrollElement;
    if (!scroller) return;
    const groupBounds = session.groupElement.getBoundingClientRect();
    if (session.currentX < groupBounds.left || session.currentX > groupBounds.right) return;
    const bounds = scroller.getBoundingClientRect();
    const edgeSize = Math.min(64, bounds.height * 0.16);
    let speed = 0;
    if (session.currentY < bounds.top + edgeSize) {
      speed = -Math.min(18, 2 + ((bounds.top + edgeSize - session.currentY) / edgeSize) * 16);
    } else if (session.currentY > bounds.bottom - edgeSize) {
      speed = Math.min(18, 2 + ((session.currentY - (bounds.bottom - edgeSize)) / edgeSize) * 16);
    }
    if (speed) scroller.scrollTop += speed;
  }

  // Rows only slide vertically, but over the Now canvas the ghost follows the pointer freely.
  function positionDragGhost(session: TaskPointerSession) {
    const ghost = dragGhostRef.current;
    if (ghost) ghost.style.transform = `translate3d(${session.overNow ? session.currentX - session.startX : 0}px, ${session.currentY - session.startY}px, 0)`;
  }

  function runPointerDragFrame() {
    const session = pointerSessionRef.current;
    if (!session?.active || session.finishing) {
      dragFrameRef.current = null;
      return;
    }
    scrollPointerEdge(session);
    updatePointerTarget(session);
    positionDragGhost(session);
    dragFrameRef.current = requestAnimationFrame(runPointerDragFrame);
  }

  function beginTaskPointer(event: ReactPointerEvent<HTMLDivElement>, group: LifeTaskGroup, task: KnowledgeItem) {
    if (event.button !== 0 || !event.isPrimary || pendingPriorityGroup || pointerSessionRef.current) return;
    const target = event.target as HTMLElement;
    if (target.closest(taskDragInteractiveSelector)) return;
    const row = event.currentTarget;
    const groupElement = row.closest<HTMLElement>(".taskGroupRows");
    if (!groupElement) return;
    const originalIds = group.tasks.map((candidate) => candidate.id);
    const rowRects = new Map<string, { top: number; height: number }>();
    taskRowsForGroup(group.key).forEach((candidate) => {
      const bounds = candidate.getBoundingClientRect();
      rowRects.set(candidate.dataset.taskId!, { top: bounds.top, height: bounds.height });
    });
    const scrollElement = row.closest<HTMLElement>(".viewScroll");
    pointerSessionRef.current = {
      pointerId: event.pointerId,
      task,
      groupKey: group.key,
      groupLabel: group.label,
      originalIds,
      nextIds: originalIds,
      sourceIndex: originalIds.indexOf(task.id),
      startX: event.clientX,
      startY: event.clientY,
      currentX: event.clientX,
      currentY: event.clientY,
      originRect: row.getBoundingClientRect(),
      rowRects,
      groupElement,
      scrollElement,
      initialScrollTop: scrollElement?.scrollTop ?? 0,
      active: false,
      finishing: false,
      target: null,
      groupTaskIds: Object.fromEntries(groups.map((candidate) => [candidate.key, candidate.tasks.map((item) => item.id)])),
      dropGroupKey: group.key,
      targetIds: [],
      overNow: false
    };
    try { row.setPointerCapture(event.pointerId); } catch { /* Pointer capture is best-effort on older WebKit. */ }
  }

  function moveTaskPointer(event: ReactPointerEvent<HTMLDivElement>) {
    const session = pointerSessionRef.current;
    if (!session || session.pointerId !== event.pointerId || session.finishing) return;
    session.currentX = event.clientX;
    session.currentY = event.clientY;
    if (!session.active) {
      if (Math.hypot(session.currentX - session.startX, session.currentY - session.startY) < 6) return;
      session.active = true;
      window.getSelection()?.removeAllRanges();
      setKeyboardReorder(null);
      setPriorityPreview({});
      setDraggedTask({ id: session.task.id, groupKey: session.groupKey });
      setDragGhost({
        task: session.task,
        left: session.originRect.left,
        top: session.originRect.top,
        width: session.originRect.width,
        height: session.originRect.height,
        grabX: session.startX - session.originRect.left,
        grabY: session.startY - session.originRect.top
      });
      setReorderAnnouncement(`${session.task.title} picked up. Move it within ${session.groupLabel} to set its priority, into Today, Upcoming, or Anytime to change its date, or onto Now.`);
      document.body.classList.add("taskPointerDragging");
      updatePointerTarget(session);
      if (dragFrameRef.current === null) dragFrameRef.current = requestAnimationFrame(runPointerDragFrame);
    } else {
      // Track the pointer on every move too, not only on animation frames (which pause in background windows).
      updatePointerTarget(session);
      positionDragGhost(session);
    }
    event.preventDefault();
  }

  function clearPointerSession(session: TaskPointerSession) {
    if (dragFrameRef.current !== null) cancelAnimationFrame(dragFrameRef.current);
    dragFrameRef.current = null;
    clearTaskRowShifts(session.groupKey);
    document.body.classList.remove("taskPointerDragging");
    pointerSessionRef.current = null;
    setDraggedTask(null);
    setDropTarget(null);
    setDropGroupKey("");
    setDragGhost(null);
    setNowDropActive(false);
  }

  function cancelTaskPointer(event?: ReactPointerEvent<HTMLDivElement>) {
    const session = pointerSessionRef.current;
    if (!session || session.finishing || (event && session.pointerId !== event.pointerId)) return;
    session.finishing = true;
    if (event) {
      try { event.currentTarget.releasePointerCapture(event.pointerId); } catch { /* Already released. */ }
    } else {
      const sourceRow = taskRowsForGroup(session.groupKey).find((row) => row.dataset.taskId === session.task.id);
      try {
        if (sourceRow?.hasPointerCapture(session.pointerId)) sourceRow.releasePointerCapture(session.pointerId);
      } catch { /* Already released. */ }
    }
    const wasActive = session.active;
    clearPointerSession(session);
    if (wasActive) setReorderAnnouncement(`${session.task.title} returned to its previous position.`);
  }

  async function finishTaskPointer(event: ReactPointerEvent<HTMLDivElement>) {
    const session = pointerSessionRef.current;
    if (!session || session.pointerId !== event.pointerId || session.finishing) return;
    if (!session.active) {
      session.finishing = true;
      try { event.currentTarget.releasePointerCapture(event.pointerId); } catch { /* Already released. */ }
      clearPointerSession(session);
      return;
    }
    event.preventDefault();
    session.finishing = true;
    suppressRowClickRef.current = true;
    window.setTimeout(() => { suppressRowClickRef.current = false; }, 400);
    try { event.currentTarget.releasePointerCapture(event.pointerId); } catch { /* Already released. */ }
    if (dragFrameRef.current !== null) cancelAnimationFrame(dragFrameRef.current);
    dragFrameRef.current = null;

    if (session.overNow) {
      const bounds = nowCanvasBounds();
      clearPointerSession(session);
      if (!bounds) return;
      const placement = now.place(session.task, (session.currentX - bounds.left) / bounds.width, (session.currentY - bounds.top) / bounds.height, bounds.width, bounds.height);
      if (placement === "full") notify(`Now holds ${NOW_LIMIT} at most. Take one off first.`, "info");
      setReorderAnnouncement(placement === "full" ? "Now is full." : `${session.task.title} is on Now.`);
      return;
    }

    if (session.dropGroupKey && session.dropGroupKey !== session.groupKey) {
      const groupKey = session.dropGroupKey;
      const orderedIds = session.targetIds.length ? session.targetIds : [session.task.id];
      clearPointerSession(session);
      void moveTaskToGroup(session.task, groupKey, orderedIds);
      return;
    }

    const changed = !sameTaskOrder(session.originalIds, session.nextIds);
    const destinationIndex = session.nextIds.indexOf(session.task.id);
    const destinationId = session.originalIds[destinationIndex] ?? session.task.id;
    const destinationRect = session.rowRects.get(destinationId) ?? { top: session.originRect.top, height: session.originRect.height };
    const scrollDelta = session.scrollElement ? session.scrollElement.scrollTop - session.initialScrollTop : 0;
    const destinationOffset = destinationRect.top - scrollDelta - session.originRect.top;
    const ghost = dragGhostRef.current;
    if (ghost) {
      ghost.classList.add("dropping");
      ghost.style.transform = `translate3d(0, ${destinationOffset}px, 0)`;
    }
    if (!window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      await new Promise((resolve) => window.setTimeout(resolve, 140));
    }
    if (pointerSessionRef.current !== session) return;

    if (changed) {
      flushSync(() => {
        previewPriority(session.nextIds);
        setDraggedTask(null);
        setDropTarget(null);
        setDragGhost(null);
      });
      clearTaskRowShifts(session.groupKey);
      document.body.classList.remove("taskPointerDragging");
      pointerSessionRef.current = null;
      setDropGroupKey("");
      void persistPriority(session.groupKey, session.groupLabel, session.nextIds, true, session.task.id);
    } else {
      clearPointerSession(session);
      setReorderAnnouncement(`${session.task.title} stayed in position.`);
    }
  }

  function handleReorderKey(event: ReactKeyboardEvent<HTMLDivElement>, group: LifeTaskGroup, task: KnowledgeItem) {
    if (event.target !== event.currentTarget || pendingPriorityGroup) return;
    if (pointerSessionRef.current?.active && event.key === "Escape") {
      event.preventDefault();
      cancelTaskPointer();
      return;
    }
    const lifted = keyboardReorder?.taskId === task.id && keyboardReorder.groupKey === group.key;
    if (!lifted && event.key === " ") {
      event.preventDefault();
      const taskIds = group.tasks.map((candidate) => candidate.id);
      setKeyboardReorder({ taskId: task.id, groupKey: group.key, originalIds: taskIds, currentIds: taskIds });
      setReorderAnnouncement(`${task.title} picked up. Use the up and down arrow keys to change its priority, then press Space to save or Escape to cancel.`);
      return;
    }
    if (!lifted || !keyboardReorder) return;
    if (event.key === "Escape") {
      event.preventDefault();
      setKeyboardReorder(null);
      setPriorityPreview({});
      setReorderAnnouncement(`${task.title} returned to its previous position.`);
      return;
    }
    if (event.key === " " || event.key === "Enter") {
      event.preventDefault();
      const changed = keyboardReorder.currentIds.some((taskId, index) => taskId !== keyboardReorder.originalIds[index]);
      const taskIds = keyboardReorder.currentIds;
      setKeyboardReorder(null);
      if (changed) void persistPriority(group.key, group.label, taskIds, true, task.id);
      else setReorderAnnouncement(`${task.title} stayed in position.`);
      return;
    }
    if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
    event.preventDefault();
    const currentIndex = keyboardReorder.currentIds.indexOf(task.id);
    const nextIndex = Math.max(0, Math.min(keyboardReorder.currentIds.length - 1, currentIndex + (event.key === "ArrowUp" ? -1 : 1)));
    if (nextIndex === currentIndex) {
      setReorderAnnouncement(`${task.title} is already at the ${nextIndex === 0 ? "highest" : "lowest"} priority in ${group.label}.`);
      return;
    }
    const nextIds = [...keyboardReorder.currentIds];
    [nextIds[currentIndex], nextIds[nextIndex]] = [nextIds[nextIndex], nextIds[currentIndex]];
    setKeyboardReorder({ ...keyboardReorder, currentIds: nextIds });
    animatePriorityPreview(group.key, nextIds);
    setReorderAnnouncement(`${task.title} moved to position ${nextIndex + 1} of ${nextIds.length} in ${group.label}.`);
  }

  return (
    <div className="viewScroll lifeListView tasksLifeView">
      <header className="tasksHeader">
        <div><h1>Tasks</h1><p>{summary}</p></div>
        <div className="taskListFilters">
          <button className="taskShowCompleted" type="button" role="switch" aria-checked={showCompleted} onClick={() => changeShowCompleted(!showCompleted)}><span className="miniSwitch" aria-hidden="true" />Show completed</button>
          {taskCategories.length > 0 && (
            <CategoryPicker mode="filter" value={categoryFilter === "all" ? "" : categoryFilter} options={taskCategories} onChange={(value) => setCategoryFilter(value || "all")} />
          )}
        </div>
      </header>

      <NowCanvas
        now={now}
        dropState={nowDropActive && draggedTask ? (now.state.items.length < NOW_LIMIT || now.state.items.some((item) => item.taskId === draggedTask.id) ? "add" : "full") : ""}
        finish={(taskId) => {
          const task = items.find((item) => item.id === taskId);
          if (task) void toggleOne(task);
        }}
      />

      <form className="taskComposer" onSubmit={(event) => { event.preventDefault(); void addTask(); }}>
        <div className="taskComposerText">
          <span className="taskQuickCheck" aria-hidden="true" />
          <div>
            <input ref={titleInputRef} value={title} placeholder="Add a task" aria-label="Task title" disabled={busy} onChange={(event) => setTitle(event.target.value)} />
            <input className="taskComposerDescription" value={description} maxLength={TASK_DESCRIPTION_MAX_LENGTH} placeholder="Short description (optional)" aria-label="Task description (optional)" disabled={busy} onChange={(event) => setDescription(event.target.value)} />
          </div>
        </div>
        <div className="taskComposerOptions">
          <DeadlinePicker value={dueAt} onChange={setDueAt} disabled={busy} />
          <CategoryPicker value={category} options={categorySuggestions} onChange={setCategory} disabled={busy} />
          <ImpactPicker value={impact} onChange={setImpact} disabled={busy} />
          <button className="taskComposerSubmit" type="submit" disabled={!title.trim() || busy}>{busy ? "Adding…" : "Add task"}</button>
        </div>
      </form>

      {openInboxItems.length > 0 && (
        <section className="taskGroup taskInbox" aria-labelledby="task-inbox-heading">
          <header>
            <h2 id="task-inbox-heading"><button className="taskGroupToggle" type="button" aria-expanded={!collapsedGroups.includes("inbox")} aria-controls="task-inbox-rows" onClick={() => toggleGroup("inbox")}><GroupChevron />Inbox</button></h2>
            <span>{openInboxItems.length}</span><small>Quick captures waiting to be sorted</small>
          </header>
          {!collapsedGroups.includes("inbox") && <div className="taskGroupRows" id="task-inbox-rows" role="list" aria-labelledby="task-inbox-heading">
            {openInboxItems.map((item) => (
              <div key={item.id} className={`taskInboxRow ${inboxBusyId === item.id ? "busy" : ""}`} role="listitem">
                <div className="lifeTaskContent"><strong>{firstLine(item.body)}</strong><span>{capturedAgo(item.createdAt)}</span></div>
                <div className="taskInboxActions" aria-label={`Sort ${firstLine(item.body)}`}>
                  <button className="taskInboxPrimary" type="button" disabled={Boolean(inboxBusyId)} onClick={() => void routeInboxOne(item, "task")}><Icon name="plus" />Add to tasks</button>
                  <button type="button" disabled={Boolean(inboxBusyId)} onClick={() => void routeInboxOne(item, "note")}>Note</button>
                  <button type="button" disabled={Boolean(inboxBusyId)} onClick={() => void routeInboxOne(item, "journal")}>Journal</button>
                  <button className="taskIconButton" type="button" aria-label={`Dismiss ${firstLine(item.body)}`} title="Dismiss" disabled={Boolean(inboxBusyId)} onClick={() => void routeInboxOne(item, "archive")}><Icon name="x" /></button>
                </div>
              </div>
            ))}
          </div>}
        </section>
      )}

      <p className="visuallyHidden" role="status" aria-live="polite" aria-atomic="true">{reorderAnnouncement}</p>
      <p className="visuallyHidden" id="task-reorder-instructions">Press Enter to edit this task. Press Space to pick it up, use the arrow keys to move it, then press Space to save or Escape to cancel.</p>
      <p className="visuallyHidden" id="task-edit-instructions">Press Enter to edit this task.</p>
      <div className="taskGroups">
        {[
          ...groups.map((group) => ({ key: group.key, group, drop: undefined as (typeof DATE_DROP_GROUPS)[number] | undefined })),
          ...(draggedTask ? DATE_DROP_GROUPS.filter((drop) => !groups.some((group) => group.key === drop.key)).map((drop) => ({ key: drop.key, group: undefined, drop })) : [])
        ].sort((left, right) => GROUP_ORDER[left.key] - GROUP_ORDER[right.key]).map(({ group, drop }) => {
          if (!group) {
            // Empty wells appear only while dragging so a task can move into a date group that has nothing in it yet.
            return (
              <section key={`drop-${drop!.key}`} className={`taskGroup taskGroupPlaceholder ${dropGroupKey === drop!.key ? "dropActive" : ""}`} data-drop-key={drop!.key}>
                <header><h2>{drop!.label}</h2></header>
                <div className="taskDropWell">{drop!.hint}</div>
              </section>
            );
          }
          const groupCanPrioritize = group.tasks.length > 0;
          const headingId = `task-group-${group.key}`;
          const rows = [...group.tasks, ...group.completedTasks];
          const collapsed = collapsedGroups.includes(group.key);
          // Earlier shows dates as separators, and every task in Today is due today, so neither repeats the date per row.
          const datedSeparators = group.key === "earlier";
          return (
            <section key={group.key} className={`taskGroup ${group.key} ${pendingPriorityGroup === group.key ? "prioritySaving" : ""} ${draggedTask && dropGroupKey === group.key && draggedTask.groupKey !== group.key ? "dropActive" : ""}`} data-drop-key={group.key}>
              <header>
                <h2 id={headingId}><button className="taskGroupToggle" type="button" aria-expanded={!collapsed} aria-controls={`${headingId}-rows`} onClick={() => toggleGroup(group.key)}><GroupChevron />{group.label}</button></h2>
                <span>{[group.tasks.length ? String(group.tasks.length) : "", group.completedTasks.length ? `${group.completedTasks.length} done` : ""].filter(Boolean).join(" · ")}</span>
              </header>
              {!collapsed && <div className="taskGroupRows" id={`${headingId}-rows`} role="list" aria-labelledby={headingId} ref={datedSeparators ? earlierRowsRef : undefined}>
                {rows.map((task, taskIndex) => {
                  const canPrioritize = groupCanPrioritize && task.status === "open";
                  const separator = datedSeparators && (taskIndex === 0 || dueDateKey(rows[taskIndex - 1].dueAt) !== dueDateKey(task.dueAt))
                    ? <div className="taskDateSeparator" aria-hidden="true"><span>{earlierSeparatorLabel(dueDateKey(task.dueAt), today)}</span></div>
                    : null;
                  return <Fragment key={task.id}>{separator}{editingId === task.id ? (
                  <form
                    key={task.id}
                    className="taskEditRow"
                    role="listitem"
                    onSubmit={(event) => { event.preventDefault(); closeEditor(); }}
                    onKeyDown={(event) => {
                      if (event.key !== "Escape") return;
                      event.preventDefault();
                      if (confirmingDeleteId === task.id) setConfirmingDeleteId("");
                      else closeEditor();
                    }}
                  >
                    <input value={edit.title} aria-label="Task title" autoFocus disabled={busy} onChange={(event) => setEdit((current) => ({ ...current, title: event.target.value }))} />
                    <input className="taskComposerDescription" value={edit.body} maxLength={Math.max(TASK_DESCRIPTION_MAX_LENGTH, edit.body.length)} placeholder="Short description (optional)" aria-label="Task description (optional)" disabled={busy} onChange={(event) => setEdit((current) => ({ ...current, body: event.target.value }))} />
                    <div className="taskComposerOptions">
                      <DeadlinePicker value={edit.dueAt} onChange={(value) => setEdit((current) => ({ ...current, dueAt: value }))} disabled={busy} />
                      <CategoryPicker value={edit.category} options={categorySuggestions} onChange={(value) => setEdit((current) => ({ ...current, category: value }))} disabled={busy} />
                      <ImpactPicker value={edit.impact} onChange={(value) => setEdit((current) => ({ ...current, impact: value }))} disabled={busy} />
                      {confirmingDeleteId === task.id ? (
                        <span className="taskEditButtons" role="group" aria-label={`Delete ${task.title}?`}>
                          <span>Delete this task?</span>
                          <button type="button" disabled={Boolean(pendingTaskId)} onClick={() => setConfirmingDeleteId("")}>Keep</button>
                          <button className="taskDeleteConfirm" type="button" disabled={Boolean(pendingTaskId)} onClick={() => void removeOne(task)}>Delete</button>
                        </span>
                      ) : (
                        <span className="taskEditButtons">
                          <span className="taskAutosaveState" role="status" aria-live="polite">{!edit.title.trim() ? "Add a title to save" : autosaveState === "saving" ? "Saving…" : autosaveState === "saved" ? "Saved" : ""}</span>
                          <button className="taskEditDelete" type="button" disabled={busy || Boolean(pendingTaskId)} onClick={() => setConfirmingDeleteId(task.id)}><Icon name="trash" />Delete</button>
                        </span>
                      )}
                    </div>
                  </form>
                ) : (
                  <div
                    key={task.id}
                    className={`lifeTaskRow ${canPrioritize ? "priorityRow" : ""} ${task.status === "done" ? "done" : ""} ${pendingTaskId === task.id ? "busy" : ""} ${draggedTask?.id === task.id ? "dragging" : ""} ${settlingTaskId === task.id ? "dropSettled" : ""} ${keyboardReorder?.taskId === task.id ? "keyboardLifted" : ""} ${dropTarget?.id === task.id ? `drop${dropTarget.edge === "before" ? "Before" : "After"}` : ""}`}
                    data-task-id={task.id}
                    data-task-group={group.key}
                    role="listitem"
                    tabIndex={0}
                    aria-roledescription={canPrioritize ? "sortable task" : undefined}
                    aria-describedby={canPrioritize ? "task-reorder-instructions" : "task-edit-instructions"}
                    aria-posinset={taskIndex + 1}
                    aria-setsize={rows.length}
                    title={canPrioritize ? "Click to edit · drag to reorder" : "Click to edit"}
                    onClick={(event) => {
                      if ((event.target as HTMLElement).closest(taskDragInteractiveSelector)) return;
                      if (suppressRowClickRef.current) {
                        suppressRowClickRef.current = false;
                        return;
                      }
                      if (!pendingTaskId) startEdit(task);
                    }}
                    onPointerDown={canPrioritize ? (event) => beginTaskPointer(event, group, task) : undefined}
                    onPointerMove={canPrioritize ? moveTaskPointer : undefined}
                    onPointerUp={canPrioritize ? (event) => void finishTaskPointer(event) : undefined}
                    onPointerCancel={canPrioritize ? cancelTaskPointer : undefined}
                    onLostPointerCapture={canPrioritize ? (event) => {
                      const session = pointerSessionRef.current;
                      if (session && !session.finishing) cancelTaskPointer(event);
                    } : undefined}
                    onKeyDown={(event) => {
                      const lifted = keyboardReorder?.taskId === task.id;
                      if (event.key === "Enter" && event.target === event.currentTarget && !lifted && !pointerSessionRef.current?.active) {
                        event.preventDefault();
                        if (!pendingTaskId) startEdit(task);
                        return;
                      }
                      if (canPrioritize) handleReorderKey(event, group, task);
                    }}
                  >
                    <button className={`dailyTaskCheck ${task.status === "done" ? "checked" : ""} ${task.impact ? `impact-${task.impact}` : ""}`} type="button" aria-label={`${task.status === "done" ? "Mark not done" : "Mark done"}: ${task.title}${task.impact ? ` (${task.impact} impact)` : ""}`} aria-pressed={task.status === "done"} disabled={Boolean(pendingTaskId)} onClick={() => void toggleOne(task)}>{task.status === "done" && <Icon name="tick" />}</button>
                    <div className="lifeTaskContent"><strong>{task.title}</strong>{task.body && <p>{firstLine(task.body)}</p>}</div>
                    <div className="lifeTaskTags">
                      {nowColors.has(task.id) && <span className={`nowRowDot now-${nowColors.get(task.id)} ${now.state.activeId === task.id ? "active" : ""}`} title={now.state.activeId === task.id ? "Your focus now" : "On Now"} />}
                      {task.category && <span className={`taskCategoryTag tone${taskCategoryTone(task.category)}`}>{task.category}</span>}
                      {task.dueAt && !datedSeparators && group.key !== "today" && <time className={task.status === "done" ? "completed" : taskDueTone(task, today)} dateTime={dueDateKey(task.dueAt)}>{dueLabel(task.dueAt, today)}</time>}
                    </div>
                  </div>
                )}</Fragment>;
                })}
              </div>}
            </section>
          );
        })}
        {!visible.length && !openInboxItems.length && (
          <div className="lifeEmptyState"><span><Icon name="check" /></span><h2>{categoryFilter !== "all" ? `Nothing in ${categoryFilter}` : "Nothing to do"}</h2><p>{categoryFilter !== "all" ? "Choose another category, or add a task above." : "Add a task above to get started."}</p></div>
        )}
      </div>
      {dragGhost && createPortal(
        <div ref={dragGhostRef} className={`taskDragGhost ${nowDropActive ? "overNow" : ""}`} style={{ left: dragGhost.left, top: dragGhost.top, width: dragGhost.width, minHeight: dragGhost.height, "--grab-x": `${dragGhost.grabX}px`, "--grab-y": `${dragGhost.grabY}px` } as CSSProperties} aria-hidden="true">
          <div className="taskDragGhostSurface">
            <span className={`taskDragGhostCheck ${dragGhost.task.impact ? `impact-${dragGhost.task.impact}` : ""}`} />
            <div className="lifeTaskContent"><strong>{dragGhost.task.title}</strong>{dragGhost.task.body && <p>{firstLine(dragGhost.task.body)}</p>}</div>
            <div className="lifeTaskTags">
              {dragGhost.task.category && <span className={`taskCategoryTag tone${taskCategoryTone(dragGhost.task.category)}`}>{dragGhost.task.category}</span>}
              {dragGhost.task.dueAt && <time className={taskDueTone(dragGhost.task, today)}>{dueLabel(dragGhost.task.dueAt, today)}</time>}
            </div>
          </div>
        </div>,
        document.body
      )}
    </div>
  );
}

export function KnowledgeView({ items, openNote }: { items: KnowledgeItem[]; openNote: (id: string) => Promise<void> }) {
  const [query, setQuery] = useState("");
  const [kind, setKind] = useState("all");
  const usefulItems = items.filter((item) => item.kind !== "task" && item.kind !== "relation" && item.status !== "archived");
  const kinds = [...new Set(usefulItems.map((item) => item.kind))].sort();
  const filtered = usefulItems.filter((item) => {
    const matchesKind = kind === "all" || item.kind === kind;
    const haystack = `${item.title} ${item.body} ${item.tags.join(" ")}`.toLowerCase();
    return matchesKind && haystack.includes(query.trim().toLowerCase());
  });

  return (
    <div className="viewScroll lifeListView knowledgeView">
      <header className="lifePageHeader"><div><p>{usefulItems.length} things you have kept</p><h1>Knowledge</h1><span>People, projects, decisions, and ideas distilled from your notes—with the source always attached.</span></div></header>
      <div className="knowledgeTools">
        <label><Icon name="search" /><input aria-label="Search knowledge" value={query} placeholder="Search your knowledge…" onChange={(event) => setQuery(event.target.value)} /></label>
        <div className="knowledgeKindFilters" role="group" aria-label="Knowledge type"><button className={kind === "all" ? "active" : ""} type="button" aria-pressed={kind === "all"} onClick={() => setKind("all")}>All</button>{kinds.map((value) => <button key={value} className={kind === value ? "active" : ""} type="button" aria-pressed={kind === value} onClick={() => setKind(value)}>{value.replaceAll("_", " ")}</button>)}</div>
      </div>
      <section className="knowledgeList">
        {filtered.map((item) => (
          <button key={item.id} type="button" onClick={() => item.provenance.sourceNoteId && void openNote(item.provenance.sourceNoteId)}>
            <span className={`knowledgeKindMark kind-${item.kind}`}>{item.kind.slice(0, 1).toUpperCase()}</span>
            <span><strong>{item.title}</strong><small>{item.body || "No description"}</small></span>
            <span className="knowledgeKindLabel">{item.kind.replaceAll("_", " ")}</span>
            <Icon name="chevron" />
          </button>
        ))}
        {!filtered.length && <div className="lifeEmptyState"><span><Icon name="search" /></span><h2>No matching knowledge</h2><p>Write naturally in Notes, then use Organize to propose reusable people, projects, ideas, and decisions.</p></div>}
      </section>
    </div>
  );
}
