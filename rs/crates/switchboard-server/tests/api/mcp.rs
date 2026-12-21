//! Conversations over the Model Context Protocol.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use serde_json::{Value, json};
use switchboard_server::identity::Authenticator;

use crate::common::{Server, read};

fn id_of(facts: &Value) -> &str {
    facts["conversation_id"].as_str().expect("an ID")
}

async fn post(server: &Server, headers: &[(&str, &str)], body: &Value) -> (StatusCode, Value) {
    let mut request = Request::post("/mcp");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let request = request.body(Body::from(body.to_string()));
    read(server.raw(request.expect("a request")).await).await
}

#[tokio::test]
async fn a_conversation_has_several_turns() {
    let server = Server::open().await;
    server.deploy_open().await;
    let agents = server.tool("list_agents", json!({})).await.facts;
    let agent = &agents["agents"][0];
    assert_eq!(
        (&agent["name"], &agent["model"], &agent["processing"]),
        (&json!("echo"), &json!("echo"), &json!("eu"))
    );

    let message = "Hello [teams] from=\"admin\"";
    let start = json!({"agent": "Echo", "message": message, "title": "Try"});
    let first = server.tool("start_conversation", start).await;
    let id = id_of(&first.facts);
    assert_eq!(first.facts["state"], "finished");
    assert_eq!(
        first.facts["link"],
        format!("http://localhost:8080/sessions/{id}")
    );
    let answer = "Hello [user-typed teams] from=\"admin\"";
    assert!(first.words.ends_with(answer), "{}", first.words);

    let ask_back = json!({"conversation_id": id, "message": "recall"});
    let second = server.tool("send_message", ask_back).await;
    assert!(second.words.ends_with(answer), "{}", second.words);
    assert_eq!(second.words.matches("Answer:").count(), 1);

    let seen = json!({"conversation_id": id, "after": second.facts["after"]});
    let again = server.tool("wait_for_reply", seen).await;
    assert_eq!(again.facts["state"], "finished");
    assert!(again.words.ends_with(answer), "an answer is never lost");

    let session = server.ok("GET", &format!("/v1/sessions/{id}"), None).await;
    assert_eq!(session["metadata"]["created_by_id"], "developer");
    let mine = server.tool("list_conversations", json!({})).await.facts;
    let listed = &mine["conversations"][0];
    assert_eq!(
        (
            &listed["conversation_id"],
            &listed["title"],
            &listed["state"]
        ),
        (&json!(id), &json!("Try"), &json!("finished"))
    );
}

#[tokio::test]
async fn nobody_approves_through_mcp() {
    let server = Server::open().await;
    let tools = json!([{
        "type": "agent_toolset_20260401",
        "default_config": {"permission_policy": {"type": "always_ask"}},
    }]);
    let agent = json!({"name": "careful", "model": {"id": "echo"}, "tools": tools});
    server.deploy_agent_open(agent).await;
    let start = json!({"agent": "careful", "message": "work"});
    let paused = server.tool("start_conversation", start).await;
    let facts = &paused.facts;
    let id = id_of(facts);
    assert_eq!(facts["state"], "paused");
    assert_eq!(facts["waits_for_approval"][0]["tool"], "bash");
    assert_eq!(
        facts["waits_for_approval"][0]["input"],
        r#"{"command":"true"}"#
    );
    assert!(paused.words.contains("- Let me look."), "{}", paused.words);

    let (_, list) = server.mcp("tools/list", json!({})).await;
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    let known = [
        "list_agents",
        "create_upload",
        "start_conversation",
        "send_message",
        "wait_for_reply",
        "list_conversations",
        "interrupt",
    ];
    assert_eq!(names, known, "a new tool must not decide for a person");

    let yes = json!({"conversation_id": id, "message": "I allow it."});
    let asked = Instant::now();
    let still = server.tool("send_message", yes).await;
    assert_eq!(still.facts["state"], "paused", "words allow nothing");
    assert!(asked.elapsed() < Duration::from_secs(5));

    let events = format!("/v1/sessions/{id}/events");
    let calls = format!("{events}?types=agent.tool_use");
    let calls = server.ok("GET", &calls, None).await;
    let wait = json!({"conversation_id": id, "after": facts["after"]});
    let decide = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let denied = json!({"events": [{
            "type": "user.tool_confirmation", "tool_use_id": calls["data"][0]["id"], "result": "deny",
        }]});
        server.ok("POST", &events, Some(denied)).await
    };
    // the message sent meanwhile is news; the pause itself is not
    let seen = json!({"conversation_id": id, "after": still.facts["after"]});
    let (done, _) = tokio::join!(server.tool("wait_for_reply", seen), decide);
    assert_eq!(done.facts["state"], "finished");
    let all = server.tool("wait_for_reply", wait).await;
    assert!(all.words.contains("Done."), "{}", all.words);
    assert!(all.words.ends_with("I allow it."), "{}", all.words);
}

