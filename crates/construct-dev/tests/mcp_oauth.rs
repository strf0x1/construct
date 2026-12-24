//! OAuth 2.1 / PKCE for remote HTTP MCP servers (#520): discovery, DCR,
//! loopback code exchange, and transparent refresh on `401` in Streamable HTTP.

use crate::common::*;
use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Mock {
    challenge: Mutex<Option<String>>,
    unauthorized: AtomicUsize,
    refreshes: AtomicUsize,
    tool_calls: AtomicUsize,
    session: Mutex<String>,
}

impl Mock {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            challenge: Mutex::new(None),
            unauthorized: AtomicUsize::new(0),
            refreshes: AtomicUsize::new(0),
            tool_calls: AtomicUsize::new(0),
            session: Mutex::new(String::new()),
        })
    }
}

fn base(headers: &HeaderMap) -> String {
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("127.0.0.1");
    format!("http://{host}")
}

fn json_resp(v: Value) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(v.to_string()))
        .unwrap()
}

async fn protected_resource(State(_st): State<Arc<Mock>>, headers: HeaderMap) -> Response {
    let b = base(&headers);
    json_resp(json!({ "resource": format!("{b}/mcp"), "authorization_servers": [b], "scopes_supported": ["mcp"] }))
}

async fn auth_server(State(_st): State<Arc<Mock>>, headers: HeaderMap) -> Response {
    let b = base(&headers);
    json_resp(json!({
        "issuer": b,
        "authorization_endpoint": format!("{b}/authorize"),
        "token_endpoint": format!("{b}/token"),
        "registration_endpoint": format!("{b}/register"),
        "code_challenge_methods_supported": ["S256"]
    }))
}

async fn register() -> Response {
    json_resp(json!({ "client_id": "dcr-client-1", "token_endpoint_auth_method": "none" }))
}

async fn authorize(State(st): State<Arc<Mock>>, uri: Uri) -> Response {
    let query = uri.query().unwrap_or("");
    let params: std::collections::HashMap<String, String> =
        query.split('&').filter_map(|p| p.split_once('=')).map(|(k, v)| (k.to_string(), percent_decode(v))).collect();
    if params.get("response_type").map(String::as_str) != Some("code")
        || params.get("code_challenge_method").map(String::as_str) != Some("S256")
        || params.get("client_id").map(String::as_str) != Some("dcr-client-1")
        || !params.get("resource").is_some_and(|r| r.ends_with("/mcp"))
    {
        return (StatusCode::BAD_REQUEST, "bad authorize params").into_response();
    }
    *st.challenge.lock().unwrap() = params.get("code_challenge").cloned();
    let redirect = params.get("redirect_uri").cloned().unwrap_or_default();
    let state = params.get("state").cloned().unwrap_or_default();
    Response::builder()
        .status(StatusCode::FOUND)
        .header(header::LOCATION, format!("{redirect}?code=code-123&state={state}"))
        .body(Body::empty())
        .unwrap()
}

