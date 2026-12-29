//! What an agent does with messages, and how its work ends.

use std::{
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::Duration,
};

use serde_json::json;
use switchboard_core::{
    agent::{Agent, AgentStatus, BlockKind},
    content::Block,
    event::EventBody,
    message::NewMessage,
    model::{ModelError, ModelRequest, ModelResponse, ModelStop},
    service::AgentService,
};

use switchboard_engine::EngineConfig;

use crate::common::{Stage, breaks_after, calls, from_person, hangs, latest, latest_raw, says};

#[tokio::test]
async fn a_message_gets_an_answer_and_the_conversation_goes_on() {
    let stage =
        Stage::new(|request| says(&format!("{}: {}", request.messages.len(), latest(request))))
            .await;
    stage.start();
    let echo = stage.profession("echo", json!({"system": "Echo."})).await;
    let agent = stage.begin(&echo, "One").await;
    assert_eq!(stage.rests(&agent).await.status, AgentStatus::Sleeping);
    stage.say(&agent, "Two").await;
    stage.rests(&agent).await;
    assert_eq!(stage.texts(&agent).await, ["1: One", "3: Two"]);
    let crew = stage.db.crew(&agent.crew_id).await.expect("read");
    let usage = crew.expect("the crew").usage;
    assert_eq!(usage.input_tokens, 200);
    assert_eq!(usage.list_cost_usd.micros(), 220);

    let requests = stage.models.requests();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].system.starts_with("Echo.\n\n"));
    assert_eq!(requests[0].system, requests[1].system);
    assert_eq!(requests[0].tools, requests[1].tools);
    let read = latest_raw(&requests[0]);
    assert!(
        read.starts_with("[switchboard:message] via=web from=\"ADA\" person=ada at="),
        "{read}"
    );
    assert_eq!(
        stage.types(&agent).await,
        [
            "message.received",
            "state.working",
            "model.request",
            "agent.text",
            "state.sleeping",
            "message.received",
            "state.working",
            "model.request",
            "agent.text",
            "state.sleeping",
        ]
    );
}

