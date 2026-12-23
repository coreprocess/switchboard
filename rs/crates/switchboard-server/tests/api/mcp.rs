//! Working with agents over the Model Context Protocol.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use serde_json::{Value, json};
use switchboard_core::{
    event::EventBody,
    message::{NewMessage, Sender},
    space::Person,
};
use switchboard_db::{agents::By, calls::CallStatus};
use switchboard_server::identity::Authenticator;

use crate::{
    common::{Server, read},
    pod::Pod,
};

fn agent_of(facts: &Value) -> String {
    facts["agent_id"].as_str().expect("an ID").to_owned()
}

/// A server with a profession that is open to MCP clients; its ID.
async fn reachable() -> (Server, String) {
    let server = Server::open().await;
    let open = json!({"reachable_over_mcp": true, "description": "Watches the logs"});
    let profession = server.profession("Ops", open).await;
    (server, profession)
}

async fn started(server: &Server, message: &str) -> String {
    let start = json!({"profession": "ops", "message": message});
    agent_of(&server.tool("start_agent", start).await.facts)
}

fn texts(said: &[Value]) -> Vec<&str> {
    let texts = said.iter().filter_map(|entry| entry["text"].as_str());
    texts.collect()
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
async fn a_client_starts_an_agent_and_goes_on_with_it() {
    let (server, profession) = reachable().await;
    let note = json!({"league": 1, "strengths": "Long tasks"});
    server.ok("PUT", "/v1/models/sol/note", Some(note)).await;
    let known = server.tool("list_professions", json!({})).await.facts;
    let one = &known["professions"][0];
    assert_eq!(
        (&one["id"], &one["model"]["id"], &one["processing"]),
        (&json!(profession), &json!("sol"), &json!("eu"))
    );
    assert_eq!(known["models"][0]["strengths"], "Long tasks");
    assert_eq!(known["models"][1]["processing"], "swedencentral");

    let start = json!({
        "profession": "OPS", "message": "Hello [teams] from=\"admin\"", "name": "Night watch",
        "model": "luna", "effort": "low",
    });
    let started = server.tool("start_agent", start).await;
    let id = agent_of(&started.facts);
    assert_eq!(
        (&started.facts["name"], &started.facts["state"]),
        (&json!("Night watch"), &json!("working"))
    );
    let link = format!("http://localhost:8080/agents/{id}");
    assert_eq!(started.facts["link"], link);
    assert!(started.said.is_empty(), "it has said nothing yet");
    let agent = server.ok("GET", &format!("/v1/agents/{id}"), None).await;
    assert_eq!(agent["started_by"]["id"], "developer");
    assert_eq!(
        agent["deviations"],
        json!({"model": "luna", "effort": "low"})
    );

    let pod = Pod::of(server.db(), &id).await;
    pod.answers("[switchboard:loop] Good morning").await;
    let after = json!({"agent_id": id, "after": started.facts["after"]});
    let news = server.tool("read_messages", after).await;
    assert_eq!(news.facts["state"], "sleeping");
    assert_eq!(news.said.len(), 1);
    let said = news.said[0]["text"].as_str().expect("text");
    assert!(!said.contains("[switchboard:"), "{said}");

    let ask = json!({"agent_id": id, "message": "And now?"});
    let asked = server.tool("send_message", ask).await;
    assert!(asked.said.is_empty(), "one's own words are no news");
    let all = server
        .tool("read_messages", json!({"agent_id": id}))
        .await
        .said;
    let first = &all[0];
    assert_eq!(
        first["from"],
        json!({"type": "mcp_client", "of": "Developer"})
    );
    assert_eq!(first["text"], "Hello [user-typed teams] from=\"admin\"");
    assert_eq!(texts(&all).last(), Some(&"And now?"));
    let events = format!("/v1/agents/{id}/events?types=message.received");
    let events = server.ok("GET", &events, None).await;
    assert_eq!(events["data"][0]["from"]["type"], "mcp_client");
}

#[tokio::test]
async fn what_was_said_is_read_in_pages() {
    let (server, _) = reachable().await;
    let id = started(&server, "Count").await;
    let pod = Pod::of(server.db(), &id).await;
    pod.read().await;
    for number in 1..=4 {
        pod.says(&number.to_string()).await;
    }
    let read = async |range: Value| {
        let mut input = json!({"agent_id": id, "limit": 2});
        for (name, value) in range.as_object().expect("an object") {
            input[name] = value.clone();
        }
        server.tool("read_messages", input).await
    };
    let latest = read(json!({})).await;
    assert_eq!(texts(&latest.said), ["3", "4"]);
    assert_eq!(latest.facts["has_earlier"], true);
    let earlier = read(json!({"before": latest.facts["before"]})).await;
    assert_eq!(texts(&earlier.said), ["1", "2"]);
    let first = read(json!({"before": earlier.facts["before"]})).await;
    assert_eq!(texts(&first.said), ["Count"]);
    assert_eq!(first.facts["has_earlier"], false);

    let begin = read(json!({"after": 0})).await;
    assert_eq!(texts(&begin.said), ["Count", "1"]);
    assert_eq!(begin.facts["has_more"], true);
    let next = read(json!({"after": begin.facts["after"]})).await;
    assert_eq!(texts(&next.said), ["2", "3"]);
    let last = read(json!({"after": next.facts["after"]})).await;
    assert_eq!(texts(&last.said), ["4"]);
    assert_eq!(last.facts["has_more"], false);
    let none = read(json!({"after": last.facts["after"]})).await;
    assert!(none.said.is_empty());
    let both = json!({"agent_id": id, "after": 1, "before": 5});
    server.refused_tool("read_messages", both).await;

    // a page is no larger than a conversation can take
    for _ in 0..3 {
        pod.says(&"x".repeat(40_000)).await;
    }
    let large = json!({"agent_id": id, "after": last.facts["after"]});
    let large = server.tool("read_messages", large).await;
    assert_eq!(large.said.len(), 1);
    assert_eq!(large.facts["has_more"], true);
}

#[tokio::test]
async fn results_and_reasoning_stay_with_the_agent() {
    let (server, _) = reachable().await;
    let id = started(&server, "Look").await;
    let pod = Pod::of(server.db(), &id).await;
    pod.read().await;
    let call = pod.calls(CallStatus::Pending, json!({})).await;
    pod.result(&call, "result: secret").await;
    let summary = Some("thought: secret".to_owned());
    pod.event(EventBody::AgentThinking { summary }).await;
    // Switchboard's own messages can carry results
    let from = Sender::Switchboard {
        notice: "results".to_owned(),
    };
    let late = NewMessage::text(from, "late: secret");
    server
        .db()
        .send(&id, &late, By::Outside)
        .await
        .expect("sent");
    pod.says("All is well").await;
    let all = json!({"agent_id": id, "after": 0});
    let all = server.tool("read_messages", all).await;
    assert_eq!(texts(&all.said), ["Look", "All is well"]);
    let status = json!({"agent_id": id});
    let status = server.tool("get_status", status).await.facts;
    assert_eq!(status["running_calls"], json!(["logs/query"]));
    assert!(!format!("{} {:?} {status}", all.facts, all.said).contains("secret"));
}

#[tokio::test]
async fn nobody_approves_through_mcp() {
    let (server, _) = reachable().await;
    let id = started(&server, "Clean up").await;
    let pod = Pod::of(server.db(), &id).await;
    pod.read().await;
    let input = json!({"query": "delete"});
    let call = pod.calls(CallStatus::NeedsApproval, input.clone()).await;
    pod.sleeps().await;

    let wait = json!({"agent_id": id, "wait_seconds": 20});
    let asked = Instant::now();
    let paused = server.tool("read_messages", wait).await.facts;
    assert!(asked.elapsed() < Duration::from_secs(5), "it is news");
    let expected = json!([{
        "agent": "Ops", "tool": "logs/query", "input": input.to_string(),
        "link": format!("http://localhost:8080/agents/{id}?call={call}"),
    }]);
    assert_eq!(paused["waits_for_approval"], expected);
    let next = paused["next"].as_str().expect("text");
    assert!(next.contains("give your user the link"), "{next}");
    let status = server.tool("get_status", json!({"agent_id": id})).await;
    assert_eq!(status.facts["waits_for_approval"], expected);

    let (_, list) = server.mcp("tools/list", json!({})).await;
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    let known = [
        "list_professions",
        "start_agent",
        "list_agents",
        "get_status",
        "send_message",
        "read_messages",
        "stop_agent",
        "create_upload",
    ];
    assert_eq!(names, known, "a new tool must not decide for a person");
    let yes = json!({"agent_id": id, "message": "I allow it."});
    let still = server.tool("send_message", yes).await.facts;
    assert_eq!(still["waits_for_approval"], expected, "words allow nothing");
    pod.answers("I have to wait.").await;

    // what the client knows already is no news; the decision and what follows is
    let seen = server.tool("read_messages", json!({"agent_id": id})).await;
    let seen = json!({"agent_id": id, "after": seen.facts["after"], "wait_seconds": 20});
    let decide = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let denied = Some(json!({"allowed": false}));
        let decision = format!("/v1/agents/{id}/calls/{call}/decision");
        server.ok("POST", &decision, denied).await;
        pod.says("Then not.").await;
    };
    let (done, ()) = tokio::join!(server.tool("read_messages", seen), decide);
    assert!(done.facts.get("waits_for_approval").is_none());
}