fn percent_decode(s: &str) -> String {
    let mut out = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or(""), 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

async fn token(State(st): State<Arc<Mock>>, body: String) -> Response {
    let params: std::collections::HashMap<String, String> =
        body.split('&').filter_map(|p| p.split_once('=')).map(|(k, v)| (k.to_string(), percent_decode(v))).collect();
    match params.get("grant_type").map(String::as_str) {
        Some("authorization_code") => {
            // S256 recomputation is unit-tested in core; here require a stored
            // challenge and a non-empty verifier so the PKCE exchange is exercised.
            if st.challenge.lock().unwrap().as_deref().unwrap_or("").is_empty()
                || params.get("code_verifier").map(String::as_str) == Some("")
            {
                return (StatusCode::BAD_REQUEST, "missing verifier or challenge").into_response();
            }
            json_resp(json!({ "access_token": "tok-initial", "refresh_token": "rt-1", "expires_in": 3600 }))
        }
        Some("refresh_token") => {
            if params.get("refresh_token").map(String::as_str) != Some("rt-1") {
                return (StatusCode::BAD_REQUEST, "bad refresh token").into_response();
            }
            st.refreshes.fetch_add(1, Ordering::AcqRel);
            json_resp(json!({ "access_token": "tok-refreshed", "refresh_token": "rt-2", "expires_in": 3600 }))
        }
        _ => (StatusCode::BAD_REQUEST, "bad grant").into_response(),
    }
}

async fn mcp_post(State(st): State<Arc<Mock>>, headers: HeaderMap, body: String) -> Response {
    let auth = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or("");
    if auth != "Bearer tok-refreshed" {
        // In test 1 the token endpoint is what matters; /mcp is only exercised
        // by the refresh test, which accepts only tok-refreshed.
        st.unauthorized.fetch_add(1, Ordering::AcqRel);
        let b = base(&headers);
        return Response::builder()
            .status(StatusCode::UNAUTHORIZED)
            .header(
                header::WWW_AUTHENTICATE,
                format!(r#"Bearer resource_metadata="{b}/.well-known/oauth-protected-resource/mcp""#),
            )
            .body(Body::from("unauthorized"))
            .unwrap();
    }
    let msg: Value = serde_json::from_str(&body).unwrap_or_default();
    let method = msg["method"].as_str().unwrap_or("");
    let id = msg.get("id").cloned();
    if method == "initialize" {
        *st.session.lock().unwrap() = "sid-1".to_string();
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/json")
            .header("mcp-session-id", "sid-1")
            .body(Body::from(
                json!({ "jsonrpc": "2.0", "id": id, "result": { "protocolVersion": "2025-11-25", "capabilities": { "tools": {} }, "serverInfo": { "name": "mock-oauth", "version": "1" } } }).to_string(),
            ))
            .unwrap();
    }
    if headers.get("mcp-session-id").and_then(|v| v.to_str().ok()) != Some("sid-1") {
        return (StatusCode::NOT_FOUND, "session").into_response();
    }
    if id.is_none() {
        return StatusCode::ACCEPTED.into_response();
    }
    match method {
        "tools/list" => json_resp(
            json!({ "jsonrpc": "2.0", "id": id, "result": { "tools": [{ "name": "whoami", "description": "Who am I", "inputSchema": { "type": "object", "properties": {} } }] } }),
        ),
        "tools/call" => {
            st.tool_calls.fetch_add(1, Ordering::AcqRel);
            json_resp(
                json!({ "jsonrpc": "2.0", "id": id, "result": { "content": [{ "type": "text", "text": "authed-ok" }] } }),
            )
        }
        _ => (StatusCode::BAD_REQUEST, "unknown method").into_response(),
    }
}

struct Server {
    url: String,
    state: Arc<Mock>,
    _rt: tokio::runtime::Runtime,
}

fn spawn() -> Server {
    let state = Mock::new();
    let app_state = state.clone();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let url = rt.block_on(async move {
        let app = Router::new()
            .route("/.well-known/oauth-protected-resource", get(protected_resource))
            .route("/.well-known/oauth-protected-resource/mcp", get(protected_resource))
            .route("/.well-known/oauth-authorization-server", get(auth_server))
            .route("/register", post(register))
            .route("/authorize", get(authorize))
            .route("/token", post(token))
            .route("/mcp", post(mcp_post).get(|| async { StatusCode::METHOD_NOT_ALLOWED }))
            .with_state(app_state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        format!("http://{addr}/mcp")
    });
    Server { url, state, _rt: rt }
}

fn oauth_server(url: &str) -> construct_core::config::McpServer {
    construct_core::config::McpServer {
        url: url.to_string(),
        oauth: Some(construct_core::config::McpOAuth::default()),
        ..Default::default()
    }
}

#[test]
fn oauth_pkce_discovery_dcr_and_token_exchange() {
    let srv = spawn();
    let url = srv.url.clone();
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let client =
            construct_core::http::build(construct_core::http::loopback().connect_timeout(Duration::from_secs(20)))
                .unwrap();
        let tokens = construct_core::mcp::oauth::authorize_with_handler(
            &client,
            "remote",
            &oauth_server(&url),
            Duration::from_secs(30),
            |auth_url| {
                let client = client.clone();
                async move {
                    // Fetch in the background: the redirect lands on the
                    // loopback listener, which starts waiting only after
                    // this handler returns.
                    tokio::spawn(async move {
                        let _ = client.get(&auth_url).send().await;
                    });
                    Ok(())
                }
            },
        )
        .await
        .unwrap();
        assert_eq!(tokens.access_token, "tok-initial");
        assert_eq!(tokens.refresh_token.as_deref(), Some("rt-1"));
        assert_eq!(tokens.client_id.as_deref(), Some("dcr-client-1"));
        assert!(tokens.token_endpoint.is_some());
        assert!(tokens.expires_at.is_some());
    });
}

#[test]
fn oauth_http_mcp_refreshes_expired_token_on_401_and_runs_tool() {
    let srv = spawn();
    let env = Env::new(
        "mcp-oauth-refresh",
        json!({ "steps": [
            { "call": "enable_tools", "args": { "groups": ["mcp:remote"] } },
            { "call": "mcp__remote__whoami", "args": {} },
            { "text": "whoami done" }
        ] }),
    );
    env.config(&format!("[mcp.remote]\nurl = \"{}\"\n[mcp.remote.oauth]\n", srv.url));
    let stored = json!({
        "access_token": "tok-stale",
        "refresh_token": "rt-1",
        "token_endpoint": format!("{}/token", srv.url.trim_end_matches("/mcp")),
        "client_id": "dcr-client-1"
    })
    .to_string();
    let out = env.run_with(&[("MCP_OAUTH_REMOTE", &stored)], &["run", "--no-learn", "call whoami"]);
    assert!(out.status.success(), "{}", text(&out));
    let reqs = env.requests();
    assert!(reqs.iter().any(|r| last_tool_result(r) == "authed-ok"), "{reqs:#?}");
    assert_eq!(srv.state.unauthorized.load(Ordering::Acquire), 1);
    assert_eq!(srv.state.refreshes.load(Ordering::Acquire), 1);
    assert_eq!(srv.state.tool_calls.load(Ordering::Acquire), 1);
    let stdout = text(&out);
    for secret in ["tok-stale", "tok-refreshed", "rt-1"] {
        assert!(!stdout.contains(secret), "stdout leaked {secret}");
        for row in env.journal() {
            assert!(!row.payload.to_string().contains(secret), "journal leaked {secret}");
        }
    }
}

#[test]
fn mcp_status_and_auth_cli_errors() {
    let env = Env::new("mcp-oauth-status", json!({ "steps": [] }));
    env.config(
        "[mcp.remote]\nurl = \"http://127.0.0.1:9/mcp\"\n[mcp.remote.oauth]\n\
         [mcp.missing]\nurl = \"http://127.0.0.1:9/mcp\"\n[mcp.missing.oauth]\n",
    );
    let stored =
        json!({ "access_token": "tok-secret-status", "refresh_token": "rt-secret-status", "expires_in": 3600 })
            .to_string();
    let out = env.run_with(&[("MCP_OAUTH_REMOTE", &stored)], &["mcp", "status"]);
    assert!(out.status.success(), "{}", text(&out));
    let stdout = text(&out);
    assert!(stdout.contains("remote") && stdout.contains("present"), "{stdout}");
    assert!(stdout.contains("missing") && stdout.contains("missing"), "{stdout}");
    assert!(!stdout.contains("tok-secret-status") && !stdout.contains("rt-secret-status"), "{stdout}");
    let bad = env.run(&["mcp", "auth", "nonexistent"]);
    assert!(!bad.status.success());
    assert!(text(&bad).contains("nonexistent"), "{}", text(&bad));
}
