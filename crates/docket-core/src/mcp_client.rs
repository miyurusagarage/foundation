use futures_util::StreamExt;
use reqwest::{
    Client,
    header::{ACCEPT, CONTENT_TYPE, HeaderMap, ORIGIN},
};
use serde_json::{Value, json};

use crate::{DocketError, MCP_ENDPOINT_URL, MCP_ORIGIN};

const MCP_SESSION_HEADER: &str = "mcp-session-id";
const MCP_PROTOCOL_VERSION: &str = "2025-11-25";
const MAX_MCP_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_EDIT_BODY_CHARS: usize = 200_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct McpUpdateReceipt {
    pub revision: i64,
}

pub(crate) async fn update_current_note(
    auth_token: &str,
    note_id: &str,
    expected_revision: i64,
    title: &str,
    body: &str,
) -> Result<McpUpdateReceipt, DocketError> {
    update_current_note_at(
        MCP_ENDPOINT_URL,
        auth_token,
        note_id,
        expected_revision,
        title,
        body,
    )
    .await
}

async fn update_current_note_at(
    endpoint: &str,
    auth_token: &str,
    note_id: &str,
    expected_revision: i64,
    title: &str,
    body: &str,
) -> Result<McpUpdateReceipt, DocketError> {
    if body.chars().count() > MAX_EDIT_BODY_CHARS {
        return Err(DocketError::Validation(format!(
            "The proposed note edit exceeds the {MAX_EDIT_BODY_CHARS}-character MCP limit."
        )));
    }
    let client = Client::builder()
        .connect_timeout(std::time::Duration::from_secs(3))
        .timeout(std::time::Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let (headers, initialized_body) = post(
        &client,
        endpoint,
        auth_token,
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {
                    "name": "docket-note-chat",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        }),
    )
    .await?;
    rpc_result(&initialized_body, 1)?;
    let session_id = headers
        .get(MCP_SESSION_HEADER)
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            DocketError::Model("Docket MCP did not establish a Streamable HTTP session.".into())
        })?;

    post(
        &client,
        endpoint,
        auth_token,
        Some(session_id),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    )
    .await?;

    let (_, get_body) = post(
        &client,
        endpoint,
        auth_token,
        Some(session_id),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {"name": "get", "arguments": {"id": note_id}}
        }),
    )
    .await?;
    let current = tool_result(&get_body, 2)?;
    let current_note = current
        .pointer("/structuredContent/note")
        .and_then(Value::as_object)
        .ok_or_else(|| DocketError::Model("Docket MCP get returned no note.".into()))?;
    let returned_id = current_note
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let returned_revision = current_note
        .get("revision")
        .and_then(Value::as_i64)
        .unwrap_or_default();
    if returned_id != note_id || returned_revision != expected_revision {
        return Err(DocketError::Conflict(format!(
            "The note changed before the MCP edit could run; expected revision {expected_revision}, found {returned_revision}."
        )));
    }
    if current_note
        .get("archived")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Err(DocketError::Conflict(
            "Restore this note before editing it through chat.".into(),
        ));
    }

    let (_, update_body) = post(
        &client,
        endpoint,
        auth_token,
        Some(session_id),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "update",
                "arguments": {
                    "id": note_id,
                    "title": title,
                    "body": body,
                    "baseRevision": expected_revision
                }
            }
        }),
    )
    .await?;
    let updated = tool_result(&update_body, 3)?;
    let revision = updated
        .pointer("/structuredContent/note/revision")
        .and_then(Value::as_i64)
        .ok_or_else(|| DocketError::Model("Docket MCP update returned no revision.".into()))?;
    if revision != expected_revision + 1 {
        return Err(DocketError::Model(format!(
            "Docket MCP returned unexpected revision {revision} after updating revision {expected_revision}."
        )));
    }
    Ok(McpUpdateReceipt { revision })
}

async fn post(
    client: &Client,
    endpoint: &str,
    auth_token: &str,
    session_id: Option<&str>,
    payload: Value,
) -> Result<(HeaderMap, String), DocketError> {
    let mut request = client
        .post(endpoint)
        .bearer_auth(auth_token)
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json, text/event-stream")
        .header(ORIGIN, MCP_ORIGIN)
        .json(&payload);
    if let Some(session_id) = session_id {
        request = request.header(MCP_SESSION_HEADER, session_id);
    }
    let response = request.send().await.map_err(|error| {
        DocketError::Model(format!(
            "Could not reach Docket MCP at {MCP_ENDPOINT_URL}: {error}"
        ))
    })?;
    let status = response.status();
    let headers = response.headers().clone();
    let body = bounded_text(response).await?;
    if !status.is_success() {
        return Err(DocketError::Model(format!(
            "Docket MCP returned {status}: {}",
            body.chars().take(800).collect::<String>()
        )));
    }
    Ok((headers, body))
}

