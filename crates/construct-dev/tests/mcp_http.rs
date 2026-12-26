//! Remote MCP end to end (#520): Streamable HTTP (`2025-11-25`, JSON and SSE
//! responses, `Mcp-Session-Id`, `MCP-Protocol-Version`, `headers`,
//! `bearer_secret`, vision image pass-through, `DELETE` on shutdown), expired
//! `404` session re-initialization, legacy HTTP+SSE fallback (`2024-11-05`),
//! and turn-boundary `notifications/tools/list_changed` refresh.

use crate::common::*;
use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use construct_dev::drive;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

/// Minimal valid 1x1 red PNG, base64-encoded.
const TINY_PNG_B64: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";

struct MockHttp {
    expected_auth: Option<String>,
    expected_header: Option<(String, String)>,
    session: Mutex<String>,
    init_count: AtomicUsize,
    expire_next_call: AtomicBool,
    delete_seen: AtomicBool,
    saw_protocol_2025: AtomicBool,
    v2_tools: AtomicBool,
    extras: AtomicBool,
    saw_roots_cap: AtomicBool,
    seen_roots: Mutex<Vec<String>>,
    sse_events: broadcast::Sender<String>,
}

impl MockHttp {
    fn new(expected_auth: Option<&str>, expected_header: Option<(&str, &str)>) -> Arc<Self> {
        let (tx, _) = broadcast::channel(32);
        Arc::new(Self {
            expected_auth: expected_auth.map(String::from),
            expected_header: expected_header.map(|(k, v)| (k.to_string(), v.to_string())),
            session: Mutex::new(String::new()),
            init_count: AtomicUsize::new(0),
            expire_next_call: AtomicBool::new(false),
            delete_seen: AtomicBool::new(false),
            saw_protocol_2025: AtomicBool::new(false),
            v2_tools: AtomicBool::new(false),
            extras: AtomicBool::new(false),
            saw_roots_cap: AtomicBool::new(false),
            seen_roots: Mutex::new(Vec::new()),
            sse_events: tx,
        })
    }

    fn tools(&self) -> Value {
        let mut list = vec![
            json!({
                "name": "add",
                "description": "Add two integers over JSON",
                "inputSchema": {
                    "type": "object",
                    "properties": { "a": { "type": "integer" }, "b": { "type": "integer" } },
                    "required": ["a", "b"]
                }
            }),
            json!({
                "name": "stream_echo",
                "description": "Echo text over SSE with progress",
                "inputSchema": {
                    "type": "object",
                    "properties": { "text": { "type": "string" } },
                    "required": ["text"]
                }
            }),
            json!({
                "name": "snapshot",
                "description": "Return a PNG image",
                "inputSchema": { "type": "object", "properties": {} }
            }),
            json!({
                "name": "trigger_list_changed",
                "description": "Add v2_tool and emit notifications/tools/list_changed",
                "inputSchema": { "type": "object", "properties": {} }
            }),
        ];
        if self.v2_tools.load(Ordering::Acquire) {
            list.push(json!({
                "name": "v2_tool",
                "description": "Added after list_changed",
                "inputSchema": { "type": "object", "properties": {} }
            }));
        }
        json!({ "tools": list })
    }
}

fn check_headers(st: &MockHttp, headers: &HeaderMap) -> Option<Response> {
    if let Some(ref want) = st.expected_auth {
        let got = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or("");
        if got != want {
            return Some((StatusCode::UNAUTHORIZED, format!("bad auth: {got:?}")).into_response());
        }
    }
    if let Some((ref k, ref want)) = st.expected_header {
        let got = headers.get(k.as_str()).and_then(|v| v.to_str().ok()).unwrap_or("");
        if got != want {
            return Some((StatusCode::BAD_REQUEST, format!("missing header {k}")).into_response());
        }
    }
    None
}

