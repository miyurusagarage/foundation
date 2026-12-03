import { useCallback, useEffect, useRef, useState, type CSSProperties, type PointerEvent as ReactPointerEvent } from "react";
import { docket, onNowState, publishNowState } from "./bridge";
import { Icon } from "./Icons";
import type { KnowledgeItem } from "./types";
import "./now.css";

// Now is the short list of things in flight, with one of them picked as the
// current focus. Switching is always a click, so it is never accidental.
export const NOW_LIMIT = 5;
const NOW_COLORS = ["coral", "sun", "mint", "sky", "grape"] as const;
const NOW_STORAGE_KEY = "docket.now";

type NowColor = (typeof NOW_COLORS)[number];
// Positions are fractions of the canvas, so the layout survives resizing.
export type NowItem = { taskId: string; title: string; color: NowColor; x: number; y: number };
export type NowState = { items: NowItem[]; activeId: string; activeSince: string };
export type NowPlacement = "added" | "moved" | "full";
export type NowController = ReturnType<typeof useNowState>;

const EMPTY_NOW: NowState = { items: [], activeId: "", activeSince: "" };
// Matches now.css: bubbles keep this far from the canvas edges and from each other.
const NOW_EDGE_X = 96;
const NOW_EDGE_Y = 92;
const NOW_SPACING = 160;

function clampFraction(value: unknown) {
  return typeof value === "number" && Number.isFinite(value) ? Math.min(1, Math.max(0, value)) : 0.5;
}

function normalizeNowState(value: unknown): NowState {
  if (!value || typeof value !== "object") return EMPTY_NOW;
  const candidate = value as Partial<NowState>;
  const items = (Array.isArray(candidate.items) ? candidate.items : [])
    .filter((item): item is NowItem => Boolean(item) && typeof item.taskId === "string" && typeof item.title === "string")
    .slice(0, NOW_LIMIT)
    .map((item) => ({
      taskId: item.taskId,
      title: item.title,
      color: NOW_COLORS.includes(item.color) ? item.color : NOW_COLORS[0],
      x: clampFraction(item.x),
      y: clampFraction(item.y)
    }));
  const activeId = typeof candidate.activeId === "string" && items.some((item) => item.taskId === candidate.activeId) ? candidate.activeId : "";
  return { items, activeId, activeSince: activeId && typeof candidate.activeSince === "string" ? candidate.activeSince : "" };
}

function readNowState() {
  try {
    return normalizeNowState(JSON.parse(localStorage.getItem(NOW_STORAGE_KEY) ?? "null"));
  } catch {
    return EMPTY_NOW;
  }
}

function writeNowState(state: NowState) {
  try {
    localStorage.setItem(NOW_STORAGE_KEY, JSON.stringify(state));
  } catch { /* Other windows still receive the change event. */ }
  publishNowState(state);
}

// A drop lands where it was let go, or on the nearest spot that does not cover another bubble.
function openSpot(others: NowItem[], x: number, y: number, width: number, height: number) {
  const fit = (value: number, edge: number, size: number) => Math.min(Math.max(value, edge / size), 1 - edge / size);
  const clear = (cx: number, cy: number) => others.every((item) => Math.hypot((fit(item.x, NOW_EDGE_X, width) - cx) * width, (fit(item.y, NOW_EDGE_Y, height) - cy) * height) >= NOW_SPACING);
  const start = { x: fit(x, NOW_EDGE_X, width), y: fit(y, NOW_EDGE_Y, height) };
  if (clear(start.x, start.y)) return start;
  for (let ring = 1; ring <= 12; ring += 1) {
    for (let step = 0; step < 16; step += 1) {
      const angle = (step / 16) * Math.PI * 2;
      const candidate = {
        x: fit(start.x + (Math.cos(angle) * ring * 32) / width, NOW_EDGE_X, width),
        y: fit(start.y + (Math.sin(angle) * ring * 32) / height, NOW_EDGE_Y, height)
      };
      if (clear(candidate.x, candidate.y)) return candidate;
    }
  }
  return start;
}

// Finished or deleted tasks leave Now on their own, and renamed ones keep their new title.
function reconcileNowState(current: NowState, openTasks: KnowledgeItem[]) {
  const titles = new Map(openTasks.map((task) => [task.id, task.title]));
  const items = current.items
    .filter((item) => titles.has(item.taskId))
    .map((item) => (titles.get(item.taskId) === item.title ? item : { ...item, title: titles.get(item.taskId)! }));
  const unchanged = items.length === current.items.length && items.every((item, index) => item === current.items[index]);
  return unchanged ? current : normalizeNowState({ ...current, items });
}

/**
 * Shared by the main window and the picture-in-picture window. Every change is
 * saved locally and broadcast, so both windows always show the same focus.
 * Pass the open tasks (or null until they load) to keep items current.
 */
