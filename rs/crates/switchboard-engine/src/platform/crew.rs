//! `list_crew`, and finding agents of the crew.

use std::{
    collections::{HashMap, HashSet},
    fmt::Write as _,
};

use serde::Deserialize;
use serde_json::json;
use switchboard_core::{
    agent::{Agent, AgentStatus, Source},
    model::{ModelNote, ToolSpec},
    service::Registration,
    setup::Setup,
    text::quoted,
};

use super::Said;
use crate::{
    crew::Member,
    flow::Halt,
    tools::{ToolError, input, refused},
};

pub(super) fn spec() -> ToolSpec {
    super::spec(
        "list_crew",
        "Shows the agents of your crew as a tree: who started whom, what each is there for, whether it works, rests or is \
         blocked and why, its model, its open calls and loops, and the threads it is registered for. Without `all`, \
         agents that only rest are left out.",
        json!({
            "all": {"type": "boolean", "description": "Also the agents that rest and have neither a thread nor a loop."},
        }),
        &[],
    )
}

#[derive(Deserialize)]
pub(super) struct ListInput {
    #[serde(default, deserialize_with = "input::flag")]
    all: bool,
}

/// The agents of a crew with their ties.
pub(super) struct Family {
    pub agents: Vec<Agent>,
}

impl Family {
    /// An agent by its ID, or by its name when only one has it.
    pub fn find(&self, who: &str) -> Result<&Agent, ToolError> {
        let who = who.trim();
        if let Some(agent) = self.agents.iter().find(|agent| agent.id == who) {
            return Ok(agent);
        }
        let mut named = self
            .agents
            .iter()
            .filter(|agent| agent.name.eq_ignore_ascii_case(who));
        match (named.next(), named.next()) {
            (Some(agent), None) => Ok(agent),
            (Some(_), Some(_)) => Err(refused(format!(
                "Several agents are called {}; use the ID.",
                quoted(who)
            ))),
            (None, _) => Err(refused(format!(
                "There is no agent {} in your crew.",
                quoted(who)
            ))),
        }
    }

    pub fn is_below(&self, above: &str, id: &str) -> bool {
        let callers: HashMap<&str, Option<&str>> = self
            .agents
            .iter()
            .map(|agent| (agent.id.as_str(), agent.caller_id.as_deref()))
            .collect();
        let mut next = callers.get(id).copied().flatten();
        while let Some(caller) = next {
            if caller == above {
                return true;
            }
            next = callers.get(caller).copied().flatten();
        }
        false
    }

    fn children<'a>(&'a self, of: Option<&'a str>) -> impl Iterator<Item = &'a Agent> {
        self.agents
            .iter()
            .filter(move |agent| agent.caller_id.as_deref() == of)
    }
}

/// What the lines about the agents are made from.
struct View<'a> {
    family: &'a Family,
    setups: HashMap<String, Setup>,
    notes: HashMap<String, ModelNote>,
    threads: Vec<Registration>,
    shown: HashSet<&'a str>,
    own_id: &'a str,
}

impl Member {
    pub(super) async fn family(&self) -> Result<Family, ToolError> {
        let crew = std::slice::from_ref(&self.crew.id);
        Ok(Family {
            agents: self.engine().db.agents_of_crews(crew).await?,
        })
    }

    /// The agent the input names, if it is below this one.
    pub(super) async fn agent_below(&self, who: &str) -> Result<Agent, ToolError> {
        let family = self.family().await?;
        let agent = family.find(who)?;
        if family.is_below(&self.id, &agent.id) {
            return Ok(agent.clone());
        }
        Err(refused(format!(
            "The agent {} ({}) is not below you.",
            quoted(&agent.name),
            agent.id
        )))
    }

    pub(super) async fn list_crew(&self, input: ListInput) -> Said {
        let family = self.family().await?;
        let db = &self.engine().db;
        let ids: Vec<String> = family.agents.iter().map(|agent| agent.id.clone()).collect();
        let mut threads = Vec::new();
        for integration in self.crew.integrations.iter() {
            threads.extend(integration.registrations(&ids).await?);
        }
        let shown = shown(&family, &threads, &self.id, input.all);
        let view = View {
            setups: db.crew_setups(std::slice::from_ref(&self.crew.id)).await?,
            notes: db.model_notes().await?,
            threads,
            shown,
            own_id: &self.id,
            family: &family,
        };
        let mut text = String::new();
        view.write(&mut text, None, 0);
        if text.is_empty() {
            return Err(Halt::Gone.into());
        }
        let hidden = family.agents.len() - view.shown.len();
        if hidden > 0 {
            let _ = write!(text, "\n{hidden} more only rest; `all` shows them.");
        }
        Ok(text)
    }
}

