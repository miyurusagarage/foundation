import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent as ReactKeyboardEvent
} from "react";
import { Icon } from "../Icons";
import type { FoundationAppDescriptor } from "./types";
import "./foundation.css";

export interface AppsLauncherProps {
  open: boolean;
  apps: FoundationAppDescriptor[];
  activeAppId?: string;
  onClose: () => void;
  onOpenApp: (appId: string) => void;
  onOpenProject?: (projectId: string) => void;
  onCreateApp?: () => void;
}

function launcherStyle(app: FoundationAppDescriptor) {
  return {
    "--foundation-app-accent": app.theme.accent
  } as CSSProperties;
}

function appMatches(app: FoundationAppDescriptor, query: string) {
  if (!query) return true;
  const haystack = `${app.name} ${app.description} ${app.kind}`.toLowerCase();
  return haystack.includes(query);
}

function focusableElements(root: HTMLElement | null) {
  if (!root) return [];
  return Array.from(
    root.querySelectorAll<HTMLElement>(
      'button:not(:disabled), input:not(:disabled), [href], [tabindex]:not([tabindex="-1"])'
    )
  ).filter((element) => !element.hasAttribute("hidden"));
}

export function AppsLauncher({
  open,
  apps,
  activeAppId,
  onClose,
  onOpenApp,
  onOpenProject,
  onCreateApp
}: AppsLauncherProps) {
  const [query, setQuery] = useState("");
  const dialogRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const restoreFocusRef = useRef<HTMLElement | null>(null);

  useEffect(() => {
    if (!open) return;
    restoreFocusRef.current = document.activeElement instanceof HTMLElement
      ? document.activeElement
      : null;
    setQuery("");
    const frame = window.requestAnimationFrame(() => searchRef.current?.focus());
    return () => {
      window.cancelAnimationFrame(frame);
      restoreFocusRef.current?.focus();
    };
  }, [open]);

  const normalizedQuery = query.trim().toLowerCase();
  const filtered = useMemo(
    () => apps.filter((app) => appMatches(app, normalizedQuery)),
    [apps, normalizedQuery]
  );
  const firstParty = filtered.filter((app) => app.kind === "first_party");
  const installedGenerated = filtered.filter(
    (app) => app.kind === "generated" && app.installed
  );
  const available = filtered.filter(
    (app) => app.kind === "generated" && !app.installed
  );

  if (!open) return null;

  function handleDialogKeyDown(event: ReactKeyboardEvent<HTMLDivElement>) {
    if (event.key === "Escape") {
      event.preventDefault();
      onClose();
      return;
    }
    if (event.key !== "Tab") return;
    const focusable = focusableElements(dialogRef.current);
    if (!focusable.length) return;
    const first = focusable[0];
    const last = focusable[focusable.length - 1];
    if (event.shiftKey && document.activeElement === first) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && document.activeElement === last) {
      event.preventDefault();
      first.focus();
    }
  }

  function handleSearchKeyDown(event: ReactKeyboardEvent<HTMLInputElement>) {
    if (event.key !== "ArrowDown") return;
    const firstResult = dialogRef.current?.querySelector<HTMLElement>(
      "[data-app-launcher-result]"
    );
    if (firstResult) {
      event.preventDefault();
      firstResult.focus();
    }
  }

  function openApp(app: FoundationAppDescriptor) {
    if (app.installed) {
      onOpenApp(app.id);
      onClose();
      return;
    }
    if (app.sourceProjectId && onOpenProject) {
      onOpenProject(app.sourceProjectId);
      onClose();
    }
  }

  return (
    <div
      className="foundationLauncherBackdrop"
      role="presentation"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <div
        className="foundationAppsLauncher"
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby="foundation-apps-title"
        onKeyDown={handleDialogKeyDown}
      >
        <header className="foundationLauncherHeader">
          <div>
            <p className="eyebrow">Foundation</p>
            <h2 id="foundation-apps-title">Apps</h2>
          </div>
          <button
            className="iconButton"
            type="button"
            aria-label="Close apps"
            onClick={onClose}
          >
            <Icon name="x" />
          </button>
        </header>

        <label className="foundationLauncherSearch">
          <Icon name="search" />
          <input
            ref={searchRef}
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            onKeyDown={handleSearchKeyDown}
            placeholder="Find an app…"
          />
          <kbd>esc</kbd>
        </label>

        <div className="foundationLauncherContent">
          <LauncherGroup
            label="First-party"
            apps={firstParty}
            activeAppId={activeAppId}
            onOpen={openApp}
          />
          <LauncherGroup
            label="Your apps"
            apps={installedGenerated}
            activeAppId={activeAppId}
            onOpen={openApp}
          />
          <LauncherGroup
            label="Canvas projects"
            apps={available}
            activeAppId={activeAppId}
            onOpen={openApp}
          />

          {!filtered.length ? (
            <div className="foundationLauncherEmpty">
              <Icon name="search" />
              <strong>No matching apps</strong>
              <span>Try a different name or create one in Canvas.</span>
            </div>
          ) : null}
        </div>

        <footer className="foundationLauncherFooter">
          <span>First-party and generated apps share this Foundation.</span>
          {onCreateApp ? (
            <button className="primaryButton" type="button" onClick={() => {
              onCreateApp();
              onClose();
            }}>
              <Icon name="plus" />
              Create with Canvas
            </button>
          ) : null}
        </footer>
      </div>
    </div>
  );
}

function LauncherGroup({
  label,
  apps,
  activeAppId,
  onOpen
}: {
  label: string;
  apps: FoundationAppDescriptor[];
  activeAppId?: string;
  onOpen: (app: FoundationAppDescriptor) => void;
}) {
  if (!apps.length) return null;
  return (
    <section className="foundationLauncherGroup" aria-label={label}>
      <p>{label}</p>
      <div className="foundationLauncherGrid">
        {apps.map((app) => (
          <button
            type="button"
            key={app.id}
            style={launcherStyle(app)}
            data-app-launcher-result
            className={app.id === activeAppId ? "active" : ""}
            onClick={() => onOpen(app)}
          >
            <span className="foundationLauncherMonogram" aria-hidden="true">
              {app.monogram.slice(0, 2)}
            </span>
            <span className="foundationLauncherAppCopy">
              <strong>{app.name}</strong>
              <small>{app.description}</small>
            </span>
            <span className={`foundationLauncherStatus ${app.installed ? "installed" : "available"}`}>
              {app.installed ? app.kind === "first_party" ? "Built in" : "Installed" : "Open in Canvas"}
            </span>
          </button>
        ))}
      </div>
    </section>
  );
}
