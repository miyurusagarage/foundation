use std::{
    fmt,
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use docket_core::{
    CLAUDE_CODE_PROVIDER_KIND, DocketError, ModelRuntime, ModelRuntimeRequest, ModelRuntimeResponse,
};

const RUNTIME_RESOURCE_DIRECTORY: &str = "model-runtime";
const CLAUDE_PROBE_SCRIPT: &str = "claude-connection-probe.mjs";
const CLAUDE_MODEL_WORKER_SCRIPT: &str = "claude-model-worker.mjs";
const CLAUDE_STATUS_TIMEOUT: Duration = Duration::from_secs(5);
const CLAUDE_LOGIN_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const CLAUDE_VERIFY_TIMEOUT: Duration = Duration::from_secs(45);
const CLAUDE_MODEL_TIMEOUT: Duration = Duration::from_secs(120);
const CLAUDE_MODEL_INNER_TIMEOUT_MS: u64 = 105_000;
const PROCESS_OUTPUT_LIMIT: usize = 64 * 1024;
const MODEL_PROCESS_OUTPUT_LIMIT: usize = 4 * 1024 * 1024;
const CLAUDE_VERIFICATION_FILE_NAME: &str = "claude-code-verification.json";
const CLAUDE_VERIFICATION_SCHEMA_VERSION: u32 = 1;
#[cfg(unix)]
const PRIVATE_DIRECTORY_MODE: u32 = 0o700;
#[cfg(unix)]
const PRIVATE_FILE_MODE: u32 = 0o600;
const CLAUDE_CREDENTIAL_ENVIRONMENT: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_AWS_WORKSPACE_ID",
    "ANTHROPIC_BASE_URL",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_USE_ANTHROPIC_AWS",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
];

type ModelRuntimeResult<T> = Result<T, String>;

#[derive(Clone)]
pub struct ModelRuntimeState {
    inner: Arc<ModelRuntimeStateInner>,
}

impl fmt::Debug for ModelRuntimeState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ModelRuntimeState")
            .field("data_dir", &self.inner.data_dir)
            .finish_non_exhaustive()
    }
}