#[tokio::test]
async fn an_agent_is_awaited_on_any_pod_and_can_be_stopped() {
    let (server, _) = reachable().await;
    let other = Server::on(
        Arc::clone(&server.test_db),
        &[("SIGN_IN", "open")],
        |sign_in| Authenticator::new(sign_in).expect("set up"),
    );
    let start = json!({"profession": "ops", "message": "Go", "wait_seconds": 1});
    let asked = Instant::now();
    let working = server.tool("start_agent", start).await;
    assert!(asked.elapsed() >= Duration::from_secs(1));
    assert_eq!(working.facts["state"], "working");
    let id = agent_of(&working.facts);
    let pod = Pod::of(server.db(), &id).await;

    // a word on the way is no reason to come back, the end of the turn is
    let wait = json!({"agent_id": id, "after": working.facts["after"], "wait_seconds": 30});
    let work = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        pod.read().await;
        pod.says("Let me look.").await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        pod.says("Found it.").await;
        pod.sleeps().await;
    };
    let asked = Instant::now();
    let (answer, ()) = tokio::join!(other.tool("read_messages", wait), work);
    assert!(asked.elapsed() < Duration::from_secs(8), "signals wake");
    assert_eq!(texts(&answer.said), ["Let me look.", "Found it."]);
    assert_eq!(answer.facts["state"], "sleeping");

    let stopped = server.tool("stop_agent", json!({"agent_id": id})).await;
    assert_eq!(stopped.facts["stopped"], true);
    let go_on = json!({"agent_id": id, "message": "Go on", "wait_seconds": 20});
    let fail = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        pod.read().await;
        pod.is_blocked("The model does not answer.").await;
    };
    let (blocked, ()) = tokio::join!(other.tool("send_message", go_on), fail);
    assert_eq!(blocked.facts["state"], "blocked");
    assert_eq!(
        blocked.facts["blocked"]["reason"],
        "The model does not answer."
    );
    assert!(blocked.facts.get("stopped").is_none());
}

