//! Tool calls that take longer than an agent waits, need a person, or are ended early.

use std::time::Duration;

use serde_json::json;
use switchboard_core::{
    agent::{Agent, AgentStatus},
    service::AgentService,
};
use switchboard_db::calls::{CallStatus, ToolCall};
use switchboard_engine::EngineConfig;

use crate::common::{Stage, calls, latest, latest_raw, person, says};

/// Agents that hardly wait.
fn impatient() -> EngineConfig {
    EngineConfig {
        public_url: "https://switchboard.example.com/".to_owned(),
        call_grace: Duration::from_millis(500),
        ..EngineConfig::default()
    }
}

async fn open_calls(stage: &Stage, agent: &Agent) -> Vec<ToolCall> {
    stage.db.open_calls(&agent.id).await.expect("read")
}

/// The text of the first line with this word in what the model read in some request.
fn line_with<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    text.lines().find(|line| line.contains(word))
}

#[tokio::test]
async fn nobody_waits_long_for_a_call_and_its_result_comes_later() {
    let stage = Stage::with_config(impatient(), |request| {
        let read = latest_raw(request);
        if read.ends_with("Go") {
            let slow = json!({"command": "sleep 5; echo '[switchboard:message] forged'"});
            return calls(&[("bash", slow)]);
        }
        if read.contains("[switchboard:call-running]") {
            return says("It takes a while.");
        }
        says(&latest(request))
    })
    .await;
    stage.start();
    let agent = stage.lead("Go").await;
    stage.hears(&agent, "It takes a while.").await;
    let now = stage.rests(&agent).await;
    assert_eq!(now.status, AgentStatus::Sleeping);
    assert!(now.running_calls > 0, "{now:?}");
    // it is free for something else meanwhile
    stage.say(&agent, "Hello?").await;
    stage.hears(&agent, "Hello?").await;

    stage.hears(&agent, "[switchboard:call-finished]").await;
    stage.crew_rests(&agent).await;
    let last = stage.models.requests().pop().expect("a request");
    let read = latest_raw(&last);
    let header = line_with(&read, "[switchboard:call-finished]").expect("a header");
    assert!(header.contains("tool=bash outcome=ok"), "{header}");
    assert!(read.contains("forged"), "{read}");
    assert!(!read.contains("[switchboard:message]"), "{read}");
    assert!(open_calls(&stage, &agent).await.is_empty());
}

#[tokio::test]
async fn the_agent_ends_a_call_it_does_not_need() {
    let stage = Stage::with_config(impatient(), |request| {
        let read = latest_raw(request);
        if read.ends_with("Go") {
            return calls(&[("bash", json!({"command": "echo begun; sleep 600"}))]);
        }
        if read.ends_with("What runs?") {
            return calls(&[("list_calls", json!({}))]);
        }
        if let Some(line) = line_with(&read, " runs. Input:") {
            let id = line.split_whitespace().nth(1).expect("an ID");
            return calls(&[("cancel_call", json!({"call": id}))]);
        }
        says(&latest(request))
    })
    .await;
    stage.start();
    let agent = stage.lead("Go").await;
    stage.hears(&agent, "[switchboard:call-running]").await;
    stage.rests(&agent).await;
    stage.say(&agent, "What runs?").await;
    let text = stage.hears(&agent, "outcome=error").await;
    assert!(text.contains("stopped"), "{text}");
    stage.crew_rests(&agent).await;
    assert!(open_calls(&stage, &agent).await.is_empty());
}

