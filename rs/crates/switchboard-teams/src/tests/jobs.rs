//! Jobs: runs, their ends, and runs that fail.

use std::time::Duration;

use serde_json::json;
use switchboard_core::{event::StopReason, session::SessionStatus};

use super::{
    assert_matches,
    support::{
        CHANNEL, CONVERSATION_DEPLOYMENT, FAST, JOB_DEPLOYMENT,
        agent::{Gate, Turn},
        bench::{Bench, Options, at, bench},
        eventually, settle,
        world::Outage,
    },
};
use crate::{
    jobs::Started,
    platform::PlatformError,
    store::{
        jobs::{JobRun, RunEnd, RunStatus},
        sessions::SessionState,
    },
};

async fn job_bench(env: &[(&str, &str)]) -> Bench {
    let bench = bench(Options {
        env,
        ..Options::default()
    })
    .await;
    bench.add_job("0 3 * * *", false).await;
    bench
}

async fn run(bench: &Bench) -> String {
    match bench.sb().run_now(&bench.job().await).await.expect("asked") {
        Started::Running(session_id) => session_id,
        other => panic!("{other:?}"),
    }
}

async fn latest_run(bench: &Bench) -> JobRun {
    let run = bench.sb().store.latest_run("job_test").await.expect("read");
    run.expect("a run")
}