struct ModelRuntimeStateInner {
    data_dir: PathBuf,
    claude_auth_lock: Mutex<()>,
    claude_model_lock: Mutex<()>,
    claude_status: Mutex<Option<ClaudeCodeStatus>>,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ClaudeCodeConnectionState {
    Unavailable,
    SignedOut,
    SignedIn,
    Verified,
    Invalid,
    Error,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeCodeStatus {
    pub state: ClaudeCodeConnectionState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_method: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cli_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug)]
struct CapturedProcessOutput {
    status: ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeProbeResult {
    ok: bool,
    kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct StoredClaudeVerification {
    schema_version: u32,
    account_label: Option<String>,
    auth_method: String,
    cli_version: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeModelWorkerRequest<'a> {
    version: u32,
    prompt: &'a str,
    system_prompt: &'a str,
    model: &'a str,
    effort: &'a str,
    response_schema: Option<&'a Value>,
    timeout_ms: u64,
}

#[derive(Debug, Deserialize)]
struct ClaudeModelWorkerResult {
    ok: bool,
    kind: String,
    text: Option<String>,
}

impl ModelRuntimeState {
    pub fn open(data_dir: impl Into<PathBuf>) -> ModelRuntimeResult<Self> {
        let data_dir = data_dir.into();
        if data_dir.as_os_str().is_empty() {
            return Err("Model runtime data directory cannot be empty".into());
        }
        secure_private_directory(&data_dir).map_err(|error| {
            format!(
                "failed to create model runtime data directory at {}: {error}",
                data_dir.display()
            )
        })?;
        #[cfg(unix)]
        let data_dir = fs::canonicalize(&data_dir).map_err(|error| {
            format!(
                "failed to resolve model runtime data directory at {}: {error}",
                data_dir.display()
            )
        })?;
        harden_existing_private_file(&data_dir.join(CLAUDE_VERIFICATION_FILE_NAME)).map_err(
            |error| {
                format!(
                    "Claude Code verification state at {} is unsafe: {error}",
                    data_dir.display()
                )
            },
        )?;
        let stored_claude_status = load_stored_claude_verification(&data_dir);
        Ok(Self {
            inner: Arc::new(ModelRuntimeStateInner {
                data_dir,
                claude_auth_lock: Mutex::new(()),
                claude_model_lock: Mutex::new(()),
                claude_status: Mutex::new(stored_claude_status),
            }),
        })
    }

    pub fn claude_code_status(&self) -> ClaudeCodeStatus {
        let live = read_claude_code_status();
        let Ok(mut cached) = self.inner.claude_status.lock() else {
            return live;
        };
        if live.state == ClaudeCodeConnectionState::SignedIn
            && let Some(previous) = cached.as_ref()
            && matches!(
                previous.state,
                ClaudeCodeConnectionState::Verified | ClaudeCodeConnectionState::Invalid
            )
            && previous.account_label == live.account_label
            && previous.auth_method == live.auth_method
            && previous.cli_version == live.cli_version
        {
            return previous.clone();
        }
        *cached = Some(live.clone());
        drop(cached);
        persist_claude_verification(&self.inner.data_dir, &live);
        live
    }

    pub fn connect_claude_code(&self) -> ClaudeCodeStatus {
        let Ok(_guard) = self.inner.claude_auth_lock.lock() else {
            return claude_error_status(
                "Claude Code connection is temporarily unavailable. Restart Docket and try again.",
            );
        };
        let Ok(_model_guard) = self.inner.claude_model_lock.lock() else {
            return claude_error_status(
                "Claude Code connection is temporarily unavailable. Restart Docket and try again.",
            );
        };
        let cli = match locate_claude() {
            Ok(cli) => cli,
            Err(_) => return claude_unavailable_status(),
        };
        let mut command = Command::new(&cli);
        command.args(["auth", "login", "--claudeai"]);
        strip_claude_credential_environment(&mut command);
        match capture_command(command, CLAUDE_LOGIN_TIMEOUT) {
            Err(ProcessCaptureError::TimedOut) => {
                return claude_error_status(
                    "Claude sign-in timed out. Start the connection again and finish it in the browser.",
                );
            }
            Err(ProcessCaptureError::Start) => {
                return claude_error_status("Claude Code could not start the sign-in flow.");
            }
            Ok(output) if !output.status.success() => {
                return claude_error_status(classify_claude_failure(
                    &output.stdout,
                    &output.stderr,
                    "Claude sign-in did not complete.",
                ));
            }
            Ok(_) => {}
        }

        let status = read_claude_code_status_with_cli(&cli);
        if !claude_subscription_signed_in(&status) {
            self.cache_claude_status(&status);
            return status;
        }
        self.verify_claude_code_with_cli(&cli, status)
    }

    pub fn verify_claude_code(&self) -> ClaudeCodeStatus {
        let Ok(_guard) = self.inner.claude_auth_lock.lock() else {
            return claude_error_status(
                "Claude Code verification is temporarily unavailable. Restart Docket and try again.",
            );
        };
        let Ok(_model_guard) = self.inner.claude_model_lock.lock() else {
            return claude_error_status(
                "Claude Code verification is temporarily unavailable. Restart Docket and try again.",
            );
        };
        let cli = match locate_claude() {
            Ok(cli) => cli,
            Err(_) => return claude_unavailable_status(),
        };
        let status = read_claude_code_status_with_cli(&cli);
        if !claude_subscription_signed_in(&status) {
            self.cache_claude_status(&status);
            return status;
        }
        self.verify_claude_code_with_cli(&cli, status)
    }

    fn verify_claude_code_with_cli(
        &self,
        cli: &Path,
        mut status: ClaudeCodeStatus,
    ) -> ClaudeCodeStatus {
        let node = match locate_node_without_shell() {
            Ok(node) => node,
            Err(_) => {
                status.state = ClaudeCodeConnectionState::Error;
                status.message =
                    Some("Node.js is required to verify the Claude Agent SDK connection.".into());
                self.cache_claude_status(&status);
                return status;
            }
        };
        let probe = match locate_claude_probe() {
            Ok(probe) => probe,
            Err(_) => {
                status.state = ClaudeCodeConnectionState::Error;
                status.message = Some("The Claude Agent SDK verifier is missing.".into());
                self.cache_claude_status(&status);
                return status;
            }
        };
        let mut command = Command::new(node);
        command
            .arg(probe)
            .env("FOUNDATION_CLAUDE_BIN", cli)
            .env("NO_COLOR", "1");
        strip_claude_credential_environment(&mut command);

        status = match capture_command(command, CLAUDE_VERIFY_TIMEOUT) {
            Err(ProcessCaptureError::TimedOut) => {
                status.state = ClaudeCodeConnectionState::Error;
                status.message =
                    Some("Claude verification timed out. Check the network and try again.".into());
                status
            }
            Err(ProcessCaptureError::Start) => {
                status.state = ClaudeCodeConnectionState::Error;
                status.message = Some("The Claude Agent SDK verifier could not start.".into());
                status
            }
            Ok(output) => apply_claude_probe_result(status, &output),
        };
        self.cache_claude_status(&status);
        status
    }

    fn invoke_claude_model_blocking(
        &self,
        request: ModelRuntimeRequest,
    ) -> docket_core::Result<ModelRuntimeResponse> {
        if request.provider != CLAUDE_CODE_PROVIDER_KIND {
            return Err(DocketError::Validation(format!(
                "The Claude Code runtime cannot invoke provider {}",
                request.provider
            )));
        }
        if !self.claude_model_ready() {
            return Err(DocketError::Secret(
                "Connect and verify Claude Code in Models before using this profile.".into(),
            ));
        }
        let _guard = self.inner.claude_model_lock.lock().map_err(|_| {
            DocketError::Model(
                "Claude Code model execution is temporarily unavailable. Restart Foundation and try again."
                    .into(),
            )
        })?;
        let node = locate_node_without_shell().map_err(|_| {
            DocketError::Model("Node.js is required to run Claude Code model profiles.".into())
        })?;
        let cli = locate_claude().map_err(|_| {
            DocketError::Model(
                "Claude Code is unavailable. Reconnect it in Models and try again.".into(),
            )
        })?;
        let worker = locate_claude_model_worker()
            .map_err(|_| DocketError::Model("The Claude Agent SDK runtime is missing.".into()))?;
        let response_schema = request
            .settings
            .json_mode
            .then_some(request.response_schema.as_ref())
            .flatten();
        let payload = serde_json::to_vec(&ClaudeModelWorkerRequest {
            version: 1,
            prompt: &request.prompt,
            system_prompt: &request.system,
            model: &request.model,
            effort: &request.effort,
            response_schema,
            timeout_ms: CLAUDE_MODEL_INNER_TIMEOUT_MS,
        })
        .map_err(|_| DocketError::Model("Claude model request could not be encoded.".into()))?;
        if payload.len() > MODEL_PROCESS_OUTPUT_LIMIT {
            return Err(DocketError::Validation(
                "Claude model request exceeded the 4 MiB limit.".into(),
            ));
        }

        let mut command = Command::new(node);
        command
            .arg(worker)
            .env("FOUNDATION_CLAUDE_BIN", cli)
            .env("NO_COLOR", "1");
        strip_claude_credential_environment(&mut command);
        let output = capture_command_with_input(
            command,
            &payload,
            CLAUDE_MODEL_TIMEOUT,
            MODEL_PROCESS_OUTPUT_LIMIT,
        )
        .map_err(|error| match error {
            ProcessCaptureError::TimedOut => DocketError::Model(
                "Claude model execution timed out. Check the network and try again.".into(),
            ),
            ProcessCaptureError::Start => {
                DocketError::Model("The Claude Agent SDK runtime could not start.".into())
            }
        })?;
        let result: ClaudeModelWorkerResult =
            serde_json::from_slice(&output.stdout).map_err(|_| {
                DocketError::Model(
                    "The Claude Agent SDK runtime returned an invalid response.".into(),
                )
            })?;
        if result.ok && output.status.success() {
            let text = result
                .text
                .filter(|text| !text.trim().is_empty())
                .ok_or_else(|| {
                    DocketError::Model("Claude completed without returning output text.".into())
                })?;
            return Ok(ModelRuntimeResponse { text });
        }

        if result.kind == "authentication" {
            self.mark_claude_invalid();
        }
        Err(claude_model_error(&result.kind))
    }

    fn claude_model_ready(&self) -> bool {
        self.inner
            .claude_status
            .lock()
            .ok()
            .and_then(|status| status.clone())
            .is_some_and(|status| {
                status.state == ClaudeCodeConnectionState::Verified
                    && status.auth_method.as_deref() == Some("Claude subscription")
            })
    }

    fn mark_claude_invalid(&self) {
        let status = self
            .inner
            .claude_status
            .lock()
            .ok()
            .and_then(|status| status.clone())
            .map(|mut status| {
                status.state = ClaudeCodeConnectionState::Invalid;
                status.message = Some(
                    "Claude rejected the local credential. Reconnect Claude Code and try again."
                        .into(),
                );
                status
            });
        if let Some(status) = status {
            self.cache_claude_status(&status);
        }
    }

    fn cache_claude_status(&self, status: &ClaudeCodeStatus) {
        if let Ok(mut cached) = self.inner.claude_status.lock() {
            *cached = Some(status.clone());
        }
        persist_claude_verification(&self.inner.data_dir, status);
    }
}

impl ModelRuntime for ModelRuntimeState {
    fn is_ready(&self, provider_kind: &str) -> bool {
        provider_kind == CLAUDE_CODE_PROVIDER_KIND && self.claude_model_ready()
    }

    fn invoke(
        &self,
        request: ModelRuntimeRequest,
    ) -> futures_util::future::BoxFuture<'static, docket_core::Result<ModelRuntimeResponse>> {
        let state = self.clone();
        Box::pin(async move {
            tauri::async_runtime::spawn_blocking(move || {
                state.invoke_claude_model_blocking(request)
            })
            .await
            .map_err(|error| {
                DocketError::Model(format!(
                    "Claude model execution task failed to join: {error}"
                ))
            })?
        })
    }
}

#[tauri::command]
pub async fn claude_code_status(
    state: tauri::State<'_, ModelRuntimeState>,
) -> ModelRuntimeResult<ClaudeCodeStatus> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.claude_code_status())
        .await
        .map_err(|error| format!("Claude Code status task failed to join: {error}"))
}

