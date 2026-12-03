import { Icon } from "../Icons";
import type { CanvasBuildStatus, CanvasProjectSummary } from "../foundation/types";
import "./canvas.css";

export interface CanvasProjectsViewProps {
  projects: CanvasProjectSummary[];
  onOpenProject: (projectId: string) => void;
  onCreateProject: () => void;
}

function relativeDate(value: string) {
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  const days = Math.round((Date.now() - date.getTime()) / 86_400_000);
  if (days <= 0) return "Today";
  if (days === 1) return "Yesterday";
  if (days < 7) return `${days} days ago`;
  return date.toLocaleDateString(undefined, { month: "short", day: "numeric" });
}

function buildLabel(status?: CanvasBuildStatus) {
  if (!status) return "Not built";
  if (status === "building") return "Building";
  return status.charAt(0).toUpperCase() + status.slice(1);
}

export function CanvasProjectsView({
  projects,
  onOpenProject,
  onCreateProject
}: CanvasProjectsViewProps) {
  // One primary action at a time: the empty state's button, or the header's once projects exist.
  return (
    <div className="canvasProjectsView">
      <header className="canvasProjectsHeader">
        <div>
          <p className="eyebrow">Canvas</p>
          <h1>Build your own apps.</h1>
          <p>Describe an app, preview it, and install it beside Docket.</p>
        </div>
        {projects.length ? (
          <button className="primaryButton" type="button" onClick={onCreateProject}>
            <Icon name="plus" />
            New app
          </button>
        ) : null}
      </header>

      {projects.length ? (
        <section className="canvasProjectsSection" aria-labelledby="canvas-projects-title">
          <div className="canvasSectionHeading">
            <h2 id="canvas-projects-title">Projects</h2>
            <span>{projects.length}</span>
          </div>

          <div className="canvasProjectGrid">
            {projects.map((project) => {
              const installed = Boolean(project.installedReleaseId);
              const updateAvailable = Boolean(
                installed
                && project.latestReleaseId
                && project.latestReleaseId !== project.installedReleaseId
              );
              return (
                <article
                  className="canvasProjectCard"
                  key={project.id}
                  style={{ "--canvas-project-accent": project.theme.accent } as React.CSSProperties}
                >
                  <button
                    type="button"
                    aria-label={`Open ${project.name}`}
                    onClick={() => onOpenProject(project.id)}
                  >
                    <span className="canvasProjectMark" aria-hidden="true">
                      {project.monogram.slice(0, 2)}
                    </span>
                    <span className="canvasProjectCardCopy">
                      <strong>{project.name}</strong>
                      <small>{project.description}</small>
                    </span>
                    <Icon name="chevron" />
                  </button>
                  <footer>
                    <span className={`canvasBuildStatus ${project.latestBuildStatus ?? "idle"}`}>
                      <i />
                      {buildLabel(project.latestBuildStatus)}
                    </span>
                    <span>
                      {project.knowledgeBindingCount} knowledge {project.knowledgeBindingCount === 1 ? "source" : "sources"}
                    </span>
                    <time dateTime={project.updatedAt}>{relativeDate(project.updatedAt)}</time>
                    {installed ? (
                      <b className={updateAvailable ? "update" : "installed"}>
                        {updateAvailable ? "Update ready" : "Installed"}
                      </b>
                    ) : null}
                  </footer>
                </article>
              );
            })}
          </div>
        </section>
      ) : (
        <div className="canvasProjectsEmpty">
          <span aria-hidden="true"><Icon name="sparkles" /></span>
          <h2>Your first app is one brief away</h2>
          <p>Build it, preview it, then install it beside Docket.</p>
          <button className="primaryButton" type="button" onClick={onCreateProject}>
            <Icon name="plus" />
            Create your first app
          </button>
        </div>
      )}
    </div>
  );
}