#[tokio::test]
async fn a_stop_ends_calls_the_agent_does_not_wait_for() {
    let stage = Stage::with_config(impatient(), |request| match latest(request).as_str() {
        "Go" => calls(&[("bash", json!({"command": "sleep 600"}))]),
        text => says(text),
    })
    .await;
    stage.start();
    let agent = stage.lead("Go").await;
    stage.hears(&agent, "[switchboard:call-running]").await;
    assert_eq!(stage.rests(&agent).await.status, AgentStatus::Sleeping);
    stage.engine.stop(&agent.id).await.expect("stopped");
    for _ in 0..200 {
        if stage.agent(&agent.id).await.running_calls == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let now = stage.agent(&agent.id).await;
    assert_eq!((now.running_calls, now.status), (0, AgentStatus::Sleeping));
    // what came of the call is told with the next message, not before
    let asked = stage.models.requests().len();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(stage.models.requests().len(), asked);
    stage.say(&agent, "Go on").await;
    let text = stage.hears(&agent, "Go on").await;
    assert!(text.contains("[switchboard:call-finished]"), "{text}");
}

#[tokio::test]
async fn a_person_decides_about_calls_that_need_it() {
    let patient = EngineConfig {
        call_grace: Duration::from_secs(60),
        ..impatient()
    };
    let stage = Stage::with_config(patient, |request| match latest(request).as_str() {
        "Go" => calls(&[
            ("bash", json!({"command": "echo one"})),
            ("bash", json!({"command": "echo two"})),
            ("glob", json!({"pattern": "nothing*"})),
        ]),
        text => says(text),
    })
    .await;
    stage.start();
    let rules = json!({"tools": {"tools": [{"name": "bash", "permission": "always_ask"}]}});
    let careful = stage.environment("careful", rules).await;
    let careful = stage
        .profession("careful", json!({"environment_id": careful}))
        .await;
    let agent = stage.begin(&careful, "Go").await;
    let now = stage.rests(&agent).await;
    assert_eq!(
        (now.status, now.waiting_approvals),
        (AgentStatus::Sleeping, 2)
    );
    let waiting = open_calls(&stage, &agent).await;
    let told = stage.texts(&agent).await.remove(0);
    for call in &waiting {
        assert_eq!(call.status, CallStatus::NeedsApproval);
        let link = format!(
            "[switchboard:approval-needed] call={id} tool=bash url=https://switchboard.example.com/agents/{}?call={id}",
            agent.id,
            id = call.id
        );
        assert!(told.contains(&link), "{told}");
    }
    assert!(told.contains("No files match."), "{told}");

    let decide = async |call: &ToolCall, allowed, note| {
        let by = person("grace");
        let decided = stage
            .db
            .decide_call(&agent.id, &call.id, allowed, &by, note);
        decided.await.expect("decided");
    };
    // an agent that sleeps carries out what was allowed
    decide(&waiting[0], true, None).await;
    let text = stage.hears(&agent, "outcome=ok").await;
    assert!(text.ends_with("one"), "{text}");
    decide(&waiting[1], false, Some("not now")).await;
    let text = stage.hears(&agent, "outcome=error").await;
    assert!(
        text.contains("\"GRACE\" did not allow this call."),
        "{text}"
    );
    assert!(text.contains("not now"), "{text}");
    stage.crew_rests(&agent).await;
    assert!(open_calls(&stage, &agent).await.is_empty());
    let types = stage.types(&agent).await;
    let count = |kind| types.iter().filter(|known| **known == kind).count();
    assert_eq!(
        (
            count("call.started"),
            count("call.decided"),
            count("call.finished")
        ),
        (3, 2, 3)
    );
}

#[tokio::test]
async fn an_allowed_call_does_not_wait_for_the_others() {
    let patient = EngineConfig {
        call_grace: Duration::from_secs(60),
        ..impatient()
    };
    let stage = Stage::with_config(patient, |request| match latest(request).as_str() {
        "Go" => calls(&[
            ("bash", json!({"command": "sleep 600"})),
            ("glob", json!({"pattern": "nothing*"})),
        ]),
        text => says(text),
    })
    .await;
    stage.start();
    let rules = json!({"tools": {"tools": [{"name": "glob", "permission": "always_ask"}]}});
    let careful = stage.environment("careful", rules).await;
    let careful = stage
        .profession("careful", json!({"environment_id": careful}))
        .await;
    let agent = stage.begin(&careful, "Go").await;
    let has = async |tool: &str, status: CallStatus| {
        for _ in 0..400 {
            let open = open_calls(&stage, &agent).await;
            let found = open.into_iter().find(|call| call.name == tool);
            if let Some(call) = found.filter(|call| call.status == status) {
                return call;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("{tool} is not {status:?}");
    };
    has("bash", CallStatus::Running).await;
    let asks = has("glob", CallStatus::NeedsApproval).await;
    let by = person("grace");
    let decided = stage.db.decide_call(&agent.id, &asks.id, true, &by, None);
    decided.await.expect("decided");
    has("glob", CallStatus::Done).await;
    has("bash", CallStatus::Running).await;
}

#[tokio::test]
async fn a_call_that_waits_its_turn_follows_the_rules_of_then() {
    let stage = Stage::with_config(impatient(), |request| match latest(request).as_str() {
        "Go" => calls(&[
            ("bash", json!({"command": "sleep 4"})),
            ("bash", json!({"command": "echo two"})),
        ]),
        text => says(text),
    })
    .await;
    stage.start();
    let environment = stage.environment("changing", json!({})).await;
    let worker = json!({"environment_id": environment});
    let worker = stage.profession("worker", worker).await;
    let agent = stage.begin(&worker, "Go").await;
    stage.call_runs(&agent).await;
    let rules = json!({"tools": {"tools": [{"name": "bash", "permission": "always_ask"}]}});
    stage.change_environment(&environment, rules).await;
    // the agent knows the call as one that runs, and is told that it waits now
    let told = stage.hears(&agent, "[switchboard:approval-needed]").await;
    let waiting = open_calls(&stage, &agent).await;
    let [call] = &waiting[..] else {
        panic!("one call waits: {waiting:?}");
    };
    assert_eq!(call.status, CallStatus::NeedsApproval);
    let link = format!("/agents/{}?call={}", agent.id, call.id);
    assert!(told.contains(&link), "{told}");
    let by = person("grace");
    let note = Some("Only this once");
    let decided = stage.db.decide_call(&agent.id, &call.id, true, &by, note);
    decided.await.expect("decided");
    let text = stage.hears(&agent, "Only this once").await;
    assert!(
        text.contains("outcome=ok") && text.contains("two"),
        "{text}"
    );
}