async fn ended(bench: &Bench, status: RunStatus) -> JobRun {
    eventually("the run ends", async || {
        latest_run(bench).await.status == status
    })
    .await;
    latest_run(bench).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_succeeds_in_silence_and_its_session_is_archived() {
    let bench = job_bench(&[]).await;
    let gate = Gate::default();
    let at_gate = gate.clone();
    bench.sessions.script(move |turn: Turn| {
        let gate = at_gate.clone();
        async move {
            gate.pass().await;
            turn.say("All deployments are fine.");
        }
    });
    let session_id = run(&bench).await;
    bench.sessions.inspect(&session_id, |stored| {
        let new = &stored.created_with;
        assert_eq!(new.deployment_id, JOB_DEPLOYMENT);
        assert_eq!(
            new.metadata.get("switchboard_kind").map(String::as_str),
            Some("job")
        );
        assert_matches(new.title.as_deref().expect("a title"), "^ops · job · ");
        assert!(
            new.first_message.is_empty(),
            "the deployment says what to do"
        );
        assert_eq!(new.extra_tools.len(), 11, "also convert_to_conversation");
    });
    let second = bench.sb().run_now(&bench.job().await).await.expect("asked");
    assert_eq!(second, Started::Skipped);
    gate.open();
    eventually("the session is archived", async || {
        let entry = bench
            .sb()
            .store
            .session_entry(&session_id)
            .await
            .expect("read");
        entry.expect("there").state == SessionState::Archived
    })
    .await;
    assert!(
        bench
            .sessions
            .inspect(&session_id, |stored| stored.session.archived_at.is_some())
    );
    assert_eq!(bench.job().await.active_run, None);
    let store = &bench.sb().store;
    let runs: Vec<(String, Option<String>)> =
        sqlx::query_as("select status, final_message from teams_job_runs order by started_at")
            .fetch_all(store.pool())
            .await
            .expect("read");
    assert_eq!(
        runs,
        [
            (
                "succeeded".to_owned(),
                Some("All deployments are fine.".to_owned())
            ),
            ("skipped".to_owned(), None)
        ]
    );
    assert!(
        bench.world.own_posts(|_| true).is_empty(),
        "nothing is posted"
    );
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_schedule_starts_one_run_per_tick_on_one_pod() {
    let bench = bench(Options {
        pods: 2,
        running: false,
        ..Options::default()
    })
    .await;
    bench.clock.start_at(at("2026-11-02T08:00:30Z"));
    bench
        .sessions
        .script(async |_: Turn| std::future::pending::<()>().await);
    bench.add_job("* * * * *", true).await;
    let tick = async || {
        tokio::join!(bench.pods[0].run_due_jobs(), bench.pods[1].run_due_jobs());
    };
    tick().await;
    assert_eq!(bench.sessions.count(), 0, "a pod starts with the next tick");
    bench.advance(Duration::from_secs(60));
    tick().await;
    tick().await;
    assert_eq!(bench.sessions.count(), 1);
    bench.advance(Duration::from_secs(60));
    tick().await;
    assert_eq!(bench.sessions.count(), 1, "the first run is still active");
    assert_eq!(latest_run(&bench).await.status, RunStatus::Skipped);

    let store = &bench.sb().store;
    store
        .enable_job("job_test", false, "test", bench.clock.now())
        .await
        .expect("stored");
    let runs = latest_run(&bench).await;
    bench.advance(Duration::from_secs(60));
    tick().await;
    assert_eq!(latest_run(&bench).await, runs, "a paused job does not run");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stuck_run_moves_into_a_thread_and_frees_the_job() {
    let bench = job_bench(&[("JOB_MAX_RUNTIME_HOURS", "1")]).await;
    bench.sessions.script(async |turn: Turn| {
        if turn.text().contains("Run the hourly check.") {
            std::future::pending::<()>().await;
        }
        turn.say("I looked into it.");
    });
    let session_id = run(&bench).await;
    bench.advance(Duration::from_secs(2 * 60 * 60));
    let stuck = ended(&bench, RunStatus::Failed).await;
    assert_eq!(stuck.reason.as_deref(), Some("stuck"));
    eventually("the agent is told", async || {
        let received = bench.sessions.received(&session_id);
        received
            .iter()
            .any(|text| text.starts_with("[switchboard:job-failed] reason=stuck at="))
    })
    .await;
    let entry = bench
        .sb()
        .store
        .session_entry(&session_id)
        .await
        .expect("read");
    let root = entry.expect("there").root_id.expect("it owns a thread now");
    bench.shows(&root, "I looked into it.").await;
    let notes = bench.world.own_threads("");
    assert_eq!(notes.len(), 1);
    assert_matches(
        &notes[0].text,
        &format!("A job run failed[^$]*got stuck[^$]*Session `{session_id}`"),
    );
    assert_eq!(bench.job().await.active_run, None);
    assert_ne!(run(&bench).await, session_id, "the next run starts");
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_turn_moves_the_run_into_a_thread() {
    let bench = job_bench(&[]).await;
    bench.sessions.script(async |turn: Turn| {
        if turn.text().contains("Run the hourly check.") {
            return turn.stop(StopReason::RetriesExhausted);
        }
        turn.say("Trying again helped.");
    });
    let session_id = run(&bench).await;
    let failed = ended(&bench, RunStatus::Failed).await;
    assert_eq!(failed.reason.as_deref(), Some("retries_exhausted"));
    eventually("it owns a thread", async || {
        let entry = bench
            .sb()
            .store
            .session_entry(&session_id)
            .await
            .expect("read");
        let entry = entry.expect("there");
        entry.is_active() && entry.root_id.is_some()
    })
    .await;
    assert_eq!(bench.world.own_threads("").len(), 1);
    bench.stop().await;
}

/// Two pods, while nothing can be posted.
async fn cut_off_bench() -> Bench {
    let bench = bench(Options {
        pods: 2,
        ..Options::default()
    })
    .await;
    bench.add_job("0 3 * * *", false).await;
    bench.world.set_outage(Some(Outage {
        root_id: None,
        beginning: "",
        error: PlatformError::failed("Teams: HTTP 503"),
    }));
    bench
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_run_gets_its_thread_once_teams_can_be_reached() {
    let bench = cut_off_bench().await;
    bench.sessions.script(async |turn: Turn| {
        if turn.text().contains("Run the hourly check.") {
            return turn.stop(StopReason::RetriesExhausted);
        }
        turn.say("Trying again helped.");
    });
    let session_id = run(&bench).await;
    ended(&bench, RunStatus::Failed).await;
    eventually("a failed post", async || bench.world.failed_posts() > 0).await;
    assert!(bench.world.own_threads("").is_empty());
    bench.world.set_outage(None);
    eventually("the thread", async || {
        !bench
            .world
            .own_threads("⚠️ **A job run failed**")
            .is_empty()
    })
    .await;
    let root = bench.world.own_threads("")[0].id.clone();
    bench.shows(&root, "Trying again helped.").await;
    assert_eq!(bench.owner(&root).await, session_id);
    // longer than the pause between two attempts
    tokio::time::sleep(FAST.claim + Duration::from_secs(1)).await;
    assert_eq!(bench.world.own_threads("").len(), 1);
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_end_of_a_jobs_session_is_told_once_teams_can_be_reached() {
    let bench = cut_off_bench().await;
    bench
        .sessions
        .script(async |turn: Turn| turn.stop(StopReason::BudgetReached));
    run(&bench).await;
    ended(&bench, RunStatus::Failed).await;
    eventually("a failed post", async || bench.world.failed_posts() > 0).await;
    bench.world.set_outage(None);
    eventually("the thread", async || {
        !bench
            .world
            .own_threads("⚠️ **A job run failed**")
            .is_empty()
    })
    .await;
    let thread = bench.world.own_threads("").remove(0);
    assert!(thread.text.contains("it reached its budget"));
    settle().await;
    assert_eq!(bench.world.own_threads("").len(), 1);
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failure_is_told_by_one_pod() {
    let bench = bench(Options {
        pods: 2,
        running: false,
        ..Options::default()
    })
    .await;
    let job = bench.add_job("0 3 * * *", false).await;
    let store = &bench.sb().store;
    let now = bench.clock.now();
    assert!(store.claim_run(&job, "manual", now).await.expect("stored"));
    let end = RunEnd {
        status: RunStatus::Failed,
        reason: Some("session not created: the deployment is archived"),
        final_message: None,
    };
    let ended = store.finish_run(&job.job_id, "manual", end, now).await;
    assert!(ended.expect("stored"));
    for _ in 0..2 {
        tokio::join!(bench.pods[0].run_due_jobs(), bench.pods[1].run_due_jobs());
    }
    assert_eq!(
        bench
            .world
            .own_threads("⚠️ A job run could not start")
            .len(),
        1
    );
    assert_eq!(bench.world.own_threads("").len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_cannot_start_is_told_in_the_channel() {
    let bench = job_bench(&[]).await;
    bench.sessions.archive_deployment(JOB_DEPLOYMENT, true);
    let started = bench.sb().run_now(&bench.job().await).await.expect("asked");
    assert!(matches!(started, Started::Failed(_)), "{started:?}");
    let notes = bench.world.own_threads("");
    assert_eq!(notes.len(), 1);
    assert!(notes[0].text.contains("A job run could not start"));
    assert_eq!(latest_run(&bench).await.status, RunStatus::Failed);
    assert_eq!(bench.job().await.active_run, None);
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_can_become_a_conversation() {
    let bench = job_bench(&[]).await;
    bench.sessions.script(async |turn: Turn| {
        if !turn.text().contains("Run the hourly check.") {
            return turn.say(format!("Echo: {}", turn.last_line()));
        }
        let described = turn
            .call("describe_conversation", json!({ "title": "x" }))
            .await;
        assert!(described.text.contains("no conversation to describe"));
        let update = turn.call("send_update", json!({ "text": "x" })).await;
        assert!(update.is_error, "{}", update.text);
        let message = json!({ "message": "Found an anomaly, let us discuss." });
        let converted = turn.call("convert_to_conversation", message).await;
        assert!(!converted.is_error, "{}", converted.text);
        turn.say("Here are the details.");
    });
    let session_id = run(&bench).await;
    eventually("the thread", async || {
        !bench.world.own_threads("Found an anomaly").is_empty()
    })
    .await;
    let root = bench.world.own_threads("Found an anomaly")[0].id.clone();
    bench.shows(&root, "Here are the details.").await;
    ended(&bench, RunStatus::Succeeded).await;
    assert_eq!(bench.owner(&root).await, session_id);
    bench.reply(&root, "Tell me more").await;
    bench.shows(&root, "Echo: Tell me more").await;
    bench.created(1).await;
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_needs_a_person_gets_a_thread() {
    let bench = job_bench(&[]).await;
    bench.sessions.script(async |turn: Turn| {
        let decision = turn.confirm("bash", json!({ "command": "ls" })).await;
        turn.say(format!("Decided: {decision:?}"));
    });
    let session_id = run(&bench).await;
    eventually("the confirmation", async || {
        !bench.world.own_posts(|post| post.card.is_some()).is_empty()
    })
    .await;
    let post = bench.card_post("The agent asks to use a tool");
    let cards = bench.sb().store.thread_cards(CHANNEL, &post.root_id).await;
    let card_id = cards.expect("read")[0].card_id.clone();
    let click = super::support::bench::click(&post, &card_id, "switchboard.deny", json!({}));
    bench.sb().click_confirmation(click).await.expect("handled");
    bench.shows(&post.root_id, "Decided: Deny").await;
    assert_eq!(bench.owner(&post.root_id).await, session_id);
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_the_job_cancels_its_run() {
    let bench = job_bench(&[]).await;
    bench
        .sessions
        .script(async |_: Turn| std::future::pending::<()>().await);
    let session_id = run(&bench).await;
    eventually("the run works", async || {
        bench.sessions.status(&session_id) == SessionStatus::Running
    })
    .await;
    bench.sb().remove_job(CHANNEL).await.expect("removed");
    assert_eq!(
        bench.sb().store.channel_job(CHANNEL).await.expect("read"),
        None
    );
    eventually("the session is archived", async || {
        bench
            .sessions
            .inspect(&session_id, |stored| stored.session.archived_at.is_some())
    })
    .await;
    settle().await;
    assert!(bench.world.own_posts(|_| true).is_empty());
    bench.stop().await;
}

#[tokio::test]
async fn a_job_needs_an_initial_message_and_no_clashing_tools() {
    let bench = job_bench(&[]).await;
    let sb = bench.sb();
    let problems = async |id: &str, kind| sb.deployment_problems(id, kind).await.expect("read");
    use crate::store::sessions::SessionKind::{Conversation, Job};
    assert!(problems(JOB_DEPLOYMENT, Job).await.is_empty());
    assert!(
        problems(CONVERSATION_DEPLOYMENT, Conversation)
            .await
            .is_empty()
    );
    bench
        .sessions
        .add_deployment("depl_00000009", "silent", super::support::AGENT, "");
    assert!(problems("depl_00000009", Conversation).await.is_empty());
    assert_matches(
        &problems("depl_00000009", Job).await.join(),
        "initial message",
    );
    let clash = switchboard_core::agent::Tool::Custom {
        name: "send_update".to_owned(),
        description: "x".to_owned(),
        input_schema: json!({ "type": "object" }),
    };
    bench
        .sessions
        .add_agent("agent_00000009", "Clash", &[clash]);
    bench
        .sessions
        .add_deployment("depl_00000008", "clash", "agent_00000009", "Hello");
    assert_matches(
        &problems("depl_00000008", Conversation).await.join(),
        "tools named like Switchboard's: send_update",
    );
    assert_eq!(problems("depl_99999999", Conversation).await.len(), 1);
    bench.stop().await;
}

trait Joined {
    fn join(&self) -> String;
}

impl Joined for Vec<String> {
    fn join(&self) -> String {
        self.as_slice().join("\n")
    }
}
