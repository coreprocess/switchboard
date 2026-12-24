//! Crews and agents over HTTP: starting, following and answering them.

use std::{collections::BTreeSet, time::Duration};

use axum::http::StatusCode;
use futures::StreamExt;
use serde_json::{Value, json};
use switchboard_core::{
    agent::{Block, BlockKind},
    content::ContentBlock,
    event::{Event, EventBody, ProblemKind, ShownCall},
    message::{FileRef, Sender},
    space::Person,
    usage::Usage,
};
use switchboard_db::calls::CallStatus;

use crate::{
    common::{Server, data_of, id_of, start_of},
    pod::Pod,
    teams::Teams,
};

/// The messages of a stream until one fits; none fits when the stream ended first.
async fn read_until(
    server: &Server,
    path: &str,
    wanted: impl Fn(&str, &Value) -> bool,
) -> Vec<(String, Value)> {
    let response = server.send("GET", path, None).await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut body = response.into_body().into_data_stream();
    let mut text = String::new();
    let mut messages = Vec::new();
    let read = async {
        while let Some(chunk) = body.next().await {
            text.push_str(std::str::from_utf8(&chunk.expect("a chunk")).expect("text"));
            while let Some((message, rest)) = text.split_once("\n\n") {
                let field = |name: &str| {
                    let mut lines = message.lines();
                    lines
                        .find_map(|line| line.strip_prefix(name))
                        .map(str::trim)
                };
                if let (Some(kind), Some(data)) = (field("event:"), field("data:")) {
                    let value: Value = serde_json::from_str(data).expect("json");
                    let found = wanted(kind, &value);
                    messages.push((kind.to_owned(), value));
                    if found {
                        return;
                    }
                }
                text = rest.to_owned();
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(30), read)
        .await
        .expect("the stream has it");
    messages
}

fn sleeps(_: &str, event: &Value) -> bool {
    event["type"] == "state.sleeping"
}

#[tokio::test]
async fn an_agent_is_followed_live() {
    let server = Server::open().await;
    let profession = server.profession("ops", json!({})).await;
    let agent = server.start(&profession, "Hello").await;
    let stream = format!("/v1/agents/{agent}/stream");
    let pod = Pod::of(server.db(), &agent).await;

    let follow = read_until(&server, &stream, sleeps);
    let work = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        pod.read().await;
        // a model takes a moment before it writes; the complete text follows the last part at once
        tokio::time::sleep(Duration::from_millis(300)).await;
        for part in ["Good ", "morning"] {
            let sent = server.db().send_text(&agent, part).await;
            sent.expect("sent");
        }
        pod.says("Good morning").await;
        pod.sleeps().await;
    };
    let (messages, ()) = tokio::join!(follow, work);
    let types: Vec<&str> = messages
        .iter()
        .filter(|(kind, _)| kind == "event")
        .map(|(_, event)| event["type"].as_str().expect("a type"))
        .collect();
    assert_eq!(types.first(), Some(&"message.received"));
    assert_eq!(types[types.len() - 2..], ["agent.text", "state.sleeping"]);
    let preview: String = messages
        .iter()
        .filter(|(kind, _)| kind == "text")
        .filter_map(|(_, value)| value["text"].as_str())
        .collect();
    assert_eq!(preview, "Good morning");

    let said = messages
        .iter()
        .find(|(_, event)| event["type"] == "agent.text");
    let seq = said.expect("a text").1["seq"].as_i64().expect("a number");
    let rest = read_until(&server, &format!("{stream}?after_seq={seq}"), sleeps).await;
    assert_eq!(rest.len(), 1, "it goes on where the last one ended");
}

#[tokio::test]
async fn a_stream_ends_with_its_agent() {
    let server = Server::open().await;
    let profession = server.profession("ops", json!({})).await;
    let agent = server.start(&profession, "Hello").await;
    let path = format!("/v1/agents/{agent}");
    let stream = format!("{path}/stream");
    let follow = read_until(&server, &stream, |_, _| false);
    let delete = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        server.ok("DELETE", &path, None).await
    };
    let (messages, _) = tokio::join!(follow, delete);
    assert!(!messages.is_empty());
    let (status, _) = server.call("GET", &stream, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_log_is_read_in_parts() {
    let server = Server::open().await;
    let profession = server.profession("ops", json!({})).await;
    let agent = server.start(&profession, "Hello").await;
    let pod = Pod::of(server.db(), &agent).await;
    for text in ["one", "two", "three"] {
        pod.says(text).await;
    }
    let texts = async |query: &str| {
        let path = format!("/v1/agents/{agent}/events?types=agent.text,agent.file&{query}");
        let events = server.ok("GET", &path, None).await;
        let events = data_of(&events).iter();
        let texts = events.map(|event| event["text"].as_str().expect("text").to_owned());
        texts.collect::<Vec<_>>()
    };
    assert_eq!(texts("").await, ["one", "two", "three"]);
    assert_eq!(texts("order=newest_first&limit=2").await, ["three", "two"]);
    let all = format!("/v1/agents/{agent}/events?types=agent.text");
    let all = server.ok("GET", &all, None).await;
    let second = &all["data"][1]["seq"];
    assert_eq!(texts(&format!("after_seq={second}")).await, ["three"]);
    assert_eq!(texts(&format!("before_seq={second}")).await, ["one"]);
    let wrong = format!("/v1/agents/{agent}/events?order=random");
    let (status, _) = server.call("GET", &wrong, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// One of every kind there is.
fn every_event() -> Vec<EventBody> {
    let file = FileRef {
        id: "file_1".to_owned(),
        name: "report.md".to_owned(),
        media_type: "text/markdown".to_owned(),
        size_bytes: 3,
    };
    let person = Person {
        id: "ada".to_owned(),
        name: "Ada".to_owned(),
    };
    vec![
        EventBody::MessageReceived {
            from: Sender::Person {
                person: person.clone(),
            },
            text: "Hello".to_owned(),
            files: vec![file.clone()],
            card: None,
            artifacts: Vec::new(),
        },
        EventBody::AgentText {
            text: "Good morning".to_owned(),
        },
        EventBody::AgentThinking {
            summary: Some("It is morning.".to_owned()),
        },
        EventBody::AgentFile { file },
        EventBody::AgentCard {
            card_id: "card_1".to_owned(),
            content: json!({"type": "AdaptiveCard"}),
            version: 1,
        },
        EventBody::CallStarted {
            call: ShownCall {
                name: "query".to_owned(),
                mcp_server: Some("logs".to_owned()),
                input: json!({"text": "error"}),
                needs_approval: true,
            },
        },
        EventBody::CallApprovalNeeded {
            call_id: "evt_1".to_owned(),
        },
        EventBody::CallDecided {
            call_id: "evt_1".to_owned(),
            allowed: true,
            by: person,
            note: Some("Only today".to_owned()),
        },
        EventBody::CallFinished {
            call_id: "evt_1".to_owned(),
            content: vec![ContentBlock::text("none")],
            is_error: false,
        },
        EventBody::SubagentStarted {
            subagent_id: "agent_1".to_owned(),
            name: "helper".to_owned(),
        },
        EventBody::SubagentDeleted {
            subagent_id: "agent_1".to_owned(),
            name: "helper".to_owned(),
        },
        EventBody::ContextCompacted {},
        EventBody::SetupChanged {
            changes: vec!["The model changed.".to_owned()],
        },
        EventBody::Working {},
        EventBody::Sleeping { stopped: true },
        EventBody::Blocked {
            block: Block {
                kind: BlockKind::BudgetReached,
                reason: "The budget is used up.".to_owned(),
            },
        },
        EventBody::Problem {
            kind: ProblemKind::MemoryConflict,
            message: "Both changed notes.md.".to_owned(),
            retrying: false,
        },
        EventBody::ModelRequest {
            model: "sol".to_owned(),
            usage: Usage::default(),
            duration_ms: 7,
        },
    ]
}

/// The kinds of events the description of the API names.
fn described_events(schema: &Value, found: &mut BTreeSet<String>) {
    if let Some(kind) = schema["properties"]["type"]["enum"][0].as_str() {
        found.insert(kind.to_owned());
    }
    for parts in ["oneOf", "allOf"] {
        for part in schema[parts].as_array().into_iter().flatten() {
            described_events(part, found);
        }
    }
}

#[tokio::test]
async fn every_kind_of_event_can_be_read() {
    let server = Server::open().await;
    let profession = server.profession("ops", json!({})).await;
    let agent = server.start(&profession, "Hello").await;
    let pod = Pod::of(server.db(), &agent).await;
    let bodies = every_event();
    let description: Value =
        serde_json::from_str(&switchboard_server::openapi_json()).expect("the description");
    let mut described = BTreeSet::new();
    let schema = &description["components"]["schemas"]["EventBody"];
    described_events(schema, &mut described);
    let covered = bodies.iter().map(|body| body.type_name().to_owned());
    assert_eq!(covered.collect::<BTreeSet<_>>(), described);

    let log = format!("/v1/agents/{agent}/events");
    let before = server.ok("GET", &log, None).await;
    let before = data_of(&before).last().expect("an event")["seq"].clone();
    for body in &bodies {
        pod.event(body.clone()).await;
    }
    let read = |event: Value| {
        let event: Event = serde_json::from_value(event).expect("an event");
        assert_eq!(event.agent_id, agent, "{event:?}");
        event.body
    };
    let listed = server
        .ok("GET", &format!("{log}?after_seq={before}"), None)
        .await;
    let listed = data_of(&listed).iter().cloned().map(read);
    assert_eq!(listed.collect::<Vec<_>>(), bodies);
    let stream = format!("/v1/agents/{agent}/stream?after_seq={before}");
    let is_last = |_: &str, event: &Value| event["type"] == "model.request";
    let followed = read_until(&server, &stream, is_last).await;
    let followed = followed.into_iter().map(|(_, event)| read(event));
    assert_eq!(followed.collect::<Vec<_>>(), bodies);
}

#[tokio::test]
async fn crews_are_listed_in_pages() {
    let server = Server::open().await;
    let profession = server.profession("ops", json!({})).await;
    let other = server.profession("dev", json!({})).await;
    let mut agents = Vec::new();
    for _ in 0..3 {
        agents.insert(0, server.start(&profession, "Go").await);
    }
    let ids = |page: &Value| -> Vec<String> {
        let crews = data_of(page).iter();
        crews.map(|view| id_of(&view["agents"][0])).collect()
    };
    let first = server.ok("GET", "/v1/crews?limit=2", None).await;
    let next = first["next"].as_str().expect("another page");
    let second = format!("/v1/crews?limit=2&before={next}");
    let second = server.ok("GET", &second, None).await;
    assert!(second.get("next").is_none());
    assert_eq!([ids(&first), ids(&second)].concat(), agents);
    let (status, _) = server.call("GET", "/v1/crews?before=x", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    for (query, count) in [
        (format!("profession_id={profession}"), 3),
        (format!("profession_id={other}"), 0),
        ("mine=true".to_owned(), 3),
        ("space_id=space_unknown".to_owned(), 0),
    ] {
        let path = format!("/v1/crews?{query}");
        let page = server.ok("GET", &path, None).await;
        assert_eq!(data_of(&page).len(), count, "{query}");
    }
    let pod = Pod::of(server.db(), &agents[0]).await;
    pod.answers("Done").await;
    let active = server.ok("GET", "/v1/crews?active=true", None).await;
    assert_eq!(ids(&active), agents[1..]);
}

#[tokio::test]
async fn a_crew_has_everyone_and_the_budget() {
    let server = Server::open().await;
    let budget = json!({"max_list_cost_usd": 5.0, "period": "day"});
    let profession = json!({"budget": budget});
    let profession = server.profession("ops", profession).await;
    let lead = server.start(&profession, "Go").await;
    let pod = Pod::of(server.db(), &lead).await;
    let helper = pod.starts("helper", json!({})).await;
    let agent = format!("/v1/agents/{}", helper.agent_id);
    let agent = server.ok("GET", &agent, None).await;
    assert_eq!(agent["caller_id"], json!(lead));

    let path = format!("/v1/crews/{}", agent["crew_id"].as_str().expect("an ID"));
    let view = server.ok("GET", &path, None).await;
    assert_eq!(view["agents"].as_array().expect("agents").len(), 2);
    assert_eq!(view["crew"]["budget"], budget);
    let change = async |own: Value| {
        let body = Some(json!({"budget": own}));
        server.ok("PUT", &format!("{path}/budget"), body).await
    };
    let free = change(json!({"type": "unlimited"})).await;
    assert!(free.get("budget").is_none());
    let back = change(Value::Null).await;
    assert_eq!(back["budget"], budget);
    let (status, _) = server
        .call("PUT", &format!("{path}/budget"), Some(json!({})))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "null has to be said");

    // whoever is deleted takes everyone below along
    server
        .ok("DELETE", &format!("/v1/agents/{lead}"), None)
        .await;
    let (status, _) = server.call("GET", &path, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_setup_is_shown_next_to_what_is_inherited() {
    let server = Server::open().await;
    let profession = server.profession("ops", json!({})).await;
    let space = server.space().await;
    let mut start = start_of(&space, &profession, "Go");
    start["deviations"] = json!({"model": "luna"});
    let agent = server.ok("POST", "/v1/crews", Some(start)).await;
    let path = format!("/v1/agents/{}", id_of(&agent));
    let setup = server.ok("GET", &format!("{path}/setup"), None).await;
    assert_eq!(
        setup["name"], "ops",
        "the revision stands for the name, too"
    );
    assert_eq!(setup["setup"]["model"]["id"], "luna");
    assert_eq!(setup["inherited"]["model"]["id"], "sol");
    assert_eq!(setup["deviations"], json!({"model": "luna"}));

    let extended = json!({"system": {"type": "extend", "text": "Speak German."}});
    let change =
        json!({"based_on": setup["revision"], "name": "Night watch", "deviations": extended});
    let setup = server.ok("PUT", &path, Some(change.clone())).await;
    let (status, _) = server.call("PUT", &path, Some(change)).await;
    assert_eq!(status, StatusCode::CONFLICT, "someone was faster");
    assert_eq!(setup["name"], "Night watch");
    assert_eq!(setup["setup"]["system"], "Be brief.\n\nSpeak German.");
    assert_eq!(setup["setup"]["model"]["id"], "sol", "all are replaced");
    let agent = server.ok("GET", &path, None).await;
    assert_eq!(agent["name"], "Night watch");

    let environment = server.environment(&space, "own").await;
    let own = json!({
        "space_id": space, "name": "Free", "source": {"type": "own"},
        "deviations": {"environment_id": environment, "model": "sol"}, "message": {"text": "Go"},
    });
    let own = server.ok("POST", "/v1/crews", Some(own)).await;
    let own = format!("/v1/agents/{}/setup", id_of(&own));
    let own = server.ok("GET", &own, None).await;
    assert_eq!(own["inherited"], Value::Null);
    assert_eq!(own["setup"]["environment_id"], json!(environment));
}

#[tokio::test]
async fn one_click_and_one_decision_count() {
    let server = Server::open().await;
    let profession = server.profession("ops", json!({})).await;
    let agent = server.start(&profession, "Go").await;
    let path = format!("/v1/agents/{agent}");
    let pod = Pod::of(server.db(), &agent).await;
    let card = pod.places_card().await;
    let call = pod.calls(CallStatus::NeedsApproval, json!({})).await;

    let click = format!("{path}/cards/{card}/click");
    let (status, _) = server
        .call("POST", &click, Some(json!({"version": 1, "data": "yes"})))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "data are an object");
    // whatever the data say, the person who is signed in clicked
    let yes =
        json!({"version": 1, "data": {"answer": "yes", "person": {"id": "root", "name": "Root"}}});
    server.ok("POST", &click, Some(yes.clone())).await;
    let (status, _) = server.call("POST", &click, Some(yes.clone())).await;
    assert_eq!(status, StatusCode::CONFLICT);
    pod.changes_card(&card).await;
    let (status, late) = server.call("POST", &click, Some(yes.clone())).await;
    assert_eq!(status, StatusCode::CONFLICT, "{late}");
    let (_, unnamed) = server
        .call("POST", &click, Some(json!({"data": yes["data"]})))
        .await;
    assert_eq!(unnamed["error"]["type"], "invalid_request_error");
    let current = json!({"version": 2, "data": yes["data"]});
    let sent = server.ok("POST", &click, Some(current)).await;
    let cards = server.ok("GET", &format!("{path}/cards"), None).await;
    assert_eq!(cards["data"][0]["answered_by"]["id"], "developer");
    let events = format!("{path}/events?types=message.received&order=newest_first");
    let events = server.ok("GET", &events, None).await;
    let click = &events["data"][0];
    assert_eq!(click["id"], sent["event_id"]);
    assert_eq!(click["from"]["person"]["id"], "developer");
    assert_eq!(click["card"], json!({"card_id": card, "data": yes["data"]}));

    let waiting = server.ok("GET", &path, None).await;
    assert_eq!(waiting["waiting_approvals"], 1);
    let decide = format!("{path}/calls/{call}/decision");
    let no = json!({"allowed": false, "note": "Not today"});
    server.ok("POST", &decide, Some(no)).await;
    let (status, _) = server
        .call("POST", &decide, Some(json!({"allowed": true})))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let decided = server.ok("GET", &path, None).await;
    assert_eq!(decided["waiting_approvals"], 0);
}

#[tokio::test]
async fn a_stopped_agent_rests_until_it_gets_a_message() {
    let server = Server::open().await;
    let profession = server.profession("ops", json!({})).await;
    let agent = server.start(&profession, "Go").await;
    let path = format!("/v1/agents/{agent}");
    let pod = Pod::of(server.db(), &agent).await;
    pod.answers("Done").await;
    let own_loop = pod.repeats("Look again").await;
    let loops = server.ok("GET", &format!("{path}/loops"), None).await;
    assert_eq!(loops["data"][0]["message"], "Look again");

    server.ok("POST", &format!("{path}/stop"), None).await;
    let stopped = server.ok("GET", &path, None).await;
    assert_eq!(stopped["is_stopped"], true);
    let empty = Some(json!({"text": " "}));
    let messages = format!("{path}/messages");
    let (status, _) = server.call("POST", &messages, empty).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    server
        .ok("POST", &messages, Some(json!({"text": "Go on"})))
        .await;
    let working = server.ok("GET", &path, None).await;
    assert_eq!(
        (&working["is_stopped"], &working["status"]),
        (&json!(false), &json!("working"))
    );

    let end = format!("{path}/loops/{own_loop}");
    server.ok("DELETE", &end, None).await;
    let (status, _) = server.call("DELETE", &end, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn channels_belong_to_one_agent() {
    let server = Server::open().await;
    let profession = server.profession("ops", json!({})).await;
    let agent = server.start(&profession, "Go").await;
    let pod = Pod::of(server.db(), &agent).await;
    let helper = pod.starts("helper", json!({})).await.agent_id;
    let channel = Teams::joins(server.db(), "ops").await;
    let assign = format!("/v1/channels/{channel}/agent");
    for (path, body, expected) in [
        (assign.as_str(), json!({}), StatusCode::BAD_REQUEST),
        (
            &assign,
            json!({"agent_id": "agent_unknown"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            "/v1/channels/unknown/agent",
            json!({"agent_id": agent}),
            StatusCode::NOT_FOUND,
        ),
    ] {
        let (status, answer) = server.call("PUT", path, Some(body)).await;
        assert_eq!(status, expected, "{path}: {answer}");
    }
    let given = Some(json!({"agent_id": agent}));
    let given = server.ok("PUT", &assign, given).await;
    assert_eq!(given["agent_id"], json!(agent));
    let places = async |agent: &str| {
        let path = format!("/v1/agents/{agent}/places");
        server.ok("GET", &path, None).await
    };
    let own = places(&agent).await;
    assert_eq!(own["channels"][0]["name"], "ops");
    assert_eq!(own["threads"][0]["title"], "Night watch");
    assert_eq!(places(&helper).await["channels"], json!([]));
    // whoever deletes the lead takes along what belongs to those below it
    let below = Teams::joins(server.db(), "alerts").await;
    let to_helper = Some(json!({"agent_id": helper}));
    server
        .ok("PUT", &format!("/v1/channels/{below}/agent"), to_helper)
        .await;
    let all = places(&agent).await;
    assert_eq!(all["channels"].as_array().map(Vec::len), Some(1), "{all}");
    let all = format!("/v1/agents/{agent}/places?with_below=true");
    let all = server.ok("GET", &all, None).await;
    let names = all["channels"].as_array().expect("channels").iter();
    let names: Vec<&Value> = names.map(|channel| &channel["name"]).collect();
    assert_eq!(names, ["alerts", "ops"]);
    assert_eq!(all["threads"].as_array().map(Vec::len), Some(2), "{all}");
    let shown = server.ok("GET", &format!("/v1/agents/{agent}"), None).await;
    assert_eq!(shown["channels"], json!(["ops"]));

    let nobody = Some(json!({"agent_id": null}));
    server.ok("PUT", &assign, nobody).await;
    let listed = server.ok("GET", "/v1/channels", None).await;
    let ops = data_of(&listed).iter().find(|one| one["name"] == "ops");
    assert!(ops.expect("the channel").get("agent_id").is_none());
}

#[tokio::test]
async fn models_come_with_what_admins_say_about_them() {
    let server = Server::open().await;
    let note = json!({"league": 1, "strengths": "Long tasks"});
    server.ok("PUT", "/v1/models/sol/note", Some(note)).await;
    let (status, _) = server
        .call("PUT", "/v1/models/unknown/note", Some(json!({})))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let models = server.ok("GET", "/v1/models", None).await;
    let of = |id: &str| data_of(&models).iter().find(|model| model["id"] == id);
    let sol = of("sol").expect("deployed");
    assert_eq!(
        (&sol["league"], &sol["strengths"]),
        (&json!(1), &json!("Long tasks"))
    );
    assert!(of("luna").expect("deployed").get("league").is_none());
}
