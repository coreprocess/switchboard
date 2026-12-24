//! Events: the append-only log of an agent that people and integrations see.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;

use crate::{
    Timestamp,
    agent::Block,
    content::ContentBlock,
    message::{CardAction, FileRef, MessageArtifact, Sender},
    space::Person,
    usage::Usage,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProblemKind {
    ModelOverloaded,
    ModelRateLimited,
    ModelRequestFailed,
    McpConnectionFailed,
    McpAuthenticationFailed,
    SandboxFailed,
    /// The sandbox was replaced or lost; its files are gone.
    SandboxReplaced,
    MemoryConflict,
    Internal,
}

/// A tool call as the log shows it. Its ID is the ID of the `call.started` event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ShownCall {
    pub name: String,
    /// The MCP server the tool belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_server: Option<String>,
    pub input: Value,
    /// A person has to decide before it is carried out.
    pub needs_approval: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type")]
pub enum EventBody {
    #[serde(rename = "message.received")]
    MessageReceived {
        from: Sender,
        text: String,
        #[serde(default)]
        files: Vec<FileRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card: Option<CardAction>,
        /// The artifacts whose addresses are in the message.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        artifacts: Vec<MessageArtifact>,
    },
    #[serde(rename = "agent.text")]
    AgentText { text: String },
    /// The model reasoned; `summary` is what its provider shows of it.
    #[serde(rename = "agent.thinking")]
    AgentThinking {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
    },
    /// The agent offers a file to whoever reads its conversation.
    #[serde(rename = "agent.file")]
    AgentFile { file: FileRef },
    /// The agent placed a card in its conversation, or changed it.
    #[serde(rename = "agent.card")]
    AgentCard {
        card_id: String,
        /// An Adaptive Card.
        content: Value,
        /// 1 when it was placed; grows with every change.
        version: i32,
    },
    #[serde(rename = "call.started")]
    CallStarted {
        #[serde(flatten)]
        call: ShownCall,
    },
    /// A person has to decide about a call that could begin without one when the agent asked for it: the environment was
    /// changed meanwhile.
    #[serde(rename = "call.approval_needed")]
    CallApprovalNeeded { call_id: String },
    #[serde(rename = "call.decided")]
    CallDecided {
        call_id: String,
        allowed: bool,
        by: Person,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    #[serde(rename = "call.finished")]
    CallFinished {
        call_id: String,
        content: Vec<ContentBlock>,
        is_error: bool,
    },
    #[serde(rename = "subagent.started")]
    SubagentStarted { subagent_id: String, name: String },
    #[serde(rename = "subagent.deleted")]
    SubagentDeleted { subagent_id: String, name: String },
    /// The conversation grew too long and was replaced by a summary.
    #[serde(rename = "context.compacted")]
    ContextCompacted {},
    /// The setup changed since the agent worked last; the lines say what is different for it.
    #[serde(rename = "setup.changed")]
    SetupChanged { changes: Vec<String> },
    #[serde(rename = "state.working")]
    Working {},
    #[serde(rename = "state.sleeping")]
    Sleeping {
        /// Someone stopped it.
        #[serde(default)]
        stopped: bool,
    },
    #[serde(rename = "state.blocked")]
    Blocked { block: Block },
    #[serde(rename = "problem")]
    Problem {
        kind: ProblemKind,
        message: String,
        /// Switchboard tries again by itself.
        retrying: bool,
    },
    /// One request to a model ended.
    #[serde(rename = "model.request")]
    ModelRequest {
        model: String,
        usage: Usage,
        duration_ms: i64,
    },
}

impl EventBody {
    pub const MESSAGE_RECEIVED: &'static str = "message.received";

    /// The `type` in JSON; also what events are filtered by.
    pub const fn type_name(&self) -> &'static str {
        match self {
            Self::MessageReceived { .. } => Self::MESSAGE_RECEIVED,
            Self::AgentText { .. } => "agent.text",
            Self::AgentThinking { .. } => "agent.thinking",
            Self::AgentFile { .. } => "agent.file",
            Self::AgentCard { .. } => "agent.card",
            Self::CallStarted { .. } => "call.started",
            Self::CallApprovalNeeded { .. } => "call.approval_needed",
            Self::CallDecided { .. } => "call.decided",
            Self::CallFinished { .. } => "call.finished",
            Self::SubagentStarted { .. } => "subagent.started",
            Self::SubagentDeleted { .. } => "subagent.deleted",
            Self::ContextCompacted {} => "context.compacted",
            Self::SetupChanged { .. } => "setup.changed",
            Self::Working {} => "state.working",
            Self::Sleeping { .. } => "state.sleeping",
            Self::Blocked { .. } => "state.blocked",
            Self::Problem { .. } => "problem",
            Self::ModelRequest { .. } => "model.request",
        }
    }
}

/// One entry of an agent's log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Event {
    pub id: String,
    pub agent_id: String,
    /// Grows by one with every event of the agent, in the order they were committed.
    pub seq: i64,
    pub created_at: Timestamp,
    /// Messages only: when the agent read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_at: Option<Timestamp>,
    #[serde(flatten)]
    pub body: EventBody,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::BlockKind;

    #[test]
    fn events_survive_json() {
        let bodies = [
            EventBody::Blocked {
                block: Block {
                    kind: BlockKind::BudgetReached,
                    reason: "The budget is used up.".to_owned(),
                },
            },
            EventBody::CallStarted {
                call: ShownCall {
                    name: "query".to_owned(),
                    mcp_server: Some("logs".to_owned()),
                    input: serde_json::json!({"text": "error"}),
                    needs_approval: true,
                },
            },
            EventBody::ContextCompacted {},
        ];
        for body in bodies {
            let event = Event {
                id: "evt_1".to_owned(),
                agent_id: "agent_1".to_owned(),
                seq: 7,
                created_at: Timestamp::now(),
                read_at: None,
                body,
            };
            let value = serde_json::to_value(&event).expect("json");
            assert_eq!(value["type"], event.body.type_name());
            assert_eq!(
                serde_json::from_value::<Event>(value).expect("an event"),
                event
            );
        }
    }
}