#[tokio::test]
async fn what_the_model_wrote_comes_back_exactly() {
    let stage = Stage::new(|request| match latest(request).as_str() {
        "Go" => calls(&[("no_such_tool", json!({"b": 1, "a": 2}))]),
        text => says(text),
    })
    .await;
    stage.start();
    let agent = stage.lead("Go").await;
    stage.rests(&agent).await;
    let requests = stage.models.requests();
    let Block::ToolUse { input, .. } = &requests[1].messages[1].content[0] else {
        panic!("the call is in the conversation");
    };
    assert_eq!(input.to_string(), r#"{"b":1,"a":2}"#);
    let texts = stage.texts(&agent).await;
    assert!(texts[0].contains("no_such_tool"), "{texts:?}");
}

#[tokio::test]
async fn messages_are_read_between_two_steps() {
    let stage = Stage::new(|request| match latest(request).as_str() {
        "Go" => calls(&[("bash", json!({"command": "sleep 2; echo done"}))]),
        text => says(text),
    })
    .await;
    stage.start();
    let agent = stage.lead("Go").await;
    stage.wait_for(&agent, "call.started").await;
    stage.say(&agent, "And this").await;
    stage.say(&agent, "And that").await;
    stage.crew_rests(&agent).await;
    let read = stage.models.requests();
    let second = latest_raw(&read[1]);
    let position = |words: &str| second.find(words).unwrap_or_else(|| panic!("{second}"));
    assert!(position("And this") < position("And that"), "{second}");
    assert_eq!(second.matches("[switchboard:message]").count(), 2);
    let events = stage.events(&agent).await;
    let unread = events.iter().filter(|event| {
        matches!(event.body, EventBody::MessageReceived { .. }) && event.read_at.is_none()
    });
    assert_eq!(unread.count(), 0);
}

#[tokio::test]
async fn a_stop_ends_the_turn_and_a_message_begins_the_next_one() {
    let stage = Stage::new(|request| match latest(request).as_str() {
        "Work" => hangs(),
        text => says(text),
    })
    .await;
    stage.start();
    let agent = stage.lead("Work").await;
    stage.asked(1).await;
    stage.engine.stop(&agent.id).await.expect("stopped");
    let now = stage.rests(&agent).await;
    assert!(now.is_stopped);
    stage.say(&agent, "Something else").await;
    let now = stage.rests(&agent).await;
    assert!(!now.is_stopped);
    assert_eq!(stage.texts(&agent).await, ["Something else"]);
    // the interrupted request counts with an estimate
    let crew = stage.db.crew(&agent.crew_id).await.expect("read");
    let usage = crew.expect("the crew").usage;
    assert!(usage.input_tokens > 100, "{usage:?}");
    assert!(usage.list_cost_usd.micros() > 110, "{usage:?}");
}

#[tokio::test]
async fn failures_are_retried_and_final_ones_block_the_agent() {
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
    let echo = stage.profession("echo", json!({})).await;
    let flaky = stage.begin(&echo, "Flaky").await;
    let broken = stage.begin(&echo, "Broken").await;
    let evil = stage.begin(&echo, "Evil").await;
    assert_eq!(stage.rests(&flaky).await.status, AgentStatus::Sleeping);
    assert!(stage.types(&flaky).await.contains(&"problem"));
    assert_eq!(stage.texts(&flaky).await, ["Flaky"]);
    assert_eq!(stage.is_blocked(&broken).await, BlockKind::ModelFailed);
    assert_eq!(stage.is_blocked(&evil).await, BlockKind::Refused);
    assert!(stage.texts(&evil).await.is_empty());
    // a message lets it try again
    stage.say(&broken, "Better").await;
    let now = stage.rests(&broken).await;
    assert_eq!((now.status, now.blocked), (AgentStatus::Sleeping, None));
    assert_eq!(stage.texts(&broken).await, ["Better"]);
}

fn limited() -> ModelError {
    ModelError::RateLimited {
        retry_after: None,
        code: "429".into(),
        message: "Too many tokens per minute.".into(),
    }
}

/// The problems in an agent's log: what its readers were told, and whether another try followed.
async fn problems(stage: &Stage, agent: &Agent) -> Vec<(String, bool)> {
    let problem = |body| match body {
        EventBody::Problem {
            message, retrying, ..
        } => Some((message, retrying)),
        _ => None,
    };
    let log = stage.log(agent).await;
    log.into_iter().filter_map(problem).collect()
}

#[tokio::test]
async fn a_request_waits_at_a_rate_limit_and_says_so_once() {
    static TRIES: AtomicUsize = AtomicUsize::new(0);
    let stage = Stage::new(|request| match latest(request).as_str() {
        "Limited" if TRIES.fetch_add(1, Ordering::SeqCst) < 2 => Err(limited()),
        text => says(text),
    })
    .await;
    stage.start();
    let agent = stage.lead("Limited").await;
    assert_eq!(stage.rests(&agent).await.status, AgentStatus::Sleeping);
    assert_eq!(stage.texts(&agent).await, ["Limited"]);
    assert_eq!(stage.models.requests().len(), 3);
    let told =
        "the model's rate limit is reached: Too many tokens per minute. (429); next try in 2 s";
    assert_eq!(problems(&stage, &agent).await, [(told.to_owned(), true)]);
}

#[tokio::test]
async fn the_patience_with_a_busy_provider_ends_and_blocks_the_agent() {
    // The patience begins with the first refusal and is shorter than the first pause of two seconds: the second
    // refusal ends it, however slow the machine is.
    let impatient = EngineConfig {
        model_patience: Duration::from_secs(1),
        ..EngineConfig::default()
    };
    let stage = Stage::with_config(impatient, |_| Err(limited())).await;
    stage.start();
    let agent = stage.lead("Hello").await;
    assert_eq!(stage.is_blocked(&agent).await, BlockKind::ModelFailed);
    let limit = "the model's rate limit is reached: Too many tokens per minute. (429)";
    let block = stage.agent(&agent.id).await.blocked.expect("a block");
    let gave_up = format!("{limit}; refused 2 times in ");
    assert!(block.reason.starts_with(&gave_up), "{}", block.reason);
    assert_eq!(
        problems(&stage, &agent).await,
        [
            (format!("{limit}; next try in 2 s"), true),
            (block.reason, false)
        ]
    );
}

#[tokio::test]
async fn a_database_that_fails_for_a_moment_does_not_end_the_turn() {
    let stage = Stage::new(|request| says(&latest(request))).await;
    let agent = stage.lead("Hello").await;
    let rename = async |from: &str, to: &str| {
        let statement = format!("alter table {from} rename to {to}");
        let pool = stage.db.pool();
        let renamed = sqlx::query(sqlx::AssertSqlSafe(statement))
            .execute(pool)
            .await;
        renamed.expect("renamed");
    };
    rename("transcript", "transcript_away").await;
    stage.start();
    tokio::time::sleep(Duration::from_secs(1)).await;
    rename("transcript_away", "transcript").await;
    assert_eq!(stage.rests(&agent).await.status, AgentStatus::Sleeping);
    assert_eq!(stage.texts(&agent).await, ["Hello"]);
}

#[tokio::test]
async fn an_image_the_provider_refuses_does_not_spoil_the_conversation() {
    let stage = Stage::new(|request| {
        let blocks = request.messages.iter().flat_map(|message| &message.content);
        let mut images = blocks.filter(|block| matches!(block, Block::Image { .. }));
        if images.next().is_some() {
            return Err(ModelError::Invalid("Could not process image".into()));
        }
        says(&latest(request))
    })
    .await;
    stage.start();
    let agent = stage.lead("Hello").await;
    let image = stage
        .engine
        .put_file("a.png", "image/png", b"\x89PNG\r\n\x1a\n");
    let message = NewMessage {
        file_ids: vec![image.await.expect("stored").id],
        ..from_person("What is this?")
    };
    stage.engine.send(&agent.id, message).await.expect("sent");
    let text = stage.hears(&agent, "What is this?").await;
    assert!(text.contains("the model provider refused"), "{text}");
    assert_eq!(stage.rests(&agent).await.status, AgentStatus::Sleeping);
}

#[tokio::test]
async fn an_answer_that_never_ends_blocks_the_agent() {
    let stage = Stage::new(|request| {
        let read = latest(request);
        let text = match read.as_str() {
            "Better" => return says("Better"),
            _ if request.messages[0].text().contains("Silent") => "",
            _ => "and so on",
        };
        let mut answer = says(text)?;
        answer.stop = ModelStop::MaxTokens;
        if text.is_empty() {
            answer.content.clear();
        }
        Ok(answer)
    })
    .await;
    stage.start();
    let echo = stage.profession("echo", json!({})).await;
    for text in ["Endless", "Silent"] {
        let before = stage.models.requests().len();
        let agent = stage.begin(&echo, text).await;
        assert_eq!(stage.is_blocked(&agent).await, BlockKind::ModelFailed);
        assert_eq!(stage.models.requests().len() - before, 6, "{text}");
        stage.say(&agent, "Better").await;
        stage.hears(&agent, "Better").await;
        assert_eq!(stage.rests(&agent).await.status, AgentStatus::Sleeping);
    }
}

#[tokio::test]
async fn interrupted_answers_count() {
    static TRIES: AtomicUsize = AtomicUsize::new(0);
    let stage = Stage::new(|request| match latest(request).as_str() {
        "Flaky" if TRIES.fetch_add(1, Ordering::SeqCst) == 0 => breaks_after(&"word ".repeat(400)),
        "Work" => hangs(),
        text => says(text),
    })
    .await;
    let first = stage.start();
    let agent = stage.lead("Flaky").await;
    assert_eq!(stage.rests(&agent).await.status, AgentStatus::Sleeping);
    let broken = stage.usage(&agent).await;
    // 10 of the answer that arrived, and a token for four of the 2000 characters before
    assert_eq!(broken.output_tokens, 510);

    // the pod shuts down in the middle of an answer
    stage.say(&agent, "Work").await;
    stage.asked(3).await;
    stage.shutdown.cancel();
    first.await.expect("it ends by itself");
    let drained = stage.usage(&agent).await;
    let more = drained.list_cost_usd.micros() - broken.list_cost_usd.micros();
    assert!(more > 100, "{drained:?}");
}

#[tokio::test]
async fn images_stay_when_a_request_is_refused_for_another_reason() {
    fn has_image(request: &ModelRequest) -> bool {
        let mut blocks = request.messages.iter().flat_map(|message| &message.content);
        blocks.any(|block| matches!(block, Block::Image { .. }))
    }
    static IS_BROKEN: AtomicBool = AtomicBool::new(true);
    let stage = Stage::new(|request| {
        if IS_BROKEN.load(Ordering::SeqCst) {
            return Err(ModelError::Invalid("a tool's name is not allowed".into()));
        }
        says(if has_image(request) {
            "I see it"
        } else {
            "I see nothing"
        })
    })
    .await;
    stage.start();
    let image = stage
        .engine
        .put_file("a.png", "image/png", b"\x89PNG\r\n\x1a\n");
    let agent = stage.profession("lead", json!({})).await;
    let message = NewMessage {
        file_ids: vec![image.await.expect("stored").id],
        ..from_person("What is this?")
    };
    let agent = stage.begin_with(&agent, message).await;
    assert_eq!(stage.is_blocked(&agent).await, BlockKind::ModelFailed);
    let asked: Vec<bool> = stage.models.requests().iter().map(has_image).collect();
    assert_eq!(asked, [true, false]);
    IS_BROKEN.store(false, Ordering::SeqCst);
    stage.say(&agent, "And now?").await;
    stage.hears(&agent, "I see").await;
    assert_eq!(stage.texts(&agent).await, ["I see it"]);
}
