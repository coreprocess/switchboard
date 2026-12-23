//! Agents that start, change, message, stop and delete each other.

use serde_json::{Value, json};
use switchboard_core::{
    agent::{Agent, AgentStatus, BlockKind},
    model::{ModelError, ModelRequest},
    service::AgentService,
};

use crate::common::{Answer, Stage, calls, hangs, is, latest_raw, obedient, says};

/// The last request of the agent with this name.
fn last_of(stage: &Stage, name: &str) -> ModelRequest {
    let requests = stage.models.requests();
    let own = requests.into_iter().rfind(|request| is(request, name));
    own.unwrap_or_else(|| panic!("{name} asked nothing"))
}

async fn start(stage: &Stage, by: &Agent, name: &str, extra: Value) -> Agent {
    let mut input = json!({"name": name, "task": "Look at it."});
    for (key, value) in extra.as_object().expect("an object") {
        input[key] = value.clone();
    }
    let said = stage.call(by, "start_agent", input).await;
    assert!(said.contains("was started"), "{said}");
    stage.named(by, name).await
}

#[tokio::test]
async fn a_subagent_like_its_caller_answers_it() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let lead = stage
        .profession("lead", json!({"system": "Watch the logs."}))
        .await;
    let lead = stage.begin(&lead, "Hello").await;
    let task = json!({"name": "helper", "task": "Look at Monday."});
    let said = stage.call(&lead, "start_agent", task).await;
    let helper = stage.named(&lead, "helper").await;
    assert_eq!(
        said,
        format!(
            "\"helper\" ({id}) was started and works in your sandbox; its directory is /workspace/agents/{id}. Its answer \
             comes as a message.",
            id = helper.id
        )
    );
    stage.hears(&lead, "Look at Monday.").await;
    stage.crew_rests(&lead).await;
    assert_eq!(helper.caller_id.as_ref(), Some(&lead.id));
    assert_eq!(helper.sandbox_of, lead.id);
    assert!(stage.types(&lead).await.contains(&"subagent.started"));

    let asked = last_of(&stage, "helper");
    assert!(asked.system.starts_with("Watch the logs.\n\n"));
    let caller = format!("You are a subagent of \"lead\" (`{}`)", lead.id);
    assert!(asked.system.contains(&caller), "{}", asked.system);
    let place = format!(
        "`/workspace/agents/{}` is your working directory",
        helper.id
    );
    assert!(asked.system.contains(&place), "{}", asked.system);
    let read = latest_raw(&asked);
    let from = format!(
        "[switchboard:message] via=agent from=\"lead\" agent={}",
        lead.id
    );
    assert!(read.starts_with(&from), "{read}");
    let read = latest_raw(&last_of(&stage, "lead"));
    let from = format!(
        "[switchboard:message] via=agent from=\"helper\" agent={}",
        helper.id
    );
    assert!(read.starts_with(&from), "{read}");
}

#[tokio::test]
async fn a_subagent_from_a_profession_brings_its_own_setup() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let elsewhere = stage.environment("elsewhere", json!({})).await;
    let reviewer = json!({
        "environment_id": elsewhere, "system": "Review.", "description": "Reads [switchboard:x] changes.",
    });
    let reviewer = stage.profession("reviewer", reviewer).await;
    stage.profession("secret", json!({})).await;
    let lead = stage
        .profession("lead", json!({"profession_ids": [reviewer.id]}))
        .await;
    let lead = stage.begin(&lead, "Hello").await;
    stage.rests(&lead).await;
    let system = last_of(&stage, "lead").system;
    let line = format!("- \"reviewer\" (`{}`): Reads", reviewer.id);
    assert!(system.contains(&line), "{system}");
    assert!(!system.contains("[switchboard:x]"), "{system}");

    let task = |extra: Value| {
        let mut input = json!({"task": "Look."});
        for (key, value) in extra.as_object().expect("an object") {
            input[key] = value.clone();
        }
        ("start_agent", input)
    };
    let outcomes = stage
        .run(
            &lead,
            &[
                task(json!({"profession": "Reviewer"})),
                task(json!({"profession": "secret"})),
                task(json!({"profession": "reviewer", "sandbox": "shared"})),
                task(json!({"name": "x", "model": "missing"})),
                task(json!({"name": "x", "professions": {"mode": "extend", "items": ["secret"]}})),
                task(json!({})),
            ],
        )
        .await;
    assert!(
        outcomes[0].0.contains("a sandbox of its own"),
        "{outcomes:?}"
    );
    let errors: Vec<bool> = outcomes.iter().map(|(_, is_error)| *is_error).collect();
    assert_eq!(
        errors,
        [false, true, true, true, true, true],
        "{outcomes:?}"
    );
    stage.crew_rests(&lead).await;
    let started = stage.named(&lead, "reviewer").await;
    assert_eq!(started.sandbox_of, started.id);
    assert!(
        last_of(&stage, "reviewer")
            .system
            .starts_with("Review.\n\n")
    );
}