async fn streamable_post(State(st): State<Arc<MockHttp>>, headers: HeaderMap, body: String) -> Response {
    if let Some(resp) = check_headers(&st, &headers) {
        return resp;
    }
    let accept = headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()).unwrap_or("");
    if !accept.contains("application/json") || !accept.contains("text/event-stream") {
        return (StatusCode::NOT_ACCEPTABLE, "must accept json and event-stream").into_response();
    }
    let msg: Value = match serde_json::from_str(&body) {
        Ok(v) => v,
        Err(e) => return (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    };
    let method = msg["method"].as_str().unwrap_or("");
    let id = msg.get("id").cloned();

    if method.is_empty() {
        if let Some(roots) = msg["result"]["roots"].as_array() {
            for r in roots {
                if let Some(uri) = r["uri"].as_str() {
                    st.seen_roots.lock().unwrap().push(uri.to_string());
                }
            }
        }
        return StatusCode::ACCEPTED.into_response();
    }

    if method == "initialize" {
        if st.extras.load(Ordering::Acquire) && msg["params"]["capabilities"].get("roots").is_some() {
            st.saw_roots_cap.store(true, Ordering::Release);
        }
        let n = st.init_count.fetch_add(1, Ordering::AcqRel) + 1;
        let sid = format!("sid-{n}");
        *st.session.lock().unwrap() = sid.clone();
        let mut caps = json!({ "tools": { "listChanged": true } });
        if st.extras.load(Ordering::Acquire) {
            caps["resources"] = json!({});
            caps["prompts"] = json!({});
        }
        let reply = json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": "2025-11-25",
                "capabilities": caps,
                "serverInfo": { "name": "mock-http", "version": "1" }
            }
        });
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/json")
            .header("mcp-session-id", sid)
            .body(Body::from(reply.to_string()))
            .unwrap();
    }

    let current_sid = st.session.lock().unwrap().clone();
    let got_sid = headers.get("mcp-session-id").and_then(|v| v.to_str().ok()).unwrap_or("");
    if got_sid != current_sid {
        return (StatusCode::NOT_FOUND, "session not found").into_response();
    }
    if headers.get("mcp-protocol-version").and_then(|v| v.to_str().ok()) == Some("2025-11-25") {
        st.saw_protocol_2025.store(true, Ordering::Release);
    }

    if id.is_none() {
        return StatusCode::ACCEPTED.into_response();
    }

    if method == "tools/call" && st.expire_next_call.swap(false, Ordering::AcqRel) {
        return (StatusCode::NOT_FOUND, "session expired").into_response();
    }

    match method {
        "tools/list" => {
            let reply = json!({ "jsonrpc": "2.0", "id": id, "result": st.tools() });
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(reply.to_string()))
                .unwrap()
        }
        "tools/call" => {
            let name = msg["params"]["name"].as_str().unwrap_or("");
            let a = &msg["params"]["arguments"];
            match name {
                "add" => {
                    let sum = a["a"].as_i64().unwrap_or(0) + a["b"].as_i64().unwrap_or(0);
                    let reply = json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "content": [{ "type": "text", "text": sum.to_string() }] }
                    });
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(reply.to_string()))
                        .unwrap()
                }
                "stream_echo" => {
                    let token = msg["params"]["_meta"]["progressToken"].clone();
                    let text = a["text"].as_str().unwrap_or("");
                    let prog = json!({
                        "jsonrpc": "2.0",
                        "method": "notifications/progress",
                        "params": { "progressToken": token, "progress": 1 }
                    });
                    let reply = json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "content": [{ "type": "text", "text": format!("sse:{text}") }] }
                    });
                    let sse = format!("event: message\ndata: {prog}\n\nevent: message\ndata: {reply}\n\n");
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
                        .body(Body::from(sse))
                        .unwrap()
                }
                "snapshot" => {
                    let reply = json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [
                                { "type": "text", "text": "captured screen" },
                                { "type": "image", "data": TINY_PNG_B64, "mimeType": "image/png" }
                            ]
                        }
                    });
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(reply.to_string()))
                        .unwrap()
                }
                "trigger_list_changed" => {
                    st.v2_tools.store(true, Ordering::Release);
                    let notif = json!({ "jsonrpc": "2.0", "method": "notifications/tools/list_changed" });
                    let _ = st.sse_events.send(format!("event: message\ndata: {notif}\n\n"));
                    let reply = json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "content": [{ "type": "text", "text": "changed" }] }
                    });
                    let sse = format!("event: message\ndata: {notif}\n\nevent: message\ndata: {reply}\n\n");
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(header::CONTENT_TYPE, "text/event-stream")
                        .body(Body::from(sse))
                        .unwrap()
                }
                "v2_tool" => {
                    let reply = json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "content": [{ "type": "text", "text": "v2 ok" }] }
                    });
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(reply.to_string()))
                        .unwrap()
                }
                _ => (StatusCode::BAD_REQUEST, "unknown tool").into_response(),
            }
        }
        "resources/list" => {
            let reply = json!({ "jsonrpc": "2.0", "id": id, "result": { "resources": [
                { "uri": "file:///docs/guide.md", "name": "guide", "description": "The guide", "mimeType": "text/markdown" },
                { "uri": "file:///docs/diagram.png", "name": "diagram", "description": "A diagram", "mimeType": "image/png" }
            ] } });
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(reply.to_string()))
                .unwrap()
        }
        "resources/read" => {
            let uri = msg["params"]["uri"].as_str().unwrap_or("");
            let contents = match uri {
                "file:///docs/guide.md" => json!([{ "uri": uri, "mimeType": "text/markdown", "text": "guide body" }]),
                "file:///docs/diagram.png" => json!([{ "uri": uri, "mimeType": "image/png", "blob": TINY_PNG_B64 }]),
                _ => json!([]),
            };
            let reply = json!({ "jsonrpc": "2.0", "id": id, "result": { "contents": contents } });
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(reply.to_string()))
                .unwrap()
        }
        "prompts/list" => {
            let reply = json!({ "jsonrpc": "2.0", "id": id, "result": { "prompts": [
                { "name": "review", "description": "Review a topic", "arguments": [{ "name": "topic", "description": "What to review" }] }
            ] } });
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(reply.to_string()))
                .unwrap()
        }
        "prompts/get" => {
            let topic = msg["params"]["arguments"]["topic"].as_str().unwrap_or("");
            let reply = json!({ "jsonrpc": "2.0", "id": id, "result": { "messages": [
                { "role": "user", "content": { "type": "text", "text": format!("Review carefully: {topic}") } }
            ] } });
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(reply.to_string()))
                .unwrap()
        }
        _ => (StatusCode::BAD_REQUEST, "unknown method").into_response(),
    }
}

