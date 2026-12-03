import type {
  CanvasBuild,
  CanvasProject,
  CanvasProjectSummary,
  CanvasSourceFile,
  FoundationAppDescriptor,
  FoundationAppInstallation,
  FoundationCapabilityGrant,
  FoundationDesktopBootstrap,
  GeneratedAppBundle
} from "./types";

// Bump when the preview persistence contract changes. Releases created before
// explicit installation did not snapshot requested capabilities and cannot be
// migrated without inventing an immutable release manifest.
const STORAGE_KEY = "foundation.desktop.preview.v4";

const now = () => new Date().toISOString();
const id = (prefix: string) =>
  `${prefix}_${globalThis.crypto?.randomUUID?.() ?? Math.random().toString(36).slice(2)}`;

const themes = {
  docket: { accent: "#5b5bf0" },
  canvas: { accent: "#de6b35" },
  generated: { accent: "#3e8ee8" }
};

interface FoundationPreviewState {
  projects: CanvasProject[];
  stateEntries: Record<string, {
    value: unknown;
    revision: number;
    createdAt: string;
    updatedAt: string;
  }>;
}

export function mockFoundationCommand(
  command: string,
  values: Record<string, unknown>
): { handled: boolean; value?: unknown; error?: string } {
  if (!command.startsWith("foundation_")) {
    return { handled: false };
  }
  const state = readState();
  try {
    switch (command) {
      case "foundation_bootstrap":
        return handled(bootstrap(state));

      case "foundation_get_project": {
        const project = canvasProjectById(state, String(values.projectId ?? ""));
        return handled(structuredClone(project));
      }

      case "foundation_create_project": {
        const name = String(values.name || "Untitled app");
        const description = String(values.description || "A Canvas app for this Foundation.");
        const project = starterProject(name, description);
        state.projects.unshift(project);
        writeState(state);
        return handled(structuredClone(project));
      }

      case "foundation_update_project": {
        const project = canvasProjectById(state, String(values.projectId ?? ""));
        project.name = String(values.name || project.name);
        project.description = String(values.description ?? project.description);
        project.manifest.name = project.name;
        project.manifest.description = project.description;
        project.updatedAt = now();
        writeState(state);
        return handled(structuredClone(project));
      }

      case "foundation_put_project_file": {
        const project = canvasProjectById(state, String(values.projectId ?? ""));
        const path = String(values.path ?? "");
        const file = project.files.find((entry) => entry.path === path);
        if (!file) throw new Error(`Project file ${path} was not found.`);
        if (Number(values.baseRevision) !== file.revision) {
          throw new Error(`Project file ${path} is at revision ${file.revision}.`);
        }
        file.content = String(values.content ?? "");
        file.revision += 1;
        file.updatedAt = now();
        project.updatedAt = file.updatedAt;
        writeState(state);
        return handled(structuredClone(project));
      }

      case "foundation_save_manifest": {
        const project = canvasProjectById(state, String(values.projectId ?? ""));
        const manifest = values.manifest as FoundationAppDescriptor;
        if (!manifest || manifest.id !== project.manifest.id) {
          throw new Error("A Canvas manifest cannot change the app ID.");
        }
        project.manifest = structuredClone(manifest);
        project.name = manifest.name;
        project.description = manifest.description;
        project.updatedAt = now();
        writeState(state);
        return handled(structuredClone(project));
      }

      case "foundation_build_project": {
        const project = canvasProjectById(state, String(values.projectId ?? ""));
        const releaseId = id("release");
        const build: CanvasBuild = {
          id: id("build"),
          projectId: project.id,
          status: "passed",
          logs: [{
            id: id("log"),
            timestamp: now(),
            level: "info",
            message: "Immutable browser-preview release built successfully."
          }],
          release: {
            id: releaseId,
            projectId: project.id,
            version: `0.1.${project.builds.filter((entry) => entry.release).length + 1}`,
            entrypoint: "index.html",
            checksum: id("sha256"),
            createdAt: now(),
            requestedCapabilities: structuredClone(project.manifest.requestedCapabilities),
            bundle: bundleFor(project)
          },
          startedAt: now(),
          completedAt: now()
        };
        project.builds.unshift(build);
        project.latestBuildStatus = "passed";
        project.latestReleaseId = releaseId;
        project.previewBundle = structuredClone(build.release?.bundle);
        project.updatedAt = now();
        writeState(state);
        return handled(structuredClone(project));
      }

      case "foundation_install_project": {
        const project = canvasProjectById(state, String(values.projectId ?? ""));
        const releaseId = String(values.releaseId ?? "");
        const release = project.builds
          .find((entry) => entry.status === "passed" && entry.release?.id === releaseId)
          ?.release;
        if (!release) throw new Error("Choose a successful immutable release to install.");
        const capabilityIds = Array.isArray(values.capabilityIds)
          ? values.capabilityIds.map(String)
          : [];
        const requested = release.requestedCapabilities ?? [];
        for (const capabilityId of capabilityIds) {
          if (!requested.some((entry) => entry.id === capabilityId)) {
            throw new Error(`Release ${releaseId} does not request ${capabilityId}.`);
          }
        }
        for (const capability of requested.filter((entry) => entry.required !== false)) {
          if (!capabilityIds.includes(capability.id)) {
            throw new Error(`Release ${releaseId} requires ${capability.id}.`);
          }
        }
        const installedAt = project.installation?.installedAt;
        project.installation = installation(
          project.manifest.id,
          releaseId,
          capabilityIds.map((capabilityId) => ({ id: capabilityId, grantedAt: now() })),
          installedAt
        );
        project.installedReleaseId = releaseId;
        project.manifest.installed = true;
        project.manifest.releaseId = releaseId;
        writeState(state);
        return handled(structuredClone(project));
      }

      case "foundation_generated_request":
        return generatedRequest(state, values);

      default:
        return { handled: true, error: `Browser preview does not implement ${command}.` };
    }
  } catch (error) {
    return {
      handled: true,
      error: error instanceof Error ? error.message : "Foundation preview command failed."
    };
  }
}

