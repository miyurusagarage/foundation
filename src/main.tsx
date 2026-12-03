import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { AppErrorBoundary } from "./AppErrorBoundary";
import { NowPipWindow } from "./NowCanvas";
import { QuickCaptureWindow } from "./QuickCaptureWindow";
import "./styles.css";

const windowKind = new URLSearchParams(window.location.search).get("window");
const isQuickCaptureWindow = windowKind === "quick-capture";
const isNowPipWindow = windowKind === "now-pip";
if (isQuickCaptureWindow || isNowPipWindow) document.documentElement.dataset.window = windowKind!;

// Appearance preferences become attributes so styles.css defines each theme once.
const darkAppearance = window.matchMedia("(prefers-color-scheme: dark)");
const reducedTransparency = window.matchMedia("(prefers-reduced-transparency: reduce)");
const syncAppearance = () => {
  document.documentElement.dataset.theme = darkAppearance.matches ? "dark" : "light";
  document.documentElement.dataset.reduceTransparency = reducedTransparency.matches ? "true" : "false";
};
syncAppearance();
darkAppearance.addEventListener?.("change", syncAppearance);
reducedTransparency.addEventListener?.("change", syncAppearance);

// Cmd/Ctrl+R reloads the current frontend. A normal packaged launch reloads its
// embedded UI and local state; a packaged `--live-ui` launch reloads Vite's current
// source. A dirty note triggers the existing beforeunload guard first.
window.addEventListener("keydown", (event) => {
  if ((event.metaKey || event.ctrlKey) && !event.altKey && (event.key === "r" || event.key === "R")) {
    event.preventDefault();
    if (isQuickCaptureWindow || isNowPipWindow) return;
    window.location.reload();
  }
});

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <AppErrorBoundary>
      {isQuickCaptureWindow ? <QuickCaptureWindow /> : isNowPipWindow ? <NowPipWindow /> : <App />}
    </AppErrorBoundary>
  </StrictMode>
);