#[tauri::command]
pub async fn connect_claude_code(
    state: tauri::State<'_, ModelRuntimeState>,
) -> ModelRuntimeResult<ClaudeCodeStatus> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.connect_claude_code())
        .await
        .map_err(|error| format!("Claude Code connection task failed to join: {error}"))
}

#[tauri::command]
pub async fn verify_claude_code(
    state: tauri::State<'_, ModelRuntimeState>,
) -> ModelRuntimeResult<ClaudeCodeStatus> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.verify_claude_code())
        .await
        .map_err(|error| format!("Claude Code verification task failed to join: {error}"))
}

fn secure_private_directory(path: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.file_type().is_dir() => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("private storage path {} is not a directory", path.display()),
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            builder.mode(PRIVATE_DIRECTORY_MODE);
            builder.create(path)?;
        }
        Err(error) => return Err(error),
    }

    #[cfg(unix)]
    {
        let mut options = OpenOptions::new();
        options
            .read(true)
            .custom_flags(libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW);
        let directory = options.open(path)?;
        if !directory.metadata()?.is_dir() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("private storage path {} is not a directory", path.display()),
            ));
        }
        directory.set_permissions(fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE))?;
    }
    Ok(())
}

fn open_existing_private_file(path: &Path) -> std::io::Result<Option<fs::File>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !metadata.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "private storage path {} is not a regular file",
                path.display()
            ),
        ));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW);
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "private storage path {} is not a regular file",
                path.display()
            ),
        ));
    }
    #[cfg(unix)]
    file.set_permissions(fs::Permissions::from_mode(PRIVATE_FILE_MODE))?;
    Ok(Some(file))
}

fn harden_existing_private_file(path: &Path) -> std::io::Result<()> {
    open_existing_private_file(path).map(drop)
}

fn create_new_private_file(path: &Path) -> std::io::Result<fs::File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options
        .mode(PRIVATE_FILE_MODE)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW);
    let file = options.open(path)?;
    #[cfg(unix)]
    file.set_permissions(fs::Permissions::from_mode(PRIVATE_FILE_MODE))?;
    Ok(file)
}

fn non_empty_env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProcessCaptureError {
    Start,
    TimedOut,
}