/// The agents to show: those something is going on with, this one, and everyone above them.
fn shown<'a>(
    family: &'a Family,
    threads: &[Registration],
    own_id: &str,
    all: bool,
) -> HashSet<&'a str> {
    let matters = |agent: &Agent| {
        all || agent.id == own_id
            || agent.status != AgentStatus::Sleeping
            || agent.loops + agent.running_calls + agent.waiting_approvals > 0
            || threads.iter().any(|thread| thread.agent_id == agent.id)
    };
    let mut shown = HashSet::new();
    for agent in family.agents.iter().filter(|agent| matters(agent)) {
        let mut next = Some(agent);
        while let Some(agent) = next {
            shown.insert(agent.id.as_str());
            let caller = agent.caller_id.as_deref();
            next = family
                .agents
                .iter()
                .find(|other| Some(other.id.as_str()) == caller);
        }
    }
    shown
}

impl View<'_> {
    fn write(&self, text: &mut String, caller_id: Option<&str>, depth: usize) {
        for agent in self.family.children(caller_id) {
            if !self.shown.contains(agent.id.as_str()) {
                continue;
            }
            let indent = "  ".repeat(depth);
            if !text.is_empty() {
                text.push('\n');
            }
            let you = if agent.id == self.own_id {
                " (you)"
            } else {
                ""
            };
            let _ = write!(
                text,
                "{indent}- {} {}{you}: {}",
                quoted(&agent.name),
                agent.id,
                describe_state(agent)
            );
            for line in self.details(agent) {
                let _ = write!(text, "\n{indent}  {line}");
            }
            self.write(text, Some(&agent.id), depth + 1);
        }
    }

    fn details(&self, agent: &Agent) -> Vec<String> {
        let mut lines = vec![format!("task: {}", quoted(&agent.task))];
        if let Some(setup) = self.setups.get(&agent.id) {
            let mut line = format!("model: {}", setup.model.id);
            if let Some(effort) = setup.model.effort {
                let _ = write!(line, ", effort {}", format!("{effort:?}").to_lowercase());
            }
            if let Some(league) = self.notes.get(&setup.model.id).and_then(|note| note.league) {
                let _ = write!(line, ", league {league}");
            }
            if let Source::Profession { profession_id } = &agent.source {
                let _ = write!(line, "; profession {profession_id}");
            }
            let _ = if agent.sandbox_of == agent.id {
                write!(line, "; own sandbox")
            } else {
                write!(line, "; in the sandbox of {}", agent.sandbox_of)
            };
            lines.push(line);
        }
        let counts = [
            (agent.running_calls, "running calls"),
            (agent.waiting_approvals, "calls that wait for an approval"),
            (agent.loops, "loops"),
        ];
        let counts: Vec<String> = counts
            .iter()
            .filter(|(count, _)| *count > 0)
            .map(|(count, what)| format!("{what}: {count}"))
            .collect();
        if !counts.is_empty() {
            lines.push(counts.join("; "));
        }
        for thread in self
            .threads
            .iter()
            .filter(|thread| thread.agent_id == agent.id)
        {
            lines.push(format!(
                "thread {} in {}: {}",
                thread.thread_id,
                quoted(&thread.channel_name),
                quoted(&thread.title)
            ));
        }
        lines
    }
}

/// What the agent does right now, for other agents.
pub(super) fn describe_state(agent: &Agent) -> String {
    match (&agent.status, &agent.blocked) {
        (AgentStatus::Working, _) => "works".to_owned(),
        (AgentStatus::Blocked, Some(block)) => format!("is blocked: {}", quoted(&block.reason)),
        (AgentStatus::Blocked, None) => "is blocked".to_owned(),
        (AgentStatus::Sleeping, _) if agent.is_stopped => "was stopped".to_owned(),
        (AgentStatus::Sleeping, _) => "rests".to_owned(),
    }
}
