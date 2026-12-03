use std::time::Duration;

use base64::{Engine as _, engine::general_purpose};
use futures_util::StreamExt;
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};
use uuid::Uuid;

use crate::{DocketError, Result};

pub(crate) const PROVIDER_KIND: &str = "openai_chatgpt";
pub(crate) const BASE_URL: &str = "https://chatgpt.com/backend-api/codex";
pub(crate) const RESPONSES_URL: &str = "https://chatgpt.com/backend-api/codex/responses";

const CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const AUTHORIZE_URL: &str = "https://auth.openai.com/oauth/authorize";
const TOKEN_URL: &str = "https://auth.openai.com/oauth/token";
const REDIRECT_URI: &str = "http://localhost:1455/auth/callback";
const CALLBACK_HOST: &str = "localhost:1455";
const CALLBACK_PATH: &str = "/auth/callback";
const CALLBACK_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const CALLBACK_READ_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_CALLBACK_BYTES: usize = 16 * 1024;
const MAX_TOKEN_RESPONSE_BYTES: usize = 64 * 1024;
const TOKEN_VERSION: u8 = 1;

static LOGIN_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

enum CallbackOutcome {
    Code(String),
    Denied,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct TokenBundle {
    #[serde(default = "token_version")]
    pub version: u8,
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at_ms: i64,
    pub account_id: Option<String>,
    pub account_label: Option<String>,
}

#[derive(Clone)]
pub(crate) struct AccessCredential {
    pub access_token: String,
    pub account_id: Option<String>,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_in: Option<i64>,
    #[serde(default)]
    id_token: Option<String>,
}

fn token_version() -> u8 {
    TOKEN_VERSION
}

impl TokenBundle {
    pub(crate) fn decode(value: &str) -> Result<Self> {
        let bundle: Self = serde_json::from_str(value).map_err(|_| {
            DocketError::Secret(
                "The stored ChatGPT credential is invalid. Disconnect and connect again.".into(),
            )
        })?;
        if bundle.version != TOKEN_VERSION
            || bundle.access_token.trim().is_empty()
            || bundle.refresh_token.trim().is_empty()
        {
            return Err(DocketError::Secret(
                "The stored ChatGPT credential is invalid. Disconnect and connect again.".into(),
            ));
        }
        Ok(bundle)
    }

    pub(crate) fn encode(&self) -> Result<String> {
        serde_json::to_string(self).map_err(Into::into)
    }

    pub(crate) fn needs_refresh(&self, now_ms: i64) -> bool {
        self.expires_at_ms <= now_ms.saturating_add(60_000)
    }

