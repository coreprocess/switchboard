//! How agents stand: one of them in detail, or many in a list.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};
use switchboard_core::{Error, agent::Agent, crew::Crew, text::clip};
use switchboard_db::calls::{CallStatus, ToolCall};

use super::{
    catalog::workspace_names,
    messages::{shown_approvals, tool_name},
    reach::{Reached, facts_of, reachable_ids},
};
use crate::{
    AppState,
    access::Access,
    error::ApiResult,
    routes::crews::{CrewQuery, CrewView, page},
};

const MAX_LOOP_CHARS: usize = 300;

/// Which agents a client lists.
pub struct Listing {
    /// Also the agents other people started, as far as the person may read them.
    pub all: bool,
    pub active: bool,
    pub before: Option<String>,
    /// How many crews one page covers.
    pub limit: i64,
}

/// The state of one agent, of its running calls, and of the agents below it.
pub async fn of(state: &AppState, reached: &Reached) -> ApiResult<Value> {
    let agent = &reached.agent;
    let calls = state.db.open_calls(&agent.id).await?;
    let is_running =
        |call: &&ToolCall| matches!(call.status, CallStatus::Pending | CallStatus::Running);
    let running: Vec<String> = calls.iter().filter(is_running).map(tool_name).collect();
    let loops = state
        .db
        .loops(std::slice::from_ref(&agent.id))
        .await?
        .into_iter()
        .map(|own| {
            json!({
                "message": clip(&own.message, MAX_LOOP_CHARS),
                "rhythm": own.rhythm,
                "next_at": own.next_at,
            })
        });
    let crew = state.db.crew(&agent.crew_id).await?;
    let crew = crew.ok_or_else(|| Error::not_found("the crew"))?;
    let mut facts = facts_of(state, agent);
    add_task(&mut facts, agent, &reached.reachable_ids);
    facts["running_calls"] = json!(running);
    facts["waits_for_approval"] = shown_approvals(state, reached).await?.into();
    facts["loops"] = loops.collect::<Vec<_>>().into();
    facts["subagents"] = reached
        .below
        .iter()
        .map(|below| shown(state, below, &reached.reachable_ids))
        .collect::<Vec<_>>()
        .into();
    facts["cost_usd"] = cost(&crew);
    facts["budget"] = json!(crew.budget);
    facts["started_at"] = json!(agent.created_at);
    facts["last_active_at"] = json!(agent.last_active_at);
    Ok(facts)
}

/// What the agent and everyone started with it cost so far at list prices; unknown for models without a price.
fn cost(crew: &Crew) -> Value {
    let cost = crew.usage.list_cost_usd;
    if cost.micros() == 0 && crew.usage.output_tokens > 0 {
        return "unknown".into();
    }
    json!(cost)
}

/// The words of a caller are shown to those who reach the caller, too.
fn add_task(facts: &mut Value, agent: &Agent, reachable_ids: &HashSet<String>) {
    let caller = agent.caller_id.as_ref();
    if caller.is_none_or(|caller| reachable_ids.contains(caller)) {
        facts["task"] = agent.task.as_str().into();
    }
}

/// An agent in a list.
fn shown(state: &AppState, agent: &Agent, reachable_ids: &HashSet<String>) -> Value {
    let mut facts = facts_of(state, agent);
    add_task(&mut facts, agent, reachable_ids);
    facts["subagent_of"] = json!(agent.caller_id);
    facts["waiting_approvals"] = agent.waiting_approvals.into();
    facts["last_active_at"] = json!(agent.last_active_at);
    facts
}

/// The agents clients reach, newest crews first. Crews without one are passed over: an empty page is the last one.
pub async fn list(state: &AppState, access: &Access, listing: Listing) -> ApiResult<Value> {
    let workspaces = workspace_names(state).await?;
    let mut before = listing.before;
    loop {
        let query = CrewQuery {
            mine: !listing.all,
            active: listing.active,
            before,
            limit: Some(listing.limit),
            ..CrewQuery::default()
        };
        let page = page(state, access, query).await?;
        let agents = open_agents(state, &page.data, &workspaces).await?;
        if !agents.is_empty() || page.next.is_none() {
            return Ok(json!({"agents": agents, "next": page.next}));
        }
        before = page.next;
    }
}

async fn open_agents(
    state: &AppState,
    crews: &[CrewView],
    workspaces: &HashMap<String, String>,
) -> ApiResult<Vec<Value>> {
    let ids: Vec<String> = crews.iter().map(|view| view.crew.id.clone()).collect();
    let reachable_ids = reachable_ids(&state.db.crew_setups(&ids).await?);
    let agents = crews
        .iter()
        .flat_map(|view| &view.agents)
        .filter(|agent| reachable_ids.contains(&agent.id))
        .map(|agent| {
            let mut facts = shown(state, agent, &reachable_ids);
            facts["workspace"] = json!(workspaces.get(&agent.space_id));
            facts["started_by"] = json!(agent.started_by.as_ref().map(|person| &person.name));
            facts
        });
    Ok(agents.collect())
}
