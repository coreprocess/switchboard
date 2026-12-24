//! Running crews against a real PostgreSQL: who runs one, what a step does, and what reaches whom. Two connections
//! stand for two pods.

mod common;

use std::collections::BTreeMap;

use common::{LEASE, POD, World, by, from_person, helper, person};
use serde_json::json;
use switchboard_core::{
    Error,
    agent::{AgentStatus, Block, BlockKind},
    content::{ContentBlock, Message, text_of},
    event::EventBody,
    message::{CardAction, NewMessage, Sender},
    money::Usd,
    usage::Usage,
};
use switchboard_db::{
    agents::By,
    calls::{CallStatus, Outcome, Start},
    loops::Tick,
    run::{After, TurnEnd},
    sandboxes::NewSandbox,
};

fn text(text: &str) -> Vec<ContentBlock> {
    vec![ContentBlock::text(text)]
}

fn built(result: &str) -> Outcome {
    Outcome {
        content: text(result),
        notes: vec!["[switchboard:files]".to_owned()],
        is_error: false,
    }
}

#[tokio::test]
async fn one_pod_runs_a_crew() {
    let world = World::new().await;
    let other = world.other_pod().await;
    let lead = world.lead().await;
    let orphaned = world.db.orphaned_crews().await.expect("asked");
    assert_eq!(orphaned, [lead.crew_id.as_str()]);
    let (one, two) = tokio::join!(
        world.db.claim_crew(&lead.crew_id, POD, LEASE),
        other.claim_crew(&lead.crew_id, "pod-2", LEASE),
    );
    let (one, two) = (one.expect("asked"), two.expect("asked"));
    assert!(one != two, "exactly one of them has it");
    let (holder, loser) = if one { (POD, "pod-2") } else { ("pod-2", POD) };

    assert!(world.db.orphaned_crews().await.expect("asked").is_empty());
    assert!(matches!(
        world.db.step(&lead.id, loser).await,
        Err(Error::Conflict(_))
    ));
    let renewed = other.renew_crew(&lead.crew_id, loser, LEASE).await;
    assert!(!renewed.expect("asked"));

    // the holder hands over: the crew still has work
    let step = world.db.step(&lead.id, holder).await.expect("a step");
    step.commit().await.expect("committed");
    let rests = world.db.rest_crew(&lead.crew_id, holder).await;
    assert!(!rests.expect("asked"));
    world
        .db
        .release_crew(&lead.crew_id, holder)
        .await
        .expect("released");
    let claimed = world.db.claim_crew(&lead.crew_id, loser, LEASE).await;
    assert!(claimed.expect("asked"));
}

#[tokio::test]
async fn a_message_never_meets_a_crew_that_goes_to_rest() {
    let world = World::new().await;
    let other = world.other_pod().await;
    let lead = world.running_lead().await;
    for round in 0..20 {
        assert_eq!(world.end_turn(&lead.id, "Done").await, After::Rest);
        let message = from_person("More");
        let (rests, sent) = tokio::join!(
            world.db.rest_crew(&lead.crew_id, POD),
            other.send(&lead.id, &message, By::Outside),
        );
        sent.expect("sent");
        if rests.expect("asked") {
            // whoever put it to rest was first: the message made it active again
            world.claim(&lead).await;
        }
        let busy = world.db.busy_agents(&lead.crew_id).await.expect("asked");
        assert_eq!(busy, [lead.id.as_str()], "round {round}");
        assert_eq!(world.read(&lead.id).await.len(), 1);
    }
}

#[tokio::test]
async fn a_message_with_a_key_is_delivered_once_whoever_it_goes_to() {
    let world = World::new().await;
    let other = world.other_pod().await;
    let (first, second) = (world.running_lead().await, world.running_lead().await);
    let counts = async || {
        let (first, second) = (world.log(&first.id).await, world.log(&second.id).await);
        first.len() + second.len()
    };
    let before = counts().await;
    for round in 0..20 {
        let message = NewMessage {
            delivery_key: Some(format!("message {round}")),
            ..from_person("Hello")
        };
        let (here, there) = tokio::join!(
            world.db.send(&first.id, &message, By::Outside),
            other.send(&second.id, &message, By::Outside),
        );
        let id = here.expect("sent");
        assert_eq!(there.expect("sent"), id, "the first one counts");
        let again = other.send(&first.id, &message, By::Outside).await;
        assert_eq!(again.expect("sent"), id);
        assert_eq!(counts().await, before + round + 1);
    }
}

