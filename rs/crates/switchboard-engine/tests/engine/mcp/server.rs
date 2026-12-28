//! A small MCP server with a sign-in and the failures of real ones.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Form, Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

/// Nobody may have to wait for the end of a server's session.
pub const SLOW_GOODBYE: Duration = Duration::from_secs(8);

/// What a server does when it is asked for its tools.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum Listing {
    #[default]
    Lists,
    /// It opens sessions, but answers this status here.
    Status(u16),
    /// It answers with an error of its own, in words it never repeats.
    Refuses,
    /// It answers with something that is no list, and never with the same.
    Unreadable,
}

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
    pub listing: Listing,
    /// How often it was asked for its tools.
    pub listed: usize,
    /// How many characters it adds to what it writes about a refusal.
    pub wordiness: usize,
    /// Its token endpoint is out of order.
    pub gives_no_tokens: bool,
    /// Ends the server: nothing listens at its address any more.
    pub stop: CancellationToken,
    /// The sessions it was told to end.
    pub ended: Vec<String>,
    /// The calls it never answers, and those it was told to give up.
    pub hanging: Vec<Value>,
    pub cancelled: Vec<Value>,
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
        .with_state(server.clone());
    let stop = server.lock().expect("no panic").stop.clone();
    let serving = axum::serve(listener, router).with_graceful_shutdown(stop.cancelled_owned());
    tokio::spawn(async move { serving.await });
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
    if server.gives_no_tokens {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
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
        // as real ones do, it describes every refusal in other words
        let more = "x".repeat(server.wordiness);
        let description = format!("The sign-in is over. Trace ID: {}{more}", server.refreshes);
        let refusal = json!({"error": "invalid_grant", "error_description": description});
        return (StatusCode::BAD_REQUEST, Json(refusal)).into_response();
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
        "tools/list" => {
            server.listed += 1;
            let trace = format!("trace {}", server.listed);
            match server.listing {
                Listing::Lists => {}
                Listing::Status(status) => {
                    let status = StatusCode::from_u16(status).expect("a status");
                    return status.into_response();
                }
                Listing::Refuses => {
                    let more = "x".repeat(server.wordiness);
                    let words = format!("It does not work ({trace}).{more}");
                    let error = json!({"code": -32603, "message": words});
                    let refusal = json!({"jsonrpc": "2.0", "id": message["id"], "error": error});
                    return Json(refusal).into_response();
                }
                Listing::Unreadable => {
                    return Json(answer(json!({"tools": trace}))).into_response();
                }
            }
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
