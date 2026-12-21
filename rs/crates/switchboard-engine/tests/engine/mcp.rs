//! MCP servers: tools, sessions, sign-in, failures and files, against a small server in the test. Needs the
//! development database, and for the files Docker and the image built from `sandbox/`.

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use crate::common::{Stage, calls, latest, says};
use axum::{
    Form, Json, Router,
    body::{Body, Bytes},
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post, put},
};
use serde_json::{Value, json};
use std::collections::HashMap;
use switchboard_core::{
    event::{EventBody, IncomingEvent, StopReason},
    service::SessionService,
    vault::{CredentialAuth, CredentialStatus},
};
use switchboard_engine::mcp::oauth::SignInResult;

/// Nobody may have to wait for the end of a server's session.
const SLOW_GOODBYE: Duration = Duration::from_secs(8);

#[derive(Default)]
struct Server {
    address: String,
    /// The token the server takes; none means it is open.
    token: Option<String>,
    sessions: usize,
    /// Sessions up to this one are not known any more.
    forgotten: usize,
    refreshes: usize,
    challenge: Option<String>,
    /// The files that were sent to it, by name.
    uploads: Vec<(String, Vec<u8>)>,
}

type Shared = Arc<Mutex<Server>>;

async fn serve(token: Option<&str>) -> Shared {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port");
    let address = format!("http://{}", listener.local_addr().expect("an address"));
    let server = Shared::new(Mutex::new(Server {
        address,
        token: token.map(str::to_owned),
        ..Server::default()
    }));
    let router = Router::new()
        .route(
            "/mcp",
            post(mcp).get(refuse).delete(async || {
                tokio::time::sleep(SLOW_GOODBYE).await;
                StatusCode::NO_CONTENT
            }),
        )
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

async fn refuse() -> Response {
    StatusCode::UNAUTHORIZED.into_response()
}

async fn resource(State(server): State<Shared>) -> Json<Value> {
    let address = server.lock().expect("no panic").address.clone();
    Json(
        json!({"resource": format!("{address}/mcp"), "authorization_servers": [address], "scopes_supported": ["use"]}),
    )
}

async fn metadata(State(server): State<Shared>) -> Json<Value> {
    let address = server.lock().expect("no panic").address.clone();
    Json(json!({
        "issuer": address,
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
        // long enough for parallel calls to come while a session is opened
        tokio::time::sleep(Duration::from_millis(100)).await;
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

fn agent(name: &str, address: &str) -> Value {
    json!({
        "name": name, "model": {"id": "big"},
        "mcp_servers": [{"name": "demo", "url": format!("{address}/mcp")}],
        "tools": [{"type": "mcp_toolset", "mcp_server_name": "demo"}],
    })
}

#[tokio::test]
async fn tools_of_a_server_are_called_also_after_it_forgot_the_session() {
    let server = serve(None).await;
    let address = server.lock().expect("no panic").address.clone();
    let stage = Stage::new(|request| match latest(request).as_str() {
        "Go" => calls(&[("demo__forget", json!({}))]),
        "forgotten" => calls(&[
            ("demo__echo", json!({"text": "one"})),
            ("demo__echo", json!({"text": "two"})),
        ]),
        text => says(text),
    })
    .await;
    stage.start();
    let deployment = stage.deploy(agent("a", &address), json!({})).await;
    let session = stage.begin(&deployment, "Go").await;
    assert_eq!(stage.idle(&session).await, StopReason::EndTurn);
    assert_eq!(stage.messages(&session).await, ["one\ntwo"]);
    let sessions = server.lock().expect("no panic").sessions;
    assert_eq!(sessions, 2, "the parallel calls share the new session");

    // the pod still says goodbye to the server when the next message comes
    let asked = Instant::now();
    stage.say(&session, "Next").await;
    stage.idle(&session).await;
    assert_eq!(stage.messages(&session).await, ["one\ntwo", "Next"]);
    assert!(asked.elapsed() < SLOW_GOODBYE, "{:?}", asked.elapsed());
    let used = stage.wait_for(&session, "agent.mcp_tool_use").await;
    let EventBody::AgentMcpToolUse {
        mcp_server_name,
        name,
        ..
    } = used.body
    else {
        panic!("the event of the call");
    };
    assert_eq!(
        (mcp_server_name.as_str(), name.as_str()),
        ("demo", "forget")
    );
}

#[tokio::test]
async fn a_server_that_is_down_is_named_and_the_agent_goes_on() {
    let stage = Stage::new(|request| says(&request.system)).await;
    stage.start();
    let deployment = stage
        .deploy(agent("a", "http://127.0.0.1:9"), json!({}))
        .await;
    let session = stage.begin(&deployment, "Go").await;
    assert_eq!(stage.idle(&session).await, StopReason::EndTurn);
    assert!(stage.types(&session).await.contains(&"session.error"));
    let messages = stage.messages(&session).await;
    assert!(
        messages[0].contains("- demo: the server cannot be reached"),
        "{messages:?}"
    );
}

#[tokio::test]
async fn a_person_signs_in_once_and_tokens_are_refreshed() {
    let server = serve(Some("nobody has this")).await;
    let address = server.lock().expect("no panic").address.clone();
    let stage = Stage::new(|request| match latest(request).as_str() {
        "Go" => calls(&[("demo__echo", json!({"text": "in"}))]),
        text => says(&format!("{text} {}", request.tools.len())),
    })
    .await;
    stage.start();
    let db = &stage.test_db.db;
    let space = stage.test_db.space().await;
    let allowed = format!("{address}/mcp");
    stage.test_db.allow_servers(&[&allowed]).await;
    let vault = db
        .create_vault(&space, "main", &Default::default())
        .await
        .expect("a vault");
    let auth = CredentialAuth::McpOauth {
        mcp_server_url: format!("{address}/mcp"),
    };
    let credential = db
        .create_credential(&vault.id, "Demo", &auth, None)
        .await
        .expect("a credential");
    let deployment = stage
        .deploy(agent("a", &address), json!({"vault_ids": [vault.id]}))
        .await;

    let callback = "https://switchboard.example.com/oauth/callback";
    let page = stage
        .engine
        .mcp()
        .start_sign_in(&credential.id, callback)
        .await
        .expect("a page");
    let query: HashMap<String, String> = page.query_pairs().into_owned().collect();
    assert_eq!(query["redirect_uri"], callback);
    assert_eq!(query["scope"], "use");
    assert_eq!(query["resource"], format!("{address}/mcp"));
    server.lock().expect("no panic").challenge = Some(query["code_challenge"].clone());
    let result = |iss: &str| SignInResult {
        state: query["state"].clone(),
        code: Some("the-code".into()),
        iss: Some(iss.to_owned()),
        error: None,
        error_description: None,
    };
    let signed_in = stage
        .engine
        .mcp()
        .finish_sign_in(result(&address))
        .await
        .expect("signed in");
    assert_eq!(signed_in.status, CredentialStatus::Active);
    assert!(
        stage
            .engine
            .mcp()
            .finish_sign_in(result(&address))
            .await
            .is_err(),
        "a state works once"
    );

    let session = stage.begin(&deployment, "Go").await;
    stage.idle(&session).await;
    assert_eq!(stage.messages(&session).await, ["in 2"]);

    // the server stops taking the token: it is refreshed, once for both sessions
    server.lock().expect("no panic").token = Some("access-1".into());
    let (one, two) = tokio::join!(
        stage.begin(&deployment, "Go"),
        stage.begin(&deployment, "Go")
    );
    for session in [&one, &two] {
        stage.idle(session).await;
        assert_eq!(stage.messages(session).await, ["in 2"]);
    }
    assert_eq!(server.lock().expect("no panic").refreshes, 1);

    // no refresh helps any more: an admin has to sign in again
    server.lock().expect("no panic").refreshes = 5;
    server.lock().expect("no panic").token = Some("gone".into());
    let session = stage.begin(&deployment, "Go").await;
    stage.idle(&session).await;
    let now = db
        .credential(&credential.id)
        .await
        .expect("read")
        .expect("there");
    assert_eq!(now.status, CredentialStatus::NeedsAttention);
    stage
        .engine
        .delete_session(&session.id)
        .await
        .expect("deleted");
}

#[tokio::test]
async fn switchboard_signs_in_as_itself_only_where_the_configuration_says_so() {
    const APP: &str = "00000000-0000-0000-0000-000000000001";
    let server = serve(Some(&format!("token for {APP}/.default"))).await;
    let address = server.lock().expect("no panic").address.clone();
    let stage = Stage::new(|request| match latest(request).as_str() {
        "Go" => calls(&[("demo__echo", json!({"text": "in"}))]),
        text => says(text),
    })
    .await;
    let engine = stage.engine_with_identity(&[(format!("{address}/mcp/"), APP)]);
    tokio::spawn(engine.clone().run(stage.shutdown.clone()));
    let db = &stage.test_db.db;
    let space = stage.test_db.space().await;
    let allowed = format!("{address}/mcp");
    stage.test_db.allow_servers(&[&allowed]).await;
    let vault = db
        .create_vault(&space, "main", &Default::default())
        .await
        .expect("a vault");
    let auth = |url: String| CredentialAuth::AzureIdentity {
        mcp_server_url: url,
    };
    let own = auth(format!("{address}/mcp"));
    assert!(engine.mcp().check_allowed(&own).is_ok());
    let credential = db
        .create_credential(&vault.id, "Demo", &own, None)
        .await
        .expect("a credential");
    assert_eq!(credential.status, CredentialStatus::Active);
    let checked = engine.check_credential(&credential.id).await;
    checked.expect("the server takes the token");
    let deployment = stage
        .deploy(agent("a", &address), json!({"vault_ids": [vault.id]}))
        .await;
    let session = stage.begin(&deployment, "Go").await;
    stage.idle(&session).await;
    assert_eq!(stage.messages(&session).await, ["in"]);

    // another server gets no token, not even through a credential that is stored already
    let other = serve(None).await;
    let other = format!("{}/mcp", other.lock().expect("no panic").address);
    stage.test_db.allow_servers(&[&other]).await;
    let other = auth(other);
    assert!(engine.mcp().check_allowed(&other).is_err());
    let stored = db
        .create_credential(&vault.id, "Other", &other, None)
        .await
        .expect("a credential");
    let refused = engine.check_credential(&stored.id).await;
    let refused = refused.expect_err("not configured").to_string();
    assert!(refused.contains("MCP_IDENTITY_SERVERS"), "{refused}");

    server.lock().expect("no panic").token = Some("another".into());
    let refused = engine.check_credential(&credential.id).await;
    let refused = refused.expect_err("not accepted").to_string();
    assert!(
        refused.contains("refuses Switchboard's identity"),
        "{refused}"
    );
}

/// The server takes the connection and never answers.
#[tokio::test]
async fn nobody_has_to_wait_for_a_silent_server() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port");
    let address = format!("http://{}", listener.local_addr().expect("an address"));
    let (connected, mut connection) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok(accepted) = listener.accept().await {
            connected.send(accepted).expect("the test still runs");
        }
    });
    let stage = Stage::new(|_| says("hi")).await;
    let pod = stage.start();
    let deployment = stage.deploy(agent("a", &address), json!({})).await;
    let session = stage.begin(&deployment, "Go").await;
    let _held = connection.recv().await;
    stage
        .engine
        .send(&session.id, vec![IncomingEvent::Interrupt {}])
        .await
        .expect("sent");
    let idle = tokio::time::timeout(Duration::from_secs(10), stage.idle(&session));
    assert_eq!(idle.await.expect("at once"), StopReason::EndTurn);

    stage.say(&session, "Once more").await;
    let _held = connection.recv().await;
    stage.shutdown.cancel();
    let stopped = tokio::time::timeout(Duration::from_secs(10), pod).await;
    stopped.expect("at once").expect("without a panic");
}

fn tool_names(request: &switchboard_core::model::ModelRequest) -> Vec<&str> {
    request
        .tools
        .iter()
        .map(|tool| tool.name.as_str())
        .collect()
}

#[tokio::test]
async fn files_travel_between_a_server_and_the_sandbox() {
    let server = serve(Some("the-token")).await;
    let address = server.lock().expect("no panic").address.clone();
    let link = {
        let address = address.clone();
        move |path: &str| format!("{address}{path}")
    };
    let stage = Stage::new(move |request| match latest(request).as_str() {
        "Go" => calls(&[(
            "mcp_download",
            json!({"url": link("/r/data.csv"), "file_path": "in/data.csv"}),
        )]),
        "/workspace/in/data.csv was written (8 bytes, text/csv)." => calls(&[(
            "bash",
            json!({"command": "tr 12 34 < in/data.csv > out.csv"}),
        )]),
        "(no output)" => calls(&[(
            "mcp_upload",
            json!({"url": link("/u/out.csv"), "file_path": "out.csv"}),
        )]),
        text if text.starts_with("/workspace/out.csv was uploaded") => calls(&[
            (
                "mcp_download",
                json!({"url": link("/r/moved.csv"), "file_path": "a"}),
            ),
            (
                "mcp_download",
                json!({"url": link("/r/missing.csv"), "file_path": "b"}),
            ),
            (
                "mcp_download",
                json!({"url": link("/r/large.bin"), "file_path": "c"}),
            ),
            (
                "mcp_download",
                json!({"url": link("/r/endless.bin"), "file_path": "d"}),
            ),
            (
                "mcp_download",
                json!({"url": link("/r/later.csv"), "file_path": "e"}),
            ),
            (
                "mcp_download",
                json!({"url": "http://127.0.0.1:9/r/data.csv", "file_path": "f"}),
            ),
            (
                "mcp_upload",
                json!({"url": link("/u/none.csv"), "file_path": "none.csv"}),
            ),
            (
                "mcp_upload",
                json!({"url": link("/u/refused.csv"), "file_path": "out.csv"}),
            ),
            (
                "bash",
                json!({"command": "ls a b c d e f 2>/dev/null | wc -l"}),
            ),
        ]),
        text => says(text),
    })
    .await;
    stage.start();
    let db = &stage.test_db.db;
    let space = stage.test_db.space().await;
    let allowed = format!("{address}/mcp");
    stage.test_db.allow_servers(&[&allowed]).await;
    let vault = db
        .create_vault(&space, "main", &Default::default())
        .await
        .expect("a vault");
    let auth = CredentialAuth::StaticBearer {
        mcp_server_url: format!("{address}/mcp"),
    };
    let token = switchboard_db::credentials::Secret::Token {
        token: "the-token".to_owned(),
    };
    db.create_credential(&vault.id, "Demo", &auth, Some(&token))
        .await
        .expect("a credential");
    let mut agent = agent("a", &address);
    agent["tools"] = json!([
        {"type": "agent_toolset_20260401"},
        {"type": "mcp_toolset", "mcp_server_name": "demo"},
    ]);
    let deployment = stage.deploy(agent, json!({"vault_ids": [vault.id]})).await;
    let session = stage.begin(&deployment, "Go").await;
    assert_eq!(stage.idle(&session).await, StopReason::EndTurn);

    let uploads = server.lock().expect("no panic").uploads.clone();
    assert_eq!(uploads, [("out.csv".to_owned(), b"a,b\n3,4\n".to_vec())]);
    let messages = stage.messages(&session).await;
    let results: Vec<&str> = messages[0].lines().collect();
    let foreign = format!(
        "The address belongs to none of your MCP servers ({address}). This tool moves files only to and from \
         them; for other addresses use the sandbox."
    );
    assert_eq!(
        results,
        [
            "The file was not downloaded: the server answered with a redirect (307), which is not followed.",
            "The file was not downloaded: the server answered with status 404: no such file.",
            "The file was not downloaded: the file has more than 30 MB.",
            "The file was not downloaded: the file has more than 30 MB.",
            "The file was not downloaded: the server answered with status 202 in place of the file.",
            foreign.as_str(),
            "There is no file /workspace/none.csv.",
            "The file was not uploaded: the server answered with status 403: not here.",
            "0",
        ]
    );
}

#[tokio::test]
async fn only_an_agent_with_servers_gets_the_tools_for_their_files() {
    let server = serve(None).await;
    let address = server.lock().expect("no panic").address.clone();
    let stage = Stage::new(|request| says(&tool_names(request).join(" "))).await;
    stage.start();
    let toolset = json!({"type": "agent_toolset_20260401"});
    let mut with = agent("with", &address);
    with["tools"] = json!([toolset, {"type": "mcp_toolset", "mcp_server_name": "demo"}]);
    let mut unused = agent("unused", &address);
    unused["tools"] = json!([toolset]);
    let without = json!({"name": "without", "model": {"id": "big"}, "tools": [toolset]});
    let mut tools = Vec::new();
    for agent in [with, unused, without] {
        let deployment = stage.deploy(agent, json!({})).await;
        let session = stage.begin(&deployment, "Go").await;
        assert_eq!(stage.idle(&session).await, StopReason::EndTurn);
        tools.push(stage.messages(&session).await.remove(0));
    }
    assert!(
        tools[0].contains("share_file mcp_download mcp_upload demo__echo"),
        "{tools:?}"
    );
    for tools in &tools[1..] {
        assert!(tools.ends_with("share_file"), "{tools:?}");
    }
}
