import {
  useEffect,
  useMemo,
  useState,
  type FormEvent,
  type KeyboardEvent as ReactKeyboardEvent
} from "react";
import { Icon } from "../Icons";
import type {
  CanvasBuild,
  CanvasEditorTab,
  CanvasProject,
  CanvasRelease,
  CanvasSourceFile,
  FoundationAppDescriptor,
  FoundationCapabilityGrant,
  GeneratedAppBundle,
  GeneratedAppRequestContext,
  KnowledgeBinding
} from "../foundation/types";
import { CanvasInstallDialog } from "./CanvasInstallDialog";
import { CanvasPreview } from "./CanvasPreview";
import "./canvas.css";

const EDITOR_TABS: Array<{ id: CanvasEditorTab; label: string }> = [
  { id: "source", label: "Source" },
  { id: "manifest", label: "Manifest" },
  { id: "preview", label: "Preview" },
  { id: "builds", label: "Builds" }
];

export interface CanvasProjectEditorProps {
  project: CanvasProject;
  activeBuild?: CanvasBuild;
  previewBundle?: GeneratedAppBundle;
  previewGrants?: FoundationCapabilityGrant[];
  onBack: () => void;
  onSaveFile: (projectId: string, file: CanvasSourceFile) => void | Promise<void>;
  onSaveManifest: (
    projectId: string,
    manifest: FoundationAppDescriptor
  ) => void | Promise<void>;
  onBuild: (projectId: string) => void | Promise<void>;
  onInstall: (
    projectId: string,
    releaseId: string,
    capabilityIds: string[]
  ) => void | Promise<void>;
  onOpenApp: (appId: string) => void;
  onDirtyChange?: (projectId: string, dirty: boolean) => void;
  onOpenProjectFolder?: (projectId: string) => void | Promise<void>;
  onOpenKnowledgeBinding?: (binding: KnowledgeBinding) => void;
  onPreviewRequest?: (
    context: GeneratedAppRequestContext
  ) => Promise<unknown> | unknown;
}

function formatManifest(manifest: FoundationAppDescriptor) {
  return JSON.stringify(manifest, null, 2);
}

function parseManifest(value: string) {
  const parsed = JSON.parse(value) as Partial<FoundationAppDescriptor>;
  if (
    !parsed
    || typeof parsed.id !== "string"
    || typeof parsed.name !== "string"
    || typeof parsed.version !== "string"
    || (parsed.runtime !== "native" && parsed.runtime !== "bundle")
    || !Array.isArray(parsed.routes)
    || !Array.isArray(parsed.requestedCapabilities)
  ) {
    throw new Error("Manifest requires id, name, version, runtime, routes, and requestedCapabilities.");
  }
  return parsed as FoundationAppDescriptor;
}

function buildStatusLabel(build?: CanvasBuild) {
  if (!build) return "Draft";
  if (build.status === "building") return "Building";
  return build.status.charAt(0).toUpperCase() + build.status.slice(1);
}

function displayDate(value: string) {
  const date = new Date(value);
  return Number.isNaN(date.getTime())
    ? value
    : date.toLocaleString(undefined, {
        month: "short",
        day: "numeric",
        hour: "2-digit",
        minute: "2-digit"
      });
}