#[cfg(not(test))]
fn read_claude_code_status() -> ClaudeCodeStatus {
    match locate_claude() {
        Ok(cli) => read_claude_code_status_with_cli(&cli),
        Err(_) => claude_unavailable_status(),
    }
}

#[cfg(test)]
fn read_claude_code_status() -> ClaudeCodeStatus {
    claude_unavailable_status()
}

fn read_claude_code_status_with_cli(cli: &Path) -> ClaudeCodeStatus {
    let cli_version = read_claude_version(cli);
    let mut command = Command::new(cli);
    command.args(["auth", "status", "--json"]);
    strip_claude_credential_environment(&mut command);
    match capture_command(command, CLAUDE_STATUS_TIMEOUT) {
        Err(ProcessCaptureError::TimedOut) => ClaudeCodeStatus {
            state: ClaudeCodeConnectionState::Error,
            account_label: None,
            auth_method: None,
            cli_version,
            message: Some("Claude Code did not return its sign-in status in time.".into()),
        },
        Err(ProcessCaptureError::Start) => ClaudeCodeStatus {
            state: ClaudeCodeConnectionState::Unavailable,
            account_label: None,
            auth_method: None,
            cli_version,
            message: Some("Claude Code could not be started.".into()),
        },
        Ok(output) => match parse_claude_auth_status(&output.stdout, cli_version) {
            Ok(status) => status,
            Err(_) if !output.status.success() => ClaudeCodeStatus {
                state: ClaudeCodeConnectionState::Error,
                account_label: None,
                auth_method: None,
                cli_version: read_claude_version(cli),
                message: Some(classify_claude_failure(
                    &output.stdout,
                    &output.stderr,
                    "Claude Code could not report its sign-in status.",
                )),
            },
            Err(_) => ClaudeCodeStatus {
                state: ClaudeCodeConnectionState::Error,
                account_label: None,
                auth_method: None,
                cli_version: read_claude_version(cli),
                message: Some("Claude Code returned an unreadable sign-in status.".into()),
            },
        },
    }
}

fn parse_claude_auth_status(
    bytes: &[u8],
    cli_version: Option<String>,
) -> ModelRuntimeResult<ClaudeCodeStatus> {
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|_| "invalid Claude auth status JSON".to_string())?;
    let logged_in = value
        .get("loggedIn")
        .and_then(serde_json::Value::as_bool)
        .ok_or_else(|| "Claude auth status omitted loggedIn".to_string())?;
    if !logged_in {
        return Ok(ClaudeCodeStatus {
            state: ClaudeCodeConnectionState::SignedOut,
            account_label: None,
            auth_method: None,
            cli_version,
            message: Some("Claude Code is not signed in on this computer.".into()),
        });
    }

    let account_label = ["email", "orgName"]
        .iter()
        .find_map(|key| value.get(*key).and_then(serde_json::Value::as_str))
        .and_then(safe_status_label);
    let auth_method = value
        .get("authMethod")
        .and_then(serde_json::Value::as_str)
        .map(normalize_claude_auth_method);
    let message = if auth_method.as_deref() == Some("Claude subscription") {
        "Claude Code is signed in locally. Verify it before using Claude Code model profiles."
            .into()
    } else {
        "Claude Code is signed in without a Claude subscription. Reconnect with Claude.ai before using Claude Code model profiles.".into()
    };
    Ok(ClaudeCodeStatus {
        state: ClaudeCodeConnectionState::SignedIn,
        account_label,
        auth_method,
        cli_version,
        message: Some(message),
    })
}

fn normalize_claude_auth_method(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "claude.ai" | "claudeai" => "Claude subscription".into(),
        "console" => "Anthropic Console".into(),
        _ => "Claude Code".into(),
    }
}

fn claude_subscription_signed_in(status: &ClaudeCodeStatus) -> bool {
    status.state == ClaudeCodeConnectionState::SignedIn
        && status.auth_method.as_deref() == Some("Claude subscription")
}