async fn streamable_get(State(st): State<Arc<MockHttp>>, headers: HeaderMap) -> Response {
    if let Some(resp) = check_headers(&st, &headers) {
        return resp;
    }
    let mut rx = st.sse_events.subscribe();
    let extras = st.extras.load(Ordering::Acquire);
    let stream = async_stream(async move {
        let mut chunks = vec![": connected\n\n".to_string()];
        if extras {
            chunks.push(
                "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":9999,\"method\":\"roots/list\"}\n\n".to_string(),
            );
            return chunks;
        }
        if let Ok(ev) = rx.recv().await {
            chunks.push(ev);
        }
        chunks
    });
    Response::builder().status(StatusCode::OK).header(header::CONTENT_TYPE, "text/event-stream").body(stream).unwrap()
}

async fn streamable_delete(State(st): State<Arc<MockHttp>>, headers: HeaderMap) -> Response {
    if headers.get("mcp-session-id").is_some() {
        st.delete_seen.store(true, Ordering::Release);
    }
    StatusCode::OK.into_response()
}

fn async_stream<F>(fut: F) -> Body
where
    F: std::future::Future<Output = Vec<String>> + Send + 'static,
{
    let s = futures::stream::once(fut)
        .flat_map(|items| futures::stream::iter(items.into_iter().map(Ok::<String, std::io::Error>)));
    Body::from_stream(s)
}

use futures::StreamExt;

struct HttpServer {
    url: String,
    _rt: tokio::runtime::Runtime,
}