    pub(crate) fn access(&self) -> AccessCredential {
        AccessCredential {
            access_token: self.access_token.clone(),
            account_id: self.account_id.clone(),
        }
    }
}

pub(crate) async fn browser_login() -> Result<TokenBundle> {
    let _login_guard = LOGIN_LOCK.lock().await;
    let listener = TcpListener::bind("127.0.0.1:1455")
        .await
        .map_err(|error| {
            DocketError::Model(format!(
                "Could not start ChatGPT sign-in on localhost:1455. Close another Codex/OpenCode login and retry: {error}"
            ))
        })?;
    let verifier = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let challenge = general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let state = Uuid::new_v4().simple().to_string();
    let authorization_url = build_authorization_url(&challenge, &state)?;

    webbrowser::open(authorization_url.as_str()).map_err(|error| {
        DocketError::Model(format!(
            "Could not open the system browser for ChatGPT sign-in: {error}"
        ))
    })?;

    let code = receive_callback(&listener, &state).await?;
    exchange_code(&code, &verifier).await
}

pub(crate) async fn refresh(bundle: &TokenBundle) -> Result<TokenBundle> {
    let fields = [
        ("grant_type", "refresh_token"),
        ("client_id", CLIENT_ID),
        ("refresh_token", bundle.refresh_token.as_str()),
    ];
    let response = token_request(&fields).await?;
    bundle_from_response(response, Some(bundle))
}

fn build_authorization_url(challenge: &str, state: &str) -> Result<Url> {
    let mut url = Url::parse(AUTHORIZE_URL)
        .map_err(|error| DocketError::Model(format!("Invalid built-in OAuth URL: {error}")))?;
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", CLIENT_ID)
        .append_pair("redirect_uri", REDIRECT_URI)
        .append_pair("scope", "openid profile email offline_access")
        .append_pair("code_challenge", challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", state)
        .append_pair("id_token_add_organizations", "true")
        .append_pair("codex_cli_simplified_flow", "true")
        .append_pair("originator", "docket");
    Ok(url)
}

async fn receive_callback(listener: &TcpListener, expected_state: &str) -> Result<String> {
    timeout(
        CALLBACK_TIMEOUT,
        receive_callback_until_valid(listener, expected_state),
    )
    .await
    .map_err(|_| DocketError::Model("ChatGPT sign-in timed out after five minutes.".into()))?
}

async fn receive_callback_until_valid(
    listener: &TcpListener,
    expected_state: &str,
) -> Result<String> {
    loop {
        let (mut stream, peer) = listener
            .accept()
            .await
            .map_err(|error| DocketError::Model(format!("ChatGPT callback failed: {error}")))?;
        if !peer.ip().is_loopback() {
            let _ = write_callback_page(&mut stream, false).await;
            continue;
        }
        match timeout(
            CALLBACK_READ_TIMEOUT,
            read_callback_outcome(&mut stream, expected_state),
        )
        .await
        {
            Ok(Ok(CallbackOutcome::Code(code))) => {
                let _ = write_callback_page(&mut stream, true).await;
                return Ok(code);
            }
            Ok(Ok(CallbackOutcome::Denied)) => {
                let _ = write_callback_page(&mut stream, false).await;
                return Err(DocketError::Model(
                    "ChatGPT sign-in was denied or cancelled.".into(),
                ));
            }
            Ok(Err(_)) | Err(_) => {
                let _ = write_callback_page(&mut stream, false).await;
            }
        }
    }
}

async fn read_callback_outcome(
    stream: &mut TcpStream,
    expected_state: &str,
) -> Result<CallbackOutcome> {
    let mut request = Vec::new();
    let mut buffer = [0_u8; 2048];
    loop {
        let read = stream.read(&mut buffer).await?;
        if read == 0 {
            return Err(DocketError::Model(
                "ChatGPT callback closed before sending a request.".into(),
            ));
        }
        request.extend_from_slice(&buffer[..read]);
        if request.len() > MAX_CALLBACK_BYTES {
            return Err(DocketError::Model(
                "ChatGPT callback request exceeded the safety limit.".into(),
            ));
        }
        if request.windows(4).any(|window| window == b"\r\n\r\n") {
            break;
        }
    }
    parse_callback_request(&request, expected_state)
}

fn parse_callback_request(request: &[u8], expected_state: &str) -> Result<CallbackOutcome> {
    let request = std::str::from_utf8(request)
        .map_err(|_| DocketError::Model("ChatGPT callback was not valid HTTP.".into()))?;
    let mut lines = request.split("\r\n");
    let request_line = lines
        .next()
        .ok_or_else(|| DocketError::Model("ChatGPT callback request was empty.".into()))?;
    let parts = request_line.split_whitespace().collect::<Vec<_>>();
    if parts.len() != 3 || parts[0] != "GET" || !parts[2].starts_with("HTTP/1.") {
        return Err(DocketError::Model(
            "ChatGPT callback used an invalid HTTP method.".into(),
        ));
    }
    let host = lines.find_map(|line| {
        line.split_once(':').and_then(|(name, value)| {
            name.eq_ignore_ascii_case("host")
                .then(|| value.trim().to_ascii_lowercase())
        })
    });
    if host.as_deref() != Some(CALLBACK_HOST) {
        return Err(DocketError::Model(
            "ChatGPT callback used an unexpected host.".into(),
        ));
    }

    let url = Url::parse(&format!("http://{CALLBACK_HOST}{}", parts[1]))
        .map_err(|_| DocketError::Model("ChatGPT callback URL was invalid.".into()))?;
    if url.path() != CALLBACK_PATH {
        return Err(DocketError::Model(
            "ChatGPT callback used an unexpected path.".into(),
        ));
    }

    let mut codes = Vec::new();
    let mut states = Vec::new();
    let mut denied = false;
    for (name, value) in url.query_pairs() {
        match name.as_ref() {
            "code" => codes.push(value.into_owned()),
            "state" => states.push(value.into_owned()),
            "error" => denied = true,
            _ => {}
        }
    }
    if states.len() != 1 || states[0] != expected_state {
        return Err(DocketError::Model(
            "ChatGPT sign-in returned an invalid state value.".into(),
        ));
    }
    if denied {
        return Ok(CallbackOutcome::Denied);
    }
    if codes.len() != 1 || codes[0].trim().is_empty() {
        return Err(DocketError::Model(
            "ChatGPT sign-in did not return one authorization code.".into(),
        ));
    }
    Ok(CallbackOutcome::Code(codes.remove(0)))
}

async fn write_callback_page(stream: &mut TcpStream, success: bool) -> std::io::Result<()> {
    let body = if success {
        "<!doctype html><title>Docket connected</title><h1>Docket received your sign-in</h1><p>You can close this tab and return to Docket.</p>"
    } else {
        "<!doctype html><title>Docket sign-in failed</title><h1>Docket could not accept this sign-in</h1><p>Close this tab and retry from Docket.</p>"
    };
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    stream.write_all(response.as_bytes()).await?;
    stream.shutdown().await
}

async fn exchange_code(code: &str, verifier: &str) -> Result<TokenBundle> {
    let fields = [
        ("grant_type", "authorization_code"),
        ("client_id", CLIENT_ID),
        ("code", code),
        ("code_verifier", verifier),
        ("redirect_uri", REDIRECT_URI),
    ];
    let response = token_request(&fields).await?;
    bundle_from_response(response, None)
}

async fn token_request(fields: &[(impl AsRef<str>, impl AsRef<str>)]) -> Result<TokenResponse> {
    let form = fields
        .iter()
        .map(|(name, value)| (name.as_ref(), value.as_ref()))
        .collect::<Vec<_>>();
    let response = oauth_client()?.post(TOKEN_URL).form(&form).send().await?;
    let status = response.status();
    let value = bounded_json(response, MAX_TOKEN_RESPONSE_BYTES).await?;
    if !status.is_success() {
        let code = value
            .pointer("/error/code")
            .and_then(Value::as_str)
            .or_else(|| value.get("error").and_then(Value::as_str))
            .map(safe_reason)
            .filter(|value| !value.is_empty());
        let suffix = code.map(|value| format!(" ({value})")).unwrap_or_default();
        return Err(DocketError::Model(format!(
            "ChatGPT token exchange returned {status}{suffix}."
        )));
    }
    serde_json::from_value(value)
        .map_err(|_| DocketError::Model("ChatGPT returned an invalid token response.".into()))
}

fn bundle_from_response(
    response: TokenResponse,
    previous: Option<&TokenBundle>,
) -> Result<TokenBundle> {
    if response.access_token.trim().is_empty() {
        return Err(DocketError::Model(
            "ChatGPT returned an empty access token.".into(),
        ));
    }
    let refresh_token = response
        .refresh_token
        .filter(|value| !value.trim().is_empty())
        .or_else(|| previous.map(|bundle| bundle.refresh_token.clone()))
        .ok_or_else(|| DocketError::Model("ChatGPT did not return a refresh token.".into()))?;
    let id_claims = response.id_token.as_deref().and_then(jwt_claims);
    let access_claims = jwt_claims(&response.access_token);
    let account_id = id_claims
        .as_ref()
        .and_then(extract_account_id)
        .or_else(|| access_claims.as_ref().and_then(extract_account_id))
        .or_else(|| previous.and_then(|bundle| bundle.account_id.clone()));
    let account_label = id_claims
        .as_ref()
        .and_then(|claims| claims.get("email"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            access_claims
                .as_ref()
                .and_then(|claims| claims.get("email"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .or_else(|| previous.and_then(|bundle| bundle.account_label.clone()));
    let expires_in = response.expires_in.unwrap_or(3600).clamp(60, 86_400);
    Ok(TokenBundle {
        version: TOKEN_VERSION,
        access_token: response.access_token,
        refresh_token,
        expires_at_ms: chrono::Utc::now()
            .timestamp_millis()
            .saturating_add(expires_in.saturating_mul(1000)),
        account_id,
        account_label,
    })
}

fn jwt_claims(token: &str) -> Option<Value> {
    let encoded = token.split('.').nth(1)?;
    let bytes = general_purpose::URL_SAFE_NO_PAD
        .decode(encoded)
        .or_else(|_| general_purpose::URL_SAFE.decode(encoded))
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn extract_account_id(claims: &Value) -> Option<String> {
    claims
        .get("chatgpt_account_id")
        .and_then(Value::as_str)
        .or_else(|| {
            claims
                .get("https://api.openai.com/auth")
                .and_then(|auth| auth.get("chatgpt_account_id"))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            claims
                .get("organizations")
                .and_then(Value::as_array)
                .and_then(|organizations| organizations.first())
                .and_then(|organization| organization.get("id"))
                .and_then(Value::as_str)
        })
        .map(str::to_owned)
}

fn oauth_client() -> Result<Client> {
    Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(Into::into)
}

async fn bounded_json(response: reqwest::Response, limit: usize) -> Result<Value> {
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Err(DocketError::Model(
            "ChatGPT token response exceeded the safety limit.".into(),
        ));
    }
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if bytes.len().saturating_add(chunk.len()) > limit {
            return Err(DocketError::Model(
                "ChatGPT token response exceeded the safety limit.".into(),
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes)
        .map_err(|_| DocketError::Model("ChatGPT returned invalid JSON.".into()))
}

fn safe_reason(value: &str) -> String {
    value
        .chars()
        .filter(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '-'))
        .take(80)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authorization_url_uses_pkce_and_fixed_callback() {
        let url = build_authorization_url("challenge", "expected-state").expect("auth URL");
        let query = url
            .query_pairs()
            .collect::<std::collections::HashMap<_, _>>();
        assert_eq!(
            url.origin().ascii_serialization(),
            "https://auth.openai.com"
        );
        assert_eq!(query.get("code_challenge_method").unwrap(), "S256");
        assert_eq!(query.get("code_challenge").unwrap(), "challenge");
        assert_eq!(query.get("state").unwrap(), "expected-state");
        assert_eq!(query.get("redirect_uri").unwrap(), REDIRECT_URI);
    }

    #[test]
    fn callback_rejects_duplicate_or_wrong_state() {
        let duplicate = b"GET /auth/callback?code=one&state=ok&state=again HTTP/1.1\r\nHost: localhost:1455\r\n\r\n";
        assert!(parse_callback_request(duplicate, "ok").is_err());
        let wrong =
            b"GET /auth/callback?code=one&state=wrong HTTP/1.1\r\nHost: localhost:1455\r\n\r\n";
        assert!(parse_callback_request(wrong, "ok").is_err());
        let denied_without_state =
            b"GET /auth/callback?error=access_denied HTTP/1.1\r\nHost: localhost:1455\r\n\r\n";
        assert!(parse_callback_request(denied_without_state, "ok").is_err());
    }

    #[test]
    fn callback_accepts_one_code_and_matching_state() {
        let request = b"GET /auth/callback?code=secret-code&state=ok HTTP/1.1\r\nHost: localhost:1455\r\n\r\n";
        match parse_callback_request(request, "ok").expect("valid callback") {
            CallbackOutcome::Code(code) => assert_eq!(code, "secret-code"),
            CallbackOutcome::Denied => panic!("expected authorization code"),
        }
    }

    #[test]
    fn account_id_is_read_from_namespaced_claim() {
        let claims = serde_json::json!({
            "https://api.openai.com/auth": {"chatgpt_account_id": "account-123"}
        });
        let payload = general_purpose::URL_SAFE_NO_PAD.encode(claims.to_string());
        let token = format!("header.{payload}.signature");
        assert_eq!(
            jwt_claims(&token).as_ref().and_then(extract_account_id),
            Some("account-123".into())
        );
    }

    #[test]
    fn access_token_account_id_is_used_when_id_token_lacks_it() {
        let id_payload = general_purpose::URL_SAFE_NO_PAD
            .encode(serde_json::json!({"email": "person@example.com"}).to_string());
        let access_payload = general_purpose::URL_SAFE_NO_PAD
            .encode(serde_json::json!({"chatgpt_account_id": "account-from-access"}).to_string());
        let bundle = bundle_from_response(
            TokenResponse {
                access_token: format!("header.{access_payload}.signature"),
                refresh_token: Some("refresh".into()),
                expires_in: Some(3600),
                id_token: Some(format!("header.{id_payload}.signature")),
            },
            None,
        )
        .expect("token bundle");
        assert_eq!(bundle.account_id.as_deref(), Some("account-from-access"));
        assert_eq!(bundle.account_label.as_deref(), Some("person@example.com"));
    }
}