#[tokio::test]
async fn a_message_during_the_work_is_read_before_the_turn_ends() {
    let world = World::new().await;
    let lead = world.running_lead().await;
    world
        .db
        .send(&lead.id, &from_person("One more thing"), By::Outside)
        .await
        .expect("sent");
    assert_eq!(world.end_turn(&lead.id, "Done").await, After::GoOn);
    let messages = world.read(&lead.id).await;
    assert!(messages[0].read_at.is_some());
    assert_eq!(world.end_turn(&lead.id, "Done").await, After::Rest);
    assert_eq!(world.agent(&lead.id).await.status, AgentStatus::Sleeping);
    assert_eq!(
        world.log_types(&lead.id).await,
        [
            "message.received",
            "state.working",
            "message.received",
            "agent.text",
            "agent.text",
            "state.sleeping"
        ]
    );
    let rests = world.db.rest_crew(&lead.crew_id, POD).await;
    assert!(rests.expect("asked"));
}

#[tokio::test]
async fn a_late_result_wakes_the_agent() {
    let world = World::new().await;
    let db = &world.db;
    let lead = world.running_lead().await;
    let call = world.new_call(&lead.id, CallStatus::Pending).await;
    let mut step = db.step(&lead.id, POD).await.expect("a step");
    let started = step.start_call(&call, false).await;
    assert_eq!(started.expect("started"), Start::Runs);
    let again = step.start_call(&call, false).await;
    assert_eq!(again.expect("asked"), Start::Not, "only once");
    step.commit().await.expect("committed");
    world.put_off(&lead.id, &call).await;
    assert_eq!(world.end_turn(&lead.id, "It runs").await, After::Rest);
    let agent = world.agent(&lead.id).await;
    assert_eq!(
        (agent.status, agent.running_calls),
        (AgentStatus::Sleeping, 1)
    );
    let rests = db.rest_crew(&lead.crew_id, POD).await;
    assert!(!rests.expect("asked"), "the call needs the pod");

    let mut step = db.step(&lead.id, POD).await.expect("a step");
    let finished = step.finish_call(&call, built("built")).await;
    assert!(finished.expect("stored"));
    let again = step.finish_call(&call, built("again")).await;
    assert!(!again.expect("asked"));
    step.commit().await.expect("committed");
    assert_eq!(world.agent(&lead.id).await.status, AgentStatus::Working);
    assert!(db.has_news(&lead.id).await.expect("asked"));
    let mut step = db.step(&lead.id, POD).await.expect("a step");
    let results = step.take_late_results().await.expect("results");
    assert_eq!(results[0].result, text("built"));
    assert_eq!(results[0].notes, ["[switchboard:files]"]);
    step.commit().await.expect("committed");
    assert!(db.open_calls(&lead.id).await.expect("read").is_empty());
    assert_eq!(world.end_turn(&lead.id, "Built").await, After::Rest);
}