export function CanvasProjectEditor({
  project,
  activeBuild,
  previewBundle,
  previewGrants = [],
  onBack,
  onSaveFile,
  onSaveManifest,
  onBuild,
  onInstall,
  onOpenApp,
  onDirtyChange,
  onOpenProjectFolder,
  onOpenKnowledgeBinding,
  onPreviewRequest
}: CanvasProjectEditorProps) {
  const [tab, setTab] = useState<CanvasEditorTab>("source");
  const [selectedPath, setSelectedPath] = useState(project.files[0]?.path ?? "");
  const [fileDraft, setFileDraft] = useState(project.files[0]?.content ?? "");
  const [fileBase, setFileBase] = useState(project.files[0]?.content ?? "");
  const [manifestDraft, setManifestDraft] = useState(() => formatManifest(project.manifest));
  const [manifestBase, setManifestBase] = useState(() => formatManifest(project.manifest));
  const [workingAction, setWorkingAction] = useState("");
  const [inlineError, setInlineError] = useState("");
  const [installOpen, setInstallOpen] = useState(false);
  const [installRelease, setInstallRelease] = useState<CanvasRelease>();
  const [installError, setInstallError] = useState("");

  useEffect(() => {
    const first = project.files[0];
    setTab("source");
    setSelectedPath(first?.path ?? "");
    setFileDraft(first?.content ?? "");
    setFileBase(first?.content ?? "");
    const nextManifest = formatManifest(project.manifest);
    setManifestDraft(nextManifest);
    setManifestBase(nextManifest);
    setInlineError("");
    setInstallOpen(false);
    setInstallRelease(undefined);
  }, [project.id]);

  const currentFile = project.files.find((file) => file.path === selectedPath);
  const fileDirty = Boolean(currentFile) && fileDraft !== fileBase;
  const manifestDirty = manifestDraft !== manifestBase;
  const dirty = fileDirty || manifestDirty;

  useEffect(() => {
    onDirtyChange?.(project.id, dirty);
  }, [dirty, onDirtyChange, project.id]);

  useEffect(() => () => {
    onDirtyChange?.(project.id, false);
  }, [onDirtyChange, project.id]);
  const builds = useMemo(() => {
    const entries = activeBuild && !project.builds.some((build) => build.id === activeBuild.id)
      ? [activeBuild, ...project.builds]
      : project.builds;
    return [...entries].sort(
      (left, right) => new Date(right.startedAt).getTime() - new Date(left.startedAt).getTime()
    );
  }, [activeBuild, project.builds]);
  const currentBuild = activeBuild ?? builds[0];
  const latestPassedBuild = builds.find(
    (build) => build.status === "passed" && build.release
  );
  const release = latestPassedBuild?.release;
  const building = currentBuild?.status === "queued" || currentBuild?.status === "building";
  const installed = Boolean(project.installation);
  const installedCurrent = Boolean(
    project.installation && release && project.installation.releaseId === release.id
  );
  const installedRelease = project.installation
    ? builds.find((entry) => entry.release?.id === project.installation?.releaseId)?.release
    : undefined;

  async function saveCurrentFile() {
    if (!currentFile || !fileDirty) return true;
    setWorkingAction("Saving source");
    setInlineError("");
    try {
      await onSaveFile(project.id, { ...currentFile, content: fileDraft });
      setFileBase(fileDraft);
      return true;
    } catch (error) {
      setInlineError(error instanceof Error ? error.message : "Could not save source.");
      return false;
    } finally {
      setWorkingAction("");
    }
  }

  async function saveCurrentManifest() {
    if (!manifestDirty) return true;
    setWorkingAction("Saving manifest");
    setInlineError("");
    try {
      const manifest = parseManifest(manifestDraft);
      await onSaveManifest(project.id, manifest);
      const formatted = formatManifest(manifest);
      setManifestDraft(formatted);
      setManifestBase(formatted);
      return true;
    } catch (error) {
      setInlineError(error instanceof Error ? error.message : "Could not save manifest.");
      setTab("manifest");
      return false;
    } finally {
      setWorkingAction("");
    }
  }

  async function saveAll() {
    if (!await saveCurrentFile()) return false;
    return saveCurrentManifest();
  }

  async function selectFile(path: string) {
    if (path === selectedPath) return;
    if (!await saveCurrentFile()) return;
    const next = project.files.find((file) => file.path === path);
    if (!next) return;
    setSelectedPath(path);
    setFileDraft(next.content);
    setFileBase(next.content);
    setInlineError("");
    setTab("source");
  }

  async function buildProject() {
    if (building || workingAction) return;
    if (!await saveAll()) return;
    setWorkingAction("Starting build");
    setInlineError("");
    try {
      await onBuild(project.id);
      setTab("builds");
    } catch (error) {
      setInlineError(error instanceof Error ? error.message : "Could not start build.");
    } finally {
      setWorkingAction("");
    }
  }

  async function install(capabilityIds: string[]) {
    if (!installRelease) return;
    setWorkingAction("Installing app");
    setInstallError("");
    try {
      await onInstall(project.id, installRelease.id, capabilityIds);
      setInstallOpen(false);
    } catch (error) {
      setInstallError(error instanceof Error ? error.message : "Could not install app.");
    } finally {
      setWorkingAction("");
    }
  }

  function openInstallDialog(target: CanvasRelease | undefined) {
    if (!target) return;
    setInstallError("");
    setInstallRelease(target);
    setInstallOpen(true);
  }

  async function saveFromForm(event: FormEvent) {
    event.preventDefault();
    await saveAll();
  }

  function handleEditorKeyDown(event: ReactKeyboardEvent<HTMLFormElement>) {
    if (!(event.metaKey || event.ctrlKey) || event.key.toLowerCase() !== "s") return;
    event.preventDefault();
    if (!workingAction && !building) void saveAll();
  }

  return (
    <form
      className="canvasProjectEditor"
      onKeyDown={handleEditorKeyDown}
      onSubmit={(event) => void saveFromForm(event)}
    >
      <header className="canvasEditorHeader">
        <div className="canvasEditorIdentity">
          <button className="iconButton" type="button" aria-label="Back to Canvas projects" onClick={onBack}>
            <Icon name="chevron" />
          </button>
          <span style={{ background: project.theme.accent }}>{project.monogram}</span>
          <div>
            <p>Canvas project</p>
            <h1>{project.name}</h1>
          </div>
          <span className={`canvasProjectState ${currentBuild?.status ?? "draft"}`}>
            <i />
            {buildStatusLabel(currentBuild)}
          </span>
        </div>
        <div className="canvasEditorActions">
          {onOpenProjectFolder ? (
            <button
              className="iconButton"
              type="button"
              aria-label="Open project folder"
              title="Open project folder"
              onClick={() => void onOpenProjectFolder(project.id)}
            >
              <Icon name="folder" />
            </button>
          ) : null}
          <button
            className="ghostButton"
            type="submit"
            disabled={!dirty || Boolean(workingAction) || building}
          >
            {workingAction.includes("Saving") ? "Saving…" : dirty ? "Save" : "Saved"}
          </button>
          <button
            className="ghostButton"
            type="button"
            disabled={Boolean(workingAction) || building}
            onClick={() => void buildProject()}
          >
            <Icon name={building ? "refresh" : "code"} />
            {building ? "Building…" : "Build"}
          </button>
          {installed ? (
            <>
              {installedRelease ? (
                <button
                  className="ghostButton canvasManagePermissions"
                  type="button"
                  disabled={Boolean(workingAction) || building}
                  onClick={() => openInstallDialog(installedRelease)}
                >
                  <Icon name="shield" />
                  Manage permissions
                </button>
              ) : null}
              {!installedCurrent ? (
                <button
                  className="primaryButton"
                  type="button"
                  disabled={!release || building || Boolean(workingAction)}
                  onClick={() => openInstallDialog(release)}
                >
                  <Icon name="download" />
                  Install update
                </button>
              ) : null}
              <button
                className={installedCurrent ? "primaryButton" : "ghostButton"}
                type="button"
                onClick={() => onOpenApp(project.manifest.id)}
              >
                Open app
                <Icon name="arrow" />
              </button>
            </>
          ) : (
            <button
              className="primaryButton"
              type="button"
              disabled={!release || building || Boolean(workingAction)}
              onClick={() => openInstallDialog(release)}
            >
              <Icon name="download" />
              Install
            </button>
          )}
        </div>
      </header>

      <div className="canvasEditorBody">
        <aside className="canvasProjectSidebar">
          <section>
            <div className="canvasSidebarHeading">
              <span>Files</span>
              <small>{project.files.length}</small>
            </div>
            <nav className="canvasFileTree" aria-label="Project files">
              {project.files.map((file) => (
                <button
                  type="button"
                  key={file.path}
                  className={selectedPath === file.path ? "active" : ""}
                  onClick={() => void selectFile(file.path)}
                >
                  <Icon name={file.language === "json" ? "sliders" : "code"} />
                  <span>{file.path}</span>
                  {selectedPath === file.path && fileDirty ? <i>edited</i> : null}
                </button>
              ))}
            </nav>
          </section>

          <section className="canvasKnowledgeSources">
            <div className="canvasSidebarHeading">
              <span>Knowledge</span>
              <small>{project.knowledgeBindings.length}</small>
            </div>
            {project.knowledgeBindings.length ? project.knowledgeBindings.map((binding) => (
              <button
                type="button"
                key={`${binding.objectType}_${binding.objectId}`}
                onClick={() => onOpenKnowledgeBinding?.(binding)}
              >
                <Icon name="note" />
                <span>
                  <strong>{binding.title}</strong>
                  <small>
                    Docket {binding.revision ? `· revision ${binding.revision}` : ""}
                  </small>
                </span>
                <i className={binding.syncedAt ? "synced" : "stale"} />
              </button>
            )) : (
              <p>No knowledge sources connected.</p>
            )}
          </section>

          <footer>
            <span><Icon name="shield" /> Sandboxed release</span>
            <small>{project.manifest.requestedCapabilities.length} requested capabilities</small>
          </footer>
        </aside>

        <main className="canvasWorkspace">
          <div className="canvasEditorTabs" role="tablist" aria-label="Canvas project">
            {EDITOR_TABS.map((entry) => (
              <button
                type="button"
                role="tab"
                aria-selected={tab === entry.id}
                className={tab === entry.id ? "active" : ""}
                key={entry.id}
                onClick={() => setTab(entry.id)}
              >
                {entry.label}
                {entry.id === "source" && fileDirty ? <i /> : null}
                {entry.id === "manifest" && manifestDirty ? <i /> : null}
                {entry.id === "builds" && builds.length ? <small>{builds.length}</small> : null}
              </button>
            ))}
          </div>

          {inlineError ? <p className="canvasInlineError" role="alert">{inlineError}</p> : null}

          {tab === "source" ? (
            <div className="canvasSourceWorkspace" role="tabpanel">
              <section className="canvasSourceEditor">
                <header>
                  <span>{currentFile?.path ?? "No file selected"}</span>
                  <small>
                    {fileDirty ? "Unsaved changes" : currentFile ? `Revision ${currentFile.revision}` : ""}
                  </small>
                </header>
                {currentFile ? (
                  <textarea
                    value={fileDraft}
                    onChange={(event) => setFileDraft(event.target.value)}
                    aria-label={`Source for ${currentFile.path}`}
                    spellCheck={false}
                  />
                ) : (
                  <div className="canvasSourceEmpty">Select a project file.</div>
                )}
              </section>
              <section className="canvasInlinePreview" aria-label="Latest successful preview">
                <CanvasPreview
                  project={project}
                  bundle={previewBundle}
                  grants={previewGrants}
                  onRequest={onPreviewRequest}
                />
              </section>
            </div>
          ) : null}

          {tab === "manifest" ? (
            <div className="canvasManifestWorkspace" role="tabpanel">
              <section className="canvasManifestIntro">
                <p className="eyebrow">App contract</p>
                <h2>Manifest</h2>
                <p>
                  Defines the installed identity, routes, theme, and scoped
                  Foundation capabilities for this app.
                </p>
                <div>
                  <span><Icon name="shield" /> Capabilities are reviewed during installation.</span>
                  <span><Icon name="code" /> Generated code remains sandboxed.</span>
                </div>
              </section>
              <section className="canvasManifestEditor">
                <header>
                  <span>foundation.app.json</span>
                  <small>{manifestDirty ? "Unsaved changes" : "Valid JSON"}</small>
                </header>
                <textarea
                  value={manifestDraft}
                  onChange={(event) => setManifestDraft(event.target.value)}
                  aria-label="Foundation app manifest"
                  spellCheck={false}
                />
              </section>
            </div>
          ) : null}

          {tab === "preview" ? (
            <div className="canvasFullPreview" role="tabpanel">
              <CanvasPreview
                project={project}
                bundle={previewBundle}
                grants={previewGrants}
                onRequest={onPreviewRequest}
              />
            </div>
          ) : null}

          {tab === "builds" ? (
            <CanvasBuildsPanel
              builds={builds}
              activeBuildId={activeBuild?.id}
              build={() => void buildProject()}
              building={building}
              installedReleaseId={project.installation?.releaseId}
              latestReleaseId={release?.id}
              onInstallRelease={openInstallDialog}
            />
          ) : null}
        </main>
      </div>

      {installRelease ? (
        <CanvasInstallDialog
          open={installOpen}
          project={project}
          release={installRelease}
          busy={workingAction === "Installing app"}
          error={installError}
          onClose={() => setInstallOpen(false)}
          onConfirm={install}
        />
      ) : null}
    </form>
  );
}

