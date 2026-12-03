import { useEffect, useRef, useState } from "react";
import { docket } from "./bridge";
import type { QuickCaptureShortcutInfo } from "./types";

export function QuickCaptureWindow() {
  const [draft, setDraft] = useState("");
  const [saving, setSaving] = useState(false);
  const [saved, setSaved] = useState(false);
  const [error, setError] = useState("");
  const [showVersion, setShowVersion] = useState(0);
  const [shortcut, setShortcut] = useState<QuickCaptureShortcutInfo>({
    shortcut: "",
    label: "⌘⇧Space",
    usesRequestedSequence: false
  });
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const hideTimerRef = useRef<number | null>(null);

  useEffect(() => {
    void docket.quickCaptureShortcutInfo()
      .then(setShortcut)
      .catch((cause) => setError(errorMessage(cause)));
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void docket.onQuickCapture(() => {
      if (hideTimerRef.current !== null) {
        window.clearTimeout(hideTimerRef.current);
        hideTimerRef.current = null;
      }
      setSaved(false);
      setError("");
      setShowVersion((version) => version + 1);
    }).then((nextUnlisten) => {
      if (disposed) nextUnlisten();
      else unlisten = nextUnlisten;
    }).catch((cause) => setError(errorMessage(cause)));
    return () => {
      disposed = true;
      unlisten?.();
      if (hideTimerRef.current !== null) window.clearTimeout(hideTimerRef.current);
    };
  }, []);

  useEffect(() => {
    const frame = window.requestAnimationFrame(() => inputRef.current?.focus());
    return () => window.cancelAnimationFrame(frame);
  }, [showVersion]);

  useEffect(() => {
    if (!draft.trim()) return;
    const warn = (event: BeforeUnloadEvent) => {
      event.preventDefault();
      event.returnValue = "";
    };
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [draft]);

  async function close(discard: boolean) {
    if (saving) return;
    setError("");
    try {
      await docket.hideQuickCapture();
      if (discard) setDraft("");
    } catch (cause) {
      setError(errorMessage(cause));
    }
  }

  async function submit() {
    const capture = draft.trim();
    if (!capture || saving) return;
    setSaving(true);
    setError("");
    try {
      await docket.captureToInbox(capture);
      setDraft("");
      setSaved(true);
      hideTimerRef.current = window.setTimeout(() => {
        hideTimerRef.current = null;
        void docket.hideQuickCapture()
          .then(() => setSaved(false))
          .catch((cause) => {
            setSaved(false);
            setError(`The capture was saved, but this window could not close: ${errorMessage(cause)}`);
          });
      }, 1_000);
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setSaving(false);
    }
  }

  if (saved) {
    return (
      <main className="quickCaptureWindowRoot success">
        <section className="quickCaptureSuccess" role="status" aria-live="polite">
          <span aria-hidden="true">✓</span>
          <div><strong>Added to Inbox</strong><small>Saved locally</small></div>
        </section>
      </main>
    );
  }

  return (
    <main className="quickCaptureWindowRoot">
      <form className="quickCaptureOverlay" role="dialog" aria-labelledby="quick-capture-title" onSubmit={(event) => {
        event.preventDefault();
        void submit();
      }}>
        <header data-tauri-drag-region="deep">
          <div>
            <p className="eyebrow">Docket quick capture</p>
            <h1 id="quick-capture-title">Add to Inbox</h1>
          </div>
          <kbd>{shortcut.label}</kbd>
        </header>
        {shortcut.detail && <p className="quickCaptureShortcutDetail">{shortcut.detail}</p>}
        <textarea
          ref={inputRef}
          value={draft}
          maxLength={4_000}
          placeholder="What do you want to remember?"
          aria-label="Quick note"
          onChange={(event) => setDraft(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Escape") {
              event.preventDefault();
              void close(true);
            } else if ((event.metaKey || event.ctrlKey) && event.key === "Enter") {
              event.preventDefault();
              void submit();
            }
          }}
        />
        {error && <p className="quickCaptureError" role="alert">{error}</p>}
        <footer>
          <span>Saved as a bullet in the Inbox note</span>
          <div>
            <button type="button" className="secondaryButton" onClick={() => void close(true)} disabled={saving}>Cancel</button>
            <button type="submit" className="primaryButton" disabled={saving || !draft.trim()}>
              {saving ? "Adding…" : "Add to Inbox"} <kbd>⌘↵</kbd>
            </button>
          </div>
        </footer>
      </form>
    </main>
  );
}

function errorMessage(error: unknown) {
  return error instanceof Error ? error.message : String(error);
}