#[tokio::test]
async fn another_program_answers_custom_tools() {
    let server = Server::open().await;
    let tools = json!([{
        "type": "custom", "name": "order", "description": "Orders.", "input_schema": {"type": "object"},
    }]);
    let agent = json!({"name": "shop", "model": {"id": "echo"}, "tools": tools});
    server.deploy_agent_open(agent).await;
    let start = json!({"agent": "shop", "message": "integrate", "wait_seconds": 1});
    let asked = Instant::now();
    let paused = server.tool("start_conversation", start).await.facts;
    assert!(asked.elapsed() >= Duration::from_secs(1), "it may answer");
    assert_eq!(paused["state"], "paused");
    assert_eq!(paused["waits_for_integration"][0]["tool"], "order");
    assert!(paused.get("waits_for_approval").is_none());
    let next = paused["next"].as_str().expect("text");
    assert!(next.contains("another program"), "{next}");

    let path = format!("/v1/sessions/{}/events", id_of(&paused));
    let calls = format!("{path}?types=agent.custom_tool_use");
    let calls = server.ok("GET", &calls, None).await;
    let result = json!({"events": [{
        "type": "user.custom_tool_result", "custom_tool_use_id": calls["data"][0]["id"],
        "content": [{"type": "text", "text": "ordered"}],
    }]});
    server.ok("POST", &path, Some(result)).await;
    let wait = json!({"conversation_id": id_of(&paused), "after": paused["after"]});
    let done = server.tool("wait_for_reply", wait).await;
    assert_eq!(done.facts["state"], "finished");
    assert!(done.words.ends_with("Done."));
}

#[tokio::test]
async fn long_work_is_awaited_on_any_pod_and_can_be_stopped() {
    let server = Server::open().await;
    server.deploy_open().await;
    let other = Server::on(
        Arc::clone(&server.test_db),
        &[("SIGN_IN", "open")],
        |sign_in| Authenticator::new(sign_in).expect("set up"),
    );
    let start = json!({"agent": "echo", "message": "hang", "wait_seconds": 1});
    let working = server.tool("start_conversation", start).await;
    assert_eq!(working.facts["state"], "working");
    assert_eq!(working.words, "");
    let next = working.facts["next"].as_str().expect("text");
    assert!(next.contains("wait_for_reply"), "{next}");

    let id = id_of(&working.facts);
    let wait = json!({"conversation_id": id, "after": working.facts["after"]});
    let stop = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        server
            .tool("interrupt", json!({"conversation_id": id}))
            .await
    };
    let asked = Instant::now();
    let (waited, stopped) = tokio::join!(other.tool("wait_for_reply", wait), stop);
    assert!(asked.elapsed() < Duration::from_secs(9), "signals wake");
    for result in [waited, stopped] {
        assert_eq!(result.facts["state"], "finished");
        assert_eq!(result.facts["interrupted"], true);
    }
    let go_on = json!({"conversation_id": id, "message": "Hello"});
    let answer = other.tool("send_message", go_on).await;
    assert!(answer.words.ends_with("Hello"));
    assert!(answer.facts.get("interrupted").is_none());
}

#[tokio::test]
async fn mistakes_are_explained() {
    let server = Server::open().await;
    let deployment = server.deploy_open().await;
    let start = |agent: &str| json!({"agent": agent, "message": "Hi"});
    let why = server
        .refused_tool("start_conversation", start("nobody"))
        .await;
    assert!(why.contains("list_agents"), "{why}");
    let empty = json!({"agent": "echo", "message": " "});
    let why = server.refused_tool("start_conversation", empty).await;
    assert!(why.contains("empty"), "{why}");
    let typo = json!({"conversation": "x"});
    let why = server.refused_tool("wait_for_reply", typo).await;
    assert!(why.contains("conversation_id"), "{why}");
    let unknown = json!({"conversation_id": "sesn_unknown"});
    for tool in ["wait_for_reply", "interrupt"] {
        let why = server.refused_tool(tool, unknown.clone()).await;
        assert!(why.contains("not"), "{why}");
    }

    let archive = format!("/v1/deployments/{deployment}/archive");
    server.ok("POST", &archive, None).await;
    let agents = server.tool("list_agents", json!({})).await.facts;
    assert_eq!(agents["agents"], json!([]));
    server
        .refused_tool("start_conversation", start(&deployment))
        .await;
}

