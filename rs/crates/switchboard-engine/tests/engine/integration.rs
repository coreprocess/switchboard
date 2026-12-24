//! What an integration adds to agents.

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use serde_json::{Value, json};
use switchboard_core::{
    Error, Result,
    agent::Agent,
    content::{Block, text_of},
    model::ToolSpec,
    service::{AgentService, Integration, IntegrationCall, Registration, ToolOutput},
};
use switchboard_engine::Engine;

use crate::common::{Stage, latest_raw, obedient};

/// A place with one thread, whose agent is the first one that asked for its tools.
struct Board {
    engine: Engine,
    calls: AtomicUsize,
}

#[async_trait]
impl Integration for Board {
    async fn tools(&self, agent: &Agent) -> Result<Vec<ToolSpec>> {
        if !agent.is_lead() {
            return Ok(Vec::new());
        }
        let names = ["pin", "fetch", "lose", "long", "slow", "break"];
        Ok(names
            .into_iter()
            .map(|name| ToolSpec {
                name: name.to_owned(),
                description: "Works on the board".to_owned(),
                input_schema: json!({"type": "object"}),
            })
            .collect())
    }

    async fn instructions(&self, agent: &Agent) -> Result<Option<String>> {
        Ok(agent
            .is_lead()
            .then(|| "# The board\n\nPin what matters.".to_owned()))
    }

    async fn call(&self, call: IntegrationCall<'_>) -> Result<ToolOutput> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        match call.tool {
            "pin" => {
                let path = call.input["path"].as_str().unwrap_or_default();
                match call.sandbox.read(path, 1_000).await {
                    Ok(content) => Ok(ToolOutput::text(format!("pinned {} bytes", content.len()))),
                    Err(Error::Internal(error)) => Err(Error::Internal(error)),
                    Err(error) => Ok(ToolOutput::error(error.to_string())),
                }
            }
            "fetch" => {
                let file = self
                    .engine
                    .put_file("plan.txt", "text/plain", b"the plan")
                    .await?;
                Ok(ToolOutput {
                    file_ids: vec![file.id],
                    ..ToolOutput::text("Here it is.")
                })
            }
            "lose" => Ok(ToolOutput {
                file_ids: vec!["file_gone".to_owned()],
                ..ToolOutput::text("Here it is.")
            }),
            "long" => Ok(ToolOutput::text("line\n".repeat(40_000))),
            "slow" => {
                tokio::time::sleep(Duration::from_secs(600)).await;
                Ok(ToolOutput::text("never"))
            }
            _ => Err(Error::internal("the board fell off the wall")),
        }
    }

    async fn registrations(&self, agent_ids: &[String]) -> Result<Vec<Registration>> {
        Ok(vec![Registration {
            agent_id: agent_ids[agent_ids.len() - 1].clone(),
            channel_id: "channel_1".to_owned(),
            channel_name: "ops".to_owned(),
            thread_id: "thread_1".to_owned(),
            title: "[teams] Outage".to_owned(),
            url: None,
        }])
    }
}

fn board(stage: &Stage) -> Arc<Board> {
    Arc::new(Board {
        engine: stage.engine.clone(),
        calls: AtomicUsize::new(0),
    })
}

fn bash(command: &str) -> (&'static str, Value) {
    ("bash", json!({"command": command}))
}

