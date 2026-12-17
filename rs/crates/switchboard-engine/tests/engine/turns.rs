//! Turns, pauses, interrupts and failures.

use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

use crate::common::{Stage, calls, hangs, latest, says};
use serde_json::json;
use switchboard_core::{
    content::{Block, ContentBlock, Source},
    event::{Confirmation, EventBody, IncomingEvent, StopReason},
    model::{ModelError, ModelResponse, ModelStop},
    service::{NewSession, SessionService},
};

#[tokio::test]
async fn a_message_gets_an_answer_and_the_conversation_goes_on() {
    let stage =
        Stage::new(|request| says(&format!("{}: {}", request.messages.len(), latest(request))))
            .await;
    stage.start();
    let deployment = stage
        .deploy(
            json!({"name": "echo", "model": {"id": "big"}, "system": "Echo."}),
            json!({"initial_message": [{"type": "text", "text": "Hello."}]}),
        )
        .await;
    let session = stage.begin(&deployment, "One").await;
    assert_eq!(stage.idle(&session).await, StopReason::EndTurn);
    stage.say(&session, "Two").await;
    stage.wait_for(&session, "agent.message").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(stage.idle(&session).await, StopReason::EndTurn);
    assert_eq!(stage.messages(&session).await, ["1: Hello.\nOne", "3: Two"]);
    let now = stage.session(&session).await;
    assert_eq!(now.usage.input_tokens, 200);
    assert_eq!(now.usage.list_cost_usd.micros(), 220);
    let requests = stage.models.requests.lock().expect("no panic");
    assert!(requests[0].system.starts_with("Echo."));
    assert!(requests[0].tools.is_empty());
}

