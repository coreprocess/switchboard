//! The port integrations (Teams) and the HTTP API use to start and follow sessions.

use std::collections::BTreeMap;

use async_trait::async_trait;
use tokio::sync::broadcast;

use crate::{
    Result,
    agent::{Agent, Tool},
    content::ContentBlock,
    deployment::Deployment,
    event::{IncomingEvent, SessionEvent},
    session::{Resource, Session},
    space::Person,
};

/// A session to start from a deployment.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NewSession {
    /// The ID the session gets (`id::new_id`), for callers that record it before the session exists; a new one when
    /// absent.
    pub id: Option<String>,
    pub deployment_id: String,
    pub title: Option<String>,
    pub metadata: BTreeMap<String, String>,
    /// Appended to the agent's instructions.
    pub system_appendix: Option<String>,
    /// Tools added to the agent's own; the caller answers their calls.
    pub extra_tools: Vec<Tool>,
    /// Added to the deployment's resources.
    pub extra_resources: Vec<Resource>,
    /// Follows the deployment's initial message, in the same message. When both are empty the session starts idle.
    pub first_message: Vec<ContentBlock>,
    /// Uploads for the session's sandbox; the message should say where they are.
    pub uploads: Vec<String>,
    /// The person who starts it and sends the first message, when it is one.
    pub sender: Option<Person>,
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
    pub limit: i64,
}

/// Starting, messaging and following sessions. All pods see the same sessions; a call may reach any of them.
#[async_trait]
pub trait SessionService: Send + Sync {
    /// Deployments that are not archived, sorted by name.
    async fn deployments(&self) -> Result<Vec<Deployment>>;

    async fn deployment(&self, id: &str) -> Result<Option<Deployment>>;

    /// An agent in the given version, or its newest one.
    async fn agent(&self, id: &str, version: Option<i32>) -> Result<Option<Agent>>;

    /// Starts a session; it begins to work at once when it has a first message.
    async fn create_session(&self, new: NewSession) -> Result<Session>;

    async fn session(&self, id: &str) -> Result<Option<Session>>;

    /// Records events for the session and wakes it; returns their IDs. Messages are always taken: one that arrives
    /// while the session works or waits for results is read when its turn ends. Results and confirmations that
    /// nobody waits for are `Conflict`s, also for a call that was answered already; so are events for archived and
    /// terminated sessions. Either all events are recorded or none.
    async fn send(&self, session_id: &str, events: Vec<IncomingEvent>) -> Result<Vec<String>>;

    async fn events(&self, session_id: &str, query: EventQuery) -> Result<Vec<SessionEvent>>;

    /// IDs of sessions that have new events, on whatever pod they happened. Notifications can be lost (a lagging
    /// receiver, a broken connection): followers also look at the tables from time to time.
    fn watch(&self) -> broadcast::Receiver<String>;

    /// Ends the session for good: its sandbox is deleted, its events stay readable. A running session is a
    /// `Conflict`; interrupt it first.
    async fn archive_session(&self, id: &str) -> Result<()>;

    /// Removes the session and everything it stored; one that is gone already counts as deleted.
    async fn delete_session(&self, id: &str) -> Result<()>;

    /// Stores a file and returns its ID.
    async fn put_file(&self, name: &str, media_type: &str, content: Vec<u8>) -> Result<String>;

    async fn delete_file(&self, id: &str) -> Result<()>;
}
