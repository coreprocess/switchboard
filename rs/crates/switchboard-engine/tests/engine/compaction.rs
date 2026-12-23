//! Conversations that get too long.

use serde_json::json;
use switchboard_core::{
    agent::{AgentStatus, BlockKind},
    model::ModelError,
};

use crate::common::{Stage, calls, latest, says};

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
    let small = json!({"model": {"id": "small"}});
    let small = stage.profession("small", small).await;
    let agent = stage.begin(&small, "One").await;
    stage.rests(&agent).await;
    stage.say(&agent, "Two").await;
    stage.wait_for(&agent, "context.compacted").await;
    stage.rests(&agent).await;
    assert_eq!(stage.texts(&agent).await, ["before", "after"]);
    let requests = stage.models.requests();
    let last = requests.last().expect("a request");
    assert_eq!(last.messages.len(), 1);
    assert!(last.messages[0].text().ends_with("Two"));
    // nothing of the setup changed, so nothing is told
    assert!(!stage.types(&agent).await.contains(&"setup.changed"));
}

#[tokio::test]
async fn a_message_the_model_cannot_take_blocks_the_agent() {
    // the summary itself works, but the long message stays unanswered and as long as it is
    let stage = Stage::new(|request| match latest(request) {
        text if text.contains("<conversation>") => says("The user sent something long."),
        text if text.contains("LONG") => Err(ModelError::ContextTooLong),
        text => says(&text),
    })
    .await;
    stage.start();
    let agent = stage.lead("Hello").await;
    stage.rests(&agent).await;
    stage.say(&agent, "LONG").await;
    assert_eq!(stage.is_blocked(&agent).await, BlockKind::ModelFailed);
    let block = stage.agent(&agent.id).await.blocked.expect("a block");
    assert!(block.reason.contains("too long"), "{}", block.reason);
    let asked = stage.models.requests().len();
    assert!(asked <= 5, "{asked} requests");
    // a later message gets an answer: the long one is summarised with the rest
    stage.say(&agent, "Never mind").await;
    let text = stage.hears(&agent, "Never mind").await;
    assert!(text.ends_with("Never mind"));
    assert_eq!(stage.rests(&agent).await.status, AgentStatus::Sleeping);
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
    let agent = stage.lead("Hello").await;
    stage.rests(&agent).await;
    stage.say(&agent, "TOO MUCH").await;
    stage.wait_for(&agent, "context.compacted").await;
    stage.rests(&agent).await;
    // the greeting, the useless summary, the real one and the answer
    let crew = stage.db.crew(&agent.crew_id).await.expect("read");
    let usage = crew.expect("the crew").usage;
    assert_eq!(usage.list_cost_usd.micros(), 4 * 110);
}

#[tokio::test]
async fn a_second_try_for_a_summary_needs_a_budget() {
    let stage = Stage::new(|request| match latest(request) {
        text if text.contains("[switchboard:compaction]") => calls(&[("bash", json!({}))]),
        text if text == "TOO MUCH" => Err(ModelError::ContextTooLong),
        text => says(&text),
    })
    .await;
    stage.start();
    // enough for the greeting and one summary
    let spender = json!({"budget": {"max_list_cost_usd": 0.00022}});
    let spender = stage.profession("spender", spender).await;
    let agent = stage.begin(&spender, "Hello").await;
    stage.rests(&agent).await;
    stage.say(&agent, "TOO MUCH").await;
    assert_eq!(stage.is_blocked(&agent).await, BlockKind::BudgetReached);
    assert_eq!(stage.models.requests().len(), 3);
}