#[tokio::test]
async fn a_custom_tool_pauses_the_session_until_its_result_arrives() {
    let stage = Stage::new(|request| match latest(request).as_str() {
        "Go" => calls(&[("ask", json!({"b": 1, "a": 2})), ("ask", json!({}))]),
        results => says(results),
    })
    .await;
    stage.start();
    let tool = json!({"type": "custom", "name": "ask", "description": "Asks", "input_schema": {"type": "object"}});
    let deployment = stage
        .deploy(
            json!({"name": "a", "model": {"id": "big"}, "tools": [tool]}),
            json!({}),
        )
        .await;
    let session = stage.begin(&deployment, "Go").await;
    let StopReason::RequiresAction { event_ids } = stage.idle(&session).await else {
        panic!("the session should wait");
    };
    assert_eq!(event_ids.len(), 2);
    // a message does not wake it; the results do, once all are there
    stage.say(&session, "Are you there?").await;
    for (index, id) in event_ids.iter().enumerate() {
        let result = IncomingEvent::CustomToolResult {
            custom_tool_use_id: id.clone(),
            content: vec![ContentBlock::text(format!("result {index}"))],
            is_error: false,
        };
        stage
            .engine
            .send(&session.id, vec![result])
            .await
            .expect("sent");
    }
    stage.wait_for(&session, "agent.message").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(stage.idle(&session).await, StopReason::EndTurn);
    assert_eq!(
        stage.messages(&session).await,
        ["result 0\nresult 1", "Are you there?"]
    );
    // the model's own words come back exactly, with keys in their order
    let requests = stage.models.requests.lock().expect("no panic");
    let Block::ToolUse { input, .. } = &requests[1].messages[1].content[0] else {
        panic!("the call is in the conversation");
    };
    assert_eq!(input.to_string(), r#"{"b":1,"a":2}"#);
}

#[tokio::test]
async fn an_interrupt_ends_the_turn_and_waiting_messages_begin_the_next_one() {
    let stage = Stage::new(|request| match latest(request).as_str() {
        "Work" => hangs(),
        text => says(text),
    })
    .await;
    stage.start();
    let deployment = stage
        .deploy(json!({"name": "a", "model": {"id": "big"}}), json!({}))
        .await;
    let session = stage.begin(&deployment, "Work").await;
    stage.asked(1).await;
    let stop = IncomingEvent::Interrupt {};
    let other = IncomingEvent::Message {
        content: vec![ContentBlock::text("Something else")],
    };
    stage
        .engine
        .send(&session.id, vec![stop, other])
        .await
        .expect("sent");
    stage.wait_for(&session, "agent.message").await;
    assert_eq!(stage.idle(&session).await, StopReason::EndTurn);
    assert_eq!(stage.messages(&session).await, ["Something else"]);
    // the interrupted request counts with an estimate: one token for "Work"
    let usage = stage.session(&session).await.usage;
    assert_eq!((usage.input_tokens, usage.output_tokens), (101, 10));
    assert_eq!(usage.list_cost_usd.micros(), 111);
}

#[tokio::test]
async fn an_interrupt_while_results_are_missing_gives_the_calls_up() {
    let stage = Stage::new(|request| match latest(request).as_str() {
        "Go" => calls(&[("ask", json!({}))]),
        text => says(text),
    })
    .await;
    stage.start();
    let tool = json!({"type": "custom", "name": "ask", "description": "", "input_schema": {"type": "object"}});
    let deployment = stage
        .deploy(
            json!({"name": "a", "model": {"id": "big"}, "tools": [tool]}),
            json!({}),
        )
        .await;
    let session = stage.begin(&deployment, "Go").await;
    let StopReason::RequiresAction { event_ids } = stage.idle(&session).await else {
        panic!("the session should wait");
    };
    stage
        .engine
        .send(&session.id, vec![IncomingEvent::Interrupt {}])
        .await
        .expect("sent");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(stage.idle(&session).await, StopReason::EndTurn);
    let late = IncomingEvent::CustomToolResult {
        custom_tool_use_id: event_ids[0].clone(),
        content: Vec::new(),
        is_error: false,
    };
    assert!(stage.engine.send(&session.id, vec![late]).await.is_err());
    stage.say(&session, "Go on").await;
    stage.wait_for(&session, "agent.message").await;
    assert_eq!(stage.messages(&session).await, ["Go on"]);
}

#[tokio::test]
async fn failures_are_retried_and_final_ones_stop_the_session() {
    static TRIES: AtomicUsize = AtomicUsize::new(0);
    let stage = Stage::new(|request| match latest(request).as_str() {
        "Flaky" if TRIES.fetch_add(1, Ordering::SeqCst) == 0 => Err(ModelError::Overloaded),
        "Broken" => Err(ModelError::Invalid("no such thing".into())),
        "Evil" => Ok(ModelResponse {
            stop: ModelStop::Refusal { explanation: None },
            ..says("I would")?
        }),
        text => says(text),
    })
    .await;
    stage.start();
    let deployment = stage
        .deploy(json!({"name": "a", "model": {"id": "big"}}), json!({}))
        .await;
    let flaky = stage.begin(&deployment, "Flaky").await;
    let broken = stage.begin(&deployment, "Broken").await;
    let evil = stage.begin(&deployment, "Evil").await;
    assert_eq!(stage.idle(&flaky).await, StopReason::EndTurn);
    assert!(stage.types(&flaky).await.contains(&"session.error"));
    assert_eq!(stage.idle(&broken).await, StopReason::RetriesExhausted);
    assert_eq!(
        stage.idle(&evil).await,
        StopReason::Refusal { explanation: None }
    );
    assert!(stage.messages(&evil).await.is_empty());
}

#[tokio::test]
async fn a_budget_stops_the_session_and_needs_a_price() {
    let stage = Stage::new(|_| calls(&[("nothing", json!({}))])).await;
    stage.start();
    let budget = json!({"budget": {"max_list_cost_usd": 0.0005}});
    let deployment = stage
        .deploy(json!({"name": "a", "model": {"id": "big"}}), budget.clone())
        .await;
    let session = stage.begin(&deployment, "Go").await;
    assert_eq!(stage.idle(&session).await, StopReason::BudgetReached);
    assert_eq!(
        stage.session(&session).await.usage.list_cost_usd.micros(),
        550
    );

    let free = stage
        .deploy(json!({"name": "b", "model": {"id": "free"}}), budget)
        .await;
    let refused = stage
        .engine
        .create_session(switchboard_core::service::NewSession {
            deployment_id: free,
            ..Default::default()
        })
        .await;
    assert!(refused.is_err());
}

#[tokio::test]
async fn a_long_conversation_is_summarised() {
    let stage = Stage::new(|request| {
        let latest = latest(request);
        if latest.contains("[switchboard:compaction]") {
            return says("The task is X.");
        }
        let mut answer = says(if latest.contains("The task is X.") {
            "after"
        } else {
            "before"
        })?;
        answer.usage.input_tokens = if request.messages.len() > 1 { 100 } else { 900 };
        Ok(answer)
    })
    .await;
    stage.start();
    let deployment = stage
        .deploy(json!({"name": "a", "model": {"id": "small"}}), json!({}))
        .await;
    let session = stage.begin(&deployment, "One").await;
    stage.idle(&session).await;
    stage.say(&session, "Two").await;
    stage
        .wait_for(&session, "agent.thread_context_compacted")
        .await;
    stage.idle(&session).await;
    assert_eq!(stage.messages(&session).await, ["before", "after"]);
    let requests = stage.models.requests.lock().expect("no panic");
    let last = requests.last().expect("a request");
    assert_eq!(last.messages.len(), 1);
    assert!(last.messages[0].text().ends_with("Two"));
}

#[tokio::test]
async fn another_pod_goes_on_and_repeats_no_call() {
    let stage = Stage::new(|request| match latest(request).as_str() {
        "Go" => calls(&[("bash", json!({"command": "sleep 60"}))]),
        text => says(text),
    })
    .await;
    let deployment = stage
        .deploy(
            json!({"name": "a", "model": {"id": "big"}, "tools": [{"type": "agent_toolset_20260401"}]}),
            json!({}),
        )
        .await;
    let first = stage.start();
    let session = stage.begin(&deployment, "Go").await;
    stage.wait_for(&session, "agent.tool_use").await;
    // the pod dies while the command runs; its lease ends
    tokio::time::sleep(Duration::from_secs(3)).await;
    first.abort();
    sqlx::query("update sessions set lease_until = now() - interval '1 second'")
        .execute(stage.test_db.db.pool())
        .await
        .expect("the lease ends");
    tokio::spawn(stage.other_engine().run(stage.shutdown.clone()));
    assert_eq!(stage.idle(&session).await, StopReason::EndTurn);
    let messages = stage.messages(&session).await;
    assert!(
        messages[0].contains("interrupted by a restart"),
        "{messages:?}"
    );
    stage
        .engine
        .delete_session(&session.id)
        .await
        .expect("deleted");
}

#[tokio::test]
async fn a_person_decides_about_calls_that_need_it() {
    let stage = Stage::new(|request| match latest(request).as_str() {
        "Go" => calls(&[
            ("bash", json!({"command": "echo one"})),
            ("bash", json!({"command": "echo two"})),
        ]),
        text => says(text),
    })
    .await;
    stage.start();
    let toolset = json!({
        "type": "agent_toolset_20260401",
        "default_config": {"permission_policy": {"type": "always_ask"}},
    });
    let deployment = stage
        .deploy(
            json!({"name": "a", "model": {"id": "big"}, "tools": [toolset]}),
            json!({}),
        )
        .await;
    let session = stage.begin(&deployment, "Go").await;
    let StopReason::RequiresAction { event_ids } = stage.idle(&session).await else {
        panic!("the session should wait");
    };
    let decide = |id: &str, result, deny_message: Option<&str>| IncomingEvent::ToolConfirmation {
        tool_use_id: id.to_owned(),
        result,
        deny_message: deny_message.map(str::to_owned),
    };
    let decisions = vec![
        decide(&event_ids[0], Confirmation::Allow, None),
        decide(&event_ids[1], Confirmation::Deny, Some("not now")),
    ];
    stage
        .engine
        .send(&session.id, decisions)
        .await
        .expect("sent");
    stage.wait_for(&session, "agent.message").await;
    stage.idle(&session).await;
    let messages = stage.messages(&session).await;
    assert_eq!(messages, ["one\nA person did not allow this call: not now"]);
    stage
        .engine
        .delete_session(&session.id)
        .await
        .expect("deleted");
}

#[tokio::test]
async fn subagents_work_side_by_side_and_remember() {
    let stage = Stage::new(|request| {
        let text = latest(request);
        if request.system.starts_with("Review.") {
            return says(&format!("reviewed {text} ({})", request.messages.len()));
        }
        match text.as_str() {
            "Go" => calls(&[
                (
                    "start_subagent",
                    json!({"agent": "reviewer", "prompt": "draft one"}),
                ),
                (
                    "start_subagent",
                    json!({"agent": "reviewer", "prompt": "draft two"}),
                ),
                ("consult_advisor", json!({"question": "Sure?"})),
            ]),
            text if text.contains("<conversation>") => says("Yes."),
            text if text.contains("draft one") && text.contains("draft two") => {
                let id = text
                    .split("[subagent ")
                    .nth(1)
                    .and_then(|rest| rest.split(']').next());
                calls(&[(
                    "message_subagent",
                    json!({"subagent_id": id, "prompt": "more"}),
                )])
            }
            text => says(text),
        }
    })
    .await;
    stage.start();
    let reviewer = json!({"name": "reviewer", "model": {"id": "big"}, "system": "Review."});
    stage.deploy(reviewer, json!({})).await;
    let agents = stage.test_db.db.agents(false).await.expect("agents");
    let lead = json!({
        "name": "lead", "model": {"id": "big"},
        "multiagent": {"subagents": [{"id": agents[0].id}], "advisor": {"id": "big"}},
    });
    let deployment = stage.deploy(lead, json!({})).await;
    let session = stage.begin(&deployment, "Go").await;
    assert_eq!(stage.idle(&session).await, StopReason::EndTurn);
    let messages = stage.messages(&session).await;
    assert!(messages[0].ends_with("reviewed more (3)"), "{messages:?}");
    let events = stage.events(&session).await;
    let threads: std::collections::HashSet<_> = events
        .iter()
        .filter_map(|event| event.session_thread_id.clone())
        .collect();
    assert_eq!(threads.len(), 2);
    let advice = events.iter().any(|event| {
        matches!(&event.body, EventBody::AgentToolResult { content, .. } if content[0].as_text() == Some("Yes."))
    });
    assert!(advice);
}

#[tokio::test]
async fn a_message_the_model_cannot_take_ends_the_turn() {
    // the summary itself works, but the long message stays unanswered and as long as it is
    let stage = Stage::new(|request| match latest(request) {
        text if text.contains("<conversation>") => says("The user sent something long."),
        text if text.contains("LONG") => Err(ModelError::ContextTooLong),
        text => says(&text),
    })
    .await;
    stage.start();
    let deployment = stage
        .deploy(json!({"name": "a", "model": {"id": "big"}}), json!({}))
        .await;
    let session = stage.begin(&deployment, "Hello").await;
    stage.wait_for(&session, "agent.message").await;
    stage.idle(&session).await;
    stage.say(&session, "LONG").await;
    let EventBody::Error { error } = stage.wait_for(&session, "session.error").await.body else {
        panic!("an error");
    };
    assert!(error.message.contains("too long"), "{}", error.message);
    assert_eq!(stage.idle(&session).await, StopReason::RetriesExhausted);
    let asked = stage.models.requests.lock().expect("no panic").len();
    assert!(asked <= 5, "{asked} requests");
    // a later message gets an answer: the long one is summarised with the rest
    stage.say(&session, "Never mind").await;
    for _ in 0..100 {
        if stage.messages(&session).await.len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(stage.idle(&session).await, StopReason::EndTurn);
    assert!(stage.messages(&session).await[1].ends_with("Never mind"));
}

#[tokio::test]
async fn summaries_that_are_of_no_use_count_as_well() {
    let stage = Stage::new(|request| match latest(request) {
        text if text.contains("<conversation>") => says("A summary."),
        // calls a tool instead of writing the summary
        text if text.contains("[switchboard:compaction]") => calls(&[("bash", json!({}))]),
        text if text == "TOO MUCH" => Err(ModelError::ContextTooLong),
        text => says(&text),
    })
    .await;
    stage.start();
    let deployment = stage
        .deploy(json!({"name": "a", "model": {"id": "big"}}), json!({}))
        .await;
    let session = stage.begin(&deployment, "Hello").await;
    stage.wait_for(&session, "agent.message").await;
    stage.idle(&session).await;
    stage.say(&session, "TOO MUCH").await;
    stage
        .wait_for(&session, "agent.thread_context_compacted")
        .await;
    stage.idle(&session).await;
    // the greeting, the useless summary, the real one and the answer
    assert_eq!(
        stage.session(&session).await.usage.list_cost_usd.micros(),
        4 * 110
    );
}

#[tokio::test]
async fn a_database_that_fails_for_a_moment_does_not_end_the_turn() {
    let stage = Stage::new(|request| says(&latest(request))).await;
    let deployment = stage
        .deploy(json!({"name": "a", "model": {"id": "big"}}), json!({}))
        .await;
    let session = stage.begin(&deployment, "Hello").await;
    let rename = async |from: &str, to: &str| {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "alter table {from} rename to {to}"
        )))
        .execute(stage.test_db.db.pool())
        .await
        .expect("renamed");
    };
    rename("threads", "threads_away").await;
    stage.start();
    tokio::time::sleep(Duration::from_secs(1)).await;
    rename("threads_away", "threads").await;
    assert_eq!(stage.idle(&session).await, StopReason::EndTurn);
    assert_eq!(stage.messages(&session).await, ["Hello"]);
}

#[tokio::test]
async fn an_image_the_provider_refuses_does_not_spoil_the_session() {
    let stage = Stage::new(|request| {
        let has_image = request
            .messages
            .iter()
            .flat_map(|message| &message.content)
            .any(|block| matches!(block, Block::Image { .. }));
        if has_image {
            return Err(ModelError::Invalid("Could not process image".into()));
        }
        says(&latest(request))
    })
    .await;
    stage.start();
    let deployment = stage
        .deploy(json!({"name": "a", "model": {"id": "big"}}), json!({}))
        .await;
    let image = ContentBlock::Image {
        source: Source::Base64 {
            media_type: "image/png".into(),
            data: "iVBORw0KGgo=".into(),
        },
    };
    let session = stage
        .engine
        .create_session(NewSession {
            deployment_id: deployment,
            first_message: vec![image, ContentBlock::text("What is this?")],
            ..NewSession::default()
        })
        .await
        .expect("a session");
    assert_eq!(stage.idle(&session).await, StopReason::EndTurn);
    let messages = stage.messages(&session).await;
    assert!(
        messages[0].contains("the model provider refused"),
        "{messages:?}"
    );
    assert!(messages[0].contains("What is this?"), "{messages:?}");
}