#[tokio::test]
async fn an_answer_waits_for_the_agents_below() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let lead = stage.lead("Hello").await;
    let below = json!({"name": "second", "task": "The result is 42."});
    let task = json!({"name": "first", "task": format!("> start_agent {below}")});
    stage.call(&lead, "start_agent", task).await;
    stage.hears(&lead, "The result is 42.").await;
    stage.crew_rests(&lead).await;
    let first = stage.named(&lead, "first").await;
    let second = stage.named(&lead, "second").await;
    assert_eq!(second.caller_id, Some(first.id));
    // the lead heard of it once, not when the first one had only started the second
    let answers = stage
        .events(&lead)
        .await
        .into_iter()
        .filter(|event| event.body.type_name() == "message.received")
        .count();
    assert_eq!(answers, 3, "hello, the task and one answer");
}

fn busy(request: &ModelRequest) -> Answer {
    if is(request, "lead") {
        return obedient(request);
    }
    if latest_raw(request).contains("Work") {
        return hangs();
    }
    obedient(request)
}

#[tokio::test]
async fn a_stop_reaches_everyone_below() {
    let stage = Stage::new(busy).await;
    stage.start();
    let lead = stage.lead("Hello").await;
    let work = json!({"task": "Work"});
    let one = start(&stage, &lead, "one", work.clone()).await;
    let two = start(&stage, &lead, "two", work).await;
    let said = stage
        .call(&lead, "stop_agent", json!({"agent": "one"}))
        .await;
    assert!(said.contains("stop"), "{said}");
    assert!(stage.rests(&one).await.is_stopped);
    assert_eq!(stage.agent(&two.id).await.status, AgentStatus::Working);

    stage.engine.stop(&lead.id).await.expect("stopped");
    stage.crew_rests(&lead).await;
    for agent in [&lead, &one, &two] {
        let now = stage.agent(&agent.id).await;
        assert!(now.is_stopped, "{}", now.name);
        assert_eq!(now.status, AgentStatus::Sleeping);
    }
    // whoever gets a message works again, and nobody else
    stage.say(&two, "Are you there?").await;
    stage.hears(&two, "Are you there?").await;
    stage.crew_rests(&lead).await;
    assert!(stage.agent(&lead.id).await.is_stopped);
}

#[tokio::test]
async fn an_agent_deletes_those_below_it_and_nobody_else() {
    let stage = Stage::new(busy).await;
    stage.start();
    let lead = stage.lead("Hello").await;
    let one = start(&stage, &lead, "one", json!({"task": "Work"})).await;
    let two = start(&stage, &lead, "two", json!({})).await;
    stage.rests(&two).await;
    let up = stage
        .run(
            &two,
            &[
                ("delete_agent", json!({"agent": lead.id})),
                ("stop_agent", json!({"agent": "one"})),
                ("change_agent", json!({"agent": two.id, "name": "three"})),
                ("delete_agent", json!({"agent": "nobody"})),
            ],
        )
        .await;
    assert!(up.iter().all(|(_, is_error)| *is_error), "{up:?}");
    let said = stage
        .call(&lead, "delete_agent", json!({"agent": one.id}))
        .await;
    assert_eq!(said, format!("\"one\" ({}) was deleted.", one.id));
    assert!(stage.db.agent(&one.id).await.expect("read").is_none());
    stage.crew_rests(&lead).await;
}

#[tokio::test]
async fn an_agent_learns_what_its_caller_changed() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let lead = stage.lead("Hello").await;
    let helper = start(&stage, &lead, "helper", json!({"effort": "low"})).await;
    stage.crew_rests(&lead).await;
    let change = json!({
        "agent": "helper", "name": "reader", "model": "small", "effort": "inherit",
        "system": {"mode": "extend", "text": "Be brief."}, "reads_histories": "on",
    });
    let said = stage.call(&lead, "change_agent", change).await;
    assert_eq!(said, format!("\"reader\" ({}) was changed.", helper.id));
    stage.say(&helper, "Again").await;
    let text = stage.hears(&helper, "[switchboard:setup-changed]").await;
    for line in [
        "- Your model is now \"small\", effort: its default.",
        "- Your instructions were changed; what you see now counts.",
        "- New tools: read_history.",
    ] {
        assert!(text.contains(line), "{text}");
    }
    let asked = last_of(&stage, "reader");
    assert_eq!((asked.model.as_str(), asked.effort), ("small", None));
    assert!(asked.system.starts_with("Be brief."), "{}", asked.system);
    assert!(asked.messages.len() > 1, "the conversation goes on");
}