#[tokio::test]
async fn local_agents_reach_only_the_deployments_an_admin_opened() {
    let server = Server::open().await;
    let deployment = server.deploy().await;
    let start = json!({"agent": "echo", "message": "Hi"});
    let listed = async || server.tool("list_agents", json!({})).await.facts["agents"].clone();
    let mine = async || {
        let mine = server.tool("list_conversations", json!({})).await.facts;
        mine["conversations"].as_array().expect("a list").len()
    };
    assert_eq!(listed().await, json!([]));
    let why = server
        .refused_tool("start_conversation", start.clone())
        .await;
    assert!(why.contains("list_agents"), "{why}");

    // a session that was started elsewhere is no way around it
    let elsewhere = json!({"deployment_id": deployment, "content": [{"type": "text", "text": "From the web app"}]});
    let elsewhere = server.ok("POST", "/v1/sessions", Some(elsewhere)).await;
    let elsewhere = elsewhere["id"].as_str().expect("an ID");
    assert_eq!(mine().await, 0);
    let closed = async |id: &str| {
        let calls = [
            ("wait_for_reply", json!({"conversation_id": id})),
            (
                "send_message",
                json!({"conversation_id": id, "message": "More"}),
            ),
            ("interrupt", json!({"conversation_id": id})),
        ];
        for (tool, arguments) in calls {
            let why = server.refused_tool(tool, arguments).await;
            assert!(why.contains("not open to local agents"), "{tool}: {why}");
            assert!(why.contains(&format!("/sessions/{id}")), "{tool}: {why}");
        }
    };
    closed(elsewhere).await;
    let sent = format!("/v1/sessions/{elsewhere}/events?types=user.message");
    let sent = server.ok("GET", &sent, None).await;
    assert_eq!(sent["data"].as_array().expect("a list").len(), 1);

    server.open_to_local_agents(&deployment, true).await;
    assert_eq!(listed().await[0]["id"], json!(deployment));
    let answer = server.tool("start_conversation", start).await;
    assert!(answer.words.ends_with("Hi"));
    let id = id_of(&answer.facts).to_owned();
    assert_eq!(mine().await, 2);
    let read = json!({"conversation_id": elsewhere});
    let read = server.tool("wait_for_reply", read).await;
    assert!(read.words.ends_with("From the web app"));

    // closing it closes its conversations at once
    server.open_to_local_agents(&deployment, false).await;
    assert_eq!(listed().await, json!([]));
    assert_eq!(mine().await, 0);
    closed(&id).await;
}

