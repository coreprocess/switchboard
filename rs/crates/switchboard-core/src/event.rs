//! Events: the append-only log of a session that people and integrations see.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;

use crate::{Timestamp, content::ContentBlock, session::Usage, space::Person};

/// Why a session (or one of its threads) stopped working.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StopReason {
    EndTurn,
    /// Results or confirmations of these tool calls are missing.
    RequiresAction {
        event_ids: Vec<String>,
    },
    /// The model could not be reached or failed several times.
    RetriesExhausted,
    BudgetReached,
    /// The model declined to go on.
    Refusal {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        explanation: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Confirmation {
    Allow,
    Deny,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SessionErrorKind {
    ModelOverloaded,
    ModelRateLimited,
    ModelRequestFailed,
    McpConnectionFailed,
    McpAuthenticationFailed,
    SandboxFailed,
    MemoryConflict,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SessionError {
    pub kind: SessionErrorKind,
    pub message: String,
    /// Switchboard tries again by itself.
    pub retrying: bool,
}

/// What happened. `user.*` events come from outside, all others from Switchboard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type")]
pub enum EventBody {
    #[serde(rename = "user.message")]
    UserMessage { content: Vec<ContentBlock> },
    /// Stops the current turn.
    #[serde(rename = "user.interrupt")]
    UserInterrupt {},
    /// Answers an `agent.tool_use` or `agent.mcp_tool_use` that waits for a person.
    #[serde(rename = "user.tool_confirmation")]
    UserToolConfirmation {
        tool_use_id: String,
        result: Confirmation,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        deny_message: Option<String>,
    },
    #[serde(rename = "user.custom_tool_result")]
    UserCustomToolResult {
        custom_tool_use_id: String,
        #[serde(default)]
        content: Vec<ContentBlock>,
        #[serde(default)]
        is_error: bool,
    },
    #[serde(rename = "agent.message")]
    AgentMessage { content: Vec<ContentBlock> },
    /// The model reasoned; `summary` is what its provider shows of it.
    #[serde(rename = "agent.thinking")]
    AgentThinking {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
    },
    /// The event's ID is the ID of the call.
    #[serde(rename = "agent.tool_use")]
    AgentToolUse {
        name: String,
        input: Value,
        requires_confirmation: bool,
    },
    #[serde(rename = "agent.tool_result")]
    AgentToolResult {
        tool_use_id: String,
        content: Vec<ContentBlock>,
        is_error: bool,
    },
    #[serde(rename = "agent.mcp_tool_use")]
    AgentMcpToolUse {
        mcp_server_name: String,
        name: String,
        input: Value,
        requires_confirmation: bool,
    },
    #[serde(rename = "agent.mcp_tool_result")]
    AgentMcpToolResult {
        mcp_tool_use_id: String,
        content: Vec<ContentBlock>,
        is_error: bool,
    },
    #[serde(rename = "agent.custom_tool_use")]
    AgentCustomToolUse { name: String, input: Value },
    /// The agent shared a file of its sandbox with the people it works for.
    #[serde(rename = "agent.file")]
    AgentFile {
        file_id: String,
        name: String,
        size_bytes: i64,
    },
    /// The conversation grew too long and was replaced by a summary.
    #[serde(rename = "agent.thread_context_compacted")]
    AgentThreadContextCompacted {},
    /// A subagent or the advisor started; its own events carry this thread's ID.
    #[serde(rename = "session.thread_created")]
    ThreadCreated {
        agent_name: String,
        tool_use_id: String,
    },
    #[serde(rename = "session.status_running")]
    StatusRunning {},
    #[serde(rename = "session.status_idle")]
    StatusIdle { stop_reason: StopReason },
    #[serde(rename = "session.status_terminated")]
    StatusTerminated {},
    #[serde(rename = "session.error")]
    Error { error: SessionError },
    /// One request to a model ended.
    #[serde(rename = "span.model_request_end")]
    ModelRequestEnd {
        model: String,
        usage: Usage,
        duration_ms: i64,
    },
}

impl EventBody {
    /// The `type` in JSON; also what events are filtered by.
    pub const fn type_name(&self) -> &'static str {
        match self {
            Self::UserMessage { .. } => "user.message",
            Self::UserInterrupt {} => "user.interrupt",
            Self::UserToolConfirmation { .. } => "user.tool_confirmation",
            Self::UserCustomToolResult { .. } => "user.custom_tool_result",
            Self::AgentMessage { .. } => "agent.message",
            Self::AgentThinking { .. } => "agent.thinking",
            Self::AgentToolUse { .. } => "agent.tool_use",
            Self::AgentToolResult { .. } => "agent.tool_result",
            Self::AgentMcpToolUse { .. } => "agent.mcp_tool_use",
            Self::AgentMcpToolResult { .. } => "agent.mcp_tool_result",
            Self::AgentCustomToolUse { .. } => "agent.custom_tool_use",
            Self::AgentFile { .. } => "agent.file",
            Self::AgentThreadContextCompacted {} => "agent.thread_context_compacted",
            Self::ThreadCreated { .. } => "session.thread_created",
            Self::StatusRunning {} => "session.status_running",
            Self::StatusIdle { .. } => "session.status_idle",
            Self::StatusTerminated {} => "session.status_terminated",
            Self::Error { .. } => "session.error",
            Self::ModelRequestEnd { .. } => "span.model_request_end",
        }
    }
}

/// One entry of a session's log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct SessionEvent {
    pub id: String,
    /// Grows by one with every event of the session, in the order they were committed.
    pub seq: i64,
    /// The subagent's thread the event belongs to; absent for the session's main thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_thread_id: Option<String>,
    pub created_at: Timestamp,
    /// When the session took the event in; `user.*` events wait for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub processed_at: Option<Timestamp>,
    /// Who sent a `user.*` event through the API; absent for what Switchboard and integrations send.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_by: Option<Person>,
    #[serde(flatten)]
    pub body: EventBody,
}

/// What can be sent to a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type")]
pub enum IncomingEvent {
    #[serde(rename = "user.message")]
    Message { content: Vec<ContentBlock> },
    #[serde(rename = "user.interrupt")]
    Interrupt {},
    #[serde(rename = "user.tool_confirmation")]
    ToolConfirmation {
        tool_use_id: String,
        result: Confirmation,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        deny_message: Option<String>,
    },
    #[serde(rename = "user.custom_tool_result")]
    CustomToolResult {
        custom_tool_use_id: String,
        #[serde(default)]
        content: Vec<ContentBlock>,
        #[serde(default)]
        is_error: bool,
    },
}

impl From<IncomingEvent> for EventBody {
    fn from(event: IncomingEvent) -> Self {
        match event {
            IncomingEvent::Message { content } => Self::UserMessage { content },
            IncomingEvent::Interrupt {} => Self::UserInterrupt {},
            IncomingEvent::ToolConfirmation {
                tool_use_id,
                result,
                deny_message,
            } => Self::UserToolConfirmation {
                tool_use_id,
                result,
                deny_message,
            },
            IncomingEvent::CustomToolResult {
                custom_tool_use_id,
                content,
                is_error,
            } => Self::UserCustomToolResult {
                custom_tool_use_id,
                content,
                is_error,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn events_survive_json() {
        let event = SessionEvent {
            id: "sevt_1".into(),
            seq: 7,
            session_thread_id: None,
            created_at: Timestamp::now(),
            processed_at: None,
            sent_by: None,
            body: EventBody::StatusIdle {
                stop_reason: StopReason::RequiresAction {
                    event_ids: vec!["sevt_0".into()],
                },
            },
        };
        let value = serde_json::to_value(&event).expect("json");
        assert_eq!(value["type"], event.body.type_name());
        assert_eq!(value["stop_reason"]["type"], "requires_action");
        assert_eq!(
            serde_json::from_value::<SessionEvent>(value).expect("an event"),
            event
        );
    }

    #[test]
    fn only_user_events_come_in() {
        let interrupt: IncomingEvent =
            serde_json::from_value(json!({"type": "user.interrupt"})).expect("an interrupt");
        assert_eq!(EventBody::from(interrupt).type_name(), "user.interrupt");
        let forged = json!({"type": "agent.message", "content": []});
        assert!(serde_json::from_value::<IncomingEvent>(forged).is_err());
    }
}