fn safe_status_label(value: &str) -> Option<String> {
    let value = value
        .chars()
        .filter(|character| !character.is_control())
        .take(160)
        .collect::<String>();
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

fn claude_unavailable_status() -> ClaudeCodeStatus {
    ClaudeCodeStatus {
        state: ClaudeCodeConnectionState::Unavailable,
        account_label: None,
        auth_method: None,
        cli_version: None,
        message: Some(
            "Claude Code is unavailable. Install the Claude Agent SDK or set FOUNDATION_CLAUDE_BIN."
                .into(),
        ),
    }
}

fn claude_error_status(message: impl Into<String>) -> ClaudeCodeStatus {
    ClaudeCodeStatus {
        state: ClaudeCodeConnectionState::Error,
        account_label: None,
        auth_method: None,
        cli_version: None,
        message: Some(message.into()),
    }
}

fn apply_claude_probe_result(
    mut status: ClaudeCodeStatus,
    output: &CapturedProcessOutput,
) -> ClaudeCodeStatus {
    let parsed = String::from_utf8_lossy(&output.stdout)
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .and_then(|line| serde_json::from_str::<ClaudeProbeResult>(line).ok());
    match parsed {
        Some(result) if result.ok => {
            status.state = ClaudeCodeConnectionState::Verified;
            status.message = Some("Claude Agent SDK inference is working.".into());
        }
        Some(result) if result.kind == "authentication" => {
            status.state = ClaudeCodeConnectionState::Invalid;
            status.message = Some(
                "Claude Code is signed in, but Anthropic rejected the credential. Reconnect and try again."
                    .into(),
            );
        }
        Some(result) if result.kind == "timeout" => {
            status.state = ClaudeCodeConnectionState::Error;
            status.message =
                Some("Claude verification timed out. Check the network and try again.".into());
        }
        Some(result) if result.kind == "network" => {
            status.state = ClaudeCodeConnectionState::Error;
            status.message =
                Some("Claude could not be reached. Check the network and try again.".into());
        }
        _ => {
            let message = classify_claude_failure(
                &output.stdout,
                &output.stderr,
                "Claude Agent SDK inference failed.",
            );
            if message.contains("rejected") {
                status.state = ClaudeCodeConnectionState::Invalid;
            } else {
                status.state = ClaudeCodeConnectionState::Error;
            }
            status.message = Some(message);
        }
    }
    status
}

fn classify_claude_failure(stdout: &[u8], stderr: &[u8], fallback: &str) -> String {
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(stdout),
        String::from_utf8_lossy(stderr)
    )
    .to_ascii_lowercase();
    if [
        "oauth access token has been revoked",
        "invalid_grant",
        "unauthorized",
        "not authenticated",
        "authentication_error",
        "status code 401",
        "401 oauth",
    ]
    .iter()
    .any(|needle| combined.contains(needle))
    {
        return "Claude rejected the local credential. Reconnect Claude Code and try again.".into();
    }
    if ["timed out", "timeout", "aborted"]
        .iter()
        .any(|needle| combined.contains(needle))
    {
        return "Claude did not respond in time. Check the network and try again.".into();
    }
    if [
        "network",
        "enotfound",
        "econnrefused",
        "connection failed",
        "could not resolve",
    ]
    .iter()
    .any(|needle| combined.contains(needle))
    {
        return "Claude could not be reached. Check the network and try again.".into();
    }
    fallback.into()
}

fn claude_model_error(kind: &str) -> DocketError {
    match kind {
        "authentication" => DocketError::Secret(
            "Claude rejected the local credential. Reconnect Claude Code in Models and try again."
                .into(),
        ),
        "timeout" => DocketError::Model(
            "Claude model execution timed out. Check the network and try again.".into(),
        ),
        "network" => DocketError::Model(
            "Claude could not be reached. Check the network and try again.".into(),
        ),
        "rateLimit" => DocketError::Model(
            "The connected Claude subscription is currently rate limited. Try again later.".into(),
        ),
        "model" => {
            DocketError::Model("Claude Code could not use this profile's model identifier.".into())
        }
        "structuredOutput" => DocketError::Model(
            "Claude could not produce output matching the requested JSON schema.".into(),
        ),
        "emptyOutput" => {
            DocketError::Model("Claude completed without returning output text.".into())
        }
        "outputLimit" => DocketError::Model("Claude output exceeded the 4 MiB limit.".into()),
        "configuration" => {
            DocketError::Model("The Claude Agent SDK runtime is misconfigured.".into())
        }
        _ => DocketError::Model("Claude Agent SDK inference failed.".into()),
    }
}

fn load_stored_claude_verification(data_dir: &Path) -> Option<ClaudeCodeStatus> {
    let path = data_dir.join(CLAUDE_VERIFICATION_FILE_NAME);
    let mut file = open_existing_private_file(&path).ok()??;
    if file.metadata().ok()?.len() > PROCESS_OUTPUT_LIMIT as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(PROCESS_OUTPUT_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > PROCESS_OUTPUT_LIMIT {
        return None;
    }
    let stored: StoredClaudeVerification = serde_json::from_slice(&bytes).ok()?;
    if stored.schema_version != CLAUDE_VERIFICATION_SCHEMA_VERSION
        || stored.auth_method != "Claude subscription"
        || !safe_status_field(stored.account_label.as_deref())
        || !safe_status_field(stored.cli_version.as_deref())
    {
        return None;
    }
    Some(ClaudeCodeStatus {
        state: ClaudeCodeConnectionState::Verified,
        account_label: stored.account_label,
        auth_method: Some(stored.auth_method),
        cli_version: stored.cli_version,
        message: Some("Claude Agent SDK inference was verified on this machine.".into()),
    })
}

fn persist_claude_verification(data_dir: &Path, status: &ClaudeCodeStatus) {
    let path = data_dir.join(CLAUDE_VERIFICATION_FILE_NAME);
    if status.state != ClaudeCodeConnectionState::Verified
        || status.auth_method.as_deref() != Some("Claude subscription")
        || !safe_status_field(status.account_label.as_deref())
        || !safe_status_field(status.cli_version.as_deref())
    {
        let _ = fs::remove_file(path);
        return;
    }
    let stored = StoredClaudeVerification {
        schema_version: CLAUDE_VERIFICATION_SCHEMA_VERSION,
        account_label: status.account_label.clone(),
        auth_method: "Claude subscription".into(),
        cli_version: status.cli_version.clone(),
    };
    let Ok(bytes) = serde_json::to_vec_pretty(&stored) else {
        return;
    };
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let temporary = data_dir.join(format!(
        ".{CLAUDE_VERIFICATION_FILE_NAME}.{}-{nonce}.tmp",
        std::process::id(),
    ));
    let write_result = (|| -> std::io::Result<()> {
        let mut file = create_new_private_file(&temporary)?;
        file.write_all(&bytes)?;
        file.sync_all()
    })();
    if write_result.is_err() {
        let _ = fs::remove_file(&temporary);
        return;
    }
    if fs::rename(&temporary, &path).is_ok() {
        return;
    }
    let removal = fs::remove_file(&path);
    let target_is_clear = removal.is_ok()
        || matches!(removal, Err(ref error) if error.kind() == std::io::ErrorKind::NotFound);
    if target_is_clear && fs::rename(&temporary, &path).is_ok() {
        return;
    }
    let _ = fs::remove_file(&temporary);
}

fn safe_status_field(value: Option<&str>) -> bool {
    value.is_none_or(|value| value.chars().count() <= 512 && !value.chars().any(char::is_control))
}

fn strip_claude_credential_environment(command: &mut Command) {
    for variable in CLAUDE_CREDENTIAL_ENVIRONMENT {
        command.env_remove(variable);
    }
    command.env("NO_COLOR", "1");
}

fn capture_command(
    command: Command,
    timeout: Duration,
) -> Result<CapturedProcessOutput, ProcessCaptureError> {
    capture_command_inner(command, None, timeout, PROCESS_OUTPUT_LIMIT)
}

fn capture_command_with_input(
    command: Command,
    input: &[u8],
    timeout: Duration,
    output_limit: usize,
) -> Result<CapturedProcessOutput, ProcessCaptureError> {
    capture_command_inner(command, Some(input.to_vec()), timeout, output_limit)
}

fn capture_command_inner(
    mut command: Command,
    input: Option<Vec<u8>>,
    timeout: Duration,
    output_limit: usize,
) -> Result<CapturedProcessOutput, ProcessCaptureError> {
    command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|_| ProcessCaptureError::Start)?;
    let stdin = input.and_then(|input| {
        child.stdin.take().map(|mut stdin| {
            thread::spawn(move || {
                let _ = stdin.write_all(&input);
            })
        })
    });
    let stdout = child
        .stdout
        .take()
        .map(|stdout| thread::spawn(move || read_process_output(stdout, output_limit)));
    let stderr = child
        .stderr
        .take()
        .map(|stderr| thread::spawn(move || read_process_output(stderr, output_limit)));
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(25)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                join_input_writer(stdin);
                join_output_reader(stdout);
                join_output_reader(stderr);
                return Err(ProcessCaptureError::TimedOut);
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                join_input_writer(stdin);
                join_output_reader(stdout);
                join_output_reader(stderr);
                return Err(ProcessCaptureError::Start);
            }
        }
    };
    join_input_writer(stdin);
    Ok(CapturedProcessOutput {
        status,
        stdout: join_output_reader(stdout),
        stderr: join_output_reader(stderr),
    })
}