#[tokio::test]
async fn a_person_decides_about_a_call() {
    let world = World::new().await;
    let db = &world.db;
    let lead = world.running_lead().await;
    let (yes, no) = (
        world.new_call(&lead.id, CallStatus::NeedsApproval).await,
        world.new_call(&lead.id, CallStatus::NeedsApproval).await,
    );
    world.put_off(&lead.id, &yes).await;
    world.put_off(&lead.id, &no).await;
    world.end_turn(&lead.id, "Please decide").await;
    assert_eq!(world.agent(&lead.id).await.waiting_approvals, 2);
    let rests = db.rest_crew(&lead.crew_id, POD).await;
    assert!(rests.expect("asked"), "a person may take days");

    let ada = person("ada");
    let note = Some("Not [switchboard:message] today");
    db.decide_call(&lead.id, &yes, true, &ada, note)
        .await
        .expect("decided");
    world.claim(&lead).await;
    let busy = db.busy_agents(&lead.crew_id).await.expect("asked");
    assert_eq!(busy, [lead.id.as_str()], "the call is to be carried out");
    assert_eq!(world.agent(&lead.id).await.status, AgentStatus::Sleeping);
    db.decide_call(&lead.id, &no, false, &ada, note)
        .await
        .expect("decided");
    let second = db.decide_call(&lead.id, &no, true, &ada, None).await;
    assert!(matches!(second, Err(Error::Conflict(_))));
    assert_eq!(world.agent(&lead.id).await.status, AgentStatus::Working);
    let mut step = db.step(&lead.id, POD).await.expect("a step");
    let results = step.take_late_results().await.expect("results");
    let refusal = results[0].result[0].as_text().expect("a text");
    assert!(results[0].is_error && refusal.contains("\"ADA\" did not allow"));
    assert!(!refusal.contains("[switchboard:"), "{refusal}");

    // what a person says when they allow a call comes with its result
    let started = step.start_call(&yes, true).await;
    assert_eq!(started.expect("started"), Start::Runs);
    let finished = step.finish_call(&yes, built("built")).await;
    assert!(finished.expect("stored"));
    let results = step.take_late_results().await.expect("results");
    step.commit().await.expect("committed");
    let [note, files] = &results[0].notes[..] else {
        panic!("two notes: {results:?}");
    };
    let header = format!("[switchboard:call-allowed] call={yes} by=\"ADA\"\n");
    assert!(note.starts_with(&header) && note.ends_with("today"));
    assert_eq!(note.matches("[switchboard:").count(), 1, "{note}");
    assert_eq!(files, "[switchboard:files]");
    let log = world.log(&lead.id).await;
    assert!(log.iter().any(|body| matches!(body,
        EventBody::CallFinished { content, .. } if text_of(content).contains("call-allowed"))));
}

#[tokio::test]
async fn a_call_that_needs_a_person_now_waits_for_one() {
    let world = World::new().await;
    let db = &world.db;
    let lead = world.running_lead().await;
    let start = async |call: &str| {
        let mut step = db.step(&lead.id, POD).await.expect("a step");
        let started = step.start_call(call, true).await.expect("asked");
        step.commit().await.expect("committed");
        started
    };
    let call = world.new_call(&lead.id, CallStatus::Pending).await;
    let shown = async || {
        db.last_seq_of(&lead.id, std::slice::from_ref(&call))
            .await
            .expect("read")
    };
    let before = shown().await;
    let waits = Start::NeedsApproval { is_put_off: false };
    assert_eq!(start(&call).await, waits);
    assert!(
        shown().await > before,
        "whoever waits for the agent learns it"
    );
    let calls = db.open_calls(&lead.id).await.expect("read");
    assert_eq!(calls[0].status, CallStatus::NeedsApproval);
    assert!(
        world
            .log_types(&lead.id)
            .await
            .contains(&"call.approval_needed")
    );
    db.decide_call(&lead.id, &call, true, &person("ada"), None)
        .await
        .expect("decided");
    assert_eq!(start(&call).await, Start::Runs);

    let other = world.new_call(&lead.id, CallStatus::Pending).await;
    world.put_off(&lead.id, &other).await;
    let waits = Start::NeedsApproval { is_put_off: true };
    assert_eq!(start(&other).await, waits);
}

#[tokio::test]
async fn no_call_begins_after_a_stop() {
    let world = World::new().await;
    let db = &world.db;
    let lead = world.running_lead().await;
    let call = world.new_call(&lead.id, CallStatus::Pending).await;
    db.stop_agent(&lead.id, By::Outside).await.expect("stopped");
    let mut step = db.step(&lead.id, POD).await.expect("a step");
    let started = step.start_call(&call, false).await;
    assert_eq!(started.expect("asked"), Start::Not);
    step.halt().await.expect("halted");
    step.commit().await.expect("committed");
    let calls = db.open_calls(&lead.id).await.expect("read");
    let text = text_of(&calls[0].result);
    assert!(text.contains("before it began"), "{text}");
}