function CanvasBuildsPanel({
  builds,
  activeBuildId,
  building,
  build,
  installedReleaseId,
  latestReleaseId,
  onInstallRelease
}: {
  builds: CanvasBuild[];
  activeBuildId?: string;
  building: boolean;
  build: () => void;
  installedReleaseId?: string;
  latestReleaseId?: string;
  onInstallRelease: (release: CanvasRelease) => void;
}) {
  const [selectedId, setSelectedId] = useState(activeBuildId ?? builds[0]?.id ?? "");

  useEffect(() => {
    if (activeBuildId) setSelectedId(activeBuildId);
    else if (!builds.some((entry) => entry.id === selectedId)) {
      setSelectedId(builds[0]?.id ?? "");
    }
  }, [activeBuildId, builds, selectedId]);

  const selected = builds.find((buildEntry) => buildEntry.id === selectedId) ?? builds[0];

  return (
    <div className="canvasBuildsWorkspace" role="tabpanel">
      <aside className="canvasBuildHistory">
        <header>
          <span>Build history</span>
          <button className="iconButton" type="button" aria-label="Start build" disabled={building} onClick={build}>
            <Icon name="plus" />
          </button>
        </header>
        {builds.map((entry) => (
          <button
            type="button"
            key={entry.id}
            className={selected?.id === entry.id ? "active" : ""}
            onClick={() => setSelectedId(entry.id)}
          >
            <span className={`canvasBuildStatus ${entry.status}`}><i />{entry.status}</span>
            <strong>{entry.release?.version ?? entry.id.slice(0, 12)}</strong>
            <small>{displayDate(entry.startedAt)}</small>
          </button>
        ))}
        {!builds.length ? <p>No builds yet.</p> : null}
      </aside>

      <section className="canvasBuildDetail">
        {selected ? (
          <>
            <header>
              <div>
                <p className="eyebrow">Build evidence</p>
                <h2>{selected.release ? `Release ${selected.release.version}` : "Build in progress"}</h2>
              </div>
              <span className={`canvasBuildStatus ${selected.status}`}><i />{selected.status}</span>
            </header>
            <dl>
              <div><dt>Build ID</dt><dd>{selected.id}</dd></div>
              <div><dt>Started</dt><dd>{displayDate(selected.startedAt)}</dd></div>
              <div><dt>Completed</dt><dd>{selected.completedAt ? displayDate(selected.completedAt) : "—"}</dd></div>
              <div><dt>Release</dt><dd>{selected.release?.id ?? "—"}</dd></div>
            </dl>
            <div className="canvasBuildLog" aria-label="Build log">
              {selected.logs.length ? selected.logs.map((line) => (
                <div className={line.level} key={line.id}>
                  <time>{new Date(line.timestamp).toLocaleTimeString()}</time>
                  <span>{line.message}</span>
                </div>
              )) : <p>Waiting for build output…</p>}
            </div>
            {selected.error ? <p className="canvasBuildError" role="alert">{selected.error}</p> : null}
            {selected.release && selected.release.id !== installedReleaseId ? (
              <div className="canvasBuildReleaseAction">
                <div>
                  <strong>
                    {!installedReleaseId
                      ? "Install this release"
                      : selected.release.id === latestReleaseId
                        ? "Install this update"
                        : "Roll back to this release"}
                  </strong>
                  <small>Review its exact capability request before activation.</small>
                </div>
                <button
                  className="primaryButton"
                  type="button"
                  disabled={building}
                  onClick={() => onInstallRelease(selected.release!)}
                >
                  <Icon name={installedReleaseId ? "refresh" : "download"} />
                  {installedReleaseId && selected.release.id !== latestReleaseId
                    ? "Review rollback"
                    : "Review install"}
                </button>
              </div>
            ) : null}
          </>
        ) : (
          <div className="canvasBuildEmpty">
            <Icon name="terminal" />
            <h2>Build the first release</h2>
            <p>Canvas will validate, package, and create an immutable preview.</p>
            <button className="primaryButton" type="button" onClick={build}>
              <Icon name="code" />
              Build project
            </button>
          </div>
        )}
      </section>
    </div>
  );
}