fn spawn_streamable(state: Arc<MockHttp>) -> HttpServer {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let url = rt.block_on(async move {
        let app = Router::new()
            .route("/mcp", post(streamable_post).get(streamable_get).delete(streamable_delete))
            .with_state(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        format!("http://{addr}/mcp")
    });
    HttpServer { url, _rt: rt }
}

fn spawn_legacy_sse() -> HttpServer {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let url = rt.block_on(async move {
        let (tx, _) = broadcast::channel::<String>(32);
        let tx = Arc::new(tx);
        let get_tx = tx.clone();
        let post_tx = tx.clone();
        let app = Router::new()
            .route(
                "/sse",
                get(move || {
                    let rx = get_tx.subscribe();
                    async move {
                        let initial = futures::stream::once(async {
                            Ok::<String, std::io::Error>("event: endpoint\ndata: /messages?sid=legacy-1\n\n".into())
                        });
                        let live = futures::stream::unfold(rx, |mut rx| async move {
                            rx.recv().await.ok().map(|msg| (Ok::<String, std::io::Error>(msg), rx))
                        });
                        Response::builder()
                            .status(StatusCode::OK)
                            .header(header::CONTENT_TYPE, "text/event-stream")
                            .body(Body::from_stream(initial.chain(live)))
                            .unwrap()
                    }
                })
                .post(|| async { StatusCode::METHOD_NOT_ALLOWED }),
            )
            .route(
                "/messages",
                post(move |body: String| {
                    let tx = post_tx.clone();
                    async move {
                        let msg: Value = serde_json::from_str(&body).unwrap_or_default();
                        let method = msg["method"].as_str().unwrap_or("");
                        let Some(id) = msg.get("id").cloned() else {
                            return StatusCode::ACCEPTED;
                        };
                        let result = match method {
                            "initialize" => json!({
                                "protocolVersion": "2024-11-05",
                                "capabilities": { "tools": {} },
                                "serverInfo": { "name": "legacy-sse", "version": "1" }
                            }),
                            "tools/list" => json!({
                                "tools": [{
                                    "name": "ping_legacy",
                                    "description": "Legacy SSE tool",
                                    "inputSchema": { "type": "object", "properties": {} }
                                }]
                            }),
                            "tools/call" => json!({ "content": [{ "type": "text", "text": "legacy ok" }] }),
                            _ => json!({}),
                        };
                        let reply = json!({ "jsonrpc": "2.0", "id": id, "result": result });
                        let _ = tx.send(format!("event: message\ndata: {reply}\n\n"));
                        StatusCode::ACCEPTED
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        format!("http://{addr}/sse")
    });
    HttpServer { url, _rt: rt }
}

#[test]
fn streamable_http_speaks_2025_headers_bearer_sse_and_vision_images() {
    let state = MockHttp::new(Some("Bearer secret-tok-42"), Some(("x-custom", "hello")));
    let srv = spawn_streamable(state.clone());
    let env = Env::new(
        "mcp-http-streamable",
        json!({ "steps": [
            { "call": "enable_tools", "args": { "groups": ["mcp:remote"] } },
            { "call": "mcp__remote__add", "args": { "a": 7, "b": 8 } },
            { "call": "mcp__remote__stream_echo", "args": { "text": "ping" } },
            { "call": "mcp__remote__snapshot", "args": {} },
            { "text": "all remote calls ok" }
        ] }),
    );
    env.config(&format!(
        "model = \"vision-model\"\n\
         [models.\"vision-model\"]\ntags = [\"vision\"]\n\
         [mcp.remote]\n\
         url = \"{}\"\n\
         headers = {{ \"X-Custom\" = \"hello\" }}\n\
         bearer_secret = \"REMOTE_MCP_TOKEN\"\n\
         description = \"remote streamable server\"\n",
        srv.url
    ));
    let out = env.run_with(&[("REMOTE_MCP_TOKEN", "secret-tok-42")], &["run", "--no-learn", "use remote mcp"]);
    assert!(out.status.success(), "{}", text(&out));

    let reqs = env.requests();
    assert_eq!(reqs.len(), 5, "{reqs:#?}");
    assert_eq!(last_tool_result(&reqs[2]), "15");
    assert_eq!(last_tool_result(&reqs[3]), "sse:ping");
    let snap_result = last_tool_result(&reqs[4]);
    assert!(snap_result.contains("captured screen") && snap_result.contains("1 image attached"), "{snap_result}");
    // Vision model receives the decoded PNG as an image_url attachment.
    let serialized = reqs[4].to_string();
    assert!(serialized.contains("data:image/png;base64,"), "vision attachment missing: {serialized}");
    // The bearer secret never leaked into any request or journal row.
    assert!(!serialized.contains("secret-tok-42"));
    assert!(!format!("{:?}", env.journal()).contains("secret-tok-42"));
    assert!(state.saw_protocol_2025.load(Ordering::Acquire), "MCP-Protocol-Version: 2025-11-25 header not sent");
    assert!(state.delete_seen.load(Ordering::Acquire), "DELETE session teardown not sent on shutdown");
}

#[test]
fn expired_http_session_404_reinitializes_transparently() {
    let state = MockHttp::new(None, None);
    let srv = spawn_streamable(state.clone());
    let env = Env::new(
        "mcp-http-404-reinit",
        json!({ "steps": [
            { "call": "enable_tools", "args": { "groups": ["mcp:remote"] } },
            { "call": "mcp__remote__add", "args": { "a": 1, "b": 2 } },
            { "call": "mcp__remote__add", "args": { "a": 10, "b": 20 } },
            { "text": "recovered" }
        ] }),
    );
    state.expire_next_call.store(true, Ordering::Release);
    env.config(&format!("[mcp.remote]\nurl = \"{}\"\n", srv.url));
    let out = env.run(&["run", "--no-learn", "add twice"]);
    assert!(out.status.success(), "{}", text(&out));

    let reqs = env.requests();
    assert_eq!(reqs.len(), 4);
    assert_eq!(last_tool_result(&reqs[2]), "3");
    assert_eq!(last_tool_result(&reqs[3]), "30");
    assert_eq!(state.init_count.load(Ordering::Acquire), 2, "must re-initialize once after 404");
}

#[test]
fn legacy_http_sse_fallback_connects_and_calls_tools() {
    let srv = spawn_legacy_sse();
    let env = Env::new(
        "mcp-http-legacy-sse",
        json!({ "steps": [
            { "call": "enable_tools", "args": { "groups": ["mcp:legacy"] } },
            { "call": "mcp__legacy__ping_legacy", "args": {} },
            { "text": "legacy worked" }
        ] }),
    );
    env.config(&format!("[mcp.legacy]\nurl = \"{}\"\n", srv.url));
    let out = env.run(&["run", "--no-learn", "ping legacy"]);
    assert!(out.status.success(), "{}", text(&out));

    let reqs = env.requests();
    assert_eq!(reqs.len(), 3);
    assert_eq!(last_tool_result(&reqs[2]), "legacy ok");
}

#[test]
fn tools_list_changed_refreshes_at_turn_boundary_not_mid_turn() {
    let state = MockHttp::new(None, None);
    let srv = spawn_streamable(state.clone());
    let env = Env::new(
        "mcp-list-changed",
        json!({ "steps": [
            { "call": "enable_tools", "args": { "groups": ["mcp:live"] } },
            { "call": "mcp__live__trigger_list_changed", "args": {} },
            { "text": "turn one done" },
            { "call": "mcp__live__v2_tool", "args": {} },
            { "text": "turn two done" }
        ] }),
    );
    env.config(&format!("[learn]\nenabled = false\n[tools]\ninitial = [\"web\", \"memory\", \"history\", \"jobs\"]\n[mcp.live]\nurl = \"{}\"\n", srv.url));
    let mut d = drive::Driver::spawn(
        &[construct().display().to_string()],
        &env.env(),
        Some(env.work.to_str().unwrap()),
        110,
        34,
    )
    .unwrap();
    let play = |d: &mut drive::Driver, s: &str| {
        let mut log = Vec::new();
        if let Err(e) = drive::run_script(d, s, &mut log) {
            panic!("{e:#}\n{}", String::from_utf8_lossy(&log));
        }
    };
    play(
        &mut d,
        &format!(
            "wait \"ask construct\" {}\ntype turn one\nkey enter\nwait \"turn one done\" {}\n\
             type turn two\nkey enter\nwait \"turn two done\" {}\n",
            budget(3000),
            budget(8000),
            budget(8000)
        ),
    );
    let _ = d.send(b"/quit\r");
    d.kill();

    let reqs = env.requests();
    assert_eq!(reqs.len(), 5, "{reqs:#?}");
    // Mid-turn (req[2], right after trigger_list_changed): tool list must NOT mutate mid-turn.
    assert!(
        !tool_names(&reqs[2]).contains(&"mcp__live__v2_tool".to_string()),
        "tools must not mutate mid-turn (prompt-cache discipline): {:?}",
        tool_names(&reqs[2])
    );
    // Next turn boundary (req[3]): refreshed catalog now exposes v2_tool.
    assert!(
        tool_names(&reqs[3]).contains(&"mcp__live__v2_tool".to_string()),
        "tools must refresh at next turn boundary: {:?}",
        tool_names(&reqs[3])
    );
    assert_eq!(last_tool_result(&reqs[4]), "v2 ok");
}

#[test]
fn http_mcp_roots_resources_and_slash_prompt() {
    let state = MockHttp::new(None, None);
    state.extras.store(true, Ordering::Release);
    let srv = spawn_streamable(state.clone());
    let env = Env::new(
        "mcp-http-roots-resources-prompt",
        json!({ "steps": [
            { "call": "enable_tools", "args": { "groups": ["mcp:live"] } },
            { "call": "mcp__live__list_resources", "args": {} },
            { "call": "mcp__live__read_resource", "args": { "uri": "file:///docs/guide.md" } },
            { "call": "mcp__live__read_resource", "args": { "uri": "file:///docs/diagram.png" } },
            { "text": "prompt and resources ok" }
        ] }),
    );
    env.config(&format!(
        "model = \"vision-model\"\n\
         [models.\"vision-model\"]\ntags = [\"vision\"]\n\
         [mcp.live]\nurl = \"{}\"\n",
        srv.url
    ));
    let mut d = drive::Driver::spawn(
        &[construct().display().to_string()],
        &env.env(),
        Some(env.work.to_str().unwrap()),
        110,
        34,
    )
    .unwrap();
    let play = |d: &mut drive::Driver, s: &str| {
        let mut log = Vec::new();
        if let Err(e) = drive::run_script(d, s, &mut log) {
            panic!("{e:#}\n{}", String::from_utf8_lossy(&log));
        }
    };
    play(
        &mut d,
        &format!(
            "wait \"ask construct\" {}\ntype /mcp:live:review auth\nkey enter\nwait \"prompt and resources ok\" {}\n",
            budget(3000),
            budget(8000)
        ),
    );
    let _ = d.send(b"/quit\r");
    d.kill();

    assert!(state.saw_roots_cap.load(Ordering::Acquire), "client did not advertise roots capability");
    let reqs = env.requests();
    assert!(reqs[0].to_string().contains("Review carefully: auth"), "prompt body not sent: {:?}", reqs[0]);
    assert!(reqs.iter().any(|r| last_tool_result(r).contains("guide body")), "guide body not returned: {reqs:#?}");
    let serialized = reqs.iter().map(|r| r.to_string()).collect::<Vec<_>>().join("\n");
    assert!(serialized.contains("data:image/png;base64,"), "resource image attachment missing");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let roots = state.seen_roots.lock().unwrap().clone();
        if roots.iter().any(|u| u.starts_with("file://") && u.contains("mcp-http-roots-resources-prompt")) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "server never saw a roots/list reply: {roots:?}");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}