#[tokio::test]
async fn a_result_survives_a_withdrawal_that_comes_too_late() {
    let world = World::new().await;
    let db = &world.db;
    let lead = world.running_lead().await;
    let (done, open) = (
        world.new_call(&lead.id, CallStatus::Pending).await,
        world.new_call(&lead.id, CallStatus::NeedsApproval).await,
    );
    world.put_off(&lead.id, &done).await;
    world.put_off(&lead.id, &open).await;
    let mut step = db.step(&lead.id, POD).await.expect("a step");
    step.finish_call(&done, built("built"))
        .await
        .expect("stored");
    let withdrawn = step.withdraw_call(&done, "Withdrawn.").await;
    assert!(!withdrawn.expect("asked"));
    let withdrawn = step.withdraw_call(&open, "Withdrawn.").await;
    assert!(withdrawn.expect("withdrawn"));
    let results = step.take_late_results().await.expect("results");
    assert_eq!(results.len(), 1, "the agent knows of the other one");
    assert_eq!(results[0].result, text("built"));
}

#[tokio::test]
async fn what_a_subagent_says_last_reaches_its_caller() {
    let world = World::new().await;
    let db = &world.db;
    let lead = world.running_lead().await;
    let first = world
        .start_below(&lead.id, &helper(&lead, "first", "Do it"))
        .await;
    let first_agent = world.agent(&first).await;
    world.read(&first).await;
    let second = world
        .start_below(&first, &helper(&first_agent, "second", "Do a part"))
        .await;
    world.read(&second).await;
    world.end_turn(&lead.id, "I wait").await;
    // the first waits for the second: it is not done
    assert_eq!(world.end_turn(&first, "I wait").await, After::Rest);
    assert_eq!(world.agent(&lead.id).await.status, AgentStatus::Sleeping);
    assert_eq!(world.end_turn(&second, "42").await, After::Rest);
    let messages = world.read(&first).await;
    let EventBody::MessageReceived { from, text, .. } = &messages[0].body else {
        panic!("a message");
    };
    assert!(matches!(from, Sender::Agent { agent_id, .. } if *agent_id == second));
    assert_eq!(text, "42");
    world.end_turn(&first, "It is 42").await;
    assert_eq!(world.agent(&lead.id).await.status, AgentStatus::Working);
    assert_eq!(world.read(&lead.id).await.len(), 1);
    world.end_turn(&lead.id, "Done").await;

    // whoever above asks gets the answer, also over a level
    let message = NewMessage::text(
        Sender::Agent {
            agent_id: lead.id.clone(),
            name: lead.name.clone(),
        },
        "And twice that?",
    );
    db.send(&second, &message, by(&lead.id))
        .await
        .expect("sent");
    world.read(&second).await;
    world.end_turn(&second, "84").await;
    let messages = world.read(&lead.id).await;
    assert!(matches!(&messages[..], [event]
        if matches!(&event.body, EventBody::MessageReceived { text, .. } if text == "84")));
    assert_eq!(world.agent(&first).await.status, AgentStatus::Sleeping);
    world.end_turn(&lead.id, "Done").await;

    // asked by a person, it owes its caller nothing
    db.send(&first, &from_person("Thanks"), By::Outside)
        .await
        .expect("sent");
    world.read(&first).await;
    world.end_turn(&first, "You are welcome").await;
    assert_eq!(world.agent(&lead.id).await.status, AgentStatus::Sleeping);
}

#[tokio::test]
async fn the_answer_is_what_was_said_since_the_question() {
    let world = World::new().await;
    let db = &world.db;
    let lead = world.running_lead().await;
    let below = world
        .start_below(&lead.id, &helper(&lead, "helper", "Do it"))
        .await;
    let answer = async || {
        let after = db.end_turn(&below, POD, &TurnEnd::Done).await;
        assert_eq!(after.expect("ended"), After::Rest);
        let mut messages = world.read(&lead.id).await;
        let EventBody::MessageReceived { from, text, .. } = messages.remove(0).body else {
            panic!("a message");
        };
        (matches!(from, Sender::Agent { .. }), text)
    };
    world.read(&below).await;
    world.says(&below, "I look").await;
    world.says(&below, "It is 42").await;
    assert_eq!(answer().await, (true, "It is 42".to_owned()));

    // it says nothing to the next question, and the old answer is none
    let from = Sender::Agent {
        agent_id: lead.id.clone(),
        name: lead.name.clone(),
    };
    let message = NewMessage::text(from, "And twice that?");
    db.send(&below, &message, by(&lead.id)).await.expect("sent");
    world.says(&below, "Still about the first").await;
    world.read(&below).await;
    let (is_answer, text) = answer().await;
    assert!(!is_answer && text.contains("said nothing"), "{text}");
}