export function useNowState(openTasks: KnowledgeItem[] | null) {
  const [state, setState] = useState(readNowState);
  const stateRef = useRef(state);

  const adopt = useCallback((next: NowState) => {
    stateRef.current = next;
    setState(next);
  }, []);

  const update = useCallback((recipe: (current: NowState) => NowState) => {
    const next = recipe(stateRef.current);
    if (next === stateRef.current) return;
    adopt(next);
    writeNowState(next);
  }, [adopt]);

  useEffect(() => {
    const reread = () => adopt(readNowState());
    const onStorage = (event: StorageEvent) => {
      if (event.key === NOW_STORAGE_KEY) reread();
    };
    window.addEventListener("storage", onStorage);
    window.addEventListener("focus", reread);
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void onNowState((next) => adopt(normalizeNowState(next))).then((stop) => {
      if (disposed) stop();
      else unlisten = stop;
    });
    return () => {
      disposed = true;
      unlisten?.();
      window.removeEventListener("storage", onStorage);
      window.removeEventListener("focus", reread);
    };
  }, [adopt]);

  useEffect(() => {
    if (openTasks) update((current) => reconcileNowState(current, openTasks));
  }, [openTasks, update]);

  // x and y are fractions of a canvas that is width × height pixels.
  const place = useCallback((task: KnowledgeItem, x: number, y: number, width: number, height: number): NowPlacement => {
    const current = stateRef.current;
    const spot = openSpot(current.items.filter((item) => item.taskId !== task.id), x, y, width, height);
    if (current.items.some((item) => item.taskId === task.id)) {
      update(() => ({ ...current, items: current.items.map((item) => item.taskId === task.id ? { ...item, ...spot } : item) }));
      return "moved";
    }
    if (current.items.length >= NOW_LIMIT) return "full";
    const color = NOW_COLORS.find((candidate) => !current.items.some((item) => item.color === candidate)) ?? NOW_COLORS[0];
    update(() => ({ ...current, items: [...current.items, { taskId: task.id, title: task.title, color, ...spot }] }));
    return "added";
  }, [update]);

  const move = useCallback((taskId: string, x: number, y: number) => {
    update((current) => ({ ...current, items: current.items.map((item) => item.taskId === taskId ? { ...item, x: clampFraction(x), y: clampFraction(y) } : item) }));
  }, [update]);

  const remove = useCallback((taskId: string) => {
    update((current) => normalizeNowState({ ...current, items: current.items.filter((item) => item.taskId !== taskId) }));
  }, [update]);

  // Picking the current focus again pauses it.
  const pick = useCallback((taskId: string) => {
    update((current) => current.activeId === taskId
      ? { ...current, activeId: "", activeSince: "" }
      : { ...current, activeId: taskId, activeSince: new Date().toISOString() });
  }, [update]);

  return { state, place, move, remove, pick };
}

function useClock(running: boolean) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (!running) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 15_000);
    return () => window.clearInterval(timer);
  }, [running]);
  return now;
}

function focusDuration(since: string, now: number) {
  const minutes = Math.floor((now - Date.parse(since)) / 60_000);
  if (!(minutes >= 1)) return "Just started";
  if (minutes < 60) return `${minutes} min`;
  const hours = Math.floor(minutes / 60);
  return minutes % 60 ? `${hours} h ${minutes % 60} min` : `${hours} h`;
}

type BubbleDrag = { taskId: string; pointerId: number; startX: number; startY: number; moved: boolean; x: number; y: number };

