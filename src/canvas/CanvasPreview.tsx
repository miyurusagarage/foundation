import { useEffect, useState } from "react";
import { Icon } from "../Icons";
import { GeneratedAppHost } from "../foundation/GeneratedAppHost";
import type {
  CanvasProject,
  FoundationCapabilityGrant,
  GeneratedAppBundle,
  GeneratedAppRequestContext
} from "../foundation/types";
import "./canvas.css";
import { Dropdown } from "../Dropdown";

type PreviewViewport = "responsive" | "desktop" | "mobile";

export interface CanvasPreviewProps {
  project: CanvasProject;
  bundle?: GeneratedAppBundle;
  grants?: FoundationCapabilityGrant[];
  onRequest?: (context: GeneratedAppRequestContext) => Promise<unknown> | unknown;
}

export function CanvasPreview({
  project,
  bundle,
  grants = [],
  onRequest
}: CanvasPreviewProps) {
  const [viewport, setViewport] = useState<PreviewViewport>("responsive");
  const [route, setRoute] = useState(project.manifest.routes[0]?.path ?? "/");
  const [reloadKey, setReloadKey] = useState(0);

  useEffect(() => {
    setRoute(project.manifest.routes[0]?.path ?? "/");
    setReloadKey((value) => value + 1);
  }, [project.id, project.latestReleaseId, project.manifest.routes]);

  if (!bundle) {
    return (
      <div className="canvasPreviewEmpty">
        <Icon name="code" />
        <strong>No successful preview yet</strong>
        <span>Build this project to create a previewable release.</span>
      </div>
    );
  }

  return (
    <div className="canvasPreview">
      <header className="canvasPreviewToolbar">
        <div className="canvasPreviewRoute">
          <span />
          <Dropdown
            ariaLabel="Preview route"
            className="compact"
            value={route}
            onChange={setRoute}
            options={project.manifest.routes.length
              ? project.manifest.routes.map((entry) => ({ value: entry.path, label: entry.path }))
              : [{ value: "/", label: "/" }]}
          />
        </div>
        <div className="canvasPreviewViewport" role="group" aria-label="Preview viewport">
          {(["responsive", "desktop", "mobile"] as const).map((value) => (
            <button
              type="button"
              key={value}
              className={viewport === value ? "active" : ""}
              aria-pressed={viewport === value}
              onClick={() => setViewport(value)}
            >
              {value}
            </button>
          ))}
        </div>
        <button
          className="iconButton"
          type="button"
          aria-label="Reload preview"
          onClick={() => setReloadKey((value) => value + 1)}
        >
          <Icon name="refresh" />
        </button>
      </header>

      <div className={`canvasPreviewStage ${viewport}`}>
        <GeneratedAppHost
          key={`${project.id}_${reloadKey}`}
          app={project.manifest}
          installationId={`canvas-preview:${project.id}`}
          bundle={bundle}
          grants={grants}
          route={route}
          onRequest={onRequest}
          onNavigate={setRoute}
        />
      </div>
    </div>
  );
}