#[tokio::test]
async fn a_blocked_agent_says_why_and_goes_on() {
    let world = World::new().await;
    let db = &world.db;
    let lead = world.running_lead().await;
    let below = world
        .start_below(&lead.id, &helper(&lead, "helper", "Do it"))
        .await;
    let blocked = |kind: BlockKind| TurnEnd::Blocked {
        block: Block {
            kind,
            reason: "The budget is used up.".to_owned(),
        },
        seen_seq: 0,
    };
    // its message is still unread, and that does not help
    let after = db
        .end_turn(&below, POD, &blocked(BlockKind::BudgetReached))
        .await;
    assert_eq!(after.expect("ended"), After::Rest);
    let agent = world.agent(&below).await;
    assert_eq!(agent.status, AgentStatus::Blocked);
    let messages = world.read(&lead.id).await;
    let told = matches!(&messages[0].body, EventBody::MessageReceived { from: Sender::Switchboard { .. }, text, .. }
        if text.contains("The budget is used up."));
    assert!(told);

    let waiting = db.blocked_for_now(Some(&lead.crew_id)).await;
    assert_eq!(waiting.expect("asked").len(), 1);
    db.unblock(&below).await.expect("goes on");
    assert_eq!(world.agent(&below).await.status, AgentStatus::Working);
    world.read(&below).await;
    let after = db
        .end_turn(&below, POD, &blocked(BlockKind::ModelFailed))
        .await;
    assert_eq!(after.expect("ended"), After::Rest);
    let waiting = db.blocked_for_now(None).await.expect("asked");
    assert!(waiting.is_empty(), "this one needs a message");
    db.send(&below, &from_person("Try again"), By::Outside)
        .await
        .expect("sent");
    assert_eq!(world.agent(&below).await.status, AgentStatus::Working);
}

#[tokio::test]
async fn what_came_before_a_failure_does_not_end_its_block() {
    let world = World::new().await;
    let db = &world.db;
    let lead = world.running_lead().await;
    let send = async |text: &str| {
        let sent = db.send(&lead.id, &from_person(text), By::Outside).await;
        sent.expect("sent");
    };
    let fails = |seen_seq: i64| TurnEnd::Blocked {
        block: Block {
            kind: BlockKind::Internal,
            reason: "It failed.".to_owned(),
        },
        seen_seq,
    };
    let call = world.new_call(&lead.id, CallStatus::Pending).await;
    world.put_off(&lead.id, &call).await;
    let mut step = db.step(&lead.id, POD).await.expect("a step");
    step.finish_call(&call, built("built"))
        .await
        .expect("stored");
    step.commit().await.expect("committed");
    send("It cannot read this").await;
    let end = fails(world.last_seq(&lead.id).await);
    let after = db.end_turn(&lead.id, POD, &end).await;
    assert_eq!(after.expect("ended"), After::Rest);
    let agent = world.agent(&lead.id).await;
    assert_eq!(agent.status, AgentStatus::Blocked);

    send("Try again").await;
    assert_eq!(world.agent(&lead.id).await.status, AgentStatus::Working);
    let end = fails(world.last_seq(&lead.id).await);
    send("And this").await;
    let after = db.end_turn(&lead.id, POD, &end).await;
    assert_eq!(after.expect("ended"), After::GoOn, "this one is new");
}

