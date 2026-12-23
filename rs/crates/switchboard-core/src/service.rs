//! The ports between the engine, which runs agents, and everything that uses it or adds to it: the HTTP API, the MCP
//! server and integrations such as Teams.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::broadcast;
use utoipa::ToSchema;

use crate::{
    Result,
    agent::{Agent, Source},
    channel::Channel,
    content::ContentBlock,
    crew::BudgetOverride,
    event::Event,
    message::{FileRef, NewMessage},
    model::ToolSpec,
    setup::Deviations,
    space::Person,
};

/// The lead of a new crew.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewLead {
    pub space_id: String,
    /// The profession's name when absent; an agent without a profession needs one.
    pub name: Option<String>,
    /// A profession or nothing: a lead has no caller.
    pub source: Source,
    pub deviations: Deviations,
    pub budget: Option<BudgetOverride>,
    pub started_by: Option<Person>,
    pub message: NewMessage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Order {
    #[default]
    OldestFirst,
    NewestFirst,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EventQuery {
    /// Only events after this one.
    pub after_seq: Option<i64>,
    /// Only events before this one.
    pub before_seq: Option<i64>,
    /// Only these types (`EventBody::type_name`); all when empty.
    pub types: Vec<String>,
    pub order: Order,
    /// As many as the server gives at once when it is 0.
    pub limit: i64,
}

/// Something happened to an agent: there are new events, its state changed, or it is gone.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Signal {
    pub crew_id: String,
    pub agent_id: String,
}

/// Starting, messaging and following agents. All pods see the same agents; a call may reach any of them. Rights are
/// the caller's business.
#[async_trait]
pub trait AgentService: Send + Sync {
    /// Starts a crew with one agent, which begins to work at once.
    async fn start(&self, new: NewLead) -> Result<Agent>;

    async fn agent(&self, id: &str) -> Result<Option<Agent>>;

    /// Hands the agent a message and wakes it; returns the ID of the event. It is always taken: an agent that works
    /// reads it between two steps, one that is blocked tries again. A message whose `delivery_key` was delivered before,
    /// also to another agent, is not delivered again: the ID is that of the first event.
    async fn send(&self, agent_id: &str, message: NewMessage) -> Result<String>;

    /// Halts the agent and everyone below it. Their loops rest until each of them gets a message again.
    async fn stop(&self, agent_id: &str) -> Result<()>;

    /// Removes the agent and everyone below it with everything they stored; one that is gone already counts as
    /// deleted.
    async fn delete(&self, agent_id: &str) -> Result<()>;

    async fn events(&self, agent_id: &str, query: EventQuery) -> Result<Vec<Event>>;

    /// Signals from all pods. They can be lost (a lagging receiver, a broken connection): followers also look at the
    /// tables from time to time.
    fn watch(&self) -> broadcast::Receiver<Signal>;

    /// Stores a file for a message that follows. Files no message refers to are removed after a day.
    async fn put_file(&self, name: &str, media_type: &str, content: &[u8]) -> Result<FileRef>;

    /// A stored file with its content.
    async fn file(&self, id: &str) -> Result<Option<(FileRef, Vec<u8>)>>;
}

/// The files of the sandbox an agent works in.
#[async_trait]
pub trait SandboxFiles: Send + Sync {
    /// Reads a file of at most `limit` bytes; a relative path starts at the agent's working directory.
    async fn read(&self, path: &str, limit: usize) -> Result<Vec<u8>>;
}

/// A call of one of an integration's tools. It is carried out at most once.
pub struct IntegrationCall<'a> {
    pub agent: &'a Agent,
    pub tool: &'a str,
    /// What the model wrote: always an object, and nothing in it is checked.
    pub input: &'a Value,
    pub sandbox: &'a dyn SandboxFiles,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ToolOutput {
    pub content: Vec<ContentBlock>,
    pub is_error: bool,
    /// Stored files that come with the result; the agent finds them in its sandbox.
    pub file_ids: Vec<String>,
}

impl ToolOutput {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            content: vec![ContentBlock::text(text)],
            ..Self::default()
        }
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self {
            is_error: true,
            ..Self::text(text)
        }
    }
}

/// A thread elsewhere that an agent is registered for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Registration {
    pub agent_id: String,
    pub channel_id: String,
    pub channel_name: String,
    pub thread_id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// A file an agent posted elsewhere, where only a link to it could be shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostedFile {
    pub name: String,
    pub content: Vec<u8>,
}

/// What an integration adds to agents. The engine calls it in its own process.
#[async_trait]
pub trait Integration: Send + Sync {
    /// The tools the agent has now, with names of their own (`is_tool_name`, without `__`).
    async fn tools(&self, agent: &Agent) -> Result<Vec<ToolSpec>>;

    /// What the agent is told about them, and about its place there; part of its system prompt.
    async fn instructions(&self, agent: &Agent) -> Result<Option<String>>;

    /// Problems the agent can solve are answers with `is_error`; an error is one it cannot solve.
    async fn call(&self, call: IntegrationCall<'_>) -> Result<ToolOutput>;

    /// The threads these agents are registered for.
    async fn registrations(&self, agent_ids: &[String]) -> Result<Vec<Registration>>;

    /// The file whose link has this token. Everyone who signed in and has the link may read it.
    async fn posted_file(&self, _token: &str) -> Result<Option<PostedFile>> {
        Ok(None)
    }
}

/// The assignment of channels, which belongs to the integration that knows them.
#[async_trait]
pub trait ChannelService: Send + Sync {
    /// Gives the channel to an agent, or to none. Registrations for its threads end, except those of the agent's crew.
    async fn assign(
        &self,
        channel_id: &str,
        agent_id: Option<&str>,
        by: &Person,
    ) -> Result<Channel>;
}