export function NowCanvas({ now, dropState, finish }: {
  now: NowController;
  dropState: "" | "add" | "full";
  finish: (taskId: string) => void;
}) {
  const { state, move, remove, pick } = now;
  const canvasRef = useRef<HTMLElement>(null);
  const dragRef = useRef<BubbleDrag | null>(null);
  // A bubble drag ends with a click on the bubble; this keeps that click from switching focus.
  const suppressClickRef = useRef(false);
  const clock = useClock(Boolean(state.activeId));

  function beginBubbleDrag(event: ReactPointerEvent<HTMLButtonElement>, taskId: string) {
    if (event.button !== 0 || !event.isPrimary) return;
    dragRef.current = { taskId, pointerId: event.pointerId, startX: event.clientX, startY: event.clientY, moved: false, x: 0, y: 0 };
    try { event.currentTarget.setPointerCapture(event.pointerId); } catch { /* Pointer capture is best-effort on older WebKit. */ }
  }

  function moveBubble(event: ReactPointerEvent<HTMLButtonElement>) {
    const drag = dragRef.current;
    const canvas = canvasRef.current;
    if (!drag || drag.pointerId !== event.pointerId || !canvas) return;
    if (!drag.moved && Math.hypot(event.clientX - drag.startX, event.clientY - drag.startY) < 5) return;
    drag.moved = true;
    const bounds = canvas.getBoundingClientRect();
    drag.x = Math.min(1, Math.max(0, (event.clientX - bounds.left) / bounds.width));
    drag.y = Math.min(1, Math.max(0, (event.clientY - bounds.top) / bounds.height));
    // Follow the pointer without re-rendering; the position is saved once on release.
    const bubble = event.currentTarget.parentElement!;
    bubble.classList.add("moving");
    bubble.style.setProperty("--x", `${drag.x * 100}%`);
    bubble.style.setProperty("--y", `${drag.y * 100}%`);
  }

  function endBubbleDrag(event: ReactPointerEvent<HTMLButtonElement>, cancelled = false) {
    const drag = dragRef.current;
    if (!drag || drag.pointerId !== event.pointerId) return;
    dragRef.current = null;
    try { event.currentTarget.releasePointerCapture(event.pointerId); } catch { /* Already released. */ }
    if (!drag.moved) return;
    event.currentTarget.parentElement!.classList.remove("moving");
    suppressClickRef.current = true;
    window.setTimeout(() => { suppressClickRef.current = false; }, 400);
    if (!cancelled) move(drag.taskId, drag.x, drag.y);
  }

  const className = [
    "nowCanvas",
    state.items.length ? "" : "empty",
    state.activeId ? "focused" : "",
    dropState ? `drop-${dropState}` : ""
  ].filter(Boolean).join(" ");

  return (
    <section ref={canvasRef} className={className} aria-label="Now">
      <header className="nowCanvasLabel"><strong>Now</strong><span>{state.items.length}/{NOW_LIMIT}</span></header>
      {state.items.map((item, index) => {
        const active = item.taskId === state.activeId;
        return (
          <div
            key={item.taskId}
            className={`nowBubble now-${item.color} ${active ? "active" : ""}`}
            style={{ "--x": `${item.x * 100}%`, "--y": `${item.y * 100}%`, "--bob-delay": `${index * -1.3}s` } as CSSProperties}
          >
            <button
              className="nowBubbleBody"
              type="button"
              aria-pressed={active}
              title={active ? "Click to pause · drag to move" : "Click to focus · drag to move"}
              onPointerDown={(event) => beginBubbleDrag(event, item.taskId)}
              onPointerMove={moveBubble}
              onPointerUp={(event) => endBubbleDrag(event)}
              onPointerCancel={(event) => endBubbleDrag(event, true)}
              onClick={() => {
                if (suppressClickRef.current) {
                  suppressClickRef.current = false;
                  return;
                }
                pick(item.taskId);
              }}
            >
              <strong>{item.title}</strong>
              {active && <span>{focusDuration(state.activeSince, clock)}</span>}
            </button>
            {active && <button className="nowBubbleDone" type="button" aria-label={`Finish ${item.title}`} title="Done" onClick={() => finish(item.taskId)}><Icon name="tick" /></button>}
            <button className="nowBubbleRemove" type="button" aria-label={`Take ${item.title} off Now`} title="Take off Now" onClick={() => remove(item.taskId)}><Icon name="x" /></button>
          </div>
        );
      })}
      {!state.items.length && !dropState && <div className="nowCanvasEmpty"><span><Icon name="plus" /></span><p>Drag tasks here</p></div>}
      {dropState && <p className="nowCanvasDropHint">{dropState === "full" ? `Full · ${NOW_LIMIT} max` : "Drop it here"}</p>}
      {state.items.length > 0 && !state.activeId && !dropState && <p className="nowCanvasHint">Pick one to focus on</p>}
    </section>
  );
}

export function NowPipWindow() {
  const { state, pick } = useNowState(null);
  const active = state.items.find((item) => item.taskId === state.activeId);
  const others = state.items.filter((item) => item !== active);
  const clock = useClock(Boolean(active));

  return (
    <main className="nowPip">
      <header data-tauri-drag-region>
        <strong data-tauri-drag-region>Now</strong>
        <button type="button" aria-label="Open Foundation" title="Open Foundation" onClick={() => void docket.restoreMainWindow()}><Icon name="external" /></button>
      </header>
      {active ? (
        <button className={`nowPipActive now-${active.color}`} type="button" aria-pressed="true" title="Click to pause" onClick={() => pick(active.taskId)}>
          <strong>{active.title}</strong>
          <span>{focusDuration(state.activeSince, clock)}</span>
        </button>
      ) : (
        <p className="nowPipIdle" data-tauri-drag-region>{state.items.length ? "Pick one to focus on" : "Nothing on Now"}</p>
      )}
      {others.length > 0 && (
        <div className="nowPipChoices">
          {others.map((item) => (
            <button key={item.taskId} className={`nowPipChoice now-${item.color}`} type="button" title={`Switch to ${item.title}`} onClick={() => pick(item.taskId)}>
              {item.title}
            </button>
          ))}
        </div>
      )}
    </main>
  );
}