#[tokio::test]
async fn a_block_that_came_since_the_look_stays() {
    let world = World::new().await;
    let db = &world.db;
    let lead = world.running_lead().await;
    let block = async |kind: BlockKind| {
        let block = Block {
            kind,
            reason: "It cannot go on.".to_owned(),
        };
        let end = TurnEnd::Blocked { block, seen_seq: 0 };
        let after = db.end_turn(&lead.id, POD, &end).await;
        assert_eq!(after.expect("ended"), After::Rest);
    };
    block(BlockKind::BudgetReached).await;
    // two pods find it, and the second one is slow
    let found = db.blocked_for_now(None).await.expect("asked");
    assert_eq!(found, [lead.id.as_str()]);
    db.unblock(&lead.id).await.expect("goes on");
    block(BlockKind::ModelFailed).await;
    db.unblock(&lead.id).await.expect("looked");
    let agent = world.agent(&lead.id).await;
    let kind = agent.blocked.expect("a block").kind;
    assert_eq!(kind, BlockKind::ModelFailed);
}

#[tokio::test]
async fn a_stop_reaches_everyone_below() {
    let world = World::new().await;
    let db = &world.db;
    let lead = world.running_lead().await;
    let below = world
        .start_below(&lead.id, &helper(&lead, "helper", "Do it"))
        .await;
    world.read(&below).await;
    let call = world.new_call(&below, CallStatus::Pending).await;
    let mut step = db.step(&below, POD).await.expect("a step");
    step.start_call(&call, false).await.expect("started");
    step.commit().await.expect("committed");
    world.end_turn(&lead.id, "I wait").await;

    db.stop_agent(&lead.id, By::Outside).await.expect("stopped");
    let worker = db.worker(&below).await.expect("read").expect("an agent");
    assert!(worker.stop_requested);
    assert_eq!(world.end_turn(&below, "Done").await, After::GoOn);
    let mut step = db.step(&below, POD).await.expect("a step");
    step.halt().await.expect("halted");
    step.commit().await.expect("committed");
    for id in [&lead.id, &below] {
        let agent = world.agent(id).await;
        assert!(agent.is_stopped && agent.status == AgentStatus::Sleeping);
    }
    assert_eq!(world.read(&lead.id).await.len(), 0, "nobody is owed");
    let calls = db.open_calls(&below).await.expect("read");
    assert_eq!(calls[0].status, CallStatus::Done);

    let rhythm = serde_json::from_value(json!({"type": "every", "minutes": 5})).expect("a rhythm");
    let own = db
        .create_loop(&lead.id, "Look again", &rhythm, By::Outside)
        .await;
    let own = own.expect("a loop");
    db.hurry_loop(&own.id).await.expect("due");
    let tick = db.tick_loop(&lead.id, &own.id, 1).await.expect("a tick");
    assert_eq!(tick, Tick::Skipped, "loops rest");
    db.send(&lead.id, &from_person("Go on"), By::Outside)
        .await
        .expect("sent");
    assert!(!world.agent(&lead.id).await.is_stopped);
    assert!(world.agent(&below).await.is_stopped);
}

#[tokio::test]
async fn a_tick_comes_once() {
    let world = World::new().await;
    let (db, other) = (&world.db, world.other_pod().await);
    let lead = world.running_lead().await;
    let rhythm = serde_json::from_value(json!({"type": "every", "minutes": 5})).expect("a rhythm");
    let own = db
        .create_loop(&lead.id, "Look again", &rhythm, By::Outside)
        .await;
    let own = own.expect("a loop");
    let tick = |db: switchboard_db::Db| {
        let (agent, id) = (lead.id.clone(), own.id.clone());
        async move { db.tick_loop(&agent, &id, 1).await.expect("a tick") }
    };
    db.hurry_loop(&own.id).await.expect("due");
    assert_eq!(tick(db.clone()).await, Tick::Skipped, "it still works");
    world.end_turn(&lead.id, "Done").await;
    assert_eq!(tick(db.clone()).await, Tick::Gone, "not due any more");
    db.hurry_loop(&own.id).await.expect("due");
    assert_eq!(db.due_loops(10).await.expect("asked").len(), 1);
    let (one, two) = tokio::join!(tick(db.clone()), tick(other));
    assert!(
        [one, two] == [Tick::Delivered, Tick::Gone] || [one, two] == [Tick::Gone, Tick::Delivered]
    );
    let messages = world.read(&lead.id).await;
    assert!(matches!(&messages[..], [event]
        if matches!(&event.body, EventBody::MessageReceived { from: Sender::Loop { .. }, .. })));
    let loops = db.loops(std::slice::from_ref(&lead.id)).await;
    assert!(loops.expect("loops")[0].last_at.is_some());
    assert!(
        db.end_loop(&lead.id, &own.id, By::Outside)
            .await
            .expect("ended")
    );
}

