import { useEffect, useMemo, useRef, useState } from "react";
import { Icon } from "../Icons";
import type {
    CanvasProject,
    CanvasRelease,
    FoundationCapabilityRequest
} from "../foundation/types";
import "./canvas.css";

export interface CanvasInstallDialogProps {
  open: boolean;
  project: CanvasProject;
  release: CanvasRelease;
  busy?: boolean;
  error?: string;
  onClose: () => void;
  onConfirm: (capabilityIds: string[]) => void | Promise<void>;
}

function riskIcon(capability: FoundationCapabilityRequest) {
  if (capability.risk === "execute") return "terminal";
  if (capability.risk === "write") return "code";
  return "shield";
}

export function CanvasInstallDialog({
  open,
  project,
  release,
  busy = false,
  error,
  onClose,
  onConfirm
}: CanvasInstallDialogProps) {
  const requests = release.requestedCapabilities ?? project.manifest.requestedCapabilities;
  const releaseId = release.id;
  const requiredIds = useMemo(
    () => requests.filter((entry) => entry.required !== false).map((entry) => entry.id),
    [requests]
  );
  const requestedIds = useMemo(
    () => new Set(requests.map((entry) => entry.id)),
    [requests]
  );
  const initialIds = useMemo(() => {
    const ids = new Set(requiredIds);
    for (const grant of project.installation?.grants ?? []) {
      if (requestedIds.has(grant.id)) ids.add(grant.id);
    }
    return ids;
  }, [project.installation?.grants, requestedIds, requiredIds]);
  const [selected, setSelected] = useState<Set<string>>(() => new Set(initialIds));
  const dialogRef = useRef<HTMLDivElement>(null);
  const restoreFocusRef = useRef<HTMLElement | null>(null);

  useEffect(() => {
    if (!open) return;
    setSelected(new Set(initialIds));
    restoreFocusRef.current = document.activeElement instanceof HTMLElement
      ? document.activeElement
      : null;
    const frame = window.requestAnimationFrame(() => {
      dialogRef.current?.querySelector<HTMLElement>("button, input")?.focus();
    });
    return () => {
      window.cancelAnimationFrame(frame);
      restoreFocusRef.current?.focus();
    };
  }, [initialIds, open, releaseId]);

  if (!open) return null;

  function toggle(capability: FoundationCapabilityRequest) {
    if (capability.required !== false) return;
    setSelected((current) => {
      const next = new Set(current);
      if (next.has(capability.id)) next.delete(capability.id);
      else next.add(capability.id);
      return next;
    });
  }

  const managing = project.installation?.releaseId === releaseId;
  const updating = Boolean(project.installation) && !managing;
  const rollingBack = updating && releaseId !== project.latestReleaseId;

  return (
    <div
      className="canvasDialogBackdrop"
      role="presentation"
      onMouseDown={(event) => {
        if (!busy && event.target === event.currentTarget) onClose();
      }}
    >
      <div
        className="canvasInstallDialog"
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby="canvas-install-title"
        onKeyDown={(event) => {
          if (event.key === "Escape" && !busy) {
            event.preventDefault();
            onClose();
          }
        }}
      >
        <header>
          <div className="canvasInstallIdentity">
            <span style={{ background: project.theme.accent }}>{project.monogram}</span>
            <div>
              <p>
                {managing
                  ? "Manage app permissions"
                  : rollingBack
                    ? "Roll back Foundation app"
                    : updating
                    ? "Update Foundation app"
                    : "Install Foundation app"}
              </p>
              <h2 id="canvas-install-title">{project.name}</h2>
            </div>
          </div>
          <button
            className="iconButton"
            type="button"
            aria-label={managing ? "Close permission management" : "Close installation"}
            disabled={busy}
            onClick={onClose}
          >
            <Icon name="x" />
          </button>
        </header>

        <div className="canvasInstallCopy">
          <strong>
            {managing
              ? "Review and change what this installed app can access."
              : "Review what this app can access."}
          </strong>
          {managing ? (
            <p>
              Applying changes reinstalls release <code>{releaseId}</code> with this
              selection. Cleared optional permissions are revoked immediately;
              required permissions cannot be removed while the app remains installed.
            </p>
          ) : rollingBack ? (
            <p>
              Rollback activates immutable release <code>{releaseId}</code> only after
              this capability review. The currently installed release keeps running
              if activation fails.
            </p>
          ) : (
            <p>
              Release <code>{releaseId}</code> runs in a sandbox. Foundation grants
              only the capabilities listed below.
            </p>
          )}
        </div>

        <div className="canvasCapabilityList">
          {requests.length ? requests.map((capability) => {
            const required = capability.required !== false;
            const checked = selected.has(capability.id);
            return (
              <label key={capability.id} className={`canvasCapabilityRow risk-${capability.risk}`}>
                <input
                  type="checkbox"
                  checked={checked}
                  disabled={required || busy}
                  onChange={() => toggle(capability)}
                />
                <span className="canvasCapabilityIcon">
                  <Icon name={riskIcon(capability)} />
                </span>
                <span>
                  <strong>{capability.label}</strong>
                  <small>{capability.description}</small>
                  {capability.scopes?.length ? (
                    <code>{capability.scopes.join(" · ")}</code>
                  ) : null}
                </span>
                <b>{required ? "Required" : capability.risk}</b>
              </label>
            );
          }) : (
            <div className="canvasNoCapabilities">
              <Icon name="shield" />
              This app requests no Foundation capabilities.
            </div>
          )}
        </div>

        {error ? <p className="canvasDialogError" role="alert">{error}</p> : null}

        <footer>
          <span>
            <Icon name="shield" />
            App code cannot access Docket or local files directly.
          </span>
          <div>
            <button className="ghostButton" type="button" disabled={busy} onClick={onClose}>
              Cancel
            </button>
            <button
              className="primaryButton"
              type="button"
              disabled={busy}
              onClick={() => void onConfirm(Array.from(selected))}
            >
              <Icon name={busy || rollingBack ? "refresh" : managing ? "shield" : "download"} />
              {busy
                ? managing ? "Applying…" : rollingBack ? "Rolling back…" : "Installing…"
                : managing
                  ? "Apply changes"
                  : rollingBack
                    ? "Roll back app"
                    : updating ? "Install update" : "Install app"}
            </button>
          </div>
        </footer>
      </div>
    </div>
  );
}