fn read_process_output(mut reader: impl Read, output_limit: usize) -> Vec<u8> {
    let mut retained = Vec::new();
    let mut buffer = [0_u8; 8 * 1024];
    while let Ok(count) = reader.read(&mut buffer) {
        if count == 0 {
            break;
        }
        if retained.len() < output_limit {
            let remaining = output_limit - retained.len();
            retained.extend_from_slice(&buffer[..count.min(remaining)]);
        }
    }
    retained
}

fn join_input_writer(writer: Option<thread::JoinHandle<()>>) {
    if let Some(writer) = writer {
        let _ = writer.join();
    }
}

fn join_output_reader(reader: Option<thread::JoinHandle<Vec<u8>>>) -> Vec<u8> {
    reader
        .and_then(|reader| reader.join().ok())
        .unwrap_or_default()
}

fn locate_claude_probe() -> ModelRuntimeResult<PathBuf> {
    locate_runtime_script(
        "FOUNDATION_CLAUDE_PROBE",
        CLAUDE_PROBE_SCRIPT,
        "Claude Agent SDK verifier",
    )
}

fn locate_claude_model_worker() -> ModelRuntimeResult<PathBuf> {
    locate_runtime_script(
        "FOUNDATION_CLAUDE_MODEL_WORKER",
        CLAUDE_MODEL_WORKER_SCRIPT,
        "Claude Agent SDK model runtime",
    )
}

fn locate_runtime_script(
    override_variable: &str,
    script: &str,
    description: &str,
) -> ModelRuntimeResult<PathBuf> {
    if let Some(path) = non_empty_env_path(override_variable) {
        if !path.is_absolute() {
            return Err(format!("{override_variable} must be an absolute path"));
        }
        return require_file(path, override_variable);
    }
    if let Ok(current_executable) = std::env::current_exe()
        && let Some(directory) = current_executable.parent()
    {
        let bundled = directory
            .join("../Resources")
            .join(RUNTIME_RESOURCE_DIRECTORY)
            .join(script);
        if bundled.is_file() {
            return Ok(bundled);
        }
    }
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../scripts")
        .join(script);
    require_file(source, description)
}

fn locate_claude() -> ModelRuntimeResult<PathBuf> {
    if let Some(candidate) = non_empty_env_path("FOUNDATION_CLAUDE_BIN") {
        if !candidate.is_absolute() {
            return Err("FOUNDATION_CLAUDE_BIN must be an absolute path".into());
        }
        return claude_binary_works(&candidate)
            .then_some(candidate)
            .ok_or_else(|| {
                "FOUNDATION_CLAUDE_BIN does not point to a working Claude Code binary".into()
            });
    }

    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let executable = if cfg!(windows) {
        "claude.exe"
    } else {
        "claude"
    };
    let mut candidates = Vec::new();
    if let Some(package) = claude_sdk_platform_package() {
        candidates.push(
            manifest_dir
                .join("../node_modules/@anthropic-ai")
                .join(package)
                .join(executable),
        );
    }
    if let Ok(current_executable) = std::env::current_exe()
        && let Some(directory) = current_executable.parent()
    {
        candidates.push(directory.join(executable));
        candidates.push(directory.join("../Resources").join(executable));
    }
    if let Some(home) = non_empty_env_path("HOME") {
        candidates.push(home.join(".local").join("bin").join(executable));
    }
    candidates.extend([
        PathBuf::from("/opt/homebrew/bin").join(executable),
        PathBuf::from("/usr/local/bin").join(executable),
    ]);
    if let Some(path) = std::env::var_os("PATH") {
        candidates.extend(std::env::split_paths(&path).map(|directory| directory.join(executable)));
    }

    candidates
        .into_iter()
        .find(|candidate| claude_binary_works(candidate))
        .ok_or_else(|| "Claude Code executable was not found".into())
}

