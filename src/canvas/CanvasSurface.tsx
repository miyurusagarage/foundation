import type {
  CanvasBuild,
  CanvasProject,
  CanvasProjectSummary,
  CanvasSourceFile,
  FoundationAppDescriptor,
  FoundationCapabilityGrant,
  GeneratedAppBundle,
  GeneratedAppRequestContext,
  KnowledgeBinding
} from "../foundation/types";
import { CanvasProjectEditor } from "./CanvasProjectEditor";
import { CanvasProjectsView } from "./CanvasProjectsView";
import "./canvas.css";

export interface CanvasSurfaceProps {
  projects: CanvasProjectSummary[];
  selectedProject?: CanvasProject | null;
  activeBuild?: CanvasBuild;
  previewBundle?: GeneratedAppBundle;
  previewGrants?: FoundationCapabilityGrant[];
  onSelectProject: (projectId: string | null) => void;
  onCreateProject: () => void;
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

export function CanvasSurface({
  projects,
  selectedProject,
  activeBuild,
  previewBundle,
  previewGrants,
  onSelectProject,
  onCreateProject,
  onSaveFile,
  onSaveManifest,
  onBuild,
  onInstall,
  onOpenApp,
  onDirtyChange,
  onOpenProjectFolder,
  onOpenKnowledgeBinding,
  onPreviewRequest
}: CanvasSurfaceProps) {
  if (!selectedProject) {
    return (
      <CanvasProjectsView
        projects={projects}
        onOpenProject={(projectId) => onSelectProject(projectId)}
        onCreateProject={onCreateProject}
      />
    );
  }

  return (
    <CanvasProjectEditor
      project={selectedProject}
      activeBuild={activeBuild}
      previewBundle={previewBundle}
      previewGrants={previewGrants}
      onBack={() => onSelectProject(null)}
      onSaveFile={onSaveFile}
      onSaveManifest={onSaveManifest}
      onBuild={onBuild}
      onInstall={onInstall}
      onOpenApp={onOpenApp}
      onDirtyChange={onDirtyChange}
      onOpenProjectFolder={onOpenProjectFolder}
      onOpenKnowledgeBinding={onOpenKnowledgeBinding}
      onPreviewRequest={onPreviewRequest}
    />
  );
}