#[tokio::test]
async fn an_integration_brings_tools_instructions_and_files() {
    let stage = Stage::new(obedient).await;
    let board = board(&stage);
    stage.start_with(vec![board.clone()]);
    let lead = stage.lead("Hello").await;
    let out = stage
        .run(&lead, &[bash("echo hello > note"), ("fetch", json!({}))])
        .await;
    assert!(
        out[1]
            .0
            .starts_with("Here it is.\n\n[switchboard:files] in your sandbox:\n- /mnt/files/"),
        "{out:?}"
    );
    // what Switchboard says stands beside the result, not in it
    let requests = stage.models.requests();
    let read = &requests.last().expect("a request").messages;
    let blocks = &read.last().expect("a message").content;
    let is_result = |block: &Block| matches!(block, Block::ToolResult { .. });
    let first_note = blocks.iter().position(|block| !is_result(block));
    assert_eq!(first_note, Some(2), "{blocks:?}");
    assert!(blocks[2..].iter().all(|block| !is_result(block)));
    for block in &blocks[..2] {
        let Block::ToolResult { content, .. } = block else {
            continue;
        };
        assert!(!text_of(content).contains("[switchboard:"), "{content:?}");
    }
    let path = out[1]
        .0
        .split_whitespace()
        .find(|word| word.starts_with("/mnt/files/"));
    let path = path.expect("a path");
    let out = stage
        .run(
            &lead,
            &[
                bash(&format!("cat {path}")),
                ("pin", json!({"path": "note"})),
                ("pin", json!({"path": "none"})),
                ("break", json!({})),
            ],
        )
        .await;
    assert_eq!(out[0].0, "the plan");
    assert_eq!(out[1], ("pinned 6 bytes".to_owned(), false));
    assert!(out[2].1 && out[2].0.contains("/workspace/none"), "{out:?}");
    assert!(out[3].1 && !out[3].0.contains("wall"), "{out:?}");
    assert_eq!(board.calls.load(Ordering::SeqCst), 4, "each call once");

    stage
        .call(
            &lead,
            "start_agent",
            json!({"name": "helper", "task": "Hello"}),
        )
        .await;
    stage.crew_rests(&lead).await;
    let requests = stage.models.requests();
    let of = |name: &str| {
        let own = requests
            .iter()
            .rfind(|request| crate::common::is(request, name));
        own.expect("a request")
    };
    assert!(
        of("lead")
            .system
            .ends_with("# The board\n\nPin what matters.")
    );
    assert!(of("lead").tools.iter().any(|tool| tool.name == "pin"));
    assert!(!of("helper").system.contains("# The board"));
    assert!(of("helper").tools.iter().all(|tool| tool.name != "pin"));
    let crew = stage.call(&lead, "list_crew", json!({})).await;
    assert!(crew.contains("thread thread_1 in \"ops\": \""), "{crew}");
    assert!(!crew.contains("[teams]"), "{crew}");
}

#[tokio::test]
async fn a_large_result_goes_to_a_file() {
    let stage = Stage::new(obedient).await;
    stage.start_with(vec![board(&stage)]);
    let lead = stage.lead("Hello").await;
    let out = stage.run(&lead, &[("long", json!({}))]).await.remove(0).0;
    assert!(out.len() < 21_000, "{} bytes", out.len());
    let (_, note) = out
        .split_once("[The result is 200000 bytes long and cut here;")
        .expect("a note");
    let path = note
        .trim()
        .trim_start_matches("the complete text is in ")
        .trim_end_matches(".]");
    assert_eq!(
        stage.run(&lead, &[bash(&format!("wc -l < {path}"))]).await[0].0,
        "40000"
    );
}

#[tokio::test]
async fn a_stop_ends_the_call_of_an_integration() {
    let stage = Stage::new(obedient).await;
    let board = board(&stage);
    stage.start_with(vec![board.clone()]);
    let lead = stage.lead("> slow {}").await;
    while board.calls.load(Ordering::SeqCst) == 0 {
        crate::common::pause().await;
    }
    stage.engine.stop(&lead.id).await.expect("stopped");
    assert!(stage.rests(&lead).await.is_stopped);
    stage.say(&lead, "And now?").await;
    stage.hears(&lead, "And now?").await;
    let requests = stage.models.requests();
    let read = latest_raw(requests.last().expect("a request"));
    assert!(read.contains("stopped"), "{read}");
    assert_eq!(board.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_result_without_its_file_reaches_the_agent() {
    let stage = Stage::new(obedient).await;
    stage.start_with(vec![board(&stage)]);
    let lead = stage.lead("Hello").await;
    let lose = [("lose", json!({}))];
    // a new sandbox can take long while all tests run
    let out = tokio::time::timeout(Duration::from_secs(60), stage.run(&lead, &lose)).await;
    let (text, is_error) = out.expect("nothing hangs").remove(0);
    assert!(is_error && text.starts_with("Here it is."), "{text}");
    assert!(text.contains("are missing"), "{text}");
}