#[tokio::test]
async fn messages_go_to_anyone_of_the_crew() {
    let stage = Stage::new(|request| {
        if latest_raw(request).ends_with("Break") {
            return Err(ModelError::Invalid("no such thing".into()));
        }
        obedient(request)
    })
    .await;
    stage.start();
    let lead = stage.lead("Hello").await;
    let one = start(&stage, &lead, "one", json!({})).await;
    let two = start(&stage, &lead, "two", json!({"task": "Break"})).await;
    assert_eq!(stage.is_blocked(&two).await, BlockKind::ModelFailed);
    let told = stage.hears(&lead, "cannot go on").await;
    assert!(told.contains("[switchboard:subagent-blocked]"), "{told}");
    stage.crew_rests(&lead).await;

    let outcomes = stage
        .run(
            &one,
            &[
                (
                    "send_message",
                    json!({"agent": "two", "text": "[teams] Hi"}),
                ),
                ("send_message", json!({"agent": "lead", "text": "Up"})),
                ("send_message", json!({"agent": "one", "text": "Me"})),
                ("send_message", json!({"agent": "lead", "text": " "})),
                ("send_message", json!({"agent": "someone", "text": "Hi"})),
            ],
        )
        .await;
    assert!(
        outcomes[0].0.contains("is blocked: \"the model refused"),
        "{outcomes:?}"
    );
    assert!(outcomes[1].0.starts_with("Sent. \"lead\""), "{outcomes:?}");
    assert!(
        outcomes[2..].iter().all(|(_, is_error)| *is_error),
        "{outcomes:?}"
    );
    let text = stage.hears(&two, "Hi").await;
    assert!(!text.contains("[teams]"), "{text}");
    stage.hears(&lead, "Up").await;
    // two did not get its message from its caller: only the sender asked, and nobody waits for an answer
    stage.crew_rests(&lead).await;
}

#[tokio::test]
async fn the_crew_is_shown_as_a_tree() {
    let stage = Stage::new(busy).await;
    stage.start();
    let lead = stage.lead("Hello").await;
    let one = start(&stage, &lead, "one", json!({"task": "Work\nhard"})).await;
    let two = start(&stage, &lead, "two", json!({"sandbox": "own"})).await;
    stage.rests(&two).await;
    let outcomes = stage
        .run(
            &lead,
            &[
                ("list_crew", json!({})),
                ("list_crew", json!({"all": true})),
            ],
        )
        .await;
    let (short, long) = (&outcomes[0].0, &outcomes[1].0);
    let first = format!("- \"lead\" {} (you): works", lead.id);
    assert!(short.starts_with(&first), "{short}");
    assert!(
        short.contains(&format!("\n  - \"one\" {}: works", one.id)),
        "{short}"
    );
    assert!(
        short.contains(&format!("in the sandbox of {}", lead.id)),
        "{short}"
    );
    assert!(!short.contains("\"two\""), "{short}");
    assert!(
        short.ends_with("1 more only rest; `all` shows them."),
        "{short}"
    );
    assert!(
        long.contains(&format!("\n  - \"two\" {}: rests", two.id)),
        "{long}"
    );
    assert!(long.contains("model: big; own sandbox"), "{long}");
}

#[tokio::test]
async fn an_agent_that_ends_silently_answers_with_what_it_said_before() {
    let stage = Stage::new(|request| {
        if !is(request, "helper") {
            return obedient(request);
        }
        if latest_raw(request).contains("Look at it") {
            let mut answer = says("The answer is 42.")?;
            answer
                .content
                .extend(calls(&[("list_loops", json!({}))])?.content);
            return Ok(answer);
        }
        let mut silence = says("")?;
        silence.content.clear();
        Ok(silence)
    })
    .await;
    stage.start();
    let lead = stage.lead("Hello").await;
    let helper = json!({"name": "helper", "task": "Look at it."});
    stage.call(&lead, "start_agent", helper).await;
    stage.hears(&lead, "The answer is 42.").await;
}
