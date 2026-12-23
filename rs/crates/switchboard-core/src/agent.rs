//! Agents: what runs. An agent has a conversation, a state and a place in a crew; what it works with follows from its
//! source and its deviations.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::{
    Result, Timestamp,
    setup::{Deviations, Setup},
    space::Person,
};

/// Where an agent has everything from that its deviations don't say.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Source {
    Profession {
        profession_id: String,
    },
    /// The agent that started it.
    Caller,
    /// Nowhere: its deviations are its complete setup.
    Own,
}

/// Whose files and processes an agent works with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SandboxChoice {
    /// The caller's sandbox, in a working directory of its own. Everyone in a sandbox has the same memory.
    #[default]
    Shared,
    Own,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    Working,
    /// It has nothing to do; a message, a result it waits for or a loop wakes it.
    Sleeping,
    /// It would work but cannot; `blocked` says why.
    Blocked,
}

impl AgentStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Sleeping => "sleeping",
            Self::Blocked => "blocked",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "working" => Some(Self::Working),
            "sleeping" => Some(Self::Sleeping),
            "blocked" => Some(Self::Blocked),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BlockKind {
    /// The crew's budget is used up.
    BudgetReached,
    /// The model is not deployed any more, or has no price while the crew has a budget.
    ModelMissing,
    /// Which models are deployed is not known at the moment.
    ModelsUnknown,
    /// The model could not be reached or failed several times.
    ModelFailed,
    /// The model declined to go on.
    Refused,
    /// The setup cannot be used as it is.
    SetupInvalid,
    Internal,
}

impl BlockKind {
    /// Whether the agent goes on without a new message as soon as the cause is gone.
    pub const fn ends_by_itself(self) -> bool {
        matches!(
            self,
            Self::BudgetReached | Self::ModelMissing | Self::ModelsUnknown | Self::SetupInvalid
        )
    }
}

/// Why an agent cannot work; the text is for people.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Block {
    pub kind: BlockKind,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Agent {
    pub id: String,
    /// The workspace it belongs to.
    pub space_id: String,
    pub crew_id: String,
    /// The agent that started it; absent for the lead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller_id: Option<String>,
    pub name: String,
    /// The beginning of its first message.
    pub task: String,
    pub source: Source,
    /// How it differs from its source. Empty for people who may not configure the workspace.
    pub deviations: Deviations,
    /// The agent whose sandbox it works in: itself, or one above it.
    pub sandbox_of: String,
    pub status: AgentStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked: Option<Block>,
    /// Someone stopped it: its loops rest until it gets a message again.
    pub is_stopped: bool,
    /// Tool calls that wait for a person's decision.
    pub waiting_approvals: i64,
    /// Tool calls that still run.
    pub running_calls: i64,
    pub loops: i64,
    /// The names of the channels that belong to it.
    pub channels: Vec<String>,
    /// The person who started its crew; absent when an integration did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_by: Option<Person>,
    pub created_at: Timestamp,
    /// The last message or the last step of work; what the retention of the workspace counts from.
    pub last_active_at: Timestamp,
    /// Grows with every change of the name or the deviations; a change says which one it is based on.
    pub revision: i32,
}

impl Agent {
    pub const fn is_lead(&self) -> bool {
        self.caller_id.is_none()
    }

    /// What people see who may not configure the workspace.
    #[must_use]
    pub fn summary(self) -> Self {
        Self {
            deviations: Deviations::default(),
            ..self
        }
    }
}

/// One step on the way from an agent to the end of its sources: the agent's deviations, and the setup of its
/// profession if that is where the way ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub deviations: Deviations,
    pub profession: Option<Setup>,
}

/// The setup an agent has now. The chain begins with the agent itself and ends with the first one whose source is not
/// its caller. A change above may have made it one that nobody can work with (`Setup::validate`): what it names counts
/// as used all the same, and people have to see it to repair it.
pub fn resolve(chain: &[Link]) -> Result<Setup> {
    let Some((last, before)) = chain.split_last() else {
        return Err(crate::Error::internal("an agent without a setup"));
    };
    let base = match &last.profession {
        Some(profession) => profession.with(&last.deviations),
        None => last.deviations.merged(),
    };
    Ok(before
        .iter()
        .rev()
        .fold(base, |setup, link| setup.with(&link.deviations)))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn link(deviations: Value, profession: Option<Value>) -> Link {
        Link {
            deviations: serde_json::from_value(deviations).expect("deviations"),
            profession: profession.map(|setup| serde_json::from_value(setup).expect("a setup")),
        }
    }

    #[test]
    fn a_setup_comes_down_the_whole_chain() {
        let profession = json!({
            "environment_id": "env_ops", "model": {"id": "sol", "effort": "high"}, "system": "Watch.",
        });
        let chain = [
            link(json!({"effort": "low"}), None),
            link(
                json!({"system": {"type": "extend", "text": "Read logs."}}),
                None,
            ),
            link(json!({"model": "astra"}), Some(profession)),
        ];
        let setup = resolve(&chain).expect("a setup");
        assert_eq!(setup.model.id, "astra");
        assert_eq!(setup.model.effort, Some(crate::setup::Effort::Low));
        assert_eq!(setup.system.as_deref(), Some("Watch.\n\nRead logs."));
        assert_eq!(setup.environment_id, "env_ops");
    }

    #[test]
    fn an_unusable_setup_can_be_looked_at() {
        let setup = resolve(&[link(json!({"model": "sol"}), None)]).expect("a setup");
        assert_eq!(setup.model.id, "sol");
        assert!(setup.validate().is_err());
        assert!(resolve(&[]).is_err());
    }
}