function generatedRequest(
  state: FoundationPreviewState,
  values: Record<string, unknown>
) {
  const appId = String(values.appId ?? "");
  const method = String(values.method ?? "");
  const params = record(values.params);
  if (!bootstrap(state).apps.some((app) => app.id === appId && app.installed)) {
    throw new Error("The requesting app is not installed.");
  }
  if (method === "docket.note.get") {
    const noteId = String(params.noteId || "note_preview");
    return handled({
      workspaceId: "workspace_default",
      documents: [{
        noteId,
        title: "Preview knowledge document",
        body: "Browser preview content for a capability-scoped generated app.",
        revision: 1,
        sourceKind: "manual",
        sourceHash: `preview-${noteId}-1`,
        updatedAt: now(),
        knowledgeItems: []
      }]
    });
  }
  if (method === "appState.get") {
    const key = `${appId}:${String(params.key ?? "")}`;
    const entry = state.stateEntries[key];
    return handled(entry ? { ...entry, appId, key: params.key } : null);
  }
  if (method === "appState.set") {
    const key = `${appId}:${String(params.key ?? "")}`;
    const current = state.stateEntries[key];
    const base = params.baseRevision == null ? undefined : Number(params.baseRevision);
    if ((current && base !== current.revision) || (!current && base != null)) {
      throw new Error(`State key is at revision ${current?.revision ?? 0}.`);
    }
    const timestamp = now();
    state.stateEntries[key] = {
      value: structuredClone(params.value),
      revision: (current?.revision ?? 0) + 1,
      createdAt: current?.createdAt ?? timestamp,
      updatedAt: timestamp
    };
    writeState(state);
    return handled({ appId, key: params.key, ...state.stateEntries[key] });
  }
  if (method === "artifact.list") return handled([]);
  if (method === "artifact.open") return handled({ opened: true });
  throw new Error(`Unsupported generated app method ${method}.`);
}

function bootstrap(state: FoundationPreviewState): FoundationDesktopBootstrap {
  const projectApps = state.projects.map((project) => project.manifest);
  const apps = [
    firstParty("docket"),
    firstParty("canvas"),
    ...projectApps
  ];
  const grants: Record<string, FoundationCapabilityGrant[]> = {};
  const installations: Record<string, FoundationAppInstallation> = {};
  for (const project of state.projects) {
    grants[project.manifest.id] = project.installation?.grants ?? [];
    if (project.installation) {
      installations[project.manifest.id] = project.installation;
    }
  }
  const bundles = Object.fromEntries(
    state.projects
      .filter((project) => project.installation)
      .map((project) => {
        const installedRelease = project.builds
          .find((entry) => entry.release?.id === project.installation?.releaseId)
          ?.release;
        return [project.manifest.id, installedRelease?.bundle ?? bundleFor(project)];
      })
  );
  return {
    principal: {
      id: "principal_local",
      kind: "local_user",
      displayName: "Local user",
      createdAt: now(),
      updatedAt: now()
    },
    workspace: {
      id: "workspace_default",
      name: "My Foundation",
      role: "owner",
      createdAt: now(),
      updatedAt: now()
    },
    apps,
    projects: state.projects.map(projectSummary),
    bundles,
    grants,
    installations
  };
}