async fn bounded_text(response: reqwest::Response) -> Result<String, DocketError> {
    if response
        .content_length()
        .is_some_and(|length| length > MAX_MCP_RESPONSE_BYTES as u64)
    {
        return Err(DocketError::Model(
            "Docket MCP response exceeded the 4 MiB limit.".into(),
        ));
    }
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if bytes.len().saturating_add(chunk.len()) > MAX_MCP_RESPONSE_BYTES {
            return Err(DocketError::Model(
                "Docket MCP response exceeded the 4 MiB limit.".into(),
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes)
        .map_err(|_| DocketError::Model("Docket MCP returned invalid UTF-8.".into()))
}

fn rpc_result(body: &str, id: i64) -> Result<Value, DocketError> {
    let message = rpc_message(body, id)?;
    if let Some(error) = message.get("error") {
        return Err(DocketError::Model(format!(
            "Docket MCP JSON-RPC error: {}",
            error
        )));
    }
    message
        .get("result")
        .cloned()
        .ok_or_else(|| DocketError::Model("Docket MCP returned no JSON-RPC result.".into()))
}

fn tool_result(body: &str, id: i64) -> Result<Value, DocketError> {
    let result = rpc_result(body, id)?;
    if result
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        let detail = result
            .pointer("/structuredContent/error")
            .and_then(Value::as_str)
            .or_else(|| result.pointer("/content/0/text").and_then(Value::as_str))
            .unwrap_or("unknown Docket MCP tool error");
        return Err(DocketError::Model(format!(
            "Docket MCP tool failed: {detail}"
        )));
    }
    Ok(result)
}

fn rpc_message(body: &str, id: i64) -> Result<Value, DocketError> {
    if let Ok(value) = serde_json::from_str::<Value>(body)
        && value.get("id").and_then(Value::as_i64) == Some(id)
    {
        return Ok(value);
    }
    for line in body.lines() {
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data.is_empty() {
            continue;
        }
        if let Ok(value) = serde_json::from_str::<Value>(data)
            && value.get("id").and_then(Value::as_i64) == Some(id)
        {
            return Ok(value);
        }
    }
    Err(DocketError::Model(format!(
        "Docket MCP returned no response for request {id}."
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{Arc, Mutex},
        thread,
    };

    #[test]
    fn extracts_json_rpc_results_from_streamable_http_events() {
        let body = "data: \nid: 0\n\ndata: {\"jsonrpc\":\"2.0\",\"id\":3,\"result\":{\"structuredContent\":{\"note\":{\"revision\":2}},\"isError\":false}}\n\n";
        let result = tool_result(body, 3).expect("tool result");
        assert_eq!(
            result
                .pointer("/structuredContent/note/revision")
                .and_then(Value::as_i64),
            Some(2)
        );
    }

    #[test]
    fn rejects_structured_mcp_tool_errors() {
        let body = r#"{"jsonrpc":"2.0","id":2,"result":{"structuredContent":{"error":"revision conflict"},"isError":true}}"#;
        assert!(matches!(
            tool_result(body, 2),
            Err(DocketError::Model(message)) if message.contains("revision conflict")
        ));
    }

    #[tokio::test]
    async fn update_bridge_gets_current_revision_before_calling_mcp_update() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake MCP");
        let endpoint = format!(
            "http://{}/mcp",
            listener.local_addr().expect("fake MCP address")
        );
        let requests = Arc::new(Mutex::new(Vec::<Value>::new()));
        let server_requests = requests.clone();
        let server = thread::spawn(move || {
            let responses = [
                (
                    "200 OK",
                    Some("test-session"),
                    "data: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocolVersion\":\"2025-11-25\"}}\n\n",
                ),
                ("202 Accepted", None, ""),
                (
                    "200 OK",
                    None,
                    "data: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"structuredContent\":{\"note\":{\"id\":\"note_test\",\"revision\":4,\"archived\":false}},\"isError\":false}}\n\n",
                ),
                (
                    "200 OK",
                    None,
                    "data: {\"jsonrpc\":\"2.0\",\"id\":3,\"result\":{\"structuredContent\":{\"note\":{\"id\":\"note_test\",\"revision\":5}},\"isError\":false}}\n\n",
                ),
            ];
            for (status, session, body) in responses {
                let (mut stream, _) = listener.accept().expect("accept fake MCP request");
                let mut received = Vec::new();
                let mut buffer = [0_u8; 4096];
                loop {
                    let count = stream.read(&mut buffer).expect("read fake MCP request");
                    if count == 0 {
                        break;
                    }
                    received.extend_from_slice(&buffer[..count]);
                    let Some(header_end) = received
                        .windows(4)
                        .position(|window| window == b"\r\n\r\n")
                        .map(|position| position + 4)
                    else {
                        continue;
                    };
                    let headers = String::from_utf8_lossy(&received[..header_end]);
                    assert!(headers.lines().any(|line| {
                        line.eq_ignore_ascii_case("authorization: Bearer test-auth-token")
                    }));
                    let content_length = headers
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|value| value.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if received.len() >= header_end + content_length {
                        let payload = &received[header_end..header_end + content_length];
                        server_requests
                            .lock()
                            .expect("lock fake MCP requests")
                            .push(serde_json::from_slice(payload).expect("parse fake MCP request"));
                        break;
                    }
                }
                let session_header = session
                    .map(|value| format!("mcp-session-id: {value}\r\n"))
                    .unwrap_or_default();
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\n{session_header}connection: close\r\n\r\n{body}",
                    body.len()
                )
                .expect("write fake MCP response");
            }
        });

        let receipt = update_current_note_at(
            &endpoint,
            "test-auth-token",
            "note_test",
            4,
            "Revised",
            "# Revised\n\nBody",
        )
        .await
        .expect("MCP update");
        assert_eq!(receipt.revision, 5);
        server.join().expect("fake MCP server");
        let requests = requests.lock().expect("lock captured requests");
        assert_eq!(requests.len(), 4);
        assert_eq!(
            requests[2].pointer("/params/name").and_then(Value::as_str),
            Some("get")
        );
        assert_eq!(
            requests[3]
                .pointer("/params/arguments/baseRevision")
                .and_then(Value::as_i64),
            Some(4)
        );
        assert_eq!(
            requests[3]
                .pointer("/params/arguments/body")
                .and_then(Value::as_str),
            Some("# Revised\n\nBody")
        );
    }
}
