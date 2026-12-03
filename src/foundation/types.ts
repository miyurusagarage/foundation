export type FoundationAppKind = "first_party" | "generated";
export type FoundationAppRuntime = "native" | "bundle";
export type FoundationAppAvailability =
  | "installed"
  | "available"
  | "building"
  | "failed";

export interface FoundationAppTheme {
  accent: string;
}

export interface FoundationAppRoute {
  id: string;
  label: string;
  path: string;
}

export type FoundationCapabilityRisk = "read" | "write" | "execute";

export interface FoundationCapabilityRequest {
  id: string;
  label: string;
  description: string;
  risk: FoundationCapabilityRisk;
  required?: boolean;
  scopes?: string[];
}

export interface FoundationCapabilityGrant {
  id: string;
  scopes?: string[];
  grantedAt?: string;
}

export interface FoundationAppDescriptor {
  id: string;
  name: string;
  description: string;
  version: string;
  kind: FoundationAppKind;
  runtime: FoundationAppRuntime;
  monogram: string;
  theme: FoundationAppTheme;
  routes: FoundationAppRoute[];
  requestedCapabilities: FoundationCapabilityRequest[];
  pinned: boolean;
  installed: boolean;
  availability?: FoundationAppAvailability;
  releaseId?: string;
  sourceProjectId?: string;
}

export interface FoundationLocation {
  appId: string;
  route: string;
  params?: Record<string, string>;
}

export interface FoundationAppInstallation {
  id: string;
  appId: string;
  releaseId: string;
  grants: FoundationCapabilityGrant[];
  installedAt: string;
  updatedAt: string;
}

export interface FoundationArtifact {
  id: string;
  appId: string;
  name: string;
  mediaType: string;
  path?: string;
  url?: string;
  bytes?: number;
  createdAt: string;
}

export interface GeneratedAppBundle {
  html: string;
  css?: string;
  javascript?: string;
}

export type GeneratedAppMethod =
  | "appState.get"
  | "appState.set"
  | "docket.note.get"
  | "artifact.list"
  | "artifact.open";

export interface GeneratedAppRequest {
  id: string;
  method: GeneratedAppMethod;
  params: Record<string, unknown>;
}

export interface GeneratedAppRequestContext {
  appId: string;
  installationId: string;
  sessionId: string;
  grants: FoundationCapabilityGrant[];
  request: GeneratedAppRequest;
}

export interface KnowledgeBinding {
  provider: "docket";
  objectType: "note" | "knowledge";
  objectId: string;
  title: string;
  revision?: number;
  syncedAt?: string;
}

export type CanvasFileLanguage =
  | "html"
  | "css"
  | "javascript"
  | "typescript"
  | "json"
  | "markdown"
  | "text";

export interface CanvasSourceFile {
  path: string;
  content: string;
  language: CanvasFileLanguage;
  revision: number;
  updatedAt?: string;
}

export interface CanvasProjectSummary {
  id: string;
  name: string;
  description: string;
  monogram: string;
  theme: FoundationAppTheme;
  updatedAt: string;
  latestBuildStatus?: CanvasBuildStatus;
  latestReleaseId?: string;
  installedReleaseId?: string;
  knowledgeBindingCount: number;
}

export interface CanvasProject extends CanvasProjectSummary {
  files: CanvasSourceFile[];
  manifest: FoundationAppDescriptor;
  knowledgeBindings: KnowledgeBinding[];
  builds: CanvasBuild[];
  installation?: FoundationAppInstallation;
  previewBundle?: GeneratedAppBundle;
}

export type CanvasBuildStatus =
  | "queued"
  | "building"
  | "passed"
  | "failed"
  | "cancelled";

export interface CanvasBuildLog {
  id: string;
  timestamp: string;
  level: "info" | "warning" | "error";
  message: string;
}

export interface CanvasRelease {
  id: string;
  projectId: string;
  version: string;
  entrypoint: string;
  checksum?: string;
  createdAt: string;
  requestedCapabilities?: FoundationCapabilityRequest[];
  bundle?: GeneratedAppBundle;
}

export interface CanvasBuild {
  id: string;
  projectId: string;
  status: CanvasBuildStatus;
  logs: CanvasBuildLog[];
  release?: CanvasRelease;
  error?: string;
  startedAt: string;
  completedAt?: string;
}

export type CanvasEditorTab = "source" | "manifest" | "preview" | "builds";

export interface FoundationPrincipal {
  id: string;
  kind: string;
  displayName: string;
  createdAt: string;
  updatedAt: string;
}

export interface FoundationWorkspace {
  id: string;
  name: string;
  role: string;
  createdAt: string;
  updatedAt: string;
}

export interface FoundationDesktopBootstrap {
  principal: FoundationPrincipal;
  workspace: FoundationWorkspace;
  apps: FoundationAppDescriptor[];
  projects: CanvasProjectSummary[];
  bundles: Record<string, GeneratedAppBundle>;
  grants: Record<string, FoundationCapabilityGrant[]>;
  installations: Record<string, FoundationAppInstallation>;
}