function starterProject(name: string, description: string): CanvasProject {
  const projectId = id("project");
  const appId = id("app");
  const timestamp = now();
  const manifest: FoundationAppDescriptor = {
    id: appId,
    name,
    description,
    version: "0.1.0",
    kind: "generated",
    runtime: "bundle",
    monogram: monogram(name),
    theme: themes.generated,
    routes: [{ id: "home", label: "Home", path: "/" }],
    requestedCapabilities: [
      capability("foundation.state.read", "App state", "Read this app’s private state.", "read"),
      capability("foundation.state.write", "App state", "Update this app’s private state.", "write")
    ],
    pinned: true,
    installed: false,
    availability: "available",
    sourceProjectId: projectId
  };
  return {
    id: projectId,
    name,
    description,
    monogram: monogram(name),
    theme: themes.generated,
    updatedAt: timestamp,
    knowledgeBindingCount: 0,
    files: [
      sourceFile("index.html", "html", `<main><p>Foundation app</p><h1>${escapeHtml(name)}</h1><button id="remember">Remember this click</button><small id="status">Ready</small></main>`),
      sourceFile("styles.css", "css", "body{display:grid;min-height:100vh;place-items:center;background:#0f1116;color:#f5f3ed;font-family:system-ui}main{max-width:560px;padding:40px;border:1px solid #30343f;border-radius:16px}button{padding:10px 14px;background:#5267d8;color:white;border:0;border-radius:7px}"),
      sourceFile("app.js", "javascript", "document.querySelector('#remember')?.addEventListener('click',()=>document.querySelector('#status').textContent='The app is running inside Foundation.');"),
      sourceFile("manifest.json", "json", JSON.stringify({
        schemaVersion: 1,
        appId,
        name,
        runtime: { kind: "static", entrypoint: "index.html" },
        capabilities: manifest.requestedCapabilities.map((entry) => entry.id)
      }, null, 2))
    ],
    manifest,
    knowledgeBindings: [],
    builds: []
  };
}

function readState(): FoundationPreviewState {
  const raw = localStorage.getItem(STORAGE_KEY);
  if (raw) {
    try {
      const stored = JSON.parse(raw) as Partial<FoundationPreviewState>;
      const projects = Array.isArray(stored.projects) ? stored.projects : [];
      for (const project of projects) {
        if (!project.previewBundle && project.latestReleaseId) {
          project.previewBundle = project.builds
            .find((entry) => entry.release?.id === project.latestReleaseId)
            ?.release?.bundle ?? bundleFor(project);
        }
      }
      return {
        projects,
        stateEntries: stored.stateEntries ?? {}
      };
    } catch {
      localStorage.removeItem(STORAGE_KEY);
    }
  }
  const state: FoundationPreviewState = {
    projects: [],
    stateEntries: {}
  };
  writeState(state);
  return state;
}

function writeState(state: FoundationPreviewState) {
  localStorage.setItem(STORAGE_KEY, JSON.stringify(state));
}

function canvasProjectById(state: FoundationPreviewState, projectId: string) {
  const project = state.projects.find((entry) => entry.id === projectId);
  if (!project) throw new Error(`Canvas project ${projectId} was not found.`);
  return project;
}

function projectSummary(project: CanvasProject): CanvasProjectSummary {
  const {
    files: _files,
    manifest: _manifest,
    knowledgeBindings: _bindings,
    builds: _builds,
    installation: _installation,
    previewBundle: _previewBundle,
    ...summary
  } = project;
  return summary;
}

function firstParty(name: "docket" | "canvas"): FoundationAppDescriptor {
  const names = { docket: "Docket", canvas: "Canvas" };
  const descriptions = {
    docket: "Canonical knowledge, revisions, provenance, and reviewable writes.",
    canvas: "Create, preview, build, and install Foundation apps."
  };
  return {
    id: `app_${name}`,
    name: names[name],
    description: descriptions[name],
    version: "0.1.1",
    kind: "first_party",
    runtime: "native",
    monogram: names[name][0],
    theme: themes[name],
    routes: [{ id: name, label: names[name], path: `/${name}` }],
    requestedCapabilities: [],
    pinned: true,
    installed: true,
    availability: "installed",
    releaseId: `release_${name}_preview`
  };
}

function installation(
  appId: string,
  releaseId: string,
  grants: FoundationCapabilityGrant[],
  installedAt = now()
): FoundationAppInstallation {
  return {
    id: `installation_${appId}`,
    appId,
    releaseId,
    grants,
    installedAt,
    updatedAt: now()
  };
}

function bundleFor(project: CanvasProject): GeneratedAppBundle {
  return {
    html: project.files.find((file) => file.path === "index.html")?.content ?? "",
    css: project.files.filter((file) => file.language === "css").map((file) => file.content).join("\n"),
    javascript: project.files.filter((file) => file.language === "javascript").map((file) => file.content).join("\n")
  };
}

function sourceFile(
  path: string,
  language: CanvasSourceFile["language"],
  content: string
): CanvasSourceFile {
  return { path, language, content, revision: 1, updatedAt: now() };
}

function capability(
  id: string,
  label: string,
  description: string,
  risk: "read" | "write" | "execute"
) {
  return { id, label, description, risk, required: true };
}

function monogram(name: string) {
  return name.split(/\s+/).map((part) => part[0]).join("").slice(0, 2).toUpperCase() || "A";
}

function escapeHtml(value: string) {
  return value
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

function record(value: unknown): Record<string, unknown> {
  return value && typeof value === "object" && !Array.isArray(value)
    ? value as Record<string, unknown>
    : {};
}

function handled(value: unknown) {
  return { handled: true, value };
}
