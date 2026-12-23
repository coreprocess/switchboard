//! What keeps an agent from working until somebody changes something, and how it goes on then.

use serde_json::json;
use switchboard_core::{
    agent::{Agent, AgentStatus, BlockKind},
    crew::{Budget, BudgetOverride, BudgetPeriod},
    model::ModelError,
    money::Usd,
};

use crate::common::{Stage, calls, latest, says};

async fn allow(stage: &Stage, agent: &Agent, micros: i64) {
    let own = BudgetOverride::Limited {
        budget: Budget {
            max_list_cost_usd: Usd::from_micros(micros),
            period: BudgetPeriod::Total,
        },
    };
    let changed = stage.db.set_crew_budget(&agent.crew_id, Some(&own));
    changed.await.expect("changed");
}

#[tokio::test]
async fn a_budget_blocks_the_crew_until_there_is_more() {
    let stage = Stage::new(|request| match latest(request).as_str() {
        text if text.contains("Enough") => says("Good."),
        _ => calls(&[("list_loops", json!({}))]),
    })
    .await;
    stage.start();
    let spender = json!({"budget": {"max_list_cost_usd": 0.0005}});
    let spender = stage.profession("spender", spender).await;
    let agent = stage.begin(&spender, "Go").await;
    assert_eq!(stage.is_blocked(&agent).await, BlockKind::BudgetReached);
    let crew = stage.db.crew(&agent.crew_id).await.expect("read");
    assert_eq!(crew.expect("the crew").spent_usd.micros(), 550);

    // a message waits: it cannot help
    stage.say(&agent, "Enough").await;
    assert_eq!(stage.is_blocked(&agent).await, BlockKind::BudgetReached);
    allow(&stage, &agent, 5_000).await;
    // a pod looks at everyone who is blocked when it starts
    let other = stage.other_engine().await;
    tokio::spawn(other.run(Vec::new(), stage.shutdown.clone()));
    stage.hears(&agent, "Good.").await;
    assert_eq!(stage.rests(&agent).await.status, AgentStatus::Sleeping);
}

#[tokio::test]
async fn a_budget_needs_a_price() {
    let stage = Stage::new(|request| says(&latest(request))).await;
    stage.start();
    let free = json!({"model": {"id": "free"}});
    let free = stage.profession("free", free).await;
    let agent = stage.begin(&free, "Hello").await;
    stage.hears(&agent, "Hello").await;
    stage.rests(&agent).await;
    allow(&stage, &agent, 5_000).await;
    stage.say(&agent, "Again").await;
    assert_eq!(stage.is_blocked(&agent).await, BlockKind::ModelMissing);
}

#[tokio::test]
async fn an_agent_waits_for_its_model() {
    let stage = Stage::new(|request| says(&latest(request))).await;
    stage.models.take_away("big");
    stage.start();
    let agent = stage.lead("Hello").await;
    assert_eq!(stage.is_blocked(&agent).await, BlockKind::ModelMissing);
    let unread = stage.wait_for(&agent, "message.received").await;
    assert_eq!(unread.read_at, None);
    stage.models.bring_back();
    let other = stage.other_engine().await;
    tokio::spawn(other.run(Vec::new(), stage.shutdown.clone()));
    stage.hears(&agent, "Hello").await;
}

#[tokio::test]
async fn an_agent_waits_until_the_models_are_known() {
    let stage = Stage::new(|request| says(&latest(request))).await;
    stage.models.set_unknown(true);
    stage.start();
    let agent = stage.lead("Hello").await;
    assert_eq!(stage.is_blocked(&agent).await, BlockKind::ModelsUnknown);
    stage.models.set_unknown(false);
    let other = stage.other_engine().await;
    tokio::spawn(other.run(Vec::new(), stage.shutdown.clone()));
    stage.hears(&agent, "Hello").await;
}

#[tokio::test]
async fn a_repeated_request_needs_a_budget_as_well() {
    let stage = Stage::new(|request| match latest(request).as_str() {
        "Flaky" => Err(ModelError::Overloaded),
        text => says(text),
    })
    .await;
    stage.start();
    let agent = stage.lead("Hello").await;
    stage.rests(&agent).await;
    stage.say(&agent, "Flaky").await;
    stage.wait_for(&agent, "problem").await;
    // the others of the crew used it up during the pause
    allow(&stage, &agent, 50).await;
    assert_eq!(stage.is_blocked(&agent).await, BlockKind::BudgetReached);
    assert_eq!(stage.models.requests().len(), 2);
}