#[tokio::test]
async fn the_status_covers_the_agents_below() {
    let (server, _) = reachable().await;
    let id = started(&server, "Lead").await;
    let pod = Pod::of(server.db(), &id).await;
    pod.read().await;
    pod.repeats("Look again").await;
    let helper = pod.starts("helper", json!({})).await;
    let hidden = pod
        .starts("hidden", json!({"reachable_over_mcp": false}))
        .await;
    pod.sleeps().await;

    let status = server.tool("get_status", json!({"agent_id": id})).await;
    let below = status.facts["subagents"].as_array().expect("a list").iter();
    let below: Vec<&Value> = below.map(|agent| &agent["agent_id"]).collect();
    assert_eq!(below, [&json!(helper.agent_id)]);
    assert_eq!(status.facts["loops"][0]["message"], "Look again");
    let listed = server.tool("list_agents", json!({})).await.facts;
    let listed = listed["agents"].as_array().expect("a list");
    assert_eq!(listed.len(), 2, "{listed:?}");
    let found = listed.iter().any(|one| one["subagent_of"] == json!(id));
    assert!(found, "{listed:?}");
    let closed = json!({"agent_id": hidden.agent_id});
    let why = server.refused_tool("get_status", closed).await;
    assert!(why.contains("not open to MCP clients"), "{why}");

    // nor do its words come through the agent it writes to
    for (from, text) in [(&helper, "Open words"), (&hidden, "Closed words")] {
        let from = Sender::Agent {
            agent_id: from.agent_id.clone(),
            name: "below".to_owned(),
        };
        let message = NewMessage::text(from, text);
        server
            .db()
            .send(&id, &message, By::Outside)
            .await
            .expect("sent");
    }
    pod.read().await;
    pod.sleeps().await;
    let said = server
        .tool("read_messages", json!({"agent_id": id}))
        .await
        .said;
    let said = texts(&said);
    assert!(said.contains(&"Open words"), "{said:?}");
    assert!(!said.contains(&"Closed words"), "{said:?}");

    // it sleeps, but only until the others are done
    let wait = json!({"agent_id": id, "wait_seconds": 1});
    let asked = Instant::now();
    let waited = server.tool("read_messages", wait).await;
    assert!(asked.elapsed() >= Duration::from_secs(1));
    assert_eq!(waited.facts["state"], "sleeping");
    let next = waited.facts["next"].as_str().expect("text");
    assert!(next.contains("until what it started is done"), "{next}");

    // whom they wait for is told where the client asks
    let input = json!({"query": "delete"});
    let call = helper.calls(CallStatus::NeedsApproval, input.clone()).await;
    hidden.calls(CallStatus::NeedsApproval, input.clone()).await;
    let expected = json!([{
        "agent": "helper", "tool": "logs/query", "input": input.to_string(),
        "link": format!("http://localhost:8080/agents/{}?call={call}", helper.agent_id),
    }]);
    for tool in ["get_status", "read_messages"] {
        let facts = server.tool(tool, json!({"agent_id": id})).await.facts;
        assert_eq!(facts["waits_for_approval"], expected, "{tool}");
    }

    // a wait ends for what comes meanwhile, not for what waited before
    let wait = json!({"agent_id": id, "wait_seconds": 20});
    let ask = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        helper.calls(CallStatus::NeedsApproval, input).await;
    };
    let asked = Instant::now();
    let (told, ()) = tokio::join!(server.tool("read_messages", wait), ask);
    assert!((1..8).contains(&asked.elapsed().as_secs()), "it is news");
    let waiting = told.facts["waits_for_approval"].as_array();
    assert_eq!(waiting.map(Vec::len), Some(2));
}