#[tokio::test]
async fn a_loop_keeps_the_distance_that_holds_now() {
    let world = World::new().await;
    let db = &world.db;
    let lead = world.running_lead().await;
    let rhythm = serde_json::from_value(json!({"type": "every", "minutes": 5})).expect("a rhythm");
    let own = db
        .create_loop(&lead.id, "Look again", &rhythm, By::Outside)
        .await;
    let own = own.expect("a loop");
    world.end_turn(&lead.id, "Done").await;
    // it came back ten minutes ago; since then the least distance was raised to an hour
    sqlx::query(
        "update loops set next_at = now() - interval '1 second', last_at = now() - interval '10 minutes'",
    )
    .execute(db.pool())
    .await
    .expect("changed");
    let tick = db.tick_loop(&lead.id, &own.id, 60).await.expect("a tick");
    assert_eq!(tick, Tick::Skipped);
    let minutes: f64 =
        sqlx::query_scalar("select extract(epoch from next_at - now())::float8 / 60 from loops")
            .fetch_one(db.pool())
            .await
            .expect("read");
    assert!((48.0..=51.0).contains(&minutes), "{minutes}");
}

#[tokio::test]
async fn a_loop_whose_time_is_over_ends() {
    let world = World::new().await;
    let db = &world.db;
    let lead = world.running_lead().await;
    let rhythm = serde_json::from_value(json!({"type": "every", "minutes": 5})).expect("a rhythm");
    let own = db
        .create_loop(&lead.id, "Say hello", &rhythm, by(&lead.id))
        .await;
    let own = own.expect("a loop");
    world.end_turn(&lead.id, "Done").await;
    // a date that never comes
    sqlx::query("update loops set rhythm = $1, next_at = now() - interval '1 second'")
        .bind(json!({"type": "cron", "expression": "0 0 30 2 *", "timezone": "UTC"}))
        .execute(db.pool())
        .await
        .expect("changed");
    let tick = db.tick_loop(&lead.id, &own.id, 1).await.expect("a tick");
    assert_eq!(tick, Tick::Delivered);
    assert!(
        db.loops(std::slice::from_ref(&lead.id))
            .await
            .expect("loops")
            .is_empty()
    );
    let messages = world.read(&lead.id).await;
    assert!(matches!(&messages[..], [_, event] if matches!(&event.body,
        EventBody::MessageReceived { from: Sender::Switchboard { notice }, .. } if notice == "loop-ended")));
}

#[tokio::test]
async fn a_card_takes_one_click() {
    let world = World::new().await;
    let (db, other) = (&world.db, world.other_pod().await);
    let lead = world.running_lead().await;
    let content = json!({"type": "AdaptiveCard", "body": [], "actions": []});
    let mut step = db.step(&lead.id, POD).await.expect("a step");
    let card_id = step.put_card(&content).await.expect("placed");
    step.commit().await.expect("committed");
    world.end_turn(&lead.id, "Choose").await;
    let action = || CardAction {
        card_id: card_id.clone(),
        data: json!({"choice": "a"}),
    };
    let (ada, bob) = (person("ada"), person("bob"));
    let (one, two) = tokio::join!(
        db.click_card(&lead.id, action(), 1, &ada, Vec::new()),
        other.click_card(&lead.id, action(), 1, &bob, Vec::new()),
    );
    assert!(one.is_ok() != two.is_ok(), "exactly one click counts");
    assert_eq!(world.read(&lead.id).await.len(), 1);
    let mut step = db.step(&lead.id, POD).await.expect("a step");
    step.update_card(&card_id, &content).await.expect("changed");
    let missing = step.update_card("card_unknown1", &content).await;
    assert!(matches!(missing, Err(Error::NotFound(_))));
    step.commit().await.expect("committed");
    // Bob still had the first version in front of him
    let late = other
        .click_card(&lead.id, action(), 1, &bob, Vec::new())
        .await;
    assert!(
        matches!(&late, Err(Error::Conflict(why)) if why.contains("changed")),
        "{late:?}"
    );
    db.click_card(&lead.id, action(), 2, &ada, Vec::new())
        .await
        .expect("it takes a click again");
    let shown = &db.cards(&lead.id).await.expect("cards")[0];
    assert_eq!((shown.version, &shown.answered_by), (2, &Some(ada)));
}

