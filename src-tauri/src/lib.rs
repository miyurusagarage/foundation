use std::{
    ffi::OsStr,
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpStream},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use docket_core::{
    AnalyzeScreenshotInput, ApplyProposalInput, Bootstrap, CreateNoteInput,
    DeleteModelProfileInput, DocketCore, ExportResult, GraphData, ImportResult, MCP_BIND_HOST,
    MCP_CHALLENGE_PATH, MCP_ENDPOINT_URL, MCP_EVENTS_URL, MCP_HEALTH_PATH, MCP_PARENT_WATCHDOG_ENV,
    MCP_PORT, MCP_SHUTDOWN_PATH, McpActivity, McpInfo, ModelProfile, ModelProfileInput,
    ModelTestResult, NoteChatInput, NoteChatMessage, NoteChatResult, NoteDetail, NoteIdInput,
    NoteSummary, OpenAiChatGptStatus, OrganizeNoteInput, Proposal, ProposalIdInput, ProposalItem,
    RouteInboxItemInput, RouteInboxItemResult, ScreenshotAnalysis, SearchInput, SearchResult,
    SourceAsset, UpdateKnowledgeItemInput, UpdateNoteInput, UpdateProposalItemInput,
    mcp_auth_challenge_is_valid, mcp_service_build_id,
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

mod foundation;
mod model_runtime;

use foundation::{
    FoundationRuntime, foundation_bootstrap, foundation_build_project, foundation_create_project,
    foundation_generated_request, foundation_get_project, foundation_install_project,
    foundation_put_project_file, foundation_save_manifest, foundation_update_project,
};
use model_runtime::{
    ModelRuntimeState, claude_code_status, connect_claude_code, verify_claude_code,
};

type CommandResult<T> = Result<T, String>;

const LIVE_UI_ARG: &str = "--live-ui";
const LIVE_UI_URL: &str = "http://127.0.0.1:5287";
const MCP_ACTIVITY_EVENT: &str = "docket:mcp-activity";
const QUICK_CAPTURE_EVENT: &str = "foundation:quick-capture";
const QUICK_CAPTURE_SAVED_EVENT: &str = "docket:quick-capture-saved";
const QUICK_CAPTURE_DOUBLE_TAP_WINDOW: Duration = Duration::from_millis(650);
// Minimizing takes focus first; the window reports minimized once the animation ends.
const NOW_PIP_MINIMIZE_CHECKS: u32 = 15;
const NOW_PIP_MINIMIZE_INTERVAL: Duration = Duration::from_millis(100);
const MAX_MCP_ACTIVITY_BUFFER: usize = 64 * 1024;

#[derive(Default)]
struct McpRuntimeState {
    startup_error: Mutex<Option<String>>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct QuickCaptureShortcutInfo {
    shortcut: String,
    label: String,
    uses_requested_sequence: bool,
    detail: Option<String>,
}

struct QuickCaptureShortcutState {
    info: QuickCaptureShortcutInfo,
}

#[derive(Default)]
struct QuickCaptureTapState {
    last_tap: Option<Instant>,
    key_down: bool,
}

impl QuickCaptureTapState {
    fn press(&mut self, now: Instant) -> bool {
        if self.key_down {
            return false;
        }
        self.key_down = true;
        if self
            .last_tap
            .is_some_and(|tap| now.duration_since(tap) <= QUICK_CAPTURE_DOUBLE_TAP_WINDOW)
        {
            self.last_tap = None;
            true
        } else {
            self.last_tap = Some(now);
            false
        }
    }

    fn release(&mut self) {
        self.key_down = false;
    }
}

#[derive(Default)]
struct QuickCapturePresentationState {
    launched_from_main: Mutex<bool>,
}

#[derive(Default)]
struct NowPipState {
    // Set by the main window while Now holds something to switch between.
    available: AtomicBool,
    placed: AtomicBool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct McpHealth {
    server: String,
    version: String,
    build_id: String,
    endpoint_url: String,
    data_path: String,
}

#[derive(Deserialize)]
struct McpChallenge {
    server: String,
    nonce: String,
    proof: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateSourceAssetCommandInput {
    bytes: Vec<u8>,
    media_type: String,
    origin: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SourceAssetIdInput {
    asset_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScreenshotAnalysisIdInput {
    analysis_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VisionProfileIdInput {
    profile_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CaptureInboxCommandInput {
    body: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct JournalEntryCommandInput {
    entry_date: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateTaskCommandInput {
    title: String,
    #[serde(default)]
    body: String,
    due_at: Option<String>,
    category: Option<String>,
    #[serde(default)]
    impact: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateTaskCommandInput {
    task_id: String,
    title: String,
    #[serde(default)]
    body: String,
    status: String,
    due_at: Option<String>,
    category: Option<String>,
    #[serde(default)]
    impact: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReorderTasksCommandInput {
    task_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateInboxItemCommandInput {
    item_id: String,
    status: String,
    routed_kind: Option<String>,
    routed_id: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SourceAssetDataUrl {
    asset: SourceAsset,
    data_url: String,
}

enum McpProbeError {
    Unavailable(String),
    Conflict(String),
    Legacy(String),
}

enum McpRelayPreparation {
    Ready,
    Retry(String),
    Stop(String),
}

enum McpActivitySubscriptionError {
    Connect(String),
    Stream(String),
}

impl std::fmt::Display for McpProbeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(message) | Self::Conflict(message) | Self::Legacy(message) => {
                formatter.write_str(message)
            }
        }
    }
}

impl std::fmt::Display for McpActivitySubscriptionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Connect(message) | Self::Stream(message) => formatter.write_str(message),
        }
    }
}

fn live_ui_requested<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    args.into_iter()
        .any(|arg| arg.as_ref() == OsStr::new(LIVE_UI_ARG))
}

fn command_error(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn show_quick_capture(app: &tauri::AppHandle) {
    let launched_from_main = app
        .get_webview_window("main")
        .and_then(|window| window.is_focused().ok())
        .unwrap_or(false);
    *app.state::<QuickCapturePresentationState>()
        .launched_from_main
        .lock()
        .expect("quick capture presentation state") = launched_from_main;
    if !launched_from_main && let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
    if let Some(window) = app.get_webview_window("quick-capture") {
        let _ = window.center();
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        let _ = window.emit(QUICK_CAPTURE_EVENT, ());
    }
}

fn hide_quick_capture(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("quick-capture") {
        let _ = window.hide();
    }
    let launched_from_main = *app
        .state::<QuickCapturePresentationState>()
        .launched_from_main
        .lock()
        .expect("quick capture presentation state");
    #[cfg(target_os = "macos")]
    if !launched_from_main {
        let _ = app.hide();
    }
}

// Tauri has no minimize event on macOS, so a focus loss starts a short watch.
fn watch_for_minimize(app: tauri::AppHandle) {
    thread::spawn(move || {
        for _ in 0..NOW_PIP_MINIMIZE_CHECKS {
            thread::sleep(NOW_PIP_MINIMIZE_INTERVAL);
            let Some(main) = app.get_webview_window("main") else {
                return;
            };
            if main.is_focused().unwrap_or(false) {
                return;
            }
            if main.is_minimized().unwrap_or(false) {
                show_now_pip(&app);
                return;
            }
        }
    });
}

fn show_now_pip(app: &tauri::AppHandle) {
    let state = app.state::<NowPipState>();
    if !state.available.load(Ordering::Relaxed) {
        return;
    }
    let Some(window) = app.get_webview_window("now-pip") else {
        return;
    };
    if !state.placed.swap(true, Ordering::Relaxed) {
        place_now_pip(app, &window);
    }
    let _ = window.show();
}

// The first time it appears, Now sits in the top-right corner of Foundation's screen.
// After that it stays wherever it was dragged.
fn place_now_pip(app: &tauri::AppHandle, window: &tauri::WebviewWindow) {
    let monitor = app
        .get_webview_window("main")
        .and_then(|main| main.current_monitor().ok().flatten())
        .or_else(|| window.primary_monitor().ok().flatten());
    let (Some(monitor), Ok(size)) = (monitor, window.outer_size()) else {
        return;
    };
    let area = monitor.work_area();
    let margin = (16.0 * monitor.scale_factor()).round() as i32;
    let x = area.position.x + area.size.width as i32 - size.width as i32 - margin;
    let y = area.position.y + margin;
    let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
}

fn hide_now_pip(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("now-pip") {
        let _ = window.hide();
    }
}

fn register_quick_capture_shortcut(app: &tauri::App) -> QuickCaptureShortcutInfo {
    #[cfg(target_os = "macos")]
    let requested_shortcut = "Command+Space";
    #[cfg(not(target_os = "macos"))]
    let requested_shortcut = "CommandOrControl+Space";

    let tap_state = Arc::new(Mutex::new(QuickCaptureTapState::default()));
    let handler_tap_state = tap_state.clone();
    let requested_result =
        app.global_shortcut()
            .on_shortcut(requested_shortcut, move |app, _shortcut, event| {
                if event.state != ShortcutState::Pressed {
                    handler_tap_state
                        .lock()
                        .expect("quick capture shortcut state")
                        .release();
                    return;
                }
                let now = Instant::now();
                let mut state = handler_tap_state
                    .lock()
                    .expect("quick capture shortcut state");
                if state.press(now) {
                    drop(state);
                    show_quick_capture(app);
                }
            });

    if requested_result.is_ok() {
        return QuickCaptureShortcutInfo {
            shortcut: requested_shortcut.into(),
            label: if cfg!(target_os = "macos") {
                "⌘Space, Space".into()
            } else {
                "Ctrl+Space, Space".into()
            },
            uses_requested_sequence: true,
            detail: None,
        };
    }

    if let Err(error) = &requested_result {
        eprintln!("Quick capture could not register {requested_shortcut}: {error}");
    }
    let fallback_shortcut = "CommandOrControl+Shift+Space";
    let fallback_key_down = Arc::new(Mutex::new(false));
    let handler_fallback_key_down = fallback_key_down.clone();
    let fallback_result =
        app.global_shortcut()
            .on_shortcut(fallback_shortcut, move |app, _shortcut, event| {
                let mut key_down = handler_fallback_key_down
                    .lock()
                    .expect("quick capture fallback shortcut state");
                if event.state != ShortcutState::Pressed {
                    *key_down = false;
                    return;
                }
                if *key_down {
                    return;
                }
                *key_down = true;
                drop(key_down);
                show_quick_capture(app);
            });
    if let Err(error) = &fallback_result {
        eprintln!("Quick capture could not register {fallback_shortcut}: {error}");
    }

    QuickCaptureShortcutInfo {
        shortcut: if fallback_result.is_ok() {
            fallback_shortcut.into()
        } else {
            String::new()
        },
        label: if fallback_result.is_ok() {
            if cfg!(target_os = "macos") {
                "⌘⇧Space".into()
            } else {
                "Ctrl+Shift+Space".into()
            }
        } else {
            "Unavailable".into()
        },
        uses_requested_sequence: false,
        detail: Some(if cfg!(target_os = "macos") {
            "macOS reserved ⌘Space, so Foundation is using ⌘⇧Space instead.".into()
        } else {
            "The requested shortcut is already in use, so Foundation is using the fallback.".into()
        }),
    }
}

fn canonical_display(path: &Path) -> String {
    path.canonicalize()
        .unwrap_or_else(|_| path.to_path_buf())
        .display()
        .to_string()
}

fn verify_mcp_service_identity(auth_token: &str) -> Result<(), McpProbeError> {
    let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, MCP_PORT);
    verify_mcp_service_identity_at(address, &format!("{MCP_BIND_HOST}:{MCP_PORT}"), auth_token)
}

fn verify_mcp_service_identity_at(
    address: SocketAddrV4,
    host: &str,
    auth_token: &str,
) -> Result<(), McpProbeError> {
    let nonce = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let mut stream = TcpStream::connect_timeout(&address.into(), Duration::from_millis(300))
        .map_err(|error| {
            McpProbeError::Unavailable(format!("MCP service is not reachable: {error}"))
        })?;
    stream
        .set_read_timeout(Some(Duration::from_secs(1)))
        .map_err(|error| {
            McpProbeError::Conflict(format!("failed to configure MCP identity probe: {error}"))
        })?;
    stream
        .set_write_timeout(Some(Duration::from_secs(1)))
        .map_err(|error| {
            McpProbeError::Conflict(format!("failed to configure MCP identity probe: {error}"))
        })?;
    let request = format!(
        "GET {MCP_CHALLENGE_PATH}?nonce={nonce} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).map_err(|error| {
        McpProbeError::Conflict(format!("failed to challenge MCP service: {error}"))
    })?;
    let mut response = Vec::new();
    stream
        .take(64 * 1024)
        .read_to_end(&mut response)
        .map_err(|error| {
            McpProbeError::Conflict(format!("invalid MCP identity response: {error}"))
        })?;
    let response = String::from_utf8(response)
        .map_err(|_| McpProbeError::Conflict("invalid non-HTTP service on the MCP port".into()))?;
    let (headers, body) = response
        .split_once("\r\n\r\n")
        .ok_or_else(|| McpProbeError::Conflict("invalid HTTP service on the MCP port".into()))?;
    let status = headers.lines().next().unwrap_or_default();
    if status.contains(" 404 ") {
        return Err(McpProbeError::Legacy(
            "an unauthenticated legacy Docket MCP service is using the port".into(),
        ));
    }
    if !status.contains(" 200 ") {
        return Err(McpProbeError::Conflict(format!(
            "an unverified service is using {MCP_BIND_HOST}:{MCP_PORT}"
        )));
    }
    let challenge: McpChallenge = serde_json::from_str(body).map_err(|_| {
        McpProbeError::Conflict("the service on the MCP port failed Docket identity proof".into())
    })?;
    if challenge.server != "docket"
        || challenge.nonce != nonce
        || !mcp_auth_challenge_is_valid(auth_token, &nonce, &challenge.proof)
    {
        return Err(McpProbeError::Conflict(
            "the service on the MCP port failed Docket identity proof".into(),
        ));
    }
    Ok(())
}

fn probe_mcp_service(
    expected_data_path: &Path,
    auth_token: &str,
) -> Result<McpHealth, McpProbeError> {
    verify_mcp_service_identity(auth_token)?;
    let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, MCP_PORT);
    let mut stream = TcpStream::connect_timeout(&address.into(), Duration::from_millis(300))
        .map_err(|error| {
            McpProbeError::Unavailable(format!("MCP service is not reachable: {error}"))
        })?;
    stream
        .set_read_timeout(Some(Duration::from_secs(1)))
        .map_err(|error| {
            McpProbeError::Conflict(format!("failed to configure MCP health probe: {error}"))
        })?;
    stream
        .set_write_timeout(Some(Duration::from_secs(1)))
        .map_err(|error| {
            McpProbeError::Conflict(format!("failed to configure MCP health probe: {error}"))
        })?;
    let request = format!(
        "GET {MCP_HEALTH_PATH} HTTP/1.1\r\nHost: {MCP_BIND_HOST}:{MCP_PORT}\r\nAuthorization: Bearer {auth_token}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).map_err(|error| {
        McpProbeError::Conflict(format!("failed to query MCP service: {error}"))
    })?;
    let mut response = Vec::new();
    stream
        .take(64 * 1024)
        .read_to_end(&mut response)
        .map_err(|error| {
            McpProbeError::Conflict(format!("invalid service on MCP port: {error}"))
        })?;
    let response = String::from_utf8(response)
        .map_err(|_| McpProbeError::Conflict("invalid non-HTTP service on MCP port".into()))?;
    let (headers, body) = response
        .split_once("\r\n\r\n")
        .ok_or_else(|| McpProbeError::Conflict("invalid HTTP service on MCP port".into()))?;
    if !headers
        .lines()
        .next()
        .is_some_and(|line| line.contains(" 200 "))
    {
        return Err(McpProbeError::Conflict(format!(
            "another service is using {MCP_BIND_HOST}:{MCP_PORT}"
        )));
    }
    let health: McpHealth = serde_json::from_str(body)
        .map_err(|_| McpProbeError::Conflict("non-Docket service is using the MCP port".into()))?;
    if health.server != "docket" || health.endpoint_url != MCP_ENDPOINT_URL {
        return Err(McpProbeError::Conflict(
            "a different service is using the Docket MCP port".into(),
        ));
    }
    if canonical_display(Path::new(&health.data_path)) != canonical_display(expected_data_path) {
        return Err(McpProbeError::Conflict(format!(
            "Docket MCP is already serving a different workspace at {}",
            health.data_path
        )));
    }
    Ok(health)
}

fn mcp_service_is_current(health: &McpHealth) -> bool {
    health.version == env!("CARGO_PKG_VERSION") && health.build_id == mcp_service_build_id()
}

fn request_mcp_shutdown(auth_token: Option<&str>) -> Result<(), String> {
    let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, MCP_PORT);
    let mut stream = TcpStream::connect_timeout(&address.into(), Duration::from_millis(300))
        .map_err(|error| format!("failed to connect to the old MCP service: {error}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(1)))
        .map_err(|error| format!("failed to configure MCP shutdown request: {error}"))?;
    stream
        .set_write_timeout(Some(Duration::from_secs(1)))
        .map_err(|error| format!("failed to configure MCP shutdown request: {error}"))?;
    let authorization = auth_token
        .map(|token| format!("Authorization: Bearer {token}\r\n"))
        .unwrap_or_default();
    let request = format!(
        "POST {MCP_SHUTDOWN_PATH} HTTP/1.1\r\nHost: {MCP_BIND_HOST}:{MCP_PORT}\r\n{authorization}Content-Length: 0\r\nConnection: close\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|error| format!("failed to request MCP shutdown: {error}"))?;
    let mut response = Vec::new();
    stream
        .take(64 * 1024)
        .read_to_end(&mut response)
        .map_err(|error| format!("invalid MCP shutdown response: {error}"))?;
    let response = String::from_utf8(response)
        .map_err(|_| "invalid non-HTTP MCP shutdown response".to_string())?;
    if response
        .lines()
        .next()
        .is_some_and(|line| line.contains(" 202 "))
    {
        Ok(())
    } else {
        Err("the running Docket MCP service refused to shut down for replacement".into())
    }
}

fn replace_stale_mcp_service(expected_data_path: &Path, auth_token: &str) -> Result<(), String> {
    request_mcp_shutdown(Some(auth_token))?;
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match probe_mcp_service(expected_data_path, auth_token) {
            Err(McpProbeError::Unavailable(_)) => return Ok(()),
            Err(McpProbeError::Conflict(message)) => return Err(message),
            Err(McpProbeError::Legacy(message)) => return Err(message),
            Ok(_) if Instant::now() >= deadline => {
                return Err("the old Docket MCP service did not stop".into());
            }
            Ok(_) => thread::sleep(Duration::from_millis(50)),
        }
    }
}

fn replace_legacy_mcp_service() -> Result<(), String> {
    request_mcp_shutdown(None)?;
    let deadline = Instant::now() + Duration::from_secs(3);
    let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, MCP_PORT);
    loop {
        match TcpStream::connect_timeout(&address.into(), Duration::from_millis(100)) {
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => return Ok(()),
            Err(error) => {
                return Err(format!(
                    "failed while waiting for legacy MCP shutdown: {error}"
                ));
            }
            Ok(_) if Instant::now() >= deadline => {
                return Err("the legacy Docket MCP service did not stop".into());
            }
            Ok(_) => thread::sleep(Duration::from_millis(50)),
        }
    }
}

fn locate_mcp_service_binary() -> Result<PathBuf, String> {
    if let Some(value) = std::env::var_os("FOUNDATION_MCP_BINARY") {
        let path = PathBuf::from(value);
        return path
            .is_file()
            .then_some(path)
            .ok_or_else(|| "FOUNDATION_MCP_BINARY does not point to a file".into());
    }
    if let Ok(current_executable) = std::env::current_exe()
        && let Some(directory) = current_executable.parent()
    {
        let bundled = directory.join(if cfg!(windows) {
            "docket-mcp.exe"
        } else {
            "docket-mcp"
        });
        if bundled.is_file() {
            return Ok(bundled);
        }
    }

    let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let executable = if cfg!(windows) {
        "docket-mcp.exe"
    } else {
        "docket-mcp"
    };
    for candidate in [
        repository.join("target/debug").join(executable),
        repository.join("target/release").join(executable),
    ] {
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err("the bundled docket-mcp service binary was not found".into())
}

fn spawn_mcp_process(binary: &Path, data_dir: &Path) -> Result<std::process::Child, String> {
    let mut command = Command::new(binary);
    command
        .arg("--data-dir")
        .arg(data_dir)
        .env(MCP_PARENT_WATCHDOG_ENV, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    command
        .spawn()
        .map_err(|error| format!("failed to launch {}: {error}", binary.display()))
}

fn supervise_mcp_process(
    binary: PathBuf,
    data_dir: PathBuf,
    auth_token: String,
    mut child: std::process::Child,
) {
    let mut parent_watchdog = child.stdin.take();
    thread::spawn(move || {
        let mut retry_delay = Duration::from_millis(250);
        loop {
            let process_id = child.id();
            match child.wait() {
                Ok(status) if status.success() => return,
                Ok(status) => eprintln!("Docket MCP process {process_id} exited with {status}"),
                Err(error) => {
                    eprintln!("Docket MCP process {process_id} could not be monitored: {error}");
                    return;
                }
            }
            drop(parent_watchdog.take());
            thread::sleep(retry_delay);
            match probe_mcp_service(&data_dir, &auth_token) {
                Ok(_) | Err(McpProbeError::Conflict(_) | McpProbeError::Legacy(_)) => return,
                Err(McpProbeError::Unavailable(_)) => {}
            }
            match spawn_mcp_process(&binary, &data_dir) {
                Ok(mut next_child) => {
                    parent_watchdog = next_child.stdin.take();
                    child = next_child;
                }
                Err(error) => {
                    eprintln!("Docket MCP restart failed: {error}");
                    return;
                }
            }
            retry_delay = (retry_delay * 2).min(Duration::from_secs(5));
        }
    });
}

fn ensure_mcp_service(core: &DocketCore) -> Result<(), String> {
    match probe_mcp_service(core.data_dir(), core.mcp_auth_token()) {
        Ok(health) if mcp_service_is_current(&health) => return Ok(()),
        Ok(_) => replace_stale_mcp_service(core.data_dir(), core.mcp_auth_token())?,
        Err(McpProbeError::Conflict(message)) => return Err(message),
        Err(McpProbeError::Legacy(_)) => replace_legacy_mcp_service()?,
        Err(McpProbeError::Unavailable(_)) => {}
    }

    let binary = locate_mcp_service_binary()?;
    let child = spawn_mcp_process(&binary, core.data_dir())?;
    supervise_mcp_process(
        binary,
        core.data_dir().to_path_buf(),
        core.mcp_auth_token().to_string(),
        child,
    );

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match probe_mcp_service(core.data_dir(), core.mcp_auth_token()) {
            Ok(_) => return Ok(()),
            Err(McpProbeError::Conflict(message)) => return Err(message),
            Err(McpProbeError::Legacy(message)) => return Err(message),
            Err(McpProbeError::Unavailable(message)) if Instant::now() >= deadline => {
                return Err(format!("Docket MCP did not become ready: {message}"));
            }
            Err(McpProbeError::Unavailable(_)) => thread::sleep(Duration::from_millis(50)),
        }
    }
}

fn prepare_mcp_activity_service(core: &DocketCore) -> McpRelayPreparation {
    match probe_mcp_service(core.data_dir(), core.mcp_auth_token()) {
        Ok(health) if mcp_service_is_current(&health) => return McpRelayPreparation::Ready,
        Err(McpProbeError::Conflict(message)) => return McpRelayPreparation::Stop(message),
        Ok(_) | Err(McpProbeError::Unavailable(_) | McpProbeError::Legacy(_)) => {}
    }

    match ensure_mcp_service(core) {
        Ok(()) => McpRelayPreparation::Ready,
        Err(error) => match probe_mcp_service(core.data_dir(), core.mcp_auth_token()) {
            Err(McpProbeError::Conflict(message) | McpProbeError::Legacy(message)) => {
                McpRelayPreparation::Stop(message)
            }
            _ => McpRelayPreparation::Retry(error),
        },
    }
}

fn parse_mcp_activity_chunk(
    buffer: &mut Vec<u8>,
    chunk: &[u8],
) -> Result<Vec<McpActivity>, String> {
    if chunk.len() > MAX_MCP_ACTIVITY_BUFFER.saturating_sub(buffer.len()) {
        return Err("Docket MCP activity stream exceeded its buffer limit".into());
    }
    buffer.extend_from_slice(chunk);

    let mut activities = Vec::new();
    while let Some(line_end) = buffer.iter().position(|byte| *byte == b'\n') {
        let mut line = buffer.drain(..=line_end).collect::<Vec<_>>();
        line.pop();
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        let Some(data) = line.strip_prefix(b"data:") else {
            continue;
        };
        let data = data.strip_prefix(b" ").unwrap_or(data);
        let activity = serde_json::from_slice::<McpActivity>(data)
            .map_err(|error| format!("invalid Docket MCP activity event: {error}"))?;
        activities.push(activity);
    }
    Ok(activities)
}

async fn subscribe_to_mcp_activity(
    app: &tauri::AppHandle,
    client: &reqwest::Client,
    auth_token: &str,
) -> Result<(), McpActivitySubscriptionError> {
    let response = client
        .get(MCP_EVENTS_URL)
        .bearer_auth(auth_token)
        .send()
        .await
        .map_err(|error| {
            McpActivitySubscriptionError::Connect(format!(
                "Docket MCP activity stream is unavailable: {error}"
            ))
        })?;
    if !response.status().is_success() {
        return Err(McpActivitySubscriptionError::Connect(format!(
            "Docket MCP activity stream returned HTTP {}",
            response.status()
        )));
    }

    // Events can be lost while the process or connection is down. A reconnect
    // invalidation makes the frontend reconcile with SQLite before continuing.
    app.emit(
        MCP_ACTIVITY_EVENT,
        McpActivity {
            sequence: 0,
            tool: "connected".into(),
            mutating: false,
        },
    )
    .map_err(|error| {
        McpActivitySubscriptionError::Stream(format!(
            "failed to notify the Docket frontend: {error}"
        ))
    })?;

    let mut stream = response.bytes_stream();
    let mut buffer = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| {
            McpActivitySubscriptionError::Stream(format!(
                "Docket MCP activity stream failed: {error}"
            ))
        })?;
        let activities = parse_mcp_activity_chunk(&mut buffer, &chunk)
            .map_err(McpActivitySubscriptionError::Stream)?;
        for activity in activities {
            app.emit(MCP_ACTIVITY_EVENT, activity).map_err(|error| {
                McpActivitySubscriptionError::Stream(format!(
                    "failed to notify the Docket frontend: {error}"
                ))
            })?;
        }
    }
    Err(McpActivitySubscriptionError::Stream(
        "Docket MCP activity stream ended".into(),
    ))
}

async fn relay_mcp_activity(app: tauri::AppHandle, core: DocketCore) {
    let client = match reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(1))
        .build()
    {
        Ok(client) => client,
        Err(error) => {
            eprintln!("Docket MCP activity client could not be created: {error}");
            return;
        }
    };
    let mut retry_delay = Duration::from_millis(250);

    loop {
        let preparation_core = core.clone();
        let preparation = tauri::async_runtime::spawn_blocking(move || {
            prepare_mcp_activity_service(&preparation_core)
        })
        .await
        .unwrap_or_else(|error| {
            McpRelayPreparation::Retry(format!("MCP recovery task failed: {error}"))
        });
        match preparation {
            McpRelayPreparation::Ready => {
                if let Ok(mut startup_error) = app.state::<McpRuntimeState>().startup_error.lock() {
                    *startup_error = None;
                }
            }
            McpRelayPreparation::Retry(error) => {
                if let Ok(mut startup_error) = app.state::<McpRuntimeState>().startup_error.lock() {
                    *startup_error = Some(error.clone());
                }
                eprintln!("Docket MCP recovery failed: {error}");
                tokio::time::sleep(retry_delay).await;
                retry_delay = (retry_delay * 2).min(Duration::from_secs(5));
                continue;
            }
            McpRelayPreparation::Stop(error) => {
                if let Ok(mut startup_error) = app.state::<McpRuntimeState>().startup_error.lock() {
                    *startup_error = Some(error.clone());
                }
                eprintln!("Docket MCP activity relay stopped: {error}");
                return;
            }
        }

        let stream_error = subscribe_to_mcp_activity(&app, &client, core.mcp_auth_token())
            .await
            .expect_err("the persistent MCP activity stream only returns after disconnect");
        eprintln!("{stream_error}");
        if matches!(stream_error, McpActivitySubscriptionError::Stream(_)) {
            retry_delay = Duration::from_millis(250);
        } else {
            retry_delay = (retry_delay * 2).min(Duration::from_secs(5));
        }
        tokio::time::sleep(retry_delay).await;
    }
}

fn current_mcp_info(core: &DocketCore, runtime: &McpRuntimeState) -> McpInfo {
    let (mut info, setup_error) = match locate_mcp_service_binary() {
        Ok(binary) => (core.mcp_setup_info(&binary), None),
        Err(error) => {
            let mut info = core.mcp_info();
            info.configured = false;
            info.configuration_state = "binary_missing".into();
            info.config_snippet.clear();
            (info, Some(error))
        }
    };
    match probe_mcp_service(core.data_dir(), core.mcp_auth_token()) {
        Ok(health) if mcp_service_is_current(&health) => {
            info.running = true;
            info.runtime_error = setup_error;
        }
        Ok(_) => {
            info.running = false;
            info.runtime_error = Some(
                "Docket MCP is running an older build; start the service to replace it".into(),
            );
        }
        Err(error) => {
            info.running = false;
            info.runtime_error = setup_error.or_else(|| {
                runtime
                    .startup_error
                    .lock()
                    .ok()
                    .and_then(|error| error.clone())
                    .or_else(|| Some(error.to_string()))
            });
        }
    }
    info
}

#[tauri::command]
fn bootstrap(
    core: tauri::State<'_, DocketCore>,
    mcp_runtime: tauri::State<'_, McpRuntimeState>,
) -> CommandResult<Bootstrap> {
    let mut bootstrap = core.bootstrap().map_err(command_error)?;
    bootstrap.mcp = current_mcp_info(core.inner(), mcp_runtime.inner());
    Ok(bootstrap)
}

#[tauri::command]
fn get_note(core: tauri::State<'_, DocketCore>, input: NoteIdInput) -> CommandResult<NoteDetail> {
    core.get_note(&input.note_id).map_err(command_error)
}

#[tauri::command]
fn create_note(
    core: tauri::State<'_, DocketCore>,
    input: CreateNoteInput,
) -> CommandResult<NoteDetail> {
    core.create_note(
        &input.title,
        &input.body,
        "user",
        "desktop",
        "desktop:create",
    )
    .map_err(command_error)
}

#[tauri::command]
fn capture_to_inbox(
    app: tauri::AppHandle,
    core: tauri::State<'_, DocketCore>,
    input: CaptureInboxCommandInput,
) -> CommandResult<NoteDetail> {
    let note = core
        .capture_to_inbox(&input.body, "user", "desktop", "desktop:quick-capture")
        .map_err(command_error)?;
    let _ = app.emit_to(
        "main",
        QUICK_CAPTURE_SAVED_EVENT,
        note.note.summary.id.clone(),
    );
    Ok(note)
}

#[tauri::command]
fn get_or_create_journal_entry(
    core: tauri::State<'_, DocketCore>,
    input: JournalEntryCommandInput,
) -> CommandResult<NoteDetail> {
    core.get_or_create_journal_entry(&input.entry_date, "user", "desktop", "desktop:journal")
        .map_err(command_error)
}

#[tauri::command]
fn create_task(
    core: tauri::State<'_, DocketCore>,
    input: CreateTaskCommandInput,
) -> CommandResult<docket_core::KnowledgeItem> {
    core.create_task(
        &input.title,
        &input.body,
        input.due_at.as_deref(),
        input.category.as_deref(),
        input.impact.as_deref(),
        "user",
        "desktop",
        "desktop:task-create",
    )
    .map_err(command_error)
}

#[tauri::command]
fn update_task(
    core: tauri::State<'_, DocketCore>,
    input: UpdateTaskCommandInput,
) -> CommandResult<docket_core::KnowledgeItem> {
    core.update_task(
        &input.task_id,
        &input.title,
        &input.body,
        &input.status,
        input.due_at.as_deref(),
        input.category.as_deref(),
        input.impact.as_deref(),
        "user",
        "desktop",
        "desktop:task-update",
    )
    .map_err(command_error)
}

#[tauri::command]
fn reorder_tasks(
    core: tauri::State<'_, DocketCore>,
    input: ReorderTasksCommandInput,
) -> CommandResult<Vec<docket_core::KnowledgeItem>> {
    core.reorder_tasks(&input.task_ids, "user", "desktop", "desktop:task-reorder")
        .map_err(command_error)
}

#[tauri::command]
fn update_inbox_item(
    core: tauri::State<'_, DocketCore>,
    input: UpdateInboxItemCommandInput,
) -> CommandResult<docket_core::InboxItem> {
    core.update_inbox_item(
        &input.item_id,
        &input.status,
        input.routed_kind.as_deref(),
        input.routed_id.as_deref(),
    )
    .map_err(command_error)
}

#[tauri::command]
fn route_inbox_item(
    core: tauri::State<'_, DocketCore>,
    input: RouteInboxItemInput,
) -> CommandResult<RouteInboxItemResult> {
    let provenance = if input.destination_kind == "task" {
        "desktop:task-inbox-route"
    } else {
        "desktop:inbox-route"
    };
    core.route_inbox_item(&input, "user", "desktop", provenance)
        .map_err(command_error)
}

#[tauri::command]
fn quick_capture_shortcut_info(
    state: tauri::State<'_, QuickCaptureShortcutState>,
) -> QuickCaptureShortcutInfo {
    state.info.clone()
}

#[tauri::command]
fn show_quick_capture_window(app: tauri::AppHandle) {
    show_quick_capture(&app);
}

#[tauri::command]
fn hide_quick_capture_window(app: tauri::AppHandle) {
    hide_quick_capture(&app);
}

#[tauri::command]
fn set_now_pip_available(
    app: tauri::AppHandle,
    state: tauri::State<'_, NowPipState>,
    available: bool,
) {
    state.available.store(available, Ordering::Relaxed);
    if !available {
        hide_now_pip(&app);
    }
}

// The main window's page also reports when it is hidden or shown, which covers a
// background window minimized or restored without ever taking focus.
#[tauri::command]
fn main_window_visibility_changed(app: tauri::AppHandle, visible: bool) {
    if visible {
        hide_now_pip(&app);
    } else {
        watch_for_minimize(app);
    }
}

#[tauri::command]
fn restore_main_window(app: tauri::AppHandle) {
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.unminimize();
        let _ = main.show();
        let _ = main.set_focus();
    }
    hide_now_pip(&app);
}

#[tauri::command]
fn update_note(
    core: tauri::State<'_, DocketCore>,
    input: UpdateNoteInput,
) -> CommandResult<NoteDetail> {
    core.update_note(
        &input.note_id,
        &input.title,
        &input.body,
        input.base_revision,
        "user",
        "desktop",
        "desktop:edit",
    )
    .map_err(command_error)
}

#[tauri::command]
fn archive_note(core: tauri::State<'_, DocketCore>, input: NoteIdInput) -> CommandResult<()> {
    core.archive_note(&input.note_id, "user", "desktop")
        .map_err(command_error)
}

#[tauri::command]
fn list_archived_notes(core: tauri::State<'_, DocketCore>) -> CommandResult<Vec<NoteSummary>> {
    core.list_notes(true)
        .map(|notes| notes.into_iter().filter(|note| note.archived).collect())
        .map_err(command_error)
}

#[tauri::command]
fn restore_note(
    core: tauri::State<'_, DocketCore>,
    input: NoteIdInput,
) -> CommandResult<NoteDetail> {
    core.restore_note(&input.note_id, "user", "desktop")
        .map_err(command_error)
}

#[tauri::command]
fn create_source_asset(
    core: tauri::State<'_, DocketCore>,
    input: CreateSourceAssetCommandInput,
) -> CommandResult<SourceAsset> {
    core.create_source_asset(input.bytes, &input.media_type, &input.origin)
        .map_err(command_error)
}

#[tauri::command]
fn get_source_asset_data_url(
    core: tauri::State<'_, DocketCore>,
    input: SourceAssetIdInput,
) -> CommandResult<SourceAssetDataUrl> {
    let asset = core.source_asset(&input.asset_id).map_err(command_error)?;
    let data_url = core
        .source_asset_data_url(&input.asset_id)
        .map_err(command_error)?;
    Ok(SourceAssetDataUrl { asset, data_url })
}

#[tauri::command]
fn get_screenshot_analysis(
    core: tauri::State<'_, DocketCore>,
    input: ScreenshotAnalysisIdInput,
) -> CommandResult<ScreenshotAnalysis> {
    core.screenshot_analysis(&input.analysis_id)
        .map_err(command_error)
}

#[tauri::command]
async fn verify_vision_profile(
    core: tauri::State<'_, DocketCore>,
    input: VisionProfileIdInput,
) -> CommandResult<ModelProfile> {
    let core = core.inner().clone();
    core.verify_vision_profile(&input.profile_id)
        .await
        .map_err(command_error)?;
    core.get_model_profile(&input.profile_id)
        .map_err(command_error)
}

#[tauri::command]
async fn analyze_screenshot(
    core: tauri::State<'_, DocketCore>,
    input: AnalyzeScreenshotInput,
) -> CommandResult<ScreenshotAnalysis> {
    let core = core.inner().clone();
    core.analyze_screenshot(&input).await.map_err(command_error)
}

#[tauri::command]
fn search(
    core: tauri::State<'_, DocketCore>,
    input: SearchInput,
) -> CommandResult<Vec<SearchResult>> {
    core.search(&input.query, input.limit.unwrap_or(30))
        .map_err(command_error)
}

#[tauri::command]
async fn organize_note(
    core: tauri::State<'_, DocketCore>,
    input: OrganizeNoteInput,
) -> CommandResult<Proposal> {
    let core = core.inner().clone();
    core.organize_note(&input.note_id, &input.profile_id)
        .await
        .map_err(command_error)
}

#[tauri::command]
async fn chat_with_note(
    core: tauri::State<'_, DocketCore>,
    input: NoteChatInput,
) -> CommandResult<NoteChatResult> {
    let core = core.inner().clone();
    core.chat_with_note(&input).await.map_err(command_error)
}

#[tauri::command]
fn list_note_chat_messages(
    core: tauri::State<'_, DocketCore>,
    input: NoteIdInput,
) -> CommandResult<Vec<NoteChatMessage>> {
    core.list_note_chat_messages(&input.note_id)
        .map_err(command_error)
}

#[tauri::command]
fn update_proposal_item(
    core: tauri::State<'_, DocketCore>,
    input: UpdateProposalItemInput,
) -> CommandResult<ProposalItem> {
    core.update_proposal_item(&input.item_id, &input.title, &input.body, input.selected)
        .map_err(command_error)
}

#[tauri::command]
fn apply_proposal(
    core: tauri::State<'_, DocketCore>,
    input: ApplyProposalInput,
) -> CommandResult<NoteDetail> {
    core.apply_proposal(&input.proposal_id, &input.item_ids, "user", "desktop")
        .map_err(command_error)
}

#[tauri::command]
fn reject_proposal(
    core: tauri::State<'_, DocketCore>,
    input: ProposalIdInput,
) -> CommandResult<()> {
    core.reject_proposal(&input.proposal_id)
        .map_err(command_error)
}

#[tauri::command]
fn update_knowledge_item(
    core: tauri::State<'_, DocketCore>,
    input: UpdateKnowledgeItemInput,
) -> CommandResult<docket_core::KnowledgeItem> {
    core.update_knowledge_item(
        &input.item_id,
        &input.status,
        "user",
        "desktop",
        "desktop:knowledge-status",
    )
    .map_err(command_error)
}

#[tauri::command]
fn save_model_profile(
    core: tauri::State<'_, DocketCore>,
    mut input: ModelProfileInput,
) -> CommandResult<ModelProfile> {
    if input
        .api_key_env
        .as_deref()
        .is_some_and(|name| !name.trim().is_empty())
    {
        return Err("Desktop model profiles use the OS keychain. Environment-variable bindings are reserved for trusted headless configuration.".into());
    }
    input.api_key_env = None;
    core.save_model_profile(&input).map_err(command_error)
}

#[tauri::command]
fn delete_model_profile(
    core: tauri::State<'_, DocketCore>,
    input: DeleteModelProfileInput,
) -> CommandResult<()> {
    core.delete_model_profile(&input.profile_id)
        .map_err(command_error)
}

#[tauri::command]
async fn test_model_profile(
    core: tauri::State<'_, DocketCore>,
    input: DeleteModelProfileInput,
) -> CommandResult<ModelTestResult> {
    let core = core.inner().clone();
    core.test_model_profile(&input.profile_id)
        .await
        .map_err(command_error)
}

#[tauri::command]
fn get_openai_chatgpt_status(
    core: tauri::State<'_, DocketCore>,
) -> CommandResult<OpenAiChatGptStatus> {
    core.openai_chatgpt_status().map_err(command_error)
}

#[tauri::command]
async fn connect_openai_chatgpt(
    core: tauri::State<'_, DocketCore>,
) -> CommandResult<OpenAiChatGptStatus> {
    let core = core.inner().clone();
    core.connect_openai_chatgpt().await.map_err(command_error)
}

#[tauri::command]
async fn disconnect_openai_chatgpt(
    core: tauri::State<'_, DocketCore>,
) -> CommandResult<OpenAiChatGptStatus> {
    let core = core.inner().clone();
    core.disconnect_openai_chatgpt()
        .await
        .map_err(command_error)
}

#[tauri::command]
fn get_graph(core: tauri::State<'_, DocketCore>) -> CommandResult<GraphData> {
    core.graph().map_err(command_error)
}

#[tauri::command]
fn import_markdown_dialog(
    core: tauri::State<'_, DocketCore>,
) -> CommandResult<Option<ImportResult>> {
    let paths = rfd::FileDialog::new()
        .add_filter("Markdown", &["md", "markdown"])
        .set_title("Import Markdown into Docket")
        .pick_files();
    paths
        .map(|paths| {
            core.import_markdown(&paths, "import", "desktop-markdown-importer")
                .map_err(command_error)
        })
        .transpose()
}

#[tauri::command]
fn export_workspace_dialog(
    core: tauri::State<'_, DocketCore>,
) -> CommandResult<Option<ExportResult>> {
    let directory: Option<PathBuf> = rfd::FileDialog::new()
        .set_title("Export Docket workspace")
        .pick_folder();
    directory
        .map(|directory| core.export_workspace(&directory).map_err(command_error))
        .transpose()
}

#[tauri::command]
fn mcp_info(
    core: tauri::State<'_, DocketCore>,
    mcp_runtime: tauri::State<'_, McpRuntimeState>,
) -> McpInfo {
    current_mcp_info(core.inner(), mcp_runtime.inner())
}

#[tauri::command]
fn start_mcp_service(
    core: tauri::State<'_, DocketCore>,
    mcp_runtime: tauri::State<'_, McpRuntimeState>,
) -> CommandResult<McpInfo> {
    let result = ensure_mcp_service(core.inner());
    if let Ok(mut startup_error) = mcp_runtime.startup_error.lock() {
        *startup_error = result.as_ref().err().cloned();
    }
    result?;
    Ok(current_mcp_info(core.inner(), mcp_runtime.inner()))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let mut context = tauri::generate_context!();
    if live_ui_requested(std::env::args_os()) {
        let live_ui_url = LIVE_UI_URL
            .parse()
            .expect("Foundation's fixed live UI URL must be valid");
        context.config_mut().build.frontend_dist =
            Some(tauri::utils::config::FrontendDist::Url(live_ui_url));
        eprintln!("Foundation live UI: {LIVE_UI_URL}");
    }

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .setup(|app| {
            let core = DocketCore::open_default()
                .map_err(|error| Box::<dyn std::error::Error>::from(error.to_string()))?;
            let model_runtime = ModelRuntimeState::open(core.data_dir().join("model-runtime"))
                .map_err(|error| Box::<dyn std::error::Error>::from(error.to_string()))?;
            let core = core.with_model_runtime(Arc::new(model_runtime.clone()));
            let foundation = FoundationRuntime::open(core.clone())
                .map_err(|error| Box::<dyn std::error::Error>::from(error.to_string()))?;
            let startup_error = ensure_mcp_service(&core).err();
            if let Some(error) = &startup_error {
                eprintln!("Docket MCP startup failed: {error}");
            }
            app.manage(McpRuntimeState {
                startup_error: Mutex::new(startup_error),
            });
            let activity_core = core.clone();
            app.manage(core);
            app.manage(foundation);
            app.manage(model_runtime);
            app.manage(QuickCapturePresentationState::default());
            let quick_capture_shortcut = register_quick_capture_shortcut(app);
            app.manage(QuickCaptureShortcutState {
                info: quick_capture_shortcut,
            });
            if let Some(window) = app.get_webview_window("quick-capture") {
                let app_to_hide = app.handle().clone();
                window.on_window_event(move |event| {
                    if matches!(event, tauri::WindowEvent::Focused(false)) {
                        hide_quick_capture(&app_to_hide);
                    }
                });
            }
            app.manage(NowPipState::default());
            if let Some(window) = app.get_webview_window("main") {
                let app_handle = app.handle().clone();
                window.on_window_event(move |event| match event {
                    tauri::WindowEvent::Focused(true) => hide_now_pip(&app_handle),
                    tauri::WindowEvent::Focused(false) => watch_for_minimize(app_handle.clone()),
                    _ => {}
                });
            }
            tauri::async_runtime::spawn(relay_mcp_activity(app.handle().clone(), activity_core));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            bootstrap,
            get_note,
            create_note,
            capture_to_inbox,
            get_or_create_journal_entry,
            create_task,
            update_task,
            reorder_tasks,
            update_inbox_item,
            route_inbox_item,
            quick_capture_shortcut_info,
            show_quick_capture_window,
            hide_quick_capture_window,
            set_now_pip_available,
            main_window_visibility_changed,
            restore_main_window,
            update_note,
            archive_note,
            list_archived_notes,
            restore_note,
            create_source_asset,
            get_source_asset_data_url,
            get_screenshot_analysis,
            verify_vision_profile,
            analyze_screenshot,
            search,
            organize_note,
            chat_with_note,
            list_note_chat_messages,
            update_proposal_item,
            apply_proposal,
            reject_proposal,
            update_knowledge_item,
            save_model_profile,
            delete_model_profile,
            test_model_profile,
            get_openai_chatgpt_status,
            connect_openai_chatgpt,
            disconnect_openai_chatgpt,
            get_graph,
            import_markdown_dialog,
            export_workspace_dialog,
            mcp_info,
            start_mcp_service,
            claude_code_status,
            connect_claude_code,
            verify_claude_code,
            foundation_bootstrap,
            foundation_get_project,
            foundation_create_project,
            foundation_update_project,
            foundation_put_project_file,
            foundation_build_project,
            foundation_save_manifest,
            foundation_install_project,
            foundation_generated_request,
        ])
        .build(context)
        .expect("error while building Foundation");
    app.run(|app, event| {
        #[cfg(target_os = "macos")]
        if matches!(event, tauri::RunEvent::Reopen { .. })
            && let Some(window) = app.get_webview_window("main")
        {
            let _ = app.show();
            let _ = window.show();
            let _ = window.unminimize();
            let _ = window.set_focus();
        }
    });
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        net::{Ipv4Addr, SocketAddrV4, TcpListener},
        thread,
        time::{Duration, Instant},
    };

    use super::{
        McpActivity, McpProbeError, QuickCaptureTapState, live_ui_requested,
        parse_mcp_activity_chunk, verify_mcp_service_identity_at,
    };

    #[test]
    fn live_ui_requires_the_explicit_flag() {
        assert!(live_ui_requested(["foundation", "--live-ui"]));
        assert!(!live_ui_requested(["foundation"]));
        assert!(!live_ui_requested([
            "foundation",
            "--live-ui=http://example.com"
        ]));
    }

    #[test]
    fn quick_capture_double_tap_requires_two_distinct_key_presses() {
        let mut state = QuickCaptureTapState::default();
        let started = Instant::now();
        assert!(!state.press(started));
        assert!(!state.press(started + Duration::from_millis(30)));
        state.release();
        assert!(state.press(started + Duration::from_millis(100)));
        state.release();

        assert!(!state.press(started + Duration::from_millis(800)));
        state.release();
        assert!(!state.press(started + Duration::from_millis(1_500)));
    }

    #[test]
    fn mcp_activity_parser_handles_split_sse_lines_and_keepalives() {
        let mut buffer = Vec::new();
        assert!(
            parse_mcp_activity_chunk(
                &mut buffer,
                b": keep-alive\r\ndata: {\"sequence\":4,\"tool\":\"up"
            )
            .unwrap()
            .is_empty()
        );
        assert_eq!(
            parse_mcp_activity_chunk(&mut buffer, b"date\",\"mutating\":true}\r\n\r\n").unwrap(),
            vec![McpActivity {
                sequence: 4,
                tool: "update".into(),
                mutating: true,
            }]
        );
        assert!(buffer.is_empty());
    }

    #[test]
    fn hostile_listener_never_receives_the_mcp_bearer_token() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind hostile listener");
        let address = match listener.local_addr().expect("hostile listener address") {
            std::net::SocketAddr::V4(address) => address,
            std::net::SocketAddr::V6(_) => panic!("expected IPv4 hostile listener"),
        };
        let hostile = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept identity probe");
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            loop {
                let count = stream.read(&mut buffer).expect("read identity probe");
                if count == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..count]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            let body = r#"{"server":"docket","nonce":"forged","proof":"forged"}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            )
            .expect("write forged identity proof");
            String::from_utf8(request).expect("identity request is UTF-8")
        });

        let token = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        assert!(matches!(
            verify_mcp_service_identity_at(
                SocketAddrV4::new(*address.ip(), address.port()),
                &address.to_string(),
                token
            ),
            Err(McpProbeError::Conflict(_))
        ));
        let request = hostile.join().expect("hostile listener");
        assert!(request.starts_with("GET /challenge?nonce="));
        assert!(!request.to_ascii_lowercase().contains("authorization:"));
        assert!(!request.contains(token));
    }
}
