use std::{
    borrow::Cow,
    convert::Infallible,
    env,
    io::Read,
    net::{Ipv4Addr, SocketAddrV4},
    path::PathBuf,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use anyhow::{Context, Result, bail};
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{
        HeaderMap, Method, StatusCode, Uri,
        header::{AUTHORIZATION, HOST, ORIGIN, WWW_AUTHENTICATE},
    },
    middleware::{self, Next},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{any_service, get, post},
};
use docket_core::{
    DocketCore, MCP_BIND_HOST, MCP_CHALLENGE_PATH, MCP_ENDPOINT_URL, MCP_EVENTS_PATH,
    MCP_HEALTH_PATH, MCP_ORIGIN, MCP_PARENT_WATCHDOG_ENV, MCP_PATH, MCP_PORT, MCP_SHUTDOWN_PATH,
    McpActivity, NoteDetail, mcp_auth_challenge_proof, mcp_service_build_id,
};
use futures_util::stream;
use rmcp::{
    ErrorData as McpError, ServerHandler, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, Implementation, JsonObject,
        ListResourceTemplatesResult, ListResourcesResult, ListToolsResult, PaginatedRequestParams,
        ProtocolVersion, ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult,
        Resource, ResourceContents, ResourceTemplate, ServerCapabilities, ServerConfig, Tool,
        ToolAnnotations,
    },
    service::{RequestContext, RoleServer},
    transport::{
        common::http_header::HEADER_SESSION_ID,
        stdio,
        streamable_http_server::{
            StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
        },
    },
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::{net::TcpListener, sync::broadcast};
use tokio_util::sync::CancellationToken;

