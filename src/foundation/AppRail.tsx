import type { CSSProperties } from "react";
import { Icon } from "../Icons";
import type { FoundationAppDescriptor } from "./types";
import "./foundation.css";

export interface AppRailProps {
  apps: FoundationAppDescriptor[];
  activeAppId: string;
  launcherOpen?: boolean;
  onOpenApp: (appId: string) => void;
  onOpenLauncher: () => void;
}

function appStyle(app: FoundationAppDescriptor) {
  return {
    "--foundation-app-accent": app.theme.accent
  } as CSSProperties;
}

export function AppRail({
  apps,
  activeAppId,
  launcherOpen = false,
  onOpenApp,
  onOpenLauncher
}: AppRailProps) {
  const visibleApps = apps.filter((app) => app.pinned && app.installed);

  return (
    <nav className="foundationAppRail" aria-label="Foundation apps">
      <button
        className="foundationHomeMark"
        type="button"
        aria-label="Open Apps"
        aria-expanded={launcherOpen}
        onClick={onOpenLauncher}
      >
        <span aria-hidden="true">F</span>
        <span className="appRailTooltip">Foundation apps</span>
      </button>

      <div className="foundationPinnedApps">
        {visibleApps.map((app) => {
          const active = app.id === activeAppId;
          return (
            <button
              className={`foundationAppRailButton${active ? " active" : ""}`}
              type="button"
              key={app.id}
              style={appStyle(app)}
              aria-label={`Open ${app.name}`}
              aria-current={active ? "page" : undefined}
              onClick={() => onOpenApp(app.id)}
            >
              <span className="foundationAppMonogram" aria-hidden="true">
                {app.monogram.slice(0, 2)}
              </span>
              <span className="appRailTooltip">
                {app.name}
                {app.kind === "generated" ? <small>Foundation app</small> : null}
              </span>
            </button>
          );
        })}
      </div>

      <button
        className={`foundationAppsButton${launcherOpen ? " active" : ""}`}
        type="button"
        aria-label="Open all apps"
        aria-expanded={launcherOpen}
        onClick={onOpenLauncher}
      >
        <Icon name="plus" />
        <span className="appRailTooltip">All apps</span>
      </button>
    </nav>
  );
}
