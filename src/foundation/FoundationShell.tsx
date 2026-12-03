import { useLayoutEffect, type ReactNode } from "react";
import { AppRail } from "./AppRail";
import { AppsLauncher } from "./AppsLauncher";
import type { FoundationAppDescriptor } from "./types";
import "./foundation.css";

export interface FoundationShellProps {
  apps: FoundationAppDescriptor[];
  activeAppId: string;
  titlePath: string[];
  sidebar?: ReactNode;
  topbar?: ReactNode;
  children: ReactNode;
  launcherOpen: boolean;
  runtimeLabel?: string;
  runtimeReady?: boolean;
  previewTrafficLights?: boolean;
  onOpenApp: (appId: string) => void;
  onOpenLauncher: () => void;
  onCloseLauncher: () => void;
  onOpenProject?: (projectId: string) => void;
  onCreateApp?: () => void;
}

// Apps supply one accent. It goes on the root element so dialogs and popovers
// portaled outside the shell share it; styles.css derives every other shade.
function useAppAccent(app?: FoundationAppDescriptor) {
  const accent = app?.theme.accent;
  useLayoutEffect(() => {
    if (!accent) return;
    const root = document.documentElement.style;
    const foreground = contrastForeground(accent);
    root.setProperty("--accent", accent);
    root.setProperty("--accent-fg", foreground);
    root.setProperty("--foundation-app-accent-fg", foreground);
    return () => {
      root.removeProperty("--accent");
      root.removeProperty("--accent-fg");
      root.removeProperty("--foundation-app-accent-fg");
    };
  }, [accent]);
}

function contrastForeground(color: string) {
  const match = color.trim().match(/^#([\da-f]{3}|[\da-f]{6})$/i);
  if (!match) return "#ffffff";
  const hex = match[1].length === 3
    ? match[1].split("").map((character) => character + character).join("")
    : match[1];
  const channels = [0, 2, 4].map((offset) => Number.parseInt(hex.slice(offset, offset + 2), 16) / 255);
  const luminance = channels
    .map((channel) => channel <= .04045 ? channel / 12.92 : ((channel + .055) / 1.055) ** 2.4)
    .reduce((total, channel, index) => total + channel * [.2126, .7152, .0722][index], 0);
  const whiteContrast = 1.05 / (luminance + .05);
  const inkLuminance = .006;
  const inkContrast = (luminance + .05) / (inkLuminance + .05);
  return inkContrast > whiteContrast ? "#111318" : "#ffffff";
}

export function FoundationShell({
  apps,
  activeAppId,
  titlePath,
  sidebar,
  topbar,
  children,
  launcherOpen,
  runtimeLabel = "Local desktop",
  runtimeReady = true,
  previewTrafficLights = false,
  onOpenApp,
  onOpenLauncher,
  onCloseLauncher,
  onOpenProject,
  onCreateApp
}: FoundationShellProps) {
  const activeApp = apps.find((app) => app.id === activeAppId);
  useAppAccent(activeApp);

  return (
    <div
      className="foundationShell"
      data-active-app={activeAppId}
    >
      <header className="foundationWindowBar" data-tauri-drag-region="deep">
        <div className="foundationTrafficLights" aria-hidden="true">
          {previewTrafficLights ? <><span /><span /><span /></> : null}
        </div>
        <div className="foundationWindowTitle">
          <span className="foundationWindowMark">F</span>
          <strong>Foundation</strong>
          {titlePath.map((part, index) => (
            <span className="foundationTitlePart" key={`${part}_${index}`}>
              <i aria-hidden="true">/</i>
              {part}
            </span>
          ))}
        </div>
        {runtimeReady ? <span /> : (
          <div className="runtimePill">
            <span />
            {runtimeLabel}
          </div>
        )}
      </header>

      <div className={`foundationBody ${sidebar ? "withSidebar" : "withoutSidebar"}`}>
        <AppRail
          apps={apps}
          activeAppId={activeAppId}
          launcherOpen={launcherOpen}
          onOpenApp={onOpenApp}
          onOpenLauncher={onOpenLauncher}
        />
        {sidebar ? <aside className="foundationAppSidebar">{sidebar}</aside> : null}
        <main className={`foundationMainSurface ${topbar ? "" : "withoutTopbar"}`}>
          {topbar ? <div className="foundationAppTopbar">{topbar}</div> : null}
          <div className="foundationAppContent">{children}</div>
        </main>
      </div>

      <AppsLauncher
        open={launcherOpen}
        apps={apps}
        activeAppId={activeAppId}
        onClose={onCloseLauncher}
        onOpenApp={onOpenApp}
        onOpenProject={onOpenProject}
        onCreateApp={onCreateApp}
      />
    </div>
  );
}