const ACTOR_KIND: &str = "mcp";
const ACTOR_ID: &str = "docket-mcp";
const PROVENANCE: &str = "mcp:docket-mcp";
const NOTE_URI_PREFIX: &str = "docket://note/";
const MCP_MAX_REQUEST_BODY_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone)]
struct HttpState {
    data_path: String,
    build_id: String,
    auth_token: Arc<str>,
    activity: ActivityHub,
    shutdown: CancellationToken,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HealthResponse {
    server: &'static str,
    version: &'static str,
    build_id: String,
    endpoint_url: &'static str,
    data_path: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChallengeResponse {
    server: &'static str,
    nonce: String,
    proof: String,
}

#[derive(Clone)]
struct DocketServer {
    core: Arc<DocketCore>,
    activity: ActivityHub,
}

impl DocketServer {
    fn new(core: DocketCore, activity: ActivityHub) -> Self {
        Self {
            core: Arc::new(core),
            activity,
        }
    }

    async fn execute_tool(&self, request: CallToolRequestParams) -> CallToolResult {
        match request.name.as_ref() {
            "status" => self.status().await,
            "list" => self.list(request.arguments).await,
            "search" => self.search(request.arguments).await,
            "get" => self.get(request.arguments).await,
            "create" => self.create(request.arguments).await,
            "update" => self.update(request.arguments).await,
            "archive" => self.archive(request.arguments).await,
            "restore" => self.restore(request.arguments).await,
            "tasks" => self.tasks(request.arguments).await,
            "context" => self.context().await,
            "organize" => self.organize(request.arguments).await,
            "apply" => self.apply(request.arguments).await,
            "reject" => self.reject(request.arguments).await,
            name => tool_error(name, format!("unknown Docket tool: {name}")),
        }
    }

    async fn status(&self) -> CallToolResult {
        let core = self.core.as_ref();
        match core.bootstrap() {
            Ok(mut bootstrap) => {
                bootstrap.mcp.running = true;
                let all_notes = match core.list_notes(true) {
                    Ok(notes) => notes,
                    Err(error) => return tool_error("status", error),
                };
                let active_notes = all_notes.iter().filter(|note| !note.archived).count();
                let archived_notes = all_notes.iter().filter(|note| note.archived).count();
                let pending_proposals = bootstrap
                    .proposals
                    .iter()
                    .filter(|proposal| proposal.status == "pending")
                    .count();
                let default_model_profile = bootstrap
                    .model_profiles
                    .iter()
                    .find(|profile| profile.is_default)
                    .map(|profile| {
                        json!({
                            "id": profile.id,
                            "name": profile.name,
                            "providerKind": profile.provider_kind,
                            "baseUrl": profile.base_url,
                            "model": profile.model,
                            "hasSecret": profile.has_secret
                        })
                    });

                tool_success(json!({
                    "workspace": bootstrap.workspace,
                    "counts": {
                        "activeNotes": active_notes,
                        "archivedNotes": archived_notes,
                        "knowledgeItems": bootstrap.knowledge_items.len(),
                        "relations": bootstrap.relations.len(),
                        "pendingProposals": pending_proposals,
                        "modelProfiles": bootstrap.model_profiles.len()
                    },
                    "defaultModelProfile": default_model_profile,
                    "mcp": bootstrap.mcp
                }))
            }
            Err(error) => tool_error("status", error),
        }
    }

    async fn list(&self, arguments: Option<JsonObject>) -> CallToolResult {
        let input = match parse_arguments::<ListInput>("list", arguments) {
            Ok(input) => input,
            Err(result) => return result,
        };
        let core = self.core.as_ref();
        match core.list_notes(input.include_archived) {
            Ok(notes) => tool_success(json!({ "notes": notes })),
            Err(error) => tool_error("list", error),
        }
    }

    async fn search(&self, arguments: Option<JsonObject>) -> CallToolResult {
        let input = match parse_arguments::<SearchInput>("search", arguments) {
            Ok(input) => input,
            Err(result) => return result,
        };
        let query = input.query.trim();
        if query.is_empty() {
            return tool_error("search", "query must not be empty");
        }

        let limit = input.limit.clamp(1, 100);
        let core = self.core.as_ref();
        match core.search(query, limit) {
            Ok(results) => tool_success(json!({
                "query": query,
                "results": results
            })),
            Err(error) => tool_error("search", error),
        }
    }

    async fn get(&self, arguments: Option<JsonObject>) -> CallToolResult {
        let input = match parse_arguments::<NoteIdInput>("get", arguments) {
            Ok(input) => input,
            Err(result) => return result,
        };
        let core = self.core.as_ref();
        match core.get_note(&input.id) {
            Ok(note) => tool_success(note),
            Err(error) => tool_error("get", error),
        }
    }

    async fn create(&self, arguments: Option<JsonObject>) -> CallToolResult {
        let input = match parse_arguments::<CreateInput>("create", arguments) {
            Ok(input) => input,
            Err(result) => return result,
        };
        if input.title.trim().is_empty() {
            return tool_error("create", "title must not be empty");
        }

        let core = self.core.as_ref();
        match core.create_note(
            input.title.trim(),
            &input.body,
            ACTOR_KIND,
            ACTOR_ID,
            PROVENANCE,
        ) {
            Ok(note) => tool_success(note),
            Err(error) => tool_error("create", error),
        }
    }

    async fn update(&self, arguments: Option<JsonObject>) -> CallToolResult {
        let input = match parse_arguments::<UpdateInput>("update", arguments) {
            Ok(input) => input,
            Err(result) => return result,
        };
        if input.title.trim().is_empty() {
            return tool_error("update", "title must not be empty");
        }

        let core = self.core.as_ref();
        match core.update_note(
            &input.id,
            input.title.trim(),
            &input.body,
            input.base_revision,
            ACTOR_KIND,
            ACTOR_ID,
            PROVENANCE,
        ) {
            Ok(note) => tool_success(note),
            Err(error) => tool_error("update", error),
        }
    }

    async fn archive(&self, arguments: Option<JsonObject>) -> CallToolResult {
        let input = match parse_arguments::<NoteIdInput>("archive", arguments) {
            Ok(input) => input,
            Err(result) => return result,
        };
        let core = self.core.as_ref();
        match core.archive_note(&input.id, ACTOR_KIND, ACTOR_ID) {
            Ok(result) => tool_success(result),
            Err(error) => tool_error("archive", error),
        }
    }

    async fn restore(&self, arguments: Option<JsonObject>) -> CallToolResult {
        let input = match parse_arguments::<NoteIdInput>("restore", arguments) {
            Ok(input) => input,
            Err(result) => return result,
        };
        let core = self.core.as_ref();
        match core.restore_note(&input.id, ACTOR_KIND, ACTOR_ID) {
            Ok(result) => tool_success(result),
            Err(error) => tool_error("restore", error),
        }
    }

    async fn tasks(&self, arguments: Option<JsonObject>) -> CallToolResult {
        let input = match parse_arguments::<TasksInput>("tasks", arguments) {
            Ok(input) => input,
            Err(result) => return result,
        };
        let core = self.core.as_ref();
        match core.list_knowledge_items(Some("task"), input.status.as_deref()) {
            Ok(tasks) => tool_success(json!({ "tasks": tasks })),
            Err(error) => tool_error("tasks", error),
        }
    }

    async fn context(&self) -> CallToolResult {
        let core = self.core.as_ref();
        match core.graph() {
            Ok(graph) => tool_success(graph),
            Err(error) => tool_error("context", error),
        }
    }

    async fn organize(&self, arguments: Option<JsonObject>) -> CallToolResult {
        let input = match parse_arguments::<OrganizeInput>("organize", arguments) {
            Ok(input) => input,
            Err(result) => return result,
        };
        let core = self.core.as_ref();
        match core.organize_note(&input.note_id, &input.profile_id).await {
            Ok(proposal) => tool_success(proposal),
            Err(error) => tool_error("organize", error),
        }
    }

    async fn apply(&self, arguments: Option<JsonObject>) -> CallToolResult {
        let input = match parse_arguments::<ApplyInput>("apply", arguments) {
            Ok(input) => input,
            Err(result) => return result,
        };
        if input.item_ids.is_empty() {
            return tool_error(
                "apply",
                "itemIds must contain at least one proposal item ID",
            );
        }

        let core = self.core.as_ref();
        match core.apply_proposal(&input.proposal_id, &input.item_ids, ACTOR_KIND, ACTOR_ID) {
            Ok(result) => tool_success(result),
            Err(error) => tool_error("apply", error),
        }
    }

    async fn reject(&self, arguments: Option<JsonObject>) -> CallToolResult {
        let input = match parse_arguments::<ProposalIdInput>("reject", arguments) {
            Ok(input) => input,
            Err(result) => return result,
        };
        let core = self.core.as_ref();
        match core.reject_proposal(&input.proposal_id) {
            Ok(result) => tool_success(result),
            Err(error) => tool_error("reject", error),
        }
    }
}

impl ServerHandler for DocketServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_resources()
                .enable_tools()
                .build(),
        )
        .with_protocol_version(ProtocolVersion::V_2025_11_25)
        .with_server_info(
            Implementation::new("docket", env!("CARGO_PKG_VERSION"))
                .with_title("Docket")
                .with_description("Local-first personal knowledge management"),
        )
        .with_instructions(
            "Docket is the user's local canonical knowledge store. Search before creating duplicate notes. Use get before update so baseRevision is current. Read tools never mutate data. Create, update, archive, restore, organize, apply, and reject mutate local state. Archive is reversible. Organize only creates a reviewable proposal. Canonical knowledge changes only when apply is called.",
        )
    }

    // Docket implements 2025-11-25; rmcp 3 would otherwise also negotiate the
    // sessionless 2026-07-28 lifecycle.
    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        Cow::Borrowed(ProtocolVersion::known_up_to(&ProtocolVersion::V_2025_11_25))
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        Ok(ListToolsResult::with_all_items(tool_catalog().clone()))
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        tool_catalog()
            .iter()
            .find(|tool| tool.name.as_ref() == name)
            .cloned()
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let tool = request.name.to_string();
        if self.get_tool(&tool).is_none() {
            return Err(McpError::invalid_params(
                format!("unknown Docket tool: {tool}"),
                None,
            ));
        }
        let result = self.execute_tool(request).await;
        self.activity.publish(tool.clone(), tool_is_mutating(&tool));
        Ok(result.into())
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, McpError> {
        let core = self.core.as_ref();
        let notes = core.list_notes(false).map_err(|error| {
            McpError::internal_error("failed to list Docket resources", Some(error_data(error)))
        })?;
        let resources = notes
            .into_iter()
            .map(|note| {
                Resource::new(note_uri(&note.id), format!("note-{}", note.id))
                    .with_title(note.title)
                    .with_description(note.excerpt)
                    .with_mime_type("text/markdown")
            })
            .collect();
        Ok(ListResourcesResult::with_all_items(resources))
    }

    async fn list_resource_templates(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, McpError> {
        Ok(ListResourceTemplatesResult::with_all_items(vec![
            ResourceTemplate::new("docket://note/{id}", "docket-note")
                .with_title("Docket note")
                .with_description("Read a Docket note by its stable ID")
                .with_mime_type("text/markdown"),
        ]))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, McpError> {
        let note_id = parse_note_uri(&request.uri).ok_or_else(|| {
            McpError::resource_not_found(
                "Docket resource URI must be docket://note/{id}",
                Some(json!({ "uri": request.uri })),
            )
        })?;
        let core = self.core.as_ref();
        let detail = core.get_note(note_id).map_err(|error| {
            McpError::resource_not_found(
                format!("Docket note not found: {note_id}"),
                Some(error_data(error)),
            )
        })?;
        let markdown = render_note_resource(&detail);
        Ok(ReadResourceResult::new(vec![
            ResourceContents::text(markdown, request.uri).with_mime_type("text/markdown"),
        ])
        .into())
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ListInput {
    #[serde(default)]
    include_archived: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SearchInput {
    query: String,
    #[serde(default = "default_search_limit")]
    limit: usize,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct NoteIdInput {
    id: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateInput {
    title: String,
    body: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UpdateInput {
    id: String,
    title: String,
    body: String,
    base_revision: i64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TasksInput {
    #[serde(default)]
    status: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OrganizeInput {
    note_id: String,
    profile_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ApplyInput {
    proposal_id: String,
    item_ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProposalIdInput {
    proposal_id: String,
}

fn default_search_limit() -> usize {
    20
}

fn parse_arguments<T: DeserializeOwned>(
    tool: &str,
    arguments: Option<JsonObject>,
) -> std::result::Result<T, CallToolResult> {
    serde_json::from_value(Value::Object(arguments.unwrap_or_default()))
        .map_err(|error| tool_error(tool, format!("invalid arguments: {error}")))
}

fn tool_success<T: Serialize>(value: T) -> CallToolResult {
    match serde_json::to_value(value) {
        Ok(value) => CallToolResult::structured(value),
        Err(error) => tool_error("response", format!("failed to serialize result: {error}")),
    }
}

fn tool_error(tool: &str, error: impl std::fmt::Display) -> CallToolResult {
    CallToolResult::structured_error(json!({
        "error": {
            "tool": tool,
            "message": error.to_string()
        }
    }))
}

fn error_data(error: impl std::fmt::Display) -> Value {
    json!({ "message": error.to_string() })
}

fn note_uri(id: &str) -> String {
    format!("{NOTE_URI_PREFIX}{id}")
}

fn parse_note_uri(uri: &str) -> Option<&str> {
    let id = uri.strip_prefix(NOTE_URI_PREFIX)?;
    if id.is_empty() || id.contains(['/', '?', '#']) {
        return None;
    }
    Some(id)
}

fn render_note_resource(detail: &NoteDetail) -> String {
    let note = &detail.note;
    let tags = if note.summary.tags.is_empty() {
        "none".to_string()
    } else {
        note.summary.tags.join(", ")
    };
    format!(
        "# {}\n\n{}\n\n---\n\nDocket ID: {}  \nRevision: {}  \nUpdated: {}  \nTags: {}\n",
        note.summary.title,
        note.body,
        note.summary.id,
        note.summary.revision,
        note.summary.updated_at,
        tags,
    )
}

fn tool_catalog() -> &'static Vec<Tool> {
    static TOOLS: OnceLock<Vec<Tool>> = OnceLock::new();
    TOOLS.get_or_init(|| {
        vec![
            read_tool(
                "status",
                "Docket status",
                "Return the local workspace identity, object counts, default model profile, and MCP configuration status.",
                empty_schema(),
            ),
            read_tool(
                "list",
                "List notes",
                "List Docket note metadata. Archived notes are excluded unless includeArchived is true.",
                schema(json!({
                    "type": "object",
                    "properties": {
                        "includeArchived": { "type": "boolean", "default": false }
                    },
                    "additionalProperties": false
                })),
            ),
            read_tool(
                "search",
                "Search Docket",
                "Search notes and accepted knowledge. Returns stable IDs that can be passed to get.",
                schema(json!({
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "minLength": 1 },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 }
                    },
                    "required": ["query"],
                    "additionalProperties": false
                })),
            ),
            read_tool(
                "get",
                "Get note",
                "Read a note with its revision history, links, knowledge items, and pending proposal.",
                id_schema(),
            ),
            write_tool(
                "create",
                "Create note",
                "Create a new local Docket note. Search first when duplication is possible.",
                schema(json!({
                    "type": "object",
                    "properties": {
                        "title": { "type": "string", "minLength": 1 },
                        "body": { "type": "string" }
                    },
                    "required": ["title", "body"],
                    "additionalProperties": false
                })),
                false,
                false,
                false,
            ),
            write_tool(
                "update",
                "Update note",
                "Update a note using optimistic revision control. Call get first and pass its current revision as baseRevision.",
                schema(json!({
                    "type": "object",
                    "properties": {
                        "id": { "type": "string", "minLength": 1 },
                        "title": { "type": "string", "minLength": 1 },
                        "body": { "type": "string" },
                        "baseRevision": { "type": "integer", "minimum": 1 }
                    },
                    "required": ["id", "title", "body", "baseRevision"],
                    "additionalProperties": false
                })),
                true,
                true,
                false,
            ),
            write_tool(
                "archive",
                "Archive note",
                "Move a Docket note out of active search, tasks, and connections while retaining its local history for restore.",
                id_schema(),
                false,
                true,
                false,
            ),
            write_tool(
                "restore",
                "Restore note",
                "Restore an archived Docket note to active search, tasks, and connections.",
                id_schema(),
                false,
                true,
                false,
            ),
            read_tool(
                "tasks",
                "List tasks",
                "List accepted task knowledge items, optionally filtered by status.",
                schema(json!({
                    "type": "object",
                    "properties": {
                        "status": { "type": ["string", "null"] }
                    },
                    "additionalProperties": false
                })),
            ),
            read_tool(
                "context",
                "Get knowledge graph context",
                "Return Docket's current note and knowledge graph as nodes and edges.",
                empty_schema(),
            ),
            write_tool(
                "organize",
                "Organize note",
                "Run a configured model profile over a note and create a reviewable proposal. This does not directly change canonical knowledge.",
                schema(json!({
                    "type": "object",
                    "properties": {
                        "noteId": { "type": "string", "minLength": 1 },
                        "profileId": { "type": "string", "minLength": 1 }
                    },
                    "required": ["noteId", "profileId"],
                    "additionalProperties": false
                })),
                false,
                false,
                true,
            ),
            write_tool(
                "apply",
                "Apply proposal",
                "Accept selected proposal items into canonical Docket knowledge.",
                schema(json!({
                    "type": "object",
                    "properties": {
                        "proposalId": { "type": "string", "minLength": 1 },
                        "itemIds": {
                            "type": "array",
                            "items": { "type": "string", "minLength": 1 },
                            "minItems": 1,
                            "uniqueItems": true
                        }
                    },
                    "required": ["proposalId", "itemIds"],
                    "additionalProperties": false
                })),
                false,
                true,
                false,
            ),
            write_tool(
                "reject",
                "Reject proposal",
                "Reject a pending organization proposal without changing canonical knowledge.",
                schema(json!({
                    "type": "object",
                    "properties": {
                        "proposalId": { "type": "string", "minLength": 1 }
                    },
                    "required": ["proposalId"],
                    "additionalProperties": false
                })),
                true,
                true,
                false,
            ),
        ]
    })
}

fn read_tool(
    name: &'static str,
    title: &str,
    description: &'static str,
    schema: JsonObject,
) -> Tool {
    Tool::new(name, description, schema)
        .with_title(title)
        .with_annotations(
            ToolAnnotations::new()
                .read_only(true)
                .destructive(false)
                .idempotent(true)
                .open_world(false),
        )
}

#[allow(clippy::too_many_arguments)]
fn write_tool(
    name: &'static str,
    title: &str,
    description: &'static str,
    schema: JsonObject,
    destructive: bool,
    idempotent: bool,
    open_world: bool,
) -> Tool {
    Tool::new(name, description, schema)
        .with_title(title)
        .with_annotations(
            ToolAnnotations::new()
                .read_only(false)
                .destructive(destructive)
                .idempotent(idempotent)
                .open_world(open_world),
        )
}

fn schema(value: Value) -> JsonObject {
    value
        .as_object()
        .cloned()
        .expect("tool schema must be a JSON object")
}

fn empty_schema() -> JsonObject {
    schema(json!({
        "type": "object",
        "additionalProperties": false
    }))
}

fn id_schema() -> JsonObject {
    schema(json!({
        "type": "object",
        "properties": {
            "id": { "type": "string", "minLength": 1 }
        },
        "required": ["id"],
        "additionalProperties": false
    }))
}

#[derive(Clone)]
struct ActivityHub {
    sequence: Arc<AtomicU64>,
    sender: broadcast::Sender<McpActivity>,
}

impl ActivityHub {
    fn new() -> Self {
        let (sender, _) = broadcast::channel(64);
        Self {
            sequence: Arc::new(AtomicU64::new(0)),
            sender,
        }
    }

    fn subscribe(&self) -> broadcast::Receiver<McpActivity> {
        self.sender.subscribe()
    }

    fn publish(&self, tool: String, mutating: bool) {
        let activity = McpActivity {
            sequence: self.sequence.fetch_add(1, Ordering::Relaxed) + 1,
            tool,
            mutating,
        };
        let _ = self.sender.send(activity);
    }
}

fn tool_is_mutating(name: &str) -> bool {
    matches!(
        name,
        "create" | "update" | "archive" | "restore" | "organize" | "apply" | "reject"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TransportMode {
    Http,
    Stdio,
}

#[derive(Debug, PartialEq, Eq)]
struct Options {
    data_dir: Option<PathBuf>,
    transport: TransportMode,
}

fn parse_options() -> Result<Options> {
    parse_options_from(env::args_os().skip(1))
}

fn parse_options_from(arguments: impl IntoIterator<Item = std::ffi::OsString>) -> Result<Options> {
    let mut args = arguments.into_iter();
    let mut data_dir = None;
    let mut transport = TransportMode::Http;

    while let Some(argument) = args.next() {
        if argument == "--help" || argument == "-h" {
            eprintln!("Usage: docket-mcp [--stdio] [--data-dir <directory>]");
            std::process::exit(0);
        }
        if argument == "--stdio" {
            if transport == TransportMode::Stdio {
                bail!("--stdio may only be specified once");
            }
            transport = TransportMode::Stdio;
            continue;
        }
        if argument == "--data-dir" {
            if data_dir.is_some() {
                bail!("--data-dir may only be specified once");
            }
            let value = args
                .next()
                .context("--data-dir requires a directory path")?;
            if value.is_empty() {
                bail!("--data-dir requires a directory path");
            }
            data_dir = Some(PathBuf::from(value));
            continue;
        }

        let text = argument.to_string_lossy();
        if let Some(value) = text.strip_prefix("--data-dir=") {
            if data_dir.is_some() {
                bail!("--data-dir may only be specified once");
            }
            if value.is_empty() {
                bail!("--data-dir requires a directory path");
            }
            data_dir = Some(PathBuf::from(value));
            continue;
        }
        bail!("unknown argument: {}", text);
    }

    Ok(Options {
        data_dir,
        transport,
    })
}

fn bearer_is_authorized(headers: &HeaderMap, expected_token: &str) -> bool {
    let mut values = headers.get_all(AUTHORIZATION).iter();
    let value = match (values.next(), values.next()) {
        (Some(value), None) => match value.to_str() {
            Ok(value) => value,
            Err(_) => return false,
        },
        _ => return false,
    };
    let Some((scheme, token)) = value.split_once(' ') else {
        return false;
    };
    scheme.eq_ignore_ascii_case("Bearer")
        && constant_time_eq(token.as_bytes(), expected_token.as_bytes())
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right)
        .fold(0_u8, |difference, (left, right)| {
            difference | (left ^ right)
        })
        == 0
}

async fn require_mcp_auth(
    State(state): State<HttpState>,
    request: Request,
    next: Next,
) -> Response {
    if request.uri().path() == MCP_CHALLENGE_PATH {
        return next.run(request).await;
    }
    if bearer_is_authorized(request.headers(), &state.auth_token) {
        return next.run(request).await;
    }
    (
        StatusCode::UNAUTHORIZED,
        [(WWW_AUTHENTICATE, "Bearer realm=\"docket-mcp\"")],
        "Docket MCP authentication required",
    )
        .into_response()
}

// rmcp 3 serves a POST carrying per-request protocol `_meta` without a session;
// Docket requires every MCP request other than initialize to name its session.
async fn require_mcp_session(request: Request, next: Next) -> Response {
    if request.method() != Method::POST || request.headers().contains_key(HEADER_SESSION_ID) {
        return next.run(request).await;
    }
    let (parts, body) = request.into_parts();
    let Ok(body) = to_bytes(body, MCP_MAX_REQUEST_BODY_BYTES).await else {
        return (StatusCode::PAYLOAD_TOO_LARGE, "Payload Too Large").into_response();
    };
    if !is_initialize_request(&body) {
        return (
            StatusCode::BAD_REQUEST,
            "Bad Request: Session ID is required",
        )
            .into_response();
    }
    next.run(Request::from_parts(parts, Body::from(body))).await
}

fn is_initialize_request(body: &[u8]) -> bool {
    serde_json::from_slice::<Value>(body)
        .is_ok_and(|message| message.get("method").and_then(Value::as_str) == Some("initialize"))
}

async fn auth_challenge(State(state): State<HttpState>, headers: HeaderMap, uri: Uri) -> Response {
    if let Err((status, message)) = validate_auxiliary_headers(&headers) {
        return (status, message).into_response();
    }
    let Some(nonce) = uri.query().and_then(|query| query.strip_prefix("nonce=")) else {
        return (StatusCode::BAD_REQUEST, "missing challenge nonce").into_response();
    };
    let Some(proof) = mcp_auth_challenge_proof(&state.auth_token, nonce) else {
        return (StatusCode::BAD_REQUEST, "invalid challenge nonce").into_response();
    };
    Json(ChallengeResponse {
        server: "docket",
        nonce: nonce.into(),
        proof,
    })
    .into_response()
}

fn validate_auxiliary_headers(
    headers: &HeaderMap,
) -> std::result::Result<(), (StatusCode, &'static str)> {
    let mut hosts = headers.get_all(HOST).iter();
    let host = match (hosts.next(), hosts.next()) {
        (Some(host), None) => host
            .to_str()
            .map_err(|_| (StatusCode::BAD_REQUEST, "invalid Host header"))?,
        (None, None) => return Err((StatusCode::BAD_REQUEST, "missing Host header")),
        _ => return Err((StatusCode::BAD_REQUEST, "multiple Host headers")),
    };
    let allowed_host = format!("{MCP_BIND_HOST}:{MCP_PORT}");
    if host != allowed_host {
        return Err((StatusCode::FORBIDDEN, "Host header is not allowed"));
    }

    let mut origins = headers.get_all(ORIGIN).iter();
    let origin = match (origins.next(), origins.next()) {
        (None, None) => return Ok(()),
        (Some(origin), None) => origin
            .to_str()
            .map_err(|_| (StatusCode::BAD_REQUEST, "invalid Origin header"))?,
        _ => return Err((StatusCode::BAD_REQUEST, "multiple Origin headers")),
    };
    if origin == MCP_ORIGIN {
        return Ok(());
    }
    if origin == "null" {
        return Err((StatusCode::FORBIDDEN, "Origin header is not allowed"));
    }
    let parsed = origin
        .parse::<Uri>()
        .map_err(|_| (StatusCode::BAD_REQUEST, "invalid Origin header"))?;
    if parsed.scheme().is_none() || parsed.authority().is_none() {
        return Err((StatusCode::BAD_REQUEST, "invalid Origin header"));
    }
    Err((StatusCode::FORBIDDEN, "Origin header is not allowed"))
}

async fn health(State(state): State<HttpState>, headers: HeaderMap) -> Response {
    if let Err((status, message)) = validate_auxiliary_headers(&headers) {
        return (status, message).into_response();
    }
    Json(HealthResponse {
        server: "docket",
        version: env!("CARGO_PKG_VERSION"),
        build_id: state.build_id,
        endpoint_url: MCP_ENDPOINT_URL,
        data_path: state.data_path,
    })
    .into_response()
}

async fn activity_events(State(state): State<HttpState>, headers: HeaderMap) -> Response {
    if let Err((status, message)) = validate_auxiliary_headers(&headers) {
        return (status, message).into_response();
    }

    let receiver = state.activity.subscribe();
    let shutdown = state.shutdown.child_token();
    let events = stream::unfold(
        (receiver, shutdown),
        |(mut receiver, shutdown)| async move {
            loop {
                tokio::select! {
                    _ = shutdown.cancelled() => return None,
                    message = receiver.recv() => match message {
                        Ok(activity) => {
                            let data = serde_json::to_string(&activity)
                                .expect("MCP activity serialization cannot fail");
                            let event = Event::default()
                                .event("mcp-activity")
                                .data(data);
                            return Some((Ok::<Event, Infallible>(event), (receiver, shutdown)));
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => return None,
                    }
                }
            }
        },
    );

    Sse::new(events)
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("keep-alive"),
        )
        .into_response()
}

async fn shutdown_service(State(state): State<HttpState>, headers: HeaderMap) -> Response {
    if let Err((status, message)) = validate_auxiliary_headers(&headers) {
        return (status, message).into_response();
    }
    state.shutdown.cancel();
    (StatusCode::ACCEPTED, "Docket MCP is shutting down").into_response()
}

async fn shutdown_signal(shutdown: CancellationToken) {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};

        let mut terminate = signal(SignalKind::terminate()).expect("install SIGTERM handler");
        tokio::select! {
            _ = shutdown.cancelled() => {}
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate.recv() => {}
        }
    }

    #[cfg(not(unix))]
    {
        tokio::select! {
            _ = shutdown.cancelled() => {}
            _ = tokio::signal::ctrl_c() => {}
        }
    }

    shutdown.cancel();
}

fn parent_watchdog_requested() -> bool {
    env::var_os(MCP_PARENT_WATCHDOG_ENV).as_deref() == Some(std::ffi::OsStr::new("1"))
}

fn monitor_parent_reader(mut reader: impl Read, shutdown: CancellationToken) {
    let mut buffer = [0_u8; 1];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    shutdown.cancel();
}

fn spawn_parent_watchdog(shutdown: &CancellationToken) -> Result<()> {
    let shutdown = shutdown.clone();
    std::thread::Builder::new()
        .name("docket-mcp-parent-watchdog".into())
        .spawn(move || {
            let stdin = std::io::stdin();
            monitor_parent_reader(stdin.lock(), shutdown);
        })
        .context("failed to start Docket MCP parent watchdog")?;
    Ok(())
}

fn streamable_http_config(shutdown: CancellationToken) -> StreamableHttpServerConfig {
    StreamableHttpServerConfig::default()
        .with_legacy_session_mode(true)
        .with_allowed_hosts([format!("{MCP_BIND_HOST}:{MCP_PORT}")])
        .with_allowed_origins([MCP_ORIGIN])
        .with_cancellation_token(shutdown)
}

#[tokio::main]
async fn main() -> Result<()> {
    let options = parse_options()?;
    let core = match options.data_dir {
        Some(data_dir) => DocketCore::open(&data_dir)
            .with_context(|| format!("failed to open Docket data at {}", data_dir.display()))?,
        None => DocketCore::open_default().context("failed to open Docket's default data")?,
    };
    core.bootstrap().context("failed to bootstrap Docket")?;

    let data_path = core.data_dir().display().to_string();
    let auth_token: Arc<str> = core.mcp_auth_token().into();
    let activity = ActivityHub::new();
    let handler = DocketServer::new(core, activity.clone());
    if options.transport == TransportMode::Stdio {
        eprintln!("Docket MCP serving a private stdio session");
        handler
            .serve(stdio())
            .await
            .context("failed to start Docket MCP stdio service")?
            .waiting()
            .await
            .context("Docket MCP stdio service failed")?;
        return Ok(());
    }

    let shutdown = CancellationToken::new();
    if parent_watchdog_requested() {
        spawn_parent_watchdog(&shutdown)?;
    }
    let config = streamable_http_config(shutdown.child_token());
    let service = StreamableHttpService::new(
        move || Ok(handler.clone()),
        Arc::new(LocalSessionManager::default()),
        config,
    );
    let http_state = HttpState {
        data_path,
        build_id: mcp_service_build_id(),
        auth_token,
        activity,
        shutdown: shutdown.clone(),
    };
    let router = Router::new()
        .route(MCP_CHALLENGE_PATH, get(auth_challenge))
        .route(MCP_HEALTH_PATH, get(health))
        .route(MCP_EVENTS_PATH, get(activity_events))
        .route(MCP_SHUTDOWN_PATH, post(shutdown_service))
        .route(
            MCP_PATH,
            any_service(service).layer(middleware::from_fn(require_mcp_session)),
        )
        .with_state(http_state.clone())
        .layer(middleware::from_fn_with_state(http_state, require_mcp_auth));
    let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, MCP_PORT);
    let listener = TcpListener::bind(address)
        .await
        .with_context(|| format!("failed to bind Docket MCP service to {address}"))?;

    eprintln!("Docket MCP listening at {MCP_ENDPOINT_URL}");
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal(shutdown))
        .await
        .context("Docket MCP Streamable HTTP service failed")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_private_stdio_options() {
        let options = parse_options_from([
            "--stdio".into(),
            "--data-dir".into(),
            "/tmp/docket data".into(),
        ])
        .expect("stdio options");
        assert_eq!(options.transport, TransportMode::Stdio);
        assert_eq!(options.data_dir, Some(PathBuf::from("/tmp/docket data")));
    }

    #[test]
    fn rejects_ambiguous_or_unknown_options() {
        assert!(parse_options_from(["--stdio".into(), "--stdio".into()]).is_err());
        assert!(
            parse_options_from([
                "--data-dir=/tmp/one".into(),
                "--data-dir".into(),
                "/tmp/two".into(),
            ])
            .is_err()
        );
        assert!(parse_options_from(["--listen-publicly".into()]).is_err());
    }

    #[test]
    fn parent_watchdog_cancels_the_service_when_its_stream_reaches_eof() {
        let shutdown = CancellationToken::new();
        monitor_parent_reader(std::io::Cursor::new(Vec::<u8>::new()), shutdown.clone());
        assert!(shutdown.is_cancelled());
    }

    #[cfg(unix)]
    #[test]
    fn parent_watchdog_stays_alive_until_the_owner_closes_its_pipe() {
        let (reader, writer) = std::os::unix::net::UnixStream::pair().expect("watchdog pipe");
        let shutdown = CancellationToken::new();
        let thread_shutdown = shutdown.clone();
        let watchdog = std::thread::spawn(move || monitor_parent_reader(reader, thread_shutdown));

        std::thread::sleep(Duration::from_millis(25));
        assert!(!shutdown.is_cancelled());
        drop(writer);
        watchdog.join().expect("watchdog thread");
        assert!(shutdown.is_cancelled());
    }

    #[test]
    fn note_uri_round_trip() {
        let uri = note_uri("note-id");
        assert_eq!(parse_note_uri(&uri), Some("note-id"));
    }

    #[test]
    fn note_uri_rejects_invalid_shapes() {
        assert_eq!(parse_note_uri("docket://note/"), None);
        assert_eq!(parse_note_uri("docket://note/a/b"), None);
        assert_eq!(parse_note_uri("docket://other/a"), None);
    }

    #[test]
    fn catalog_has_expected_tools_and_annotations() {
        let names = tool_catalog()
            .iter()
            .map(|tool| tool.name.as_ref())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            vec![
                "status", "list", "search", "get", "create", "update", "archive", "restore",
                "tasks", "context", "organize", "apply", "reject"
            ]
        );

        let search = tool_catalog()
            .iter()
            .find(|tool| tool.name == "search")
            .expect("search tool");
        assert_eq!(
            search
                .annotations
                .as_ref()
                .and_then(|annotations| annotations.read_only_hint),
            Some(true)
        );

        let archive = tool_catalog()
            .iter()
            .find(|tool| tool.name == "archive")
            .expect("archive tool");
        assert_eq!(
            archive
                .annotations
                .as_ref()
                .and_then(|annotations| annotations.destructive_hint),
            Some(false)
        );
    }

    #[test]
    fn auxiliary_headers_enforce_exact_loopback_host_and_origin() {
        let mut native = HeaderMap::new();
        native.insert(HOST, "127.0.0.1:43117".parse().unwrap());
        assert!(validate_auxiliary_headers(&native).is_ok());

        let mut allowed_browser = native.clone();
        allowed_browser.insert(ORIGIN, "http://127.0.0.1:43117".parse().unwrap());
        assert!(validate_auxiliary_headers(&allowed_browser).is_ok());

        let mut foreign_browser = native.clone();
        foreign_browser.insert(ORIGIN, "https://attacker.example".parse().unwrap());
        assert_eq!(
            validate_auxiliary_headers(&foreign_browser).unwrap_err().0,
            StatusCode::FORBIDDEN
        );

        let mut rebound = HeaderMap::new();
        rebound.insert(HOST, "attacker.example:43117".parse().unwrap());
        assert_eq!(
            validate_auxiliary_headers(&rebound).unwrap_err().0,
            StatusCode::FORBIDDEN
        );
    }

    #[test]
    fn bearer_auth_requires_one_exact_secret() {
        let token = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let mut headers = HeaderMap::new();
        assert!(!bearer_is_authorized(&headers, token));

        headers.insert(
            AUTHORIZATION,
            format!("Bearer {token}")
                .parse()
                .expect("authorization header"),
        );
        assert!(bearer_is_authorized(&headers, token));

        headers.insert(
            AUTHORIZATION,
            format!("bearer {token}")
                .parse()
                .expect("authorization header"),
        );
        assert!(bearer_is_authorized(&headers, token));

        headers.insert(
            AUTHORIZATION,
            "Bearer wrong".parse().expect("authorization header"),
        );
        assert!(!bearer_is_authorized(&headers, token));

        headers.insert(
            AUTHORIZATION,
            format!("Bearer {token}")
                .parse()
                .expect("authorization header"),
        );
        headers.append(
            AUTHORIZATION,
            format!("Bearer {token}")
                .parse()
                .expect("authorization header"),
        );
        assert!(!bearer_is_authorized(&headers, token));
    }

    #[tokio::test]
    async fn activity_hub_publishes_ordered_tool_metadata() {
        let hub = ActivityHub::new();
        let mut receiver = hub.subscribe();

        hub.publish("status".to_string(), false);
        hub.publish("update".to_string(), true);

        let first = receiver.recv().await.expect("first activity");
        assert_eq!(first.sequence, 1);
        assert_eq!(first.tool, "status");
        assert!(!first.mutating);

        let second = receiver.recv().await.expect("second activity");
        assert_eq!(second.sequence, 2);
        assert_eq!(second.tool, "update");
        assert!(second.mutating);
    }

    #[test]
    fn mutation_classification_matches_tool_annotations() {
        for tool in tool_catalog() {
            let read_only = tool
                .annotations
                .as_ref()
                .and_then(|annotations| annotations.read_only_hint)
                .expect("every Docket tool declares read-only behavior");
            assert_eq!(
                tool_is_mutating(tool.name.as_ref()),
                !read_only,
                "classification drifted for {}",
                tool.name
            );
        }
    }

    #[test]
    fn mcp_transport_policy_is_stateful_and_exact() {
        let config = streamable_http_config(CancellationToken::new());
        assert!(config.legacy_session_mode);
        assert_eq!(config.allowed_hosts, vec!["127.0.0.1:43117".to_string()]);
        assert_eq!(
            config.allowed_origins,
            vec!["http://127.0.0.1:43117".to_string()]
        );
    }

    #[test]
    fn only_initialize_may_open_a_session() {
        let initialize = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2025-11-25" }
        });
        assert!(is_initialize_request(initialize.to_string().as_bytes()));

        let sessionless_call = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "create",
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": "2025-11-25",
                    "io.modelcontextprotocol/clientCapabilities": {}
                }
            }
        });
        assert!(!is_initialize_request(
            sessionless_call.to_string().as_bytes()
        ));
        assert!(!is_initialize_request(b"not json"));
    }
}