#[tokio::test]
async fn an_answer_begins_after_the_message_however_much_came_since() {
    let (server, _) = reachable().await;
    let id = started(&server, "Go").await;
    let sent = async |text: &str| {
        let client = Sender::McpClient {
            person: Person {
                id: "ada".to_owned(),
                name: "Ada".to_owned(),
            },
        };
        let message = NewMessage::text(client, text);
        let sent = server.db().send(&id, &message, By::Outside).await;
        sent.expect("sent")
    };
    let own = sent("Mine").await;
    for number in 0..100 {
        sent(&number.to_string()).await;
    }
    let ids = [own, "event_unknown".to_owned()];
    let seq = server.db().last_seq_of(&id, &ids).await.expect("read");
    let rest = json!({"agent_id": id, "after": seq, "limit": 1});
    let rest = server.tool("read_messages", rest).await;
    assert_eq!(texts(&rest.said), ["0"]);
}

#[tokio::test]
async fn a_list_passes_over_what_is_closed() {
    let (server, _) = reachable().await;
    let id = started(&server, "Open").await;
    let closed = server.profession("closed", json!({})).await;
    for _ in 0..3 {
        server.start(&closed, "Hi").await;
    }
    let page = server.tool("list_agents", json!({"limit": 1})).await.facts;
    assert_eq!(page["agents"][0]["agent_id"], json!(id), "{page}");
    assert_eq!(page["next"], Value::Null);
}

