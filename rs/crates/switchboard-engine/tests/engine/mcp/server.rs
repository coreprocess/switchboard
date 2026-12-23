//! A small MCP server with a sign-in, links to files, and the failures of real ones.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Form, Json, Router,
    body::{Body, Bytes},
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post, put},
};
use serde_json::{Value, json};

/// Nobody may have to wait for the end of a server's session.
pub const SLOW_GOODBYE: Duration = Duration::from_secs(8);

#[derive(Default)]
pub struct Server {
    pub address: String,
    /// The token the server takes; none means it is open.
    pub token: Option<String>,
    pub sessions: usize,
    /// Sessions up to this one are not known any more.
    forgotten: usize,
    pub refreshes: usize,
    pub challenge: Option<String>,
    /// What its metadata names in place of its own address.
    pub resource: Option<String>,
    pub issuer: Option<String>,
    /// How long it takes to open a session.
    pub slowness: Duration,
    /// How many sessions were asked for.
    pub asked: usize,
    /// It opens sessions, but cannot list its tools.
    pub is_broken: bool,
    /// The sessions it was told to end.
    pub ended: Vec<String>,
    /// The calls it never answers, and those it was told to give up.
    pub hanging: Vec<Value>,
    pub cancelled: Vec<Value>,
    /// The files that were sent to it, by name.
    pub uploads: Vec<(String, Vec<u8>)>,
}

pub type Shared = Arc<Mutex<Server>>;

pub async fn serve(token: Option<&str>) -> Shared {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port");
    let address = format!("http://{}", listener.local_addr().expect("an address"));
    let server = Shared::new(Mutex::new(Server {
        address,
        token: token.map(str::to_owned),
        // long enough for parallel calls to come while a session is opened
        slowness: Duration::from_millis(100),
        ..Server::default()
    }));
    let router = Router::new()
        .route("/mcp", post(mcp).get(refuse).delete(end_session))
        .route("/.well-known/oauth-protected-resource/mcp", get(resource))
        .route("/.well-known/oauth-authorization-server", get(metadata))
        .route("/register", post(register))
        .route("/token", post(token_endpoint))
        .route("/r/{name}", get(file))
        .route("/u/{name}", put(take_file))
        .with_state(server.clone());
    tokio::spawn(async move { axum::serve(listener, router).await });
    server
}

async fn end_session(State(server): State<Shared>, headers: HeaderMap) -> StatusCode {
    let session = headers["mcp-session-id"].to_str().expect("text").to_owned();
    server.lock().expect("no panic").ended.push(session);
    tokio::time::sleep(SLOW_GOODBYE).await;
    StatusCode::NO_CONTENT
}

async fn refuse() -> Response {
    StatusCode::UNAUTHORIZED.into_response()
}

async fn resource(State(server): State<Shared>) -> Json<Value> {
    let server = server.lock().expect("no panic");
    let address = &server.address;
    let own = format!("{address}/mcp");
    let resource = server.resource.as_ref().unwrap_or(&own);
    Json(
        json!({"resource": resource, "authorization_servers": [address], "scopes_supported": ["use"]}),
    )
}

async fn metadata(State(server): State<Shared>) -> Json<Value> {
    let server = server.lock().expect("no panic");
    let address = &server.address;
    Json(json!({
        "issuer": server.issuer.as_ref().unwrap_or(address),
        "authorization_endpoint": format!("{address}/authorize"),
        "token_endpoint": format!("{address}/token"),
        "registration_endpoint": format!("{address}/register"),
        "token_endpoint_auth_methods_supported": ["none"],
        "authorization_response_iss_parameter_supported": true,
    }))
}

async fn register(Json(body): Json<Value>) -> Response {
    assert_eq!(body["token_endpoint_auth_method"], "none");
    (StatusCode::CREATED, Json(json!({"client_id": "client-1"}))).into_response()
}

async fn token_endpoint(
    State(server): State<Shared>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    use base64::{Engine as _, prelude::BASE64_URL_SAFE_NO_PAD};
    use sha2::{Digest, Sha256};
    let mut server = server.lock().expect("no panic");
    let granted = match form["grant_type"].as_str() {
        "authorization_code" => {
            let hash =
                BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(form["code_verifier"].as_bytes()));
            form["code"] == "the-code" && Some(hash) == server.challenge
        }
        "refresh_token" => {
            server.refreshes += 1;
            form["refresh_token"] == format!("refresh-{}", server.refreshes - 1)
                && server.refreshes < 3
        }
        _ => false,
    };
    if !granted {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "invalid_grant"})),
        )
            .into_response();
    }
    let number = server.refreshes;
    server.token = Some(format!("access-{number}"));
    Json(json!({
        "access_token": format!("access-{number}"),
        "refresh_token": format!("refresh-{number}"),
        "expires_in": 3600,
        "token_type": "Bearer",
    }))
    .into_response()
}

