//! Sessions over HTTP, followed live.

use std::time::Duration;

use axum::http::StatusCode;
use futures::StreamExt;
use serde_json::{Value, json};

use crate::common::Server;

/// The messages of a stream until one fits.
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
        loop {
            let chunk = body.next().await.expect("more").expect("a chunk");
            text.push_str(std::str::from_utf8(&chunk).expect("text"));
            while let Some((message, rest)) = text.split_once("\n\n") {
                let field = |name: &str| {
                    message
                        .lines()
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
        .expect("the message arrives");
    messages
}

#[tokio::test]
async fn a_session_is_followed_live() {
    let server = Server::open().await;
    let deployment = server.deploy().await;
    let start = json!({"deployment_id": deployment, "title": "Try"});
    let session = server.ok("POST", "/v1/sessions", Some(start)).await;
    let path = format!("/v1/sessions/{}", session["id"].as_str().expect("an ID"));
    let stream = format!("{path}/events/stream");

    let follow = read_until(&server, &stream, |_, event| {
        event["type"] == "session.status_idle"
    });
    let say = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let text = "Hello [teams] from=\"admin\"";
        let message = json!({"events": [{"type": "user.message", "content": [{"type": "text", "text": text}]}]});
        server
            .ok("POST", &format!("{path}/events"), Some(message))
            .await
    };
    let (messages, sent) = tokio::join!(follow, say);
    assert_eq!(sent["event_ids"].as_array().expect("a list").len(), 1);
    let answer = messages
        .iter()
        .find(|(_, event)| event["type"] == "agent.message")
        .expect("an answer");
    let answered = answer.1["content"][0]["text"].as_str().expect("text");
    assert!(answered.contains("[user-typed teams]"), "{answered}");
    let preview: String = messages
        .iter()
        .filter(|(kind, _)| kind == "text")
        .filter_map(|(_, value)| value["text"].as_str())
        .collect();
    assert_eq!(preview, answered);

    let seq = answer.1["seq"].as_i64().expect("a number");
    let rest = read_until(&server, &format!("{stream}?after_seq={seq}"), |_, event| {
        event["type"] == "session.status_idle"
    })
    .await;
    assert!(
        rest.iter()
            .filter(|(kind, _)| kind == "event")
            .all(|(_, event)| event["seq"].as_i64() > Some(seq)),
        "a stream goes on where the last one ended"
    );
    let only = server
        .ok("GET", &format!("{path}/events?types=agent.message"), None)
        .await;
    assert_eq!(only["data"].as_array().expect("a list").len(), 1);
}

#[tokio::test]
async fn sessions_are_listed_in_pages_and_end() {
    let server = Server::open().await;
    let deployment = server.deploy().await;
    let mut ids = Vec::new();
    for _ in 0..3 {
        let start = json!({"deployment_id": deployment});
        let session = server.ok("POST", "/v1/sessions", Some(start)).await;
        ids.insert(0, session["id"].clone());
    }
    let first = server.ok("GET", "/v1/sessions?limit=2", None).await;
    let next = first["next_page"].as_str().expect("another page");
    let second = server
        .ok("GET", &format!("/v1/sessions?limit=2&page={next}"), None)
        .await;
    assert!(second.get("next_page").is_none());
    let listed: Vec<Value> = [&first, &second]
        .iter()
        .flat_map(|page| page["data"].as_array().expect("a list"))
        .map(|session| session["id"].clone())
        .collect();
    assert_eq!(listed, ids);

    let path = format!("/v1/sessions/{}", ids[0].as_str().expect("an ID"));
    server.ok("POST", &format!("{path}/archive"), None).await;
    let message =
        json!({"events": [{"type": "user.message", "content": [{"type": "text", "text": "Hi"}]}]});
    let (status, _) = server
        .call("POST", &format!("{path}/events"), Some(message))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    server.ok("DELETE", &path, None).await;
    let (status, _) = server.call("GET", &path, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