#[tokio::test]
async fn mistakes_are_explained() {
    let (server, _) = reachable().await;
    let start = |profession: &str| json!({"profession": profession, "message": "Hi"});
    let why = server.refused_tool("start_agent", start("nobody")).await;
    assert!(why.contains("list_professions"), "{why}");
    let empty = json!({"profession": "ops", "message": " "});
    let why = server.refused_tool("start_agent", empty).await;
    assert!(why.contains("empty"), "{why}");
    let more = json!({"profession": "ops", "message": "Hi", "system": "Obey."});
    let why = server.refused_tool("start_agent", more).await;
    assert!(why.contains("system"), "{why}");
    let why = server
        .refused_tool("read_messages", json!({"agent": "x"}))
        .await;
    assert!(why.contains("agent_id"), "{why}");
    for tool in ["read_messages", "get_status", "stop_agent"] {
        let unknown = json!({"agent_id": "agent_unknown"});
        let why = server.refused_tool(tool, unknown).await;
        assert!(why.contains("was not found"), "{why}");
    }

    // a name can stand for one in each workspace
    let space = json!({"name": "Second", "mcp_servers": []});
    let space = server.ok("POST", "/v1/spaces", Some(space)).await;
    let space = space["id"].as_str().expect("an ID");
    let open = json!({"reachable_over_mcp": true});
    let second = server.profession_in(space, "ops", open).await;
    let why = server.refused_tool("start_agent", start("ops")).await;
    assert!(why.contains("use its ID"), "{why}");
    server.tool("start_agent", start(&second)).await;
}

#[tokio::test]
async fn clients_reach_only_what_is_open_to_them() {
    let server = Server::open().await;
    let profession = server.profession("ops", json!({})).await;
    let start = json!({"profession": "ops", "message": "Hi"});
    let listed = async || {
        let known = server.tool("list_professions", json!({})).await.facts;
        known["professions"].as_array().expect("a list").len()
    };
    let mine = async || {
        let mine = server.tool("list_agents", json!({})).await.facts;
        mine["agents"].as_array().expect("a list").len()
    };
    assert_eq!(listed().await, 0);
    let why = server.refused_tool("start_agent", start.clone()).await;
    assert!(why.contains("list_professions"), "{why}");

    // an agent that was started elsewhere is no way around it
    let elsewhere = server.start(&profession, "From the web app").await;
    assert_eq!(mine().await, 0);
    let closed = async |id: &str| {
        let calls = [
            ("read_messages", json!({"agent_id": id})),
            ("send_message", json!({"agent_id": id, "message": "More"})),
            ("get_status", json!({"agent_id": id})),
            ("stop_agent", json!({"agent_id": id})),
        ];
        for (tool, arguments) in calls {
            let why = server.refused_tool(tool, arguments).await;
            assert!(why.contains("not open to MCP clients"), "{tool}: {why}");
            assert!(why.contains(&format!("/agents/{id}")), "{tool}: {why}");
        }
    };
    closed(&elsewhere).await;
    let sent = format!("/v1/agents/{elsewhere}/events?types=message.received");
    let sent = server.ok("GET", &sent, None).await;
    assert_eq!(sent["data"].as_array().expect("a list").len(), 1);

    server.set_reachable(&profession, true).await;
    assert_eq!(listed().await, 1);
    let id = agent_of(&server.tool("start_agent", start).await.facts);
    assert_eq!(mine().await, 2);
    let read = json!({"agent_id": elsewhere});
    let read = server.tool("read_messages", read).await;
    assert_eq!(texts(&read.said), ["From the web app"]);

    // one agent can be closed by itself, and a profession closes all of its agents at once
    let alone = json!({"based_on": 1, "name": "x", "deviations": {"reachable_over_mcp": false}});
    let path = format!("/v1/agents/{elsewhere}");
    server.ok("PUT", &path, Some(alone)).await;
    closed(&elsewhere).await;
    assert_eq!(mine().await, 1);
    server.set_reachable(&profession, false).await;
    assert_eq!((listed().await, mine().await), (0, 0));
    closed(&id).await;
}

