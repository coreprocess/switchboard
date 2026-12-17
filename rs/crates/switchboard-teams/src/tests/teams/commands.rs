//! What admins do: the settings card, jobs, and the status everyone may see.

use serde_json::json;
use switchboard_core::agent::Tool;

use super::bench::{TeamsBench, ada, jane, teams_bench, with};
use crate::tests::{
    assert_matches,
    support::{
        AGENT, CHANNEL, CONVERSATION_DEPLOYMENT, JOB_DEPLOYMENT,
        agent::{Gate, Turn},
        eventually, settle,
        world::Reading,
    },
};

const ONLY_ADMINS: &str = "Only Switchboard admins can change this.";
const JOB: &str = "7 * * * *";

async fn with_job(running: bool) -> TeamsBench {
    let bench = teams_bench(running).await;
    let saved = bench
        .save(json!({ "job_deployment": JOB_DEPLOYMENT, "job_cron": JOB }))
        .await;
    assert!(saved.shown().contains("Saved by Ada Admin"), "{saved:?}");
    bench
}

#[tokio::test(flavor = "multi_thread")]
async fn only_admins_change_settings_and_everyone_sees_the_status() {
    let bench = teams_bench(false).await;
    let status = bench.command(jane(), "status").await;
    assert_matches(&status, "not set up in this channel");
    for word in ["settings", "pause", "resume", "run", "disconnect"] {
        assert_eq!(bench.command(jane(), word).await, ONLY_ADMINS, "{word}");
    }
    let data = json!({
        "switchboard_settings": CHANNEL,
        "conversation_deployment": CONVERSATION_DEPLOYMENT,
    });
    for verb in [
        "switchboard.settings.save",
        "switchboard.settings.disconnect",
    ] {
        let reply = bench.deliver(&bench.click("1", verb, data.clone())).await;
        assert_eq!(reply.shown(), ONLY_ADMINS, "{verb}");
    }
    assert!(bench.binding().await.is_none());
    assert_matches(
        &bench.command(ada(), "run").await,
        "not set up in this channel",
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_settings_card_offers_the_deployments() {
    let bench = teams_bench(false).await;
    let card = bench.command(ada(), "settings").await;
    assert_matches(&card, "Switchboard settings · ops");
    assert!(card.contains(CONVERSATION_DEPLOYMENT), "{card}");
    let option = format!("ops-hourly-check · {JOB_DEPLOYMENT} · Ops Agent v1");
    assert!(card.contains(&option), "{card}");
    assert!(!card.contains("Disconnect"), "nothing to disconnect yet");
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_that_do_not_work_are_refused_on_the_card() {
    let bench = teams_bench(false).await;
    let clashing = Tool::Custom {
        name: "send_update".to_owned(),
        description: "x".to_owned(),
        input_schema: json!({ "type": "object" }),
    };
    bench
        .sessions
        .add_agent("agent_00000009", "Clash", &[clashing]);
    bench
        .sessions
        .add_deployment("depl_00000009", "clash", "agent_00000009", "");
    bench
        .sessions
        .add_deployment("depl_00000008", "wordless", AGENT, "");
    let job = |deployment: &str, cron: &str, zone: &str| json!({ "job_deployment": deployment, "job_cron": cron, "job_timezone": zone });
    let cases = [
        (
            json!({ "conversation_deployment": "" }),
            "Choose a conversation deployment",
        ),
        (
            json!({ "conversation_deployment": "depl_00000009" }),
            "tools named like Switchboard's: send_update",
        ),
        (
            job(JOB_DEPLOYMENT, "every hour", "Europe/Berlin"),
            "cron expression with five fields",
        ),
        (
            job(JOB_DEPLOYMENT, JOB, "Europe/Atlantis"),
            "Unknown time zone",
        ),
        (
            job("../x", JOB, "Europe/Berlin"),
            "The job deployment is not valid",
        ),
        (
            job("depl_00000008", JOB, "Europe/Berlin"),
            "initial message",
        ),
    ];
    for (inputs, problem) in cases {
        let card = bench.save(inputs.clone()).await.shown();
        assert!(card.contains(problem), "{inputs}: {card}");
        assert!(bench.binding().await.is_none(), "{inputs}");
    }
    let odd = bench.save(json!({ "job_cron": 7 })).await;
    assert_eq!(odd.shown(), "Unknown action.");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_status_names_deployments_job_and_read_access() {
    let bench = with_job(false).await;
    let status = bench.command(jane(), "status").await;
    assert_matches(&status, r"^\*\*Switchboard in ops\*\*");
    assert_matches(
        &status,
        &format!(
            "Conversation deployment: ops-conversation · {CONVERSATION_DEPLOYMENT} · Ops Agent v1"
        ),
    );
    assert_matches(
        &status,
        r"Job: `7 \* \* \* \*` \(Europe/Berlin\), on; last run: none; next run: \d",
    );
    assert_matches(&status, r"- Read access: ✅ \(checked just now\)");

    bench.world.set_reading(Reading::Denied);
    let denied = bench.command(jane(), "status").await;
    assert_matches(
        &denied,
        r"⚠️ Read access: denied since .* \(checked just now\); messages without @Switchboard do not reach",
    );
    let warnings = bench
        .world
        .own_threads("⚠️ **Switchboard cannot read this channel**");
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].text.contains("ChannelMessage.Read.Group"));

    bench.world.set_reading(Reading::Down);
    assert_matches(
        &bench.command(jane(), "status").await,
        r"Read access: denied since .* \(last checked .*; the check failed just now\)",
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_channel_missing_in_the_teams_list_gets_a_note() {
    let bench = teams_bench(false).await;
    let private = "19:private@thread.tacv2";
    let mut click = bench.click(
        "1",
        "switchboard.settings.save",
        json!({ "switchboard_settings": private, "conversation_deployment": CONVERSATION_DEPLOYMENT }),
    );
    click["channelData"]["channel"]["id"] = private.into();
    click["conversation"]["id"] = format!("{private};messageid=1").into();
    let card = bench.deliver(&with(click, json!({ "from": ada() }))).await;
    assert_matches(&card.shown(), "private or shared");
    let binding = bench.binding().await.expect("bound");
    assert_eq!(binding.channel_id, private);
    assert!(binding.channel_note.is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_job_runs_on_demand_and_pauses() {
    let bench = with_job(true).await;
    let gate = Gate::default();
    let at_gate = gate.clone();
    bench.sessions.script(move |turn: Turn| {
        let gate = at_gate.clone();
        async move {
            gate.pass().await;
            turn.say("All deployments are fine.");
        }
    });
    assert_eq!(bench.command(ada(), "pause").await, "⏸️ The job is paused.");
    assert_matches(&bench.command(jane(), "status").await, r"\), paused; ");
    let started = bench.command(ada(), "run").await;
    let session_id = bench.sessions.ids().pop().expect("a session");
    assert_eq!(
        started,
        format!("▶️ Job run started (session `{session_id}`).")
    );
    assert_matches(
        &bench.command(jane(), "status").await,
        "last run: running since ",
    );
    assert_matches(
        &bench.command(ada(), "run").await,
        "previous run is still active",
    );
    gate.open();
    eventually("the run ends", async || {
        let job = bench.sb().store.channel_job(CHANNEL).await.expect("read");
        job.is_some_and(|job| job.active_run.is_none())
    })
    .await;
    assert_matches(
        &bench.command(jane(), "status").await,
        r"last run: skipped .*, started \d",
    );
    assert_eq!(bench.command(ada(), "resume").await, "▶️ The job is on.");

    bench.sessions.archive_deployment(JOB_DEPLOYMENT, true);
    assert_matches(
        &bench.command(ada(), "run").await,
        "^The run could not start: ",
    );
    bench.teams.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn disconnecting_ends_the_channels_sessions() {
    let bench = with_job(true).await;
    let root = bench.message(None, "Hello");
    bench.deliver(&root).await;
    let root_id = root["id"].as_str().expect("an ID");
    bench.shows(root_id, "Echo: Hello").await;
    let card = bench.command(ada(), "settings").await;
    assert!(card.contains("Disconnect"), "{card}");
    assert_matches(
        &bench.command(ada(), "disconnect").await,
        "^🔌 Switchboard is disconnected",
    );
    assert!(bench.binding().await.is_none());
    let job = bench.sb().store.channel_job(CHANNEL).await.expect("read");
    assert!(job.is_none());
    assert_eq!(
        bench
            .world
            .own_threads("🔌 Switchboard was disconnected")
            .len(),
        1
    );
    bench.deliver(&bench.message(None, "anyone?")).await;
    settle().await;
    assert_eq!(bench.sessions.count(), 1);
    let active = bench.sb().store.active_sessions_of(CHANNEL).await;
    assert!(active.expect("read").is_empty(), "the session is archived");
    bench.teams.stop().await;
}
