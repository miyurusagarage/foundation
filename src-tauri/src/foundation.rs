use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    process::Command,
};

use docket_core::DocketCore;
use foundation_core::{
    AppBuild, AppInstallation, AppManifest, AppProjectDetail, AppProjectFile, AppRelease,
    AppRuntime, CAP_ARTIFACTS_READ, CAP_DOCKET_KNOWLEDGE_READ, CAP_JOBS_RUN, CapabilityGrant,
    CapabilityResource, CreateAppProjectInput, FoundationApp, FoundationBootstrap, FoundationCore,
    LOCAL_PRINCIPAL_ID, PutProjectFileInput, SeedProjectFile, UpdateAppProjectInput,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

type CommandResult<T> = Result<T, String>;

#[derive(Clone)]
pub struct FoundationRuntime {
    core: FoundationCore,
    docket: DocketCore,
}

impl FoundationRuntime {
    pub fn open(docket: DocketCore) -> foundation_core::Result<Self> {
        let core = FoundationCore::open(docket.data_dir().join("foundation"))?;
        core.ensure_default_first_party_apps()?;
        Ok(Self { core, docket })
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundationDesktopBootstrap {
    principal: foundation_core::FoundationPrincipal,
    workspace: foundation_core::FoundationWorkspace,
    apps: Vec<DesktopAppDescriptor>,
    projects: Vec<CanvasProjectSummary>,
    bundles: BTreeMap<String, GeneratedAppBundle>,
    grants: BTreeMap<String, Vec<FrontendCapabilityGrant>>,
    installations: BTreeMap<String, FrontendInstallation>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopAppDescriptor {
    id: String,
    name: String,
    description: String,
    version: String,
    kind: String,
    runtime: String,
    monogram: String,
    theme: DesktopTheme,
    routes: Vec<DesktopRoute>,
    requested_capabilities: Vec<CapabilityRequest>,
    pinned: bool,
    installed: bool,
    availability: String,
    release_id: Option<String>,
    source_project_id: Option<String>,
}

// One accent per app; the interface derives every other shade from it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DesktopTheme {
    accent: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DesktopRoute {
    id: String,
    label: String,
    path: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CapabilityRequest {
    id: String,
    label: String,
    description: String,
    risk: String,
    required: bool,
    scopes: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrontendCapabilityGrant {
    id: String,
    scopes: Vec<String>,
    granted_at: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrontendInstallation {
    id: String,
    app_id: String,
    release_id: String,
    grants: Vec<FrontendCapabilityGrant>,
    installed_at: String,
    updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeneratedAppBundle {
    html: String,
    css: Option<String>,
    javascript: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CanvasProjectSummary {
    id: String,
    name: String,
    description: String,
    monogram: String,
    theme: DesktopTheme,
    updated_at: String,
    latest_build_status: Option<String>,
    latest_release_id: Option<String>,
    installed_release_id: Option<String>,
    knowledge_binding_count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CanvasProject {
    #[serde(flatten)]
    summary: CanvasProjectSummary,
    files: Vec<CanvasSourceFile>,
    manifest: DesktopAppDescriptor,
    knowledge_bindings: Vec<KnowledgeBinding>,
    builds: Vec<CanvasBuild>,
    installation: Option<FrontendInstallation>,
    preview_bundle: Option<GeneratedAppBundle>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CanvasSourceFile {
    path: String,
    content: String,
    language: String,
    revision: i64,
    updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct KnowledgeBinding {
    provider: String,
    object_type: String,
    object_id: String,
    title: String,
    revision: Option<i64>,
    synced_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CanvasBuild {
    id: String,
    project_id: String,
    status: String,
    logs: Vec<CanvasBuildLog>,
    release: Option<CanvasRelease>,
    error: Option<String>,
    started_at: String,
    completed_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CanvasBuildLog {
    id: String,
    timestamp: String,
    level: String,
    message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CanvasRelease {
    id: String,
    project_id: String,
    version: String,
    entrypoint: String,
    checksum: String,
    created_at: String,
    requested_capabilities: Vec<CapabilityRequest>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateCanvasProjectInput {
    name: String,
    description: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCanvasProjectInput {
    project_id: String,
    name: String,
    description: String,
    base_revision: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PutCanvasFileInput {
    project_id: String,
    path: String,
    content: String,
    media_type: String,
    base_revision: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildCanvasProjectInput {
    project_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveCanvasManifestInput {
    project_id: String,
    manifest: Value,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallCanvasProjectInput {
    project_id: String,
    release_id: String,
    capability_ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeneratedRequestInput {
    app_id: String,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct OpenArtifactResult {
    opened: bool,
}

#[tauri::command]
pub fn foundation_bootstrap(
    runtime: tauri::State<'_, FoundationRuntime>,
) -> CommandResult<FoundationDesktopBootstrap> {
    desktop_bootstrap(runtime.inner()).map_err(command_error)
}

#[tauri::command]
pub fn foundation_get_project(
    runtime: tauri::State<'_, FoundationRuntime>,
    project_id: String,
) -> CommandResult<CanvasProject> {
    let detail = runtime
        .core
        .get_app_project(&project_id)
        .map_err(command_error)?;
    canvas_project(&runtime.core, detail).map_err(command_error)
}

#[tauri::command]
pub fn foundation_create_project(
    runtime: tauri::State<'_, FoundationRuntime>,
    input: CreateCanvasProjectInput,
) -> CommandResult<CanvasProject> {
    let slug = unique_slug(&runtime.core, &input.name);
    let detail = runtime
        .core
        .create_app_project(
            &CreateAppProjectInput {
                slug,
                name: input.name,
                description: input.description,
                context_refs: json!({}),
            },
            LOCAL_PRINCIPAL_ID,
        )
        .map_err(command_error)?;
    for file in default_canvas_files(&detail.app.id, &detail.project.name) {
        runtime
            .core
            .put_project_file(
                &PutProjectFileInput {
                    project_id: detail.project.id.clone(),
                    path: file.path,
                    content: file.content,
                    media_type: file.media_type,
                    base_revision: None,
                },
                LOCAL_PRINCIPAL_ID,
            )
            .map_err(command_error)?;
    }
    let detail = runtime
        .core
        .get_app_project(&detail.project.id)
        .map_err(command_error)?;
    canvas_project(&runtime.core, detail).map_err(command_error)
}

#[tauri::command]
pub fn foundation_update_project(
    runtime: tauri::State<'_, FoundationRuntime>,
    input: UpdateCanvasProjectInput,
) -> CommandResult<CanvasProject> {
    let current = runtime
        .core
        .get_app_project(&input.project_id)
        .map_err(command_error)?;
    let detail = runtime
        .core
        .update_app_project(
            &UpdateAppProjectInput {
                project_id: input.project_id,
                name: input.name,
                description: input.description,
                context_refs: current.project.context_refs,
                base_revision: input.base_revision,
            },
            LOCAL_PRINCIPAL_ID,
        )
        .map_err(command_error)?;
    canvas_project(&runtime.core, detail).map_err(command_error)
}

#[tauri::command]
pub fn foundation_put_project_file(
    runtime: tauri::State<'_, FoundationRuntime>,
    input: PutCanvasFileInput,
) -> CommandResult<CanvasProject> {
    runtime
        .core
        .put_project_file(
            &PutProjectFileInput {
                project_id: input.project_id.clone(),
                path: input.path,
                content: input.content,
                media_type: input.media_type,
                base_revision: input.base_revision,
            },
            LOCAL_PRINCIPAL_ID,
        )
        .map_err(command_error)?;
    let detail = runtime
        .core
        .get_app_project(&input.project_id)
        .map_err(command_error)?;
    canvas_project(&runtime.core, detail).map_err(command_error)
}

#[tauri::command]
pub fn foundation_build_project(
    runtime: tauri::State<'_, FoundationRuntime>,
    input: BuildCanvasProjectInput,
) -> CommandResult<CanvasProject> {
    let detail = runtime
        .core
        .get_app_project(&input.project_id)
        .map_err(command_error)?;
    let build = runtime
        .core
        .start_build(
            &input.project_id,
            detail.project.context_refs.clone(),
            LOCAL_PRINCIPAL_ID,
        )
        .map_err(command_error)?;
    let result = (|| -> foundation_core::Result<AppRelease> {
        runtime.core.mark_build_running(&build.id)?;
        let capabilities = project_capabilities(&detail)?;
        runtime.core.publish_build(
            &build.id,
            &AppManifest {
                schema_version: 1,
                app_id: detail.app.id.clone(),
                name: detail.project.name.clone(),
                runtime: AppRuntime::Static {
                    entrypoint: "index.html".into(),
                },
                capabilities,
            },
            LOCAL_PRINCIPAL_ID,
        )
    })();
    if let Err(error) = &result {
        let _ = runtime.core.fail_build(&build.id, &error.to_string());
        return Err(command_error(error));
    }
    let detail = runtime
        .core
        .get_app_project(&input.project_id)
        .map_err(command_error)?;
    canvas_project(&runtime.core, detail).map_err(command_error)
}

#[tauri::command]
pub fn foundation_save_manifest(
    runtime: tauri::State<'_, FoundationRuntime>,
    input: SaveCanvasManifestInput,
) -> CommandResult<CanvasProject> {
    let current = runtime
        .core
        .get_app_project(&input.project_id)
        .map_err(command_error)?;
    let manifest_id = required_value_string(&input.manifest, "id")?;
    if manifest_id != current.app.id {
        return Err("a Canvas manifest cannot change the app ID".into());
    }
    if required_value_string(&input.manifest, "runtime")? != "bundle" {
        return Err("generated Canvas apps must use the bundle runtime".into());
    }
    let name = required_value_string(&input.manifest, "name")?
        .trim()
        .to_string();
    let description = input
        .manifest
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or(&current.project.description)
        .to_string();
    let capabilities = input
        .manifest
        .get("requestedCapabilities")
        .and_then(Value::as_array)
        .ok_or_else(|| "manifest requestedCapabilities must be an array".to_string())?
        .iter()
        .map(|request| {
            request
                .get("id")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
                .ok_or_else(|| "every capability request requires an id".to_string())
        })
        .collect::<CommandResult<Vec<_>>>()?;
    let core_manifest = AppManifest {
        schema_version: 1,
        app_id: current.app.id.clone(),
        name: name.clone(),
        runtime: AppRuntime::Static {
            entrypoint: "index.html".into(),
        },
        capabilities,
    };
    let serialized = serde_json::to_string_pretty(&core_manifest).map_err(command_error)?;
    let manifest_file = current
        .files
        .iter()
        .find(|file| file.path == "manifest.json");
    runtime
        .core
        .update_app_project(
            &UpdateAppProjectInput {
                project_id: input.project_id.clone(),
                name,
                description,
                context_refs: current.project.context_refs.clone(),
                base_revision: current.project.revision,
            },
            LOCAL_PRINCIPAL_ID,
        )
        .map_err(command_error)?;
    runtime
        .core
        .put_project_file(
            &PutProjectFileInput {
                project_id: input.project_id.clone(),
                path: "manifest.json".into(),
                content: serialized,
                media_type: "application/json".into(),
                base_revision: manifest_file.map(|file| file.revision),
            },
            LOCAL_PRINCIPAL_ID,
        )
        .map_err(command_error)?;
    let detail = runtime
        .core
        .get_app_project(&input.project_id)
        .map_err(command_error)?;
    canvas_project(&runtime.core, detail).map_err(command_error)
}

#[tauri::command]
pub fn foundation_install_project(
    runtime: tauri::State<'_, FoundationRuntime>,
    input: InstallCanvasProjectInput,
) -> CommandResult<CanvasProject> {
    let detail = runtime
        .core
        .get_app_project(&input.project_id)
        .map_err(command_error)?;
    let release = runtime
        .core
        .get_release(&input.release_id)
        .map_err(command_error)?;
    if release.app_id != detail.app.id {
        return Err("the selected release does not belong to this Canvas project".into());
    }
    let selected = input.capability_ids;
    for capability in &selected {
        if !release.manifest.capabilities.contains(capability) {
            return Err(format!(
                "release {} does not request capability {capability}",
                release.id
            ));
        }
    }
    for capability in &release.manifest.capabilities {
        if !selected.contains(capability) {
            return Err(format!(
                "release {} requires capability {capability}",
                release.id
            ));
        }
    }
    let grants = selected
        .into_iter()
        .map(|capability| {
            let scope = capability_scope(&detail, &capability)?;
            Ok((capability, scope))
        })
        .collect::<CommandResult<Vec<_>>>()?;
    runtime
        .core
        .install_app_release(&detail.app.id, &release.id, &grants, LOCAL_PRINCIPAL_ID)
        .map_err(command_error)?;
    let detail = runtime
        .core
        .get_app_project(&input.project_id)
        .map_err(command_error)?;
    canvas_project(&runtime.core, detail).map_err(command_error)
}

#[tauri::command]
pub async fn foundation_generated_request(
    runtime: tauri::State<'_, FoundationRuntime>,
    input: GeneratedRequestInput,
) -> CommandResult<Value> {
    let runtime = runtime.inner().clone();
    let principal = runtime
        .core
        .active_principal(&input.app_id, LOCAL_PRINCIPAL_ID)
        .map_err(command_error)?;
    match input.method.as_str() {
        "appState.get" => {
            let key = required_string(&input.params, "key")?;
            let key = generated_app_ui_state_key(key)?;
            serde_json::to_value(
                runtime
                    .core
                    .get_state(&principal, &key)
                    .map_err(command_error)?,
            )
            .map_err(command_error)
        }
        "appState.set" => {
            let key = required_string(&input.params, "key")?;
            let key = generated_app_ui_state_key(key)?;
            let value = input
                .params
                .get("value")
                .cloned()
                .ok_or_else(|| "appState.set requires value".to_string())?;
            let base_revision = input.params.get("baseRevision").and_then(Value::as_i64);
            serde_json::to_value(
                runtime
                    .core
                    .put_state(&principal, &key, value, base_revision)
                    .map_err(command_error)?,
            )
            .map_err(command_error)
        }
        "docket.note.get" => {
            let note_id = required_string(&input.params, "noteId")?;
            runtime
                .core
                .authorize(
                    &principal,
                    CAP_DOCKET_KNOWLEDGE_READ,
                    Some(&CapabilityResource {
                        kind: "docket_note".into(),
                        id: note_id.into(),
                    }),
                )
                .map_err(command_error)?;
            let context = runtime
                .docket
                .knowledge_context(&[note_id.to_string()])
                .map_err(command_error)?;
            serde_json::to_value(context).map_err(command_error)
        }
        "artifact.list" => serde_json::to_value(
            runtime
                .core
                .list_artifacts(&principal)
                .map_err(command_error)?,
        )
        .map_err(command_error),
        "artifact.open" => {
            let artifact_id = required_string(&input.params, "artifactId")?;
            runtime
                .core
                .authorize(&principal, CAP_ARTIFACTS_READ, None)
                .map_err(command_error)?;
            let artifacts = runtime
                .core
                .list_artifacts(&principal)
                .map_err(command_error)?;
            if !artifacts.iter().any(|artifact| artifact.id == artifact_id) {
                return Err("artifact does not belong to this app".into());
            }
            let path = runtime
                .core
                .resolve_artifact_for_shell(artifact_id)
                .map_err(command_error)?;
            open_local_path(&path)?;
            serde_json::to_value(OpenArtifactResult { opened: true }).map_err(command_error)
        }
        _ => Err(format!("unsupported generated app method {}", input.method)),
    }
}

fn desktop_bootstrap(
    runtime: &FoundationRuntime,
) -> foundation_core::Result<FoundationDesktopBootstrap> {
    let FoundationBootstrap {
        principal,
        workspace,
        apps: raw_apps,
        projects: raw_projects,
    } = runtime.core.bootstrap()?;
    let project_by_app = raw_projects
        .iter()
        .map(|project| (project.app_id.clone(), project.id.clone()))
        .collect::<HashMap<_, _>>();
    let mut apps = Vec::new();
    let mut bundles = BTreeMap::new();
    let mut grants = BTreeMap::new();
    let mut installations = BTreeMap::new();
    for app in raw_apps {
        let installation = runtime.core.get_installation(&app.id)?;
        let active_grants = runtime.core.list_active_grants(&app.id)?;
        let frontend_grants = active_grants.iter().map(frontend_grant).collect::<Vec<_>>();
        if installation.is_some()
            && app.trust_kind == "generated"
            && let Some(release) = &app.active_release
        {
            bundles.insert(
                app.id.clone(),
                load_generated_bundle(&runtime.core, release)?,
            );
        }
        let installed = installation.is_some();
        if let Some(installation) = installation {
            installations.insert(
                app.id.clone(),
                frontend_installation(&installation, frontend_grants.clone()),
            );
        }
        grants.insert(app.id.clone(), frontend_grants);
        let mut descriptor = desktop_app(&app, project_by_app.get(&app.id).cloned());
        descriptor.installed = installed;
        descriptor.availability = if installed { "installed" } else { "available" }.into();
        apps.push(descriptor);
    }

    let projects = raw_projects
        .iter()
        .map(|project| {
            let detail = runtime.core.get_app_project(&project.id)?;
            let installation = runtime.core.get_installation(&detail.app.id)?;
            Ok(canvas_summary(&detail, installation.as_ref()))
        })
        .collect::<foundation_core::Result<Vec<_>>>()?;
    Ok(FoundationDesktopBootstrap {
        principal,
        workspace,
        apps,
        projects,
        bundles,
        grants,
        installations,
    })
}

fn canvas_project(
    core: &FoundationCore,
    detail: AppProjectDetail,
) -> foundation_core::Result<CanvasProject> {
    let installation_record = core.get_installation(&detail.app.id)?;
    let grants = core.list_active_grants(&detail.app.id)?;
    let summary = canvas_summary(&detail, installation_record.as_ref());
    let installation = installation_record.as_ref().map(|installation| {
        frontend_installation(installation, grants.iter().map(frontend_grant).collect())
    });
    let installed = installation.is_some();
    let knowledge_bindings = knowledge_bindings(&detail);
    let mut manifest = desktop_app(&detail.app, Some(detail.project.id.clone()));
    manifest.installed = installed;
    manifest.availability = if installed { "installed" } else { "available" }.into();
    if let Ok(draft) = project_manifest(&detail) {
        manifest.name = draft.name;
        manifest.requested_capabilities = draft
            .capabilities
            .iter()
            .map(|capability| capability_request(capability))
            .collect();
    }
    let files = detail.files.iter().map(canvas_file).collect();
    let preview_bundle = detail
        .builds
        .iter()
        .find(|build| build.status == "succeeded" && build.release_id.is_some())
        .and_then(|build| build.release_id.as_deref())
        .map(|release_id| {
            let release = core.get_release(release_id)?;
            load_generated_bundle(core, &release)
        })
        .transpose()?;
    let builds = detail
        .builds
        .iter()
        .map(|build| {
            let release = build
                .release_id
                .as_deref()
                .map(|release_id| core.get_release(release_id))
                .transpose()?;
            Ok(canvas_build(&detail.project.id, build, release.as_ref()))
        })
        .collect::<foundation_core::Result<Vec<_>>>()?;
    Ok(CanvasProject {
        summary,
        files,
        manifest,
        knowledge_bindings,
        builds,
        installation,
        preview_bundle,
    })
}

fn canvas_summary(
    detail: &AppProjectDetail,
    installation: Option<&AppInstallation>,
) -> CanvasProjectSummary {
    let latest = detail.builds.first();
    let latest_release_id = detail
        .builds
        .iter()
        .find_map(|build| build.release_id.clone());
    CanvasProjectSummary {
        id: detail.project.id.clone(),
        name: detail.project.name.clone(),
        description: detail.project.description.clone(),
        monogram: monogram(&detail.project.name),
        theme: theme_for(&detail.app),
        updated_at: detail.project.updated_at.clone(),
        latest_build_status: latest.map(|build| frontend_build_status(&build.status)),
        latest_release_id,
        installed_release_id: installation.map(|installation| installation.release_id.clone()),
        knowledge_binding_count: knowledge_bindings(detail).len(),
    }
}

fn canvas_file(file: &AppProjectFile) -> CanvasSourceFile {
    CanvasSourceFile {
        path: file.path.clone(),
        content: file.content.clone(),
        language: language_for(&file.path, &file.media_type),
        revision: file.revision,
        updated_at: file.updated_at.clone(),
    }
}

fn canvas_build(
    project_id: &str,
    build: &AppBuild,
    published_release: Option<&AppRelease>,
) -> CanvasBuild {
    let release = published_release.map(|release| CanvasRelease {
        id: release.id.clone(),
        project_id: project_id.into(),
        version: format!("0.1.{}", release.release_number),
        entrypoint: release.entrypoint.clone(),
        checksum: release.bundle_sha256.clone(),
        created_at: release.created_at.clone(),
        requested_capabilities: release
            .manifest
            .capabilities
            .iter()
            .map(|capability| capability_request(capability))
            .collect(),
    });
    CanvasBuild {
        id: build.id.clone(),
        project_id: project_id.into(),
        status: frontend_build_status(&build.status),
        logs: vec![CanvasBuildLog {
            id: format!("{}_status", build.id),
            timestamp: build
                .finished_at
                .clone()
                .or_else(|| build.started_at.clone())
                .unwrap_or_else(|| build.created_at.clone()),
            level: if build.status == "failed" {
                "error"
            } else {
                "info"
            }
            .into(),
            message: build
                .error
                .clone()
                .unwrap_or_else(|| format!("Build {}.", frontend_build_status(&build.status))),
        }],
        release,
        error: build.error.clone(),
        started_at: build
            .started_at
            .clone()
            .unwrap_or_else(|| build.created_at.clone()),
        completed_at: build.finished_at.clone(),
    }
}

fn desktop_app(app: &FoundationApp, source_project_id: Option<String>) -> DesktopAppDescriptor {
    let release = app.active_release.as_ref();
    let (runtime, routes) = match release.map(|release| &release.manifest.runtime) {
        Some(AppRuntime::Shell { route }) => (
            "native".into(),
            vec![DesktopRoute {
                id: route.clone(),
                label: app.name.clone(),
                path: format!("/{route}"),
            }],
        ),
        _ => (
            "bundle".into(),
            vec![DesktopRoute {
                id: "home".into(),
                label: "Home".into(),
                path: "/".into(),
            }],
        ),
    };
    let requested_capabilities = release
        .map(|release| {
            release
                .manifest
                .capabilities
                .iter()
                .map(|capability| capability_request(capability))
                .collect()
        })
        .unwrap_or_default();
    DesktopAppDescriptor {
        id: app.id.clone(),
        name: app.name.clone(),
        description: app.description.clone(),
        version: release
            .map(|release| format!("0.1.{}", release.release_number))
            .unwrap_or_else(|| "0.0.0".into()),
        kind: app.trust_kind.clone(),
        runtime,
        monogram: monogram(&app.name),
        theme: theme_for(app),
        routes,
        requested_capabilities,
        pinned: app.trust_kind == "first_party",
        installed: app.status == "active" && release.is_some(),
        availability: if release.is_some() {
            "installed"
        } else {
            "available"
        }
        .into(),
        release_id: release.map(|release| release.id.clone()),
        source_project_id,
    }
}

fn capability_request(capability: &str) -> CapabilityRequest {
    let (label, description, risk) = match capability {
        "foundation.identity.read" => (
            "Foundation identity",
            "Read the active local identity and workspace.",
            "read",
        ),
        "foundation.state.read" => ("App state", "Read this app’s private state.", "read"),
        "foundation.state.write" => (
            "App state",
            "Update this app’s private state with revision checks.",
            "write",
        ),
        "foundation.artifacts.read" => (
            "Artifacts",
            "List and open artifacts created for this app.",
            "read",
        ),
        "foundation.artifacts.write" => (
            "Artifacts",
            "Register outputs created by an approved host workflow.",
            "write",
        ),
        "docket.knowledge.read" => (
            "Docket knowledge",
            "Read explicitly granted Docket notes at their current revisions.",
            "read",
        ),
        "foundation.jobs.run" => (
            "Typed jobs",
            "Run explicitly granted host jobs without arbitrary shell access.",
            "execute",
        ),
        _ => (
            "Capability",
            "Use a scoped Foundation capability.",
            "execute",
        ),
    };
    CapabilityRequest {
        id: capability.into(),
        label: label.into(),
        description: description.into(),
        risk: risk.into(),
        required: true,
        scopes: Vec::new(),
    }
}

fn frontend_grant(grant: &CapabilityGrant) -> FrontendCapabilityGrant {
    let scopes = grant
        .scope
        .as_object()
        .map(|scope| {
            scope
                .iter()
                .flat_map(|(key, value)| match value {
                    Value::Array(values) => values
                        .iter()
                        .filter_map(Value::as_str)
                        .map(|value| format!("{key}:{value}"))
                        .collect(),
                    Value::Bool(true) => vec![key.clone()],
                    _ => Vec::new(),
                })
                .collect()
        })
        .unwrap_or_default();
    FrontendCapabilityGrant {
        id: grant.capability.clone(),
        scopes,
        granted_at: grant.granted_at.clone(),
    }
}

fn frontend_installation(
    installation: &AppInstallation,
    grants: Vec<FrontendCapabilityGrant>,
) -> FrontendInstallation {
    FrontendInstallation {
        id: format!("installation_{}", installation.app_id),
        app_id: installation.app_id.clone(),
        release_id: installation.release_id.clone(),
        grants,
        installed_at: installation.installed_at.clone(),
        updated_at: installation.updated_at.clone(),
    }
}

fn theme_for(app: &FoundationApp) -> DesktopTheme {
    let accent = match app.slug.as_str() {
        "docket" => "#5b5bf0",
        "canvas" => "#de6b35",
        _ => "#3e8ee8",
    };
    DesktopTheme {
        accent: accent.into(),
    }
}

fn load_generated_bundle(
    core: &FoundationCore,
    release: &AppRelease,
) -> foundation_core::Result<GeneratedAppBundle> {
    let html = read_generated_release_text(core, release, &release.entrypoint)?;
    let mut css = Vec::new();
    let mut javascript = Vec::new();
    for file in &release.files {
        if file.path == release.entrypoint {
            continue;
        }
        if file.media_type == "text/css" {
            css.push(read_generated_release_text(core, release, &file.path)?);
        } else if matches!(
            file.media_type.as_str(),
            "text/javascript" | "application/javascript"
        ) {
            javascript.push(read_generated_release_text(core, release, &file.path)?);
        }
    }
    Ok(GeneratedAppBundle {
        html,
        css: (!css.is_empty()).then(|| css.join("\n")),
        javascript: (!javascript.is_empty()).then(|| javascript.join("\n")),
    })
}

fn read_generated_release_text(
    core: &FoundationCore,
    release: &AppRelease,
    relative_path: &str,
) -> foundation_core::Result<String> {
    String::from_utf8(core.read_release_file_for_shell(&release.id, relative_path)?).map_err(|_| {
        foundation_core::FoundationError::Integrity(format!(
            "release {} file {relative_path} is not valid UTF-8",
            release.id
        ))
    })
}

fn project_manifest(detail: &AppProjectDetail) -> foundation_core::Result<AppManifest> {
    let file = detail
        .files
        .iter()
        .find(|file| file.path == "manifest.json")
        .ok_or_else(|| {
            foundation_core::FoundationError::NotFound(format!(
                "manifest.json in project {}",
                detail.project.id
            ))
        })?;
    serde_json::from_str(&file.content).map_err(Into::into)
}

fn project_capabilities(detail: &AppProjectDetail) -> foundation_core::Result<Vec<String>> {
    match project_manifest(detail) {
        Ok(manifest) => Ok(manifest.capabilities),
        Err(foundation_core::FoundationError::NotFound(_)) => Ok(detail
            .app
            .active_release
            .as_ref()
            .map(|release| release.manifest.capabilities.clone())
            .unwrap_or_default()),
        Err(error) => Err(error),
    }
}

fn capability_scope(detail: &AppProjectDetail, capability: &str) -> CommandResult<Value> {
    match capability {
        CAP_DOCKET_KNOWLEDGE_READ => {
            let note_id = detail
                .project
                .context_refs
                .get("docket")
                .and_then(|value| value.get("noteId"))
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    "Docket knowledge access requires an explicit Canvas knowledge binding"
                        .to_string()
                })?;
            Ok(json!({ "noteIds": [note_id] }))
        }
        CAP_JOBS_RUN => Err("typed host jobs are not registered for generated Canvas apps".into()),
        _ => Ok(json!({})),
    }
}

fn knowledge_bindings(detail: &AppProjectDetail) -> Vec<KnowledgeBinding> {
    let docket = detail.project.context_refs.get("docket");
    let Some(docket) = docket.filter(|value| !value.is_null()) else {
        return Vec::new();
    };
    let Some(note_id) = docket.get("noteId").and_then(Value::as_str) else {
        return Vec::new();
    };
    vec![KnowledgeBinding {
        provider: "docket".into(),
        object_type: "note".into(),
        object_id: note_id.into(),
        title: docket
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("Docket note")
            .into(),
        revision: docket.get("revision").and_then(Value::as_i64),
        synced_at: Some(detail.project.updated_at.clone()),
    }]
}

fn default_canvas_files(app_id: &str, name: &str) -> Vec<SeedProjectFile> {
    let safe_name = html_escape(name);
    vec![
        SeedProjectFile {
            path: "index.html".into(),
            media_type: "text/html".into(),
            content: format!(
                r#"<main class="starter">
  <span class="mark">C</span>
  <p>Foundation app</p>
  <h1>{safe_name}</h1>
  <p class="lede">Edit this project in Canvas, build an immutable release, then open it from the Foundation rail.</p>
  <button id="remember" type="button">Remember this click</button>
  <small id="status">App ID · {app_id}</small>
</main>"#
            ),
        },
        SeedProjectFile {
            path: "styles.css".into(),
            media_type: "text/css".into(),
            content: r#":root { color: #f5f3ed; background: #0f1116; font-family: Inter, ui-sans-serif, system-ui; }
* { box-sizing: border-box; }
body { display: grid; min-height: 100vh; place-items: center; background: radial-gradient(circle at 70% 15%, rgba(222,107,53,.18), transparent 32%), #0f1116; }
.starter { width: min(620px, calc(100% - 48px)); padding: 42px; border: 1px solid #30343f; border-radius: 16px; background: rgba(22,25,32,.92); }
.mark { display: grid; width: 38px; height: 38px; place-items: center; border-radius: 9px; background: #de6b35; font-weight: 850; }
p { color: #999da8; } h1 { margin: 18px 0 8px; font-size: 38px; } .lede { max-width: 490px; line-height: 1.55; }
button { margin: 18px 0; padding: 10px 14px; border: 0; border-radius: 7px; background: #de6b35; color: white; font-weight: 700; cursor: pointer; }
small { display: block; color: #676c78; font-family: ui-monospace, monospace; }"#
                .into(),
        },
        SeedProjectFile {
            path: "app.js".into(),
            media_type: "text/javascript".into(),
            content: r##"document.querySelector("#remember")?.addEventListener("click", async () => {
  const status = document.querySelector("#status");
  try {
    const current = await window.foundation.request("appState.get", { key: "starter" });
    const params = { key: "starter", value: { clickedAt: new Date().toISOString() } };
    if (current?.revision) params.baseRevision = current.revision;
    const saved = await window.foundation.request("appState.set", params);
    status.textContent = `Persisted at revision ${saved.revision}`;
  } catch (error) {
    status.textContent = error.message;
  }
});"##
                .into(),
        },
        SeedProjectFile {
            path: "manifest.json".into(),
            media_type: "application/json".into(),
            content: serde_json::to_string_pretty(&AppManifest {
                schema_version: 1,
                app_id: app_id.into(),
                name: name.into(),
                runtime: AppRuntime::Static {
                    entrypoint: "index.html".into(),
                },
                capabilities: vec![
                    "foundation.state.read".into(),
                    "foundation.state.write".into(),
                ],
            })
            .expect("the built-in Canvas starter manifest must serialize"),
        },
    ]
}

fn unique_slug(core: &FoundationCore, name: &str) -> String {
    let base = slugify(name);
    let existing = core
        .list_apps(true)
        .unwrap_or_default()
        .into_iter()
        .map(|app| app.slug)
        .collect::<Vec<_>>();
    if !existing.iter().any(|slug| slug == &base) {
        return base;
    }
    for suffix in 2..10_000 {
        let candidate = format!("{base}-{suffix}");
        if !existing.iter().any(|slug| slug == &candidate) {
            return candidate;
        }
    }
    format!("{base}-{}", Uuid::new_v4().simple())
}

fn slugify(name: &str) -> String {
    let mut slug = String::new();
    let mut separator = false;
    for character in name.to_lowercase().chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character);
            separator = false;
        } else if !separator && !slug.is_empty() {
            slug.push('-');
            separator = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.len() < 2 {
        "canvas-app".into()
    } else {
        slug.chars().take(56).collect()
    }
}

fn monogram(name: &str) -> String {
    let letters = name
        .split_whitespace()
        .filter_map(|part| part.chars().next())
        .take(2)
        .collect::<String>()
        .to_uppercase();
    if letters.is_empty() {
        "A".into()
    } else {
        letters
    }
}

fn language_for(path: &str, media_type: &str) -> String {
    if path.ends_with(".html") || media_type == "text/html" {
        "html"
    } else if path.ends_with(".css") || media_type == "text/css" {
        "css"
    } else if path.ends_with(".ts") {
        "typescript"
    } else if path.ends_with(".js") || media_type.contains("javascript") {
        "javascript"
    } else if path.ends_with(".json") || media_type == "application/json" {
        "json"
    } else if path.ends_with(".md") || media_type == "text/markdown" {
        "markdown"
    } else {
        "text"
    }
    .into()
}

fn frontend_build_status(status: &str) -> String {
    match status {
        "succeeded" => "passed",
        other => other,
    }
    .into()
}

fn required_string<'a>(params: &'a Value, key: &str) -> CommandResult<&'a str> {
    params
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("{key} is required"))
}

fn required_value_string<'a>(value: &'a Value, key: &str) -> CommandResult<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("manifest {key} is required"))
}

fn open_local_path(path: &Path) -> CommandResult<()> {
    #[cfg(target_os = "macos")]
    let status = Command::new("open").arg(path).status();
    #[cfg(target_os = "windows")]
    let status = Command::new("explorer.exe").arg(path).status();
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    let status = Command::new("xdg-open").arg(path).status();
    let status = status.map_err(command_error)?;
    if status.success() {
        Ok(())
    } else {
        Err("the operating system did not open the artifact".into())
    }
}

fn command_error(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn generated_app_ui_state_key(key: &str) -> CommandResult<String> {
    if key.is_empty() || key.len() > 120 || key.chars().any(char::is_control) {
        return Err("app state key must be 1-120 printable characters".into());
    }
    Ok(format!("ui/{key}"))
}

fn html_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

#[cfg(test)]
mod tests {
    use foundation_core::{
        AppManifest, AppRuntime, CreateAppProjectInput, FoundationCore, FoundationError,
        LOCAL_PRINCIPAL_ID, PutProjectFileInput,
    };
    use serde_json::json;

    use super::{
        FoundationRuntime, desktop_bootstrap, generated_app_ui_state_key, load_generated_bundle,
        slugify,
    };

    #[test]
    fn canvas_slugs_are_lowercase_and_stable() {
        assert_eq!(slugify("My First App!"), "my-first-app");
        assert_eq!(slugify("A"), "canvas-app");
    }

    #[test]
    fn generated_app_state_is_forced_into_the_ui_namespace() {
        assert_eq!(
            generated_app_ui_state_key("workspace").unwrap(),
            "ui/workspace"
        );
        assert_eq!(
            generated_app_ui_state_key("production.current").unwrap(),
            "ui/production.current"
        );
    }

    #[test]
    fn generated_bundle_loader_rejects_tampered_javascript() {
        let root = std::env::temp_dir().join(format!(
            "foundation-verified-bundle-{}",
            uuid::Uuid::new_v4()
        ));
        let core = FoundationCore::open(&root).expect("open Foundation test store");
        let project = core
            .create_app_project(
                &CreateAppProjectInput {
                    slug: "verified-bundle".into(),
                    name: "Verified bundle".into(),
                    description: String::new(),
                    context_refs: json!({}),
                },
                LOCAL_PRINCIPAL_ID,
            )
            .expect("create app project");
        for (path, content, media_type) in [
            ("index.html", "<main>verified</main>", "text/html"),
            ("app.js", "console.log('safe');", "application/javascript"),
        ] {
            core.put_project_file(
                &PutProjectFileInput {
                    project_id: project.project.id.clone(),
                    path: path.into(),
                    content: content.into(),
                    media_type: media_type.into(),
                    base_revision: None,
                },
                LOCAL_PRINCIPAL_ID,
            )
            .expect("put app file");
        }
        let build = core
            .start_build(&project.project.id, json!({}), LOCAL_PRINCIPAL_ID)
            .expect("start build");
        let release = core
            .publish_build(
                &build.id,
                &AppManifest {
                    schema_version: 1,
                    app_id: project.app.id,
                    name: project.app.name,
                    runtime: AppRuntime::Static {
                        entrypoint: "index.html".into(),
                    },
                    capabilities: vec![],
                },
                LOCAL_PRINCIPAL_ID,
            )
            .expect("publish release");
        let bundle = load_generated_bundle(&core, &release).expect("load verified bundle");
        assert_eq!(bundle.javascript.as_deref(), Some("console.log('safe');"));

        std::fs::write(
            root.join("releases").join(&release.id).join("app.js"),
            b"console.log('evil');",
        )
        .expect("tamper release JavaScript");
        assert!(matches!(
            load_generated_bundle(&core, &release),
            Err(FoundationError::Integrity(_))
        ));
        drop(core);
        std::fs::remove_dir_all(root).expect("remove Foundation test store");
    }

    #[test]
    fn desktop_bootstrap_keeps_unbuilt_canvas_projects_visible() {
        let root = std::env::temp_dir().join(format!(
            "foundation-unbuilt-bootstrap-{}",
            uuid::Uuid::new_v4()
        ));
        let docket = docket_core::DocketCore::open(&root).expect("open Docket test store");
        let runtime = FoundationRuntime::open(docket).expect("open Foundation runtime");
        let project = runtime
            .core
            .create_app_project(
                &CreateAppProjectInput {
                    slug: "unbuilt-desktop".into(),
                    name: "Unbuilt desktop".into(),
                    description: String::new(),
                    context_refs: json!({}),
                },
                LOCAL_PRINCIPAL_ID,
            )
            .expect("create unbuilt project");

        let snapshot = desktop_bootstrap(&runtime).expect("aggregate desktop bootstrap");
        assert!(
            snapshot
                .projects
                .iter()
                .any(|entry| entry.id == project.project.id),
            "unbuilt project must not be dropped from Canvas"
        );
        let app = snapshot
            .apps
            .iter()
            .find(|entry| entry.id == project.app.id)
            .expect("unbuilt generated app descriptor");
        assert!(!app.installed);
        assert_eq!(app.release_id, None);
        assert!(!snapshot.installations.contains_key(&project.app.id));
        assert!(
            snapshot
                .grants
                .get(&project.app.id)
                .expect("unbuilt grant set")
                .is_empty()
        );
        drop(runtime);
        std::fs::remove_dir_all(root).expect("remove Foundation test store");
    }

    #[test]
    fn published_canvas_release_is_previewable_without_becoming_installed() {
        let root = std::env::temp_dir().join(format!(
            "foundation-published-preview-{}",
            uuid::Uuid::new_v4()
        ));
        let docket = docket_core::DocketCore::open(&root).expect("open Docket test store");
        let runtime = FoundationRuntime::open(docket).expect("open Foundation runtime");
        let project = runtime
            .core
            .create_app_project(
                &CreateAppProjectInput {
                    slug: "published-preview".into(),
                    name: "Published preview".into(),
                    description: String::new(),
                    context_refs: json!({}),
                },
                LOCAL_PRINCIPAL_ID,
            )
            .expect("create preview project");
        runtime
            .core
            .put_project_file(
                &PutProjectFileInput {
                    project_id: project.project.id.clone(),
                    path: "index.html".into(),
                    content: "<main>Published, not installed</main>".into(),
                    media_type: "text/html".into(),
                    base_revision: None,
                },
                LOCAL_PRINCIPAL_ID,
            )
            .expect("put preview entrypoint");
        let build = runtime
            .core
            .start_build(&project.project.id, json!({}), LOCAL_PRINCIPAL_ID)
            .expect("start preview build");
        let release = runtime
            .core
            .publish_build(
                &build.id,
                &AppManifest {
                    schema_version: 1,
                    app_id: project.app.id.clone(),
                    name: project.app.name.clone(),
                    runtime: AppRuntime::Static {
                        entrypoint: "index.html".into(),
                    },
                    capabilities: vec![],
                },
                LOCAL_PRINCIPAL_ID,
            )
            .expect("publish preview release");

        let detail = runtime
            .core
            .get_app_project(&project.project.id)
            .expect("reload preview project");
        let canvas =
            super::canvas_project(&runtime.core, detail).expect("aggregate Canvas project");
        assert!(canvas.installation.is_none());
        assert_eq!(canvas.summary.latest_release_id, Some(release.id.clone()));
        assert_eq!(
            canvas
                .builds
                .first()
                .and_then(|entry| entry.release.as_ref())
                .map(|entry| entry.id.as_str()),
            Some(release.id.as_str())
        );
        assert_eq!(
            canvas
                .preview_bundle
                .as_ref()
                .map(|bundle| bundle.html.as_str()),
            Some("<main>Published, not installed</main>")
        );
        let snapshot = desktop_bootstrap(&runtime).expect("aggregate published bootstrap");
        assert!(!snapshot.installations.contains_key(&project.app.id));
        assert!(!snapshot.bundles.contains_key(&project.app.id));
        assert!(
            !snapshot
                .apps
                .iter()
                .find(|entry| entry.id == project.app.id)
                .expect("published app descriptor")
                .installed
        );
        drop(runtime);
        std::fs::remove_dir_all(root).expect("remove Foundation test store");
    }
}