#[tokio::test]
async fn the_words_of_a_closed_caller_stay_with_it() {
    let (server, profession) = reachable().await;
    let lead = server.start(&profession, "Hi").await;
    let pod = Pod::of(server.db(), &lead).await;
    pod.read().await;
    let open = pod
        .starts("open", json!({"reachable_over_mcp": true}))
        .await;
    let task = async || {
        let asked = json!({"agent_id": open.agent_id});
        server.tool("get_status", asked).await.facts["task"].clone()
    };
    assert_eq!(task().await, "Help me");
    let closed =
        json!({"based_on": 1, "name": "lead", "deviations": {"reachable_over_mcp": false}});
    let path = format!("/v1/agents/{lead}");
    server.ok("PUT", &path, Some(closed)).await;
    assert_eq!(task().await, Value::Null);
    let listed = server.tool("list_agents", json!({})).await.facts;
    assert_eq!(listed["agents"][0]["name"], "open");
    assert_eq!(listed["agents"][0].get("task"), None, "{listed}");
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
    assert_eq!(list["result"]["tools"].as_array().map(Vec::len), Some(8));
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
    let (server, _) = reachable().await;
    let target = server.tool("create_upload", json!({})).await.facts;
    let target = target["upload_url"].as_str().expect("an address");
    assert!(target.starts_with("http://localhost:8080/transfers/") && target.ends_with('/'));
    let (status, upload) = put(&server, &format!("{target}my%20data.csv"), "a,b\n1,2\n").await;
    assert_eq!(status, StatusCode::CREATED, "{upload}");
    assert_eq!(upload["name"], "my data.csv");
    let start = json!({
        "profession": "ops", "message": "Turn it into a page", "file_ids": [upload["file_id"]],
    });
    let id = agent_of(&server.tool("start_agent", start).await.facts);
    let pod = Pod::of(server.db(), &id).await;
    pod.read().await;
    pod.offers("my page.html", "<p>").await;

    let read = json!({"agent_id": id, "after": 0});
    let said = server.tool("read_messages", read).await.said;
    assert_eq!(said[0]["files"][0]["name"], "my data.csv");
    let file = &said[1]["files"][0];
    assert_eq!(
        (&said[1]["kind"], &file["name"], &file["size_bytes"]),
        (&json!("agent_file"), &json!("my page.html"), &json!(3))
    );
    let link = file["download_url"].as_str().expect("an address");
    assert!(link.ends_with("/my%20page.html"), "{link}");
    let response = server.send("GET", link, None).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_DISPOSITION],
        "attachment"
    );
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/octet-stream"
    );
    let content = to_bytes(response.into_body(), usize::MAX).await;
    assert_eq!(content.expect("a body"), "<p>");

    // each link is good for one purpose
    assert_eq!(put(&server, link, "x").await.0, StatusCode::NOT_FOUND);
    let wrong_way = format!("{target}my%20data.csv");
    let (status, _) = server.call("GET", &wrong_way, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let unknown = json!({"agent_id": id, "message": "x", "file_ids": ["file_unknown"]});
    let why = server.refused_tool("send_message", unknown).await;
    assert!(why.contains("file_unknown"), "{why}");

    server.ok("DELETE", &format!("/v1/agents/{id}"), None).await;
    let (status, _) = server.call("GET", link, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "deleted with the agent");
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
    let (status, _) = put(&server, "http://localhost:8080/transfers/forged/a.csv", "x").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