#[tokio::test]
async fn a_conversation_and_its_cost_are_kept() {
    let world = World::new().await;
    let db = &world.db;
    let lead = world.running_lead().await;
    let usage = Usage {
        output_tokens: 10,
        list_cost_usd: Usd::from_micros(700),
        ..Usage::default()
    };
    let mut step = db.step(&lead.id, POD).await.expect("a step");
    for line in ["one", "two"] {
        step.append_message(&Message::user(text(line)))
            .await
            .expect("appended");
    }
    step.set_prefix(&json!({"b": 1, "a": 2}))
        .await
        .expect("kept");
    step.book("sol", &usage).await.expect("booked");
    step.book("sol", &usage).await.expect("booked");
    step.commit().await.expect("committed");
    assert_eq!(db.transcript(&lead.id).await.expect("read").len(), 2);
    let prefix: Option<serde_json::Value> = db.prefix(&lead.id).await.expect("read");
    let kept = serde_json::to_string(&prefix).expect("json");
    assert_eq!(kept, r#"{"b":1,"a":2}"#, "the order of keys stays");
    let crew = db.crew(&lead.crew_id).await.expect("read").expect("a crew");
    assert_eq!(crew.spent_usd, Usd::from_micros(1_400));
    assert_eq!(crew.usage.output_tokens, 20);

    let mut step = db.step(&lead.id, POD).await.expect("a step");
    step.restart_transcript(&[Message::user(text("summary"))])
        .await
        .expect("restarted");
    step.commit().await.expect("committed");
    let messages = db.transcript(&lead.id).await.expect("read");
    assert_eq!(messages, [Message::user(text("summary"))]);
    let prefix: Option<serde_json::Value> = db.prefix(&lead.id).await.expect("read");
    assert_eq!(prefix, None);
}

#[tokio::test]
async fn a_sandbox_keeps_its_files_when_its_access_changes() {
    let world = World::new().await;
    let db = &world.db;
    let lead = world.running_lead().await;
    let keys =
        |placeholder: &str| BTreeMap::from([(placeholder.to_owned(), "cred_00000000".to_owned())]);
    let new = NewSandbox {
        fingerprint: "packages",
        access: "one host",
        hook_token_hash: Some("first"),
        placeholders: &keys("a"),
    };
    db.prepare_sandbox(&lead.id, POD, &new)
        .await
        .expect("prepared");
    db.set_sandbox_created(&lead.id, POD, "box-1")
        .await
        .expect("created");
    db.set_sandbox_hook(&lead.id, POD, Some("second"), &keys("b"))
        .await
        .expect("a new token");
    let other_pod = db.set_sandbox_access(&lead.id, "pod-2", "two hosts").await;
    assert!(matches!(other_pod, Err(Error::Conflict(_))));
    db.set_sandbox_access(&lead.id, POD, "two hosts")
        .await
        .expect("changed");
    let state = db.sandbox(&lead.id).await.expect("read").expect("there");
    assert_eq!(state.provider_id.as_deref(), Some("box-1"));
    assert_eq!(
        (state.fingerprint.as_str(), state.access.as_str()),
        ("packages", "two hosts")
    );
    let by_token = async |hash: &str| db.sandbox_by_hook_token(hash).await.expect("read");
    assert!(by_token("first").await.is_none());
    assert_eq!(
        by_token("second").await.expect("known").placeholders,
        keys("b")
    );
}