async fn mcp(
    State(server): State<Shared>,
    headers: HeaderMap,
    Json(message): Json<Value>,
) -> Response {
    if message["method"] == "initialize" {
        let slowness = {
            let mut server = server.lock().expect("no panic");
            server.asked += 1;
            server.slowness
        };
        tokio::time::sleep(slowness).await;
    }
    if message["params"]["arguments"]["text"] == "hang" {
        let id = message["id"].clone();
        server.lock().expect("no panic").hanging.push(id);
        return std::future::pending().await;
    }
    let mut server = server.lock().expect("no panic");
    if let Some(token) = &server.token {
        let given = headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok());
        if given != Some(&format!("Bearer {token}")) {
            return StatusCode::UNAUTHORIZED.into_response();
        }
    }
    let method = message["method"].as_str().unwrap_or_default();
    let session = headers
        .get("mcp-session-id")
        .and_then(|value| value.to_str().ok());
    let answer = |result: Value| json!({"jsonrpc": "2.0", "id": message["id"], "result": result});
    if method == "initialize" {
        server.sessions += 1;
        let id = format!("session-{}", server.sessions);
        let result =
            answer(json!({"protocolVersion": "2025-06-18", "capabilities": {}, "serverInfo": {}}));
        return ([("mcp-session-id", id)], Json(result)).into_response();
    }
    let number = session
        .and_then(|session| session.strip_prefix("session-"))
        .and_then(|number| number.parse::<usize>().ok());
    if number.is_none_or(|number| number <= server.forgotten) {
        return StatusCode::NOT_FOUND.into_response();
    }
    assert_eq!(headers["mcp-protocol-version"], "2025-06-18");
    match method {
        "notifications/initialized" => StatusCode::ACCEPTED.into_response(),
        "notifications/cancelled" => {
            let id = message["params"]["requestId"].clone();
            server.cancelled.push(id);
            StatusCode::ACCEPTED.into_response()
        }
        "tools/list" if server.is_broken => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        "tools/list" => {
            let schema = json!({"type": "object", "properties": {"text": {"type": "string"}}});
            let (name, cursor) = if message["params"]["cursor"].is_null() {
                ("echo", json!("2"))
            } else {
                ("forget", Value::Null)
            };
            let mut page =
                json!({"tools": [{"name": name, "description": "A tool", "inputSchema": schema}]});
            if !cursor.is_null() {
                page["nextCursor"] = cursor;
            }
            Json(answer(page)).into_response()
        }
        "tools/call" if message["params"]["name"] == "forget" => {
            // as after a restart of the server
            server.forgotten = server.sessions;
            Json(answer(
                json!({"content": [{"type": "text", "text": "forgotten"}]}),
            ))
            .into_response()
        }
        "tools/call" => {
            let text = message["params"]["arguments"]["text"].clone();
            let result = answer(json!({"content": [{"type": "text", "text": text}]}));
            let stream = format!(
                "event: message\ndata: {}\n\nevent: message\ndata: {result}\n\n",
                json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": {}})
            );
            ([(header::CONTENT_TYPE, "text/event-stream")], stream).into_response()
        }
        _ => StatusCode::BAD_REQUEST.into_response(),
    }
}

/// The server's files are behind links that need nothing else: a credential that comes along is a mistake.
fn carries_credential(headers: &HeaderMap) -> Option<Response> {
    headers
        .contains_key(header::AUTHORIZATION)
        .then(|| (StatusCode::BAD_REQUEST, "a credential came along").into_response())
}

async fn file(Path(name): Path<String>, headers: HeaderMap) -> Response {
    if let Some(refusal) = carries_credential(&headers) {
        return refusal;
    }
    let megabyte = || Bytes::from(vec![0_u8; 1024 * 1024]);
    match name.as_str() {
        "data.csv" => ([(header::CONTENT_TYPE, "text/csv")], "a,b\n1,2\n").into_response(),
        "large.bin" => vec![0_u8; 31 * 1024 * 1024].into_response(),
        // without a length, so that only reading it shows its size
        "endless.bin" => {
            let parts = (0..31).map(move |_| Ok::<_, std::io::Error>(megabyte()));
            Body::from_stream(futures::stream::iter(parts)).into_response()
        }
        "moved.csv" => Redirect::temporary("/r/data.csv").into_response(),
        "later.csv" => StatusCode::ACCEPTED.into_response(),
        _ => (StatusCode::NOT_FOUND, "no such file").into_response(),
    }
}

async fn take_file(
    State(server): State<Shared>,
    Path(name): Path<String>,
    headers: HeaderMap,
    content: Bytes,
) -> Response {
    if let Some(refusal) = carries_credential(&headers) {
        return refusal;
    }
    if name == "refused.csv" {
        return (StatusCode::FORBIDDEN, "not here").into_response();
    }
    let mut server = server.lock().expect("no panic");
    server.uploads.push((name, content.to_vec()));
    (StatusCode::CREATED, "stored").into_response()
}
