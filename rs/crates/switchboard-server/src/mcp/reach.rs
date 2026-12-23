//! Which agents a client may work with: those the person may, as long as the agent's setup opens it to MCP clients.
//! It is checked with every call, so closing an agent or taking a right away counts at once.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};
use switchboard_core::{
    agent::{Agent, AgentStatus},
    setup::Setup,
};

use crate::{
    AppState,
    access::Access,
    error::{ApiError, ApiResult, ErrorKind},
};

#[derive(Clone, Copy)]
pub enum Use {
    Read,
    Write,
}

/// An agent with what matters of the agents below it.
pub struct Reached {
    pub agent: Agent,
    /// The agents below it, at any depth, that clients reach, too.
    pub below: Vec<Agent>,
    /// Whether any agent below it still has something to do, also one that clients do not reach.
    pub is_awaiting_others: bool,
    /// Everyone in its crew whom clients reach.
    pub reachable_ids: HashSet<String>,
}

impl Reached {
    /// Whether the agent, asleep, wakes by itself when what it started is done.
    pub const fn is_waiting(&self) -> bool {
        let agent = &self.agent;
        let has_calls = agent.running_calls > 0 || agent.waiting_approvals > 0;
        !agent.is_stopped && (has_calls || self.is_awaiting_others)
    }
}

/// The agent's page in the web app.
pub fn page_of(state: &AppState, agent_id: &str) -> String {
    state.config.address(&format!("/agents/{agent_id}")).into()
}

/// Where a person decides about a tool call.
pub fn call_page_of(state: &AppState, agent_id: &str, call_id: &str) -> String {
    let path = format!("/agents/{agent_id}?call={call_id}");
    state.config.address(&path).into()
}

/// The agent, for who may use it this way.
pub async fn reach(state: &AppState, access: &Access, id: &str, wanted: Use) -> ApiResult<Reached> {
    let found = state.db.agent(id).await?;
    let agent = match wanted {
        Use::Read => access.readable(found),
        Use::Write => access.writable(found),
    }?;
    let crew = [agent.crew_id.clone()];
    let setups = state.db.crew_setups(&crew).await?;
    let reachable_ids = reachable_ids(&setups);
    if !reachable_ids.contains(&agent.id) {
        return Err(ApiError::new(
            ErrorKind::PermissionError,
            format!(
                "This agent is not open to MCP clients. Your user can go on in the web app: {}",
                page_of(state, &agent.id)
            ),
        ));
    }
    let mut below = below(state.db.agents_of_crews(&crew).await?, &agent.id);
    let is_awaiting_others = below.iter().any(is_busy);
    below.retain(|other| reachable_ids.contains(&other.id));
    Ok(Reached {
        agent,
        below,
        is_awaiting_others,
        reachable_ids,
    })
}

/// The agents whose setups open them to clients.
pub fn reachable_ids(setups: &HashMap<String, Setup>) -> HashSet<String> {
    let open = setups.iter().filter(|(_, setup)| setup.reachable_over_mcp);
    open.map(|(id, _)| id.clone()).collect()
}

fn is_busy(agent: &Agent) -> bool {
    agent.status == AgentStatus::Working || agent.running_calls > 0 || agent.waiting_approvals > 0
}

/// The agents of a crew that were started by this one, or by one of those.
fn below(crew: Vec<Agent>, id: &str) -> Vec<Agent> {
    let mut callers = vec![id.to_owned()];
    let mut rest = crew;
    let mut below = Vec::new();
    while let Some(caller) = callers.pop() {
        let (started, others): (Vec<_>, Vec<_>) = rest
            .into_iter()
            .partition(|agent| agent.caller_id.as_ref() == Some(&caller));
        callers.extend(started.iter().map(|agent| agent.id.clone()));
        below.extend(started);
        rest = others;
    }
    below
}

/// What every answer about an agent begins with.
pub fn facts_of(state: &AppState, agent: &Agent) -> Value {
    let mut facts = json!({
        "agent_id": agent.id,
        "name": agent.name,
        "state": agent.status,
        "link": page_of(state, &agent.id),
    });
    if agent.is_stopped {
        facts["stopped"] = true.into();
    }
    if let Some(blocked) = &agent.blocked {
        facts["blocked"] = json!(blocked);
    }
    facts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(id: &str, caller_id: Option<&str>) -> Agent {
        let agent = json!({
            "id": id, "space_id": "space_1", "crew_id": "crew_1", "caller_id": caller_id, "name": id, "task": "t",
            "source": {"type": "own"}, "deviations": {}, "revision": 1, "sandbox_of": id, "status": "sleeping",
            "is_stopped": false, "waiting_approvals": 0, "running_calls": 0, "loops": 0, "channels": [],
            "created_at": "2026-01-01T00:00:00Z", "last_active_at": "2026-01-01T00:00:00Z",
        });
        serde_json::from_value(agent).expect("an agent")
    }

    #[test]
    fn everyone_below_is_found() {
        let crew = || {
            vec![
                agent("lead", None),
                agent("a", Some("lead")),
                agent("b", Some("lead")),
                agent("a1", Some("a")),
            ]
        };
        let ids = |id| {
            let mut ids: Vec<String> = below(crew(), id).into_iter().map(|one| one.id).collect();
            ids.sort();
            ids
        };
        assert_eq!(ids("lead"), ["a", "a1", "b"]);
        assert_eq!(ids("a"), ["a1"]);
        assert!(ids("b").is_empty());
    }
}