fn claude_binary_works(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    let mut command = Command::new(path);
    command.arg("--version");
    capture_command(command, CLAUDE_STATUS_TIMEOUT).is_ok_and(|output| output.status.success())
}

fn read_claude_version(path: &Path) -> Option<String> {
    let mut command = Command::new(path);
    command.arg("--version");
    let output = capture_command(command, CLAUDE_STATUS_TIMEOUT).ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .next()
        .filter(|version| {
            !version.is_empty()
                && version
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || ".-_".contains(character))
        })
        .map(str::to_string)
}

fn claude_sdk_platform_package() -> Option<&'static str> {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some("claude-agent-sdk-darwin-arm64")
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        Some("claude-agent-sdk-darwin-x64")
    } else if cfg!(all(
        target_os = "linux",
        target_arch = "aarch64",
        target_env = "musl"
    )) {
        Some("claude-agent-sdk-linux-arm64-musl")
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some("claude-agent-sdk-linux-arm64")
    } else if cfg!(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_env = "musl"
    )) {
        Some("claude-agent-sdk-linux-x64-musl")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("claude-agent-sdk-linux-x64")
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        Some("claude-agent-sdk-win32-arm64")
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Some("claude-agent-sdk-win32-x64")
    } else {
        None
    }
}

fn locate_node_without_shell() -> ModelRuntimeResult<PathBuf> {
    if let Some(candidate) = non_empty_env_path("FOUNDATION_NODE_BIN") {
        return executable_works(&candidate)
            .then_some(candidate)
            .ok_or_else(|| {
                "FOUNDATION_NODE_BIN does not point to a working node executable".into()
            });
    }
    [
        PathBuf::from("node"),
        PathBuf::from("/opt/homebrew/bin/node"),
        PathBuf::from("/usr/local/bin/node"),
        PathBuf::from("/usr/bin/node"),
    ]
    .into_iter()
    .find(|candidate| executable_works(candidate))
    .or_else(|| locate_nvm_executable("node"))
    .ok_or_else(|| "node executable was not found".into())
}

fn executable_works(path: &Path) -> bool {
    Command::new(path)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn locate_nvm_executable(name: &str) -> Option<PathBuf> {
    let home = non_empty_env_path("HOME")?;
    let versions = home.join(".nvm").join("versions").join("node");
    let mut candidates = fs::read_dir(versions)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path().join("bin").join(name))
        .filter(|path| path.is_file())
        .collect::<Vec<_>>();
    candidates.sort();
    candidates
        .into_iter()
        .rev()
        .find(|path| executable_works(path))
}