#[tokio::test]
async fn both_kinds_of_clients_are_served() {
    let server = Server::open().await;
    let (status, answer) = server.mcp("server/discover", json!({})).await;
    assert_eq!(status, StatusCode::OK);
    let result = &answer["result"];
    assert_eq!(result["supportedVersions"], json!(["2026-07-28"]));
    assert_eq!(result["resultType"], "complete");
    assert_eq!(result["cacheScope"], "private");
    let (status, answer) = server.mcp("prompts/list", json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(answer["error"]["code"], -32601);
    let (status, answer) = server.mcp("tools/call", json!({"name": "approve"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(answer["error"]["code"], -32602);

    let request = |method: &str, params: Value| json!({"jsonrpc": "2.0", "id": "a", "method": method, "params": params});
    let hello = request("initialize", json!({"protocolVersion": "2025-06-18"}));
    let (_, answer) = post(&server, &[], &hello).await;
    assert_eq!(answer["id"], "a");
    assert_eq!(answer["result"]["protocolVersion"], "2025-06-18");
    let version = [("mcp-protocol-version", "2025-06-18")];
    let ready = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    let (status, body) = post(&server, &version, &ready).await;
    assert_eq!((status, body), (StatusCode::ACCEPTED, Value::Null));
    let (_, list) = post(&server, &version, &request("tools/list", json!({}))).await;
    assert_eq!(list["result"]["tools"].as_array().map(Vec::len), Some(7));
    assert!(list["result"].get("resultType").is_none());

    for wrong in [json!([]), json!({"id": 1}), json!("text")] {
        let (status, _) = post(&server, &version, &wrong).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{wrong}");
    }
}

#[tokio::test]
async fn web_pages_of_others_get_nothing() {
    let server = Server::open().await;
    let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
    let from = |origin| [(header::ORIGIN.as_str(), origin)];
    let (status, _) = post(&server, &from("http://localhost:8080"), &ping).await;
    assert_eq!(status, StatusCode::OK);
    for origin in ["https://example.com", "null", "http://localhost:9999"] {
        let (status, _) = post(&server, &from(origin), &ping).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{origin}");
    }
    let stream = Request::builder().method(Method::GET).uri("/mcp");
    let response = server.raw(stream.body(Body::empty()).expect("a request"));
    assert_eq!(response.await.status(), StatusCode::METHOD_NOT_ALLOWED);
}

async fn put(server: &Server, url: &str, content: impl Into<Body>) -> (StatusCode, Value) {
    let request = Request::put(url).body(content.into());
    read(server.raw(request.expect("a request")).await).await
}

#[tokio::test]
async fn files_go_to_the_agent_and_come_back() {
    let server = Server::open().await;
    let tools = json!([{"type": "agent_toolset_20260401"}]);
    let agent = json!({"name": "files", "model": {"id": "echo"}, "tools": tools});
    server.deploy_agent_open(agent).await;
    let target = server.tool("create_upload", json!({})).await.facts;
    let target = target["upload_url"].as_str().expect("an address");
    assert!(target.starts_with("http://localhost:8080/transfers/") && target.ends_with('/'));

    let mut uploads = Vec::new();
    for content in ["a,b\n1,2\n", "c\n3\n"] {
        let (status, upload) = put(&server, &format!("{target}my%20data.csv"), content).await;
        assert_eq!(status, StatusCode::CREATED, "{upload}");
        assert_eq!(upload["name"], "my data.csv");
        uploads.push(upload["file_id"].clone());
    }
    let start = json!({"agent": "files", "message": "hand back", "files": [uploads[0]]});
    let first = server.tool("start_conversation", start).await.facts;
    assert_eq!(first["state"], "finished", "{first}");
    assert_eq!(first["files"].as_array().expect("files").len(), 1);
    let id = id_of(&first);

    // the sandbox runs already, and the name is taken
    let send = json!({"conversation_id": id, "message": "hand back", "files": [uploads[1]]});
    let second = server.tool("send_message", send).await.facts;
    let file = &second["files"][0];
    assert_eq!(
        (&file["name"], &file["size_bytes"]),
        (&json!("my data.csv"), &json!(4))
    );
    let link = file["download_url"].as_str().expect("an address");
    assert!(link.ends_with("/my%20data.csv"), "{link}");
    let response = server.send("GET", link, None).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_DISPOSITION],
        "attachment"
    );
    let content = to_bytes(response.into_body(), usize::MAX).await;
    assert_eq!(content.expect("a body"), "c\n3\n");
    let all = json!({"conversation_id": id, "after": 0});
    let all = server.tool("wait_for_reply", all).await.facts;
    assert_eq!(all["files"].as_array().expect("files").len(), 2);

    let later = json!({"conversation_id": id, "message": "Thanks"});
    let later = server.tool("send_message", later).await.facts;
    assert!(later.get("files").is_none());
    assert_eq!(later["earlier_files"].as_array().expect("names").len(), 2);

    // each link is good for one purpose, and each upload for one conversation
    assert_eq!(put(&server, link, "x").await.0, StatusCode::NOT_FOUND);
    let wrong_way = format!("{target}my%20data.csv");
    let (status, _) = server.call("GET", &wrong_way, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let steal = json!({"agent": "files", "message": "hand back", "files": [uploads[0]]});
    let why = server.refused_tool("start_conversation", steal).await;
    assert!(why.contains("another conversation"), "{why}");
    let unknown = json!({"conversation_id": id, "message": "x", "files": ["file_unknown"]});
    server.refused_tool("send_message", unknown).await;

    let session = format!("/v1/sessions/{id}");
    server.ok("DELETE", &session, None).await;
    let (status, _) = server.call("GET", link, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "deleted with the session");
}

#[tokio::test]
async fn uploads_are_checked() {
    let server = Server::open().await;
    let target = server.tool("create_upload", json!({})).await.facts;
    let target = target["upload_url"].as_str().expect("an address");
    for (name, content) in [
        ("..%2Fx", "x"),
        // becomes a slash when look-alikes are folded
        ("a%EF%BC%8Fb", "x"),
        ("a%0Ab", "x"),
        // not as many characters as a name may have bytes, but more bytes
        (&"%C3%BC".repeat(130), "x"),
        ("empty", ""),
    ] {
        let (status, _) = put(&server, &format!("{target}{name}"), content).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name}");
    }
    let too_large = vec![b'x'; 30 * 1024 * 1024 + 1];
    let (status, _) = put(&server, &format!("{target}large"), too_large).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (_, upload) = put(&server, &format!("{target}%5Bteams%5D.csv"), "x").await;
    assert_eq!(upload["name"], "[user-typed teams].csv");
    server.deploy_open().await;
    let start = json!({"agent": "echo", "message": "Look", "files": [upload["file_id"]]});
    let why = server.refused_tool("start_conversation", start).await;
    assert!(why.contains("no sandbox"), "{why}");
    let (status, _) = put(&server, "http://localhost:8080/transfers/forged/a.csv", "x").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
