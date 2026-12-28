//! Several pods on one database: a crew has one pod at a time, and another one goes on where it stopped.

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use serde_json::json;
use switchboard_core::{
    Result,
    agent::{Agent, AgentStatus},
    event::EventBody,
    model::{ModelRequest, ToolSpec},
    service::{Integration, IntegrationCall, Registration, ToolOutput},
};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::common::{Answer, ScriptedModels, Stage, calls, latest, pause, says};

/// A tool that is done when the test says so, and counts how often it is carried out by any pod.
struct Gate {
    open: Semaphore,
    begun: AtomicUsize,
    /// Calls that were carried out or given up.
    over: AtomicUsize,
}

/// A call at the gate, until its pod is through with it.
struct Passing<'a>(&'a Gate);

impl Drop for Passing<'_> {
    fn drop(&mut self) {
        self.0.over.fetch_add(1, Ordering::SeqCst);
    }
}

impl Gate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            open: Semaphore::new(0),
            begun: AtomicUsize::new(0),
            over: AtomicUsize::new(0),
        })
    }

    /// Whatever goes through the gate from now on is done at once.
    fn open(&self) {
        self.open.close();
    }
}

#[async_trait]
impl Integration for Gate {
    async fn tools(&self, _agent: &Agent) -> Result<Vec<ToolSpec>> {
        Ok(vec![ToolSpec {
            name: "pass".to_owned(),
            description: "Goes through the gate".to_owned(),
            input_schema: json!({"type": "object"}),
        }])
    }

    async fn instructions(&self, _agent: &Agent) -> Result<Option<String>> {
        Ok(None)
    }

    async fn call(&self, _call: IntegrationCall<'_>) -> Result<ToolOutput> {
        self.begun.fetch_add(1, Ordering::SeqCst);
        let _passing = Passing(self);
        // it is never given a permit: it waits until the gate is closed for waiting
        let _ = self.open.acquire().await;
        Ok(ToolOutput::text("done"))
    }

    async fn registrations(&self, _agent_ids: &[String]) -> Result<Vec<Registration>> {
        Ok(Vec::new())
    }
}

fn works(request: &ModelRequest) -> Answer {
    match latest(request).as_str() {
        "Go" => calls(&[("pass", json!({}))]),
        text => says(text),
    }
}

/// What a crashed pod or one without a connection leaves behind.
pub async fn end_leases(stage: &Stage) {
    sqlx::query("update crews set lease_until = now() - interval '1 second'")
        .execute(stage.db.pool())
        .await
        .expect("the leases end");
}

async fn count(stage: &Stage, agent: &Agent, kind: &str) -> usize {
    let types = stage.types(agent).await;
    types.iter().filter(|known| **known == kind).count()
}

async fn start_other(stage: &Stage, gate: &Arc<Gate>) {
    let other = stage.other_engine().await;
    tokio::spawn(other.run(vec![gate.clone()], stage.shutdown.clone()));
}

#[tokio::test]
async fn another_pod_goes_on_and_repeats_no_call() {
    let (stage, gate) = (Stage::new(works).await, Gate::new());
    let first = stage.start_with(vec![gate.clone()]);
    let agent = stage.lead("Go").await;
    stage.call_runs(&agent).await;
    // the call is recorded before it begins
    while gate.begun.load(Ordering::SeqCst) == 0 {
        pause().await;
    }
    first.abort();
    end_leases(&stage).await;
    gate.open();
    start_other(&stage, &gate).await;
    let text = stage.hears(&agent, "interrupted by a restart").await;
    assert!(!text.contains("done"), "{text}");
    assert_eq!(stage.rests(&agent).await.status, AgentStatus::Sleeping);
    assert_eq!(gate.begun.load(Ordering::SeqCst), 1);
    assert_eq!(count(&stage, &agent, "call.finished").await, 1);
}

#[tokio::test]
async fn a_pod_that_lost_the_crew_writes_nothing_more() {
    let (stage, gate) = (Stage::new(works).await, Gate::new());
    stage.start_with(vec![gate.clone()]);
    let agent = stage.lead("Go").await;
    stage.call_runs(&agent).await;
    // the first pod lives on and does not know yet that its time is over
    end_leases(&stage).await;
    start_other(&stage, &gate).await;
    stage.hears(&agent, "interrupted by a restart").await;
    stage.rests(&agent).await;
    // its call succeeds now, unless it has learned it already
    gate.open();
    while gate.over.load(Ordering::SeqCst) == 0 {
        pause().await;
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(gate.begun.load(Ordering::SeqCst), 1);
    assert_eq!(stage.texts(&agent).await.len(), 1);
    assert_eq!(count(&stage, &agent, "call.finished").await, 1);
}

#[tokio::test]
async fn a_pod_that_shuts_down_lets_calls_end_and_hands_over() {
    let (stage, gate) = (Stage::new(works).await, Gate::new());
    let shutdown = CancellationToken::new();
    let engine = stage.engine.clone();
    let first = tokio::spawn(engine.run(vec![gate.clone()], shutdown.clone()));
    let agent = stage.lead("Go").await;
    stage.call_runs(&agent).await;
    shutdown.cancel();
    gate.open();
    first.await.expect("it ends by itself");
    let result = stage.wait_for(&agent, "call.finished").await.body;
    let EventBody::CallFinished { content, .. } = result else {
        panic!("the end of the call");
    };
    assert_eq!(content[0].as_text(), Some("done"));
    assert!(stage.texts(&agent).await.is_empty());
    start_other(&stage, &gate).await;
    stage.hears(&agent, "done").await;
    assert_eq!(gate.begun.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn two_pods_share_the_crews() {
    let echo = |request: &ModelRequest| says(&latest(request));
    let stage = Stage::new(echo).await;
    stage.start();
    let models = Arc::new(ScriptedModels::new(echo));
    let other = stage.other_engine_with(&models).await;
    tokio::spawn(other.run(Vec::new(), stage.shutdown.clone()));
    let echo = stage.profession("echo", json!({})).await;
    let mut agents = Vec::new();
    // whoever is first has the crew: it goes on until each of them was
    let has_both = || !stage.models.requests().is_empty() && !models.requests().is_empty();
    while agents.len() < 12 || !has_both() {
        assert!(agents.len() < 300, "one pod has all the crews");
        let number = agents.len();
        agents.push(stage.begin(&echo, &format!("Hello {number}")).await);
    }
    for agent in &agents {
        stage.say(agent, "More").await;
    }
    for (number, agent) in agents.iter().enumerate() {
        stage.rests(agent).await;
        let text = stage.texts(agent).await.join("\n");
        // the second message comes along with the first one or in a turn of its own
        assert_eq!(text, format!("Hello {number}\nMore"));
        assert_eq!(count(&stage, agent, "state.blocked").await, 0);
    }
}