fn require_file(path: PathBuf, description: &str) -> ModelRuntimeResult<PathBuf> {
    path.is_file()
        .then_some(path.clone())
        .ok_or_else(|| format!("{description} does not point to a file: {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::{
        CLAUDE_VERIFICATION_FILE_NAME, ClaudeCodeConnectionState, ClaudeCodeStatus,
        ModelRuntimeState, parse_claude_auth_status,
    };
    use docket_core::{DocketCore, ModelProfileInput};
    use serde_json::json;
    #[cfg(unix)]
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::{
        fs,
        path::{Path, PathBuf},
        process,
        sync::Arc,
        time::{SystemTime, UNIX_EPOCH},
    };

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new(name: &str) -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir()
                .join(format!("model-runtime-{name}-{}-{nonce}", process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn verified_status() -> ClaudeCodeStatus {
        ClaudeCodeStatus {
            state: ClaudeCodeConnectionState::Verified,
            account_label: Some("person@example.com".into()),
            auth_method: Some("Claude subscription".into()),
            cli_version: Some("2.1.218".into()),
            message: Some("A diagnostic that must not be persisted".into()),
        }
    }

    #[test]
    fn tauri_bundle_includes_the_claude_model_runtime() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).expect("Tauri configuration");
        let resources = config
            .pointer("/bundle/resources")
            .and_then(serde_json::Value::as_object)
            .expect("Tauri resource mappings");
        assert_eq!(
            resources
                .get("generated/model-runtime")
                .and_then(serde_json::Value::as_str),
            Some(super::RUNTIME_RESOURCE_DIRECTORY)
        );
        let preparation = include_str!("../../scripts/prepare-model-runtime.mjs");
        for required in [
            super::CLAUDE_PROBE_SCRIPT,
            super::CLAUDE_MODEL_WORKER_SCRIPT,
            "@anthropic-ai/claude-agent-sdk",
            "assertNoMachOFiles(outputDirectory)",
        ] {
            assert!(
                preparation.contains(required),
                "model runtime staging must include {required}"
            );
        }
    }

    #[test]
    fn claude_status_parser_exposes_only_safe_connection_fields() {
        let status = parse_claude_auth_status(
            br#"{
                "loggedIn": true,
                "authMethod": "claude.ai",
                "apiProvider": "firstParty",
                "email": "person@example.com",
                "orgId": "secret-org-id",
                "oauthToken": "secret-token"
            }"#,
            Some("2.1.218".into()),
        )
        .unwrap();

        assert_eq!(status.state, ClaudeCodeConnectionState::SignedIn);
        assert_eq!(status.account_label.as_deref(), Some("person@example.com"));
        assert_eq!(status.auth_method.as_deref(), Some("Claude subscription"));
        assert_eq!(status.cli_version.as_deref(), Some("2.1.218"));
        let serialized = serde_json::to_string(&status).unwrap();
        assert!(!serialized.contains("secret-org-id"));
        assert!(!serialized.contains("secret-token"));
        assert!(!serialized.contains("apiProvider"));
    }

    #[test]
    fn claude_status_parser_handles_signed_out_and_rejects_ambiguous_json() {
        let signed_out =
            parse_claude_auth_status(br#"{"loggedIn":false,"email":"stale@example.com"}"#, None)
                .unwrap();
        assert_eq!(signed_out.state, ClaudeCodeConnectionState::SignedOut);
        assert_eq!(signed_out.account_label, None);

        assert!(parse_claude_auth_status(br#"{"email":"person@example.com"}"#, None).is_err());
        assert!(parse_claude_auth_status(b"not-json", None).is_err());
    }

    #[test]
    fn verified_claude_connection_survives_restart_without_storing_a_token() {
        let directory = TestDirectory::new("claude-verification");
        let state = ModelRuntimeState::open(directory.path()).unwrap();
        state.cache_claude_status(&verified_status());

        let stored =
            fs::read_to_string(directory.path().join(CLAUDE_VERIFICATION_FILE_NAME)).unwrap();
        assert!(stored.contains("person@example.com"));
        assert!(stored.contains("Claude subscription"));
        assert!(!stored.contains("diagnostic"));
        assert!(!stored.to_ascii_lowercase().contains("token"));
        #[cfg(unix)]
        {
            assert_eq!(
                fs::metadata(directory.path()).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                fs::metadata(directory.path().join(CLAUDE_VERIFICATION_FILE_NAME))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
            fs::set_permissions(
                directory.path().join(CLAUDE_VERIFICATION_FILE_NAME),
                fs::Permissions::from_mode(0o644),
            )
            .expect("make verification state permissive");
        }

        let restored = ModelRuntimeState::open(directory.path()).unwrap();
        assert!(restored.claude_model_ready());
        #[cfg(unix)]
        assert_eq!(
            fs::metadata(directory.path().join(CLAUDE_VERIFICATION_FILE_NAME))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        let status = restored
            .inner
            .claude_status
            .lock()
            .unwrap()
            .clone()
            .unwrap();
        assert_eq!(status.state, ClaudeCodeConnectionState::Verified);
        assert_eq!(status.cli_version.as_deref(), Some("2.1.218"));
    }

    #[cfg(unix)]
    #[test]
    fn model_runtime_rejects_symlinked_storage_and_verification_paths() {
        let directory = TestDirectory::new("private-paths");
        let real_root = directory.path().join("real");
        fs::create_dir(&real_root).expect("create real runtime root");
        let linked_root = directory.path().join("linked");
        symlink(&real_root, &linked_root).expect("symlink runtime root");
        assert!(ModelRuntimeState::open(&linked_root).is_err());

        let state = ModelRuntimeState::open(&real_root).expect("open real runtime root");
        drop(state);
        let outside = directory.path().join("outside.json");
        fs::write(&outside, b"{}").expect("write outside verification file");
        symlink(&outside, real_root.join(CLAUDE_VERIFICATION_FILE_NAME))
            .expect("symlink verification file");
        assert!(ModelRuntimeState::open(&real_root).is_err());
    }

    #[test]
    fn invalid_claude_connection_removes_persisted_verification() {
        let directory = TestDirectory::new("claude-invalid");
        let state = ModelRuntimeState::open(directory.path()).unwrap();
        state.cache_claude_status(&verified_status());
        assert!(
            directory
                .path()
                .join(CLAUDE_VERIFICATION_FILE_NAME)
                .is_file()
        );

        state.cache_claude_status(&ClaudeCodeStatus {
            state: ClaudeCodeConnectionState::Invalid,
            ..verified_status()
        });
        assert!(
            !directory
                .path()
                .join(CLAUDE_VERIFICATION_FILE_NAME)
                .exists()
        );
        let restored = ModelRuntimeState::open(directory.path()).unwrap();
        assert!(!restored.claude_model_ready());
    }

    #[tokio::test]
    #[ignore = "requires a connected Claude subscription and network access"]
    async fn live_claude_code_profile_round_trip() {
        let directory = TestDirectory::new("claude-live-profile");
        let runtime = ModelRuntimeState::open(directory.path().join("model-runtime")).unwrap();
        let status = runtime.verify_claude_code();
        assert_eq!(status.state, ClaudeCodeConnectionState::Verified);
        assert_eq!(status.auth_method.as_deref(), Some("Claude subscription"));

        let core = DocketCore::open(directory.path().join("docket"))
            .unwrap()
            .with_model_runtime(Arc::new(runtime));
        let profile = core
            .save_model_profile(&ModelProfileInput {
                id: None,
                name: "Claude Code live check".into(),
                provider_kind: docket_core::CLAUDE_CODE_PROVIDER_KIND.into(),
                base_url: String::new(),
                model: "claude-opus-4-8".into(),
                effort: "low".into(),
                api_key_env: None,
                api_key: None,
                clear_api_key: true,
                temperature: 0.0,
                max_tokens: 2_400,
                json_mode: true,
                is_default: false,
                system_prompt: None,
                custom_headers: json!({}),
            })
            .unwrap();
        let result = core.test_model_profile(&profile.id).await.unwrap();
        assert!(result.ok, "{}", result.message);
    }
}
