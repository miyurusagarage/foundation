import { useEffect, useRef, useState, type FormEvent } from "react";
import { Icon } from "../Icons";
import "./canvas.css";

export interface CanvasCreateProjectInput {
  name: string;
  description: string;
}

export interface CanvasCreateDialogProps {
  open: boolean;
  busy?: boolean;
  error?: string;
  onClose: () => void;
  onConfirm: (
    input: CanvasCreateProjectInput
  ) => void | Promise<void>;
}

const DEFAULT_DESCRIPTION =
  "A persistent app built and hosted inside Foundation.";

export function CanvasCreateDialog({
  open,
  busy = false,
  error,
  onClose,
  onConfirm
}: CanvasCreateDialogProps) {
  const [name, setName] = useState("");
  const [description, setDescription] = useState(DEFAULT_DESCRIPTION);
  const nameRef = useRef<HTMLInputElement>(null);
  const restoreFocusRef = useRef<HTMLElement | null>(null);

  useEffect(() => {
    if (!open) return;
    setName("");
    setDescription(DEFAULT_DESCRIPTION);
    restoreFocusRef.current = document.activeElement instanceof HTMLElement
      ? document.activeElement
      : null;
    const frame = window.requestAnimationFrame(() => nameRef.current?.focus());
    return () => {
      window.cancelAnimationFrame(frame);
      restoreFocusRef.current?.focus();
    };
  }, [open]);

  if (!open) return null;

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const trimmedName = name.trim();
    if (!trimmedName || busy) return;
    void onConfirm({
      name: trimmedName,
      description: description.trim() || DEFAULT_DESCRIPTION
    });
  }

  return (
    <div
      className="canvasDialogBackdrop"
      role="presentation"
      onMouseDown={(event) => {
        if (!busy && event.target === event.currentTarget) onClose();
      }}
    >
      <form
        className="canvasInstallDialog canvasCreateDialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="canvas-create-title"
        onSubmit={submit}
        onKeyDown={(event) => {
          if (event.key === "Escape" && !busy) {
            event.preventDefault();
            onClose();
          }
        }}
      >
        <header>
          <div className="canvasInstallIdentity">
            <span className="canvasCreateMonogram">C</span>
            <div>
              <p>Canvas project</p>
              <h2 id="canvas-create-title">Create Foundation app</h2>
            </div>
          </div>
          <button
            className="iconButton"
            type="button"
            aria-label="Close new app"
            disabled={busy}
            onClick={onClose}
          >
            <Icon name="x" />
          </button>
        </header>

        <div className="canvasCreateFields">
          <p>
            Start with a private HTML, CSS, and JavaScript app. You can review
            its capabilities before installing a release.
          </p>
          <label>
            <span>App name</span>
            <input
              ref={nameRef}
              value={name}
              disabled={busy}
              maxLength={80}
              placeholder="Research dashboard"
              autoComplete="off"
              onChange={(event) => setName(event.target.value)}
            />
          </label>
          <label>
            <span>Description</span>
            <textarea
              value={description}
              disabled={busy}
              maxLength={280}
              rows={3}
              onChange={(event) => setDescription(event.target.value)}
            />
          </label>
        </div>

        {error ? <p className="canvasDialogError" role="alert">{error}</p> : null}

        <footer>
          <span>
            <Icon name="shield" />
            No capabilities are granted until you build and install.
          </span>
          <div>
            <button
              className="ghostButton"
              type="button"
              disabled={busy}
              onClick={onClose}
            >
              Cancel
            </button>
            <button
              className="primaryButton"
              type="submit"
              disabled={busy || !name.trim()}
            >
              <Icon name={busy ? "refresh" : "plus"} />
              {busy ? "Creating…" : "Create app"}
            </button>
          </div>
        </footer>
      </form>
    </div>
  );
}
