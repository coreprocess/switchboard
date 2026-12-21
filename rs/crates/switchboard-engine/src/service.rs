//! The engine as the integrations and the HTTP API see it.

use async_trait::async_trait;
use switchboard_core::{
    Result,
    agent::Agent,
    deployment::Deployment,
    event::{IncomingEvent, SessionEvent},
    service::{EventQuery, NewSession, SessionService},
    session::Session,
};
use tokio::sync::broadcast;

use crate::Engine;

#[async_trait]
impl SessionService for Engine {
    async fn deployments(&self) -> Result<Vec<Deployment>> {
        self.db.deployments(false).await
    }

    async fn deployment(&self, id: &str) -> Result<Option<Deployment>> {
        self.db.deployment(id).await
    }

    async fn agent(&self, id: &str, version: Option<i32>) -> Result<Option<Agent>> {
        self.db.agent(id, version).await
    }

    async fn create_session(&self, new: NewSession) -> Result<Session> {
        let record = self.resolve(new).await?;
        let session = self.db.create_session(&record).await?;
        tracing::info!(session = %session.id, agent = %session.agent.name, "session created");
        Ok(session)
    }

    async fn session(&self, id: &str) -> Result<Option<Session>> {
        self.db.session(id).await
    }

    async fn send(&self, session_id: &str, events: Vec<IncomingEvent>) -> Result<Vec<String>> {
        self.db.send(session_id, events).await
    }

    async fn events(&self, session_id: &str, query: EventQuery) -> Result<Vec<SessionEvent>> {
        self.db.events(session_id, &query).await
    }

    fn watch(&self) -> broadcast::Receiver<String> {
        self.wake.events()
    }

    async fn archive_session(&self, id: &str) -> Result<()> {
        let sandbox = self.db.archive_session(id).await?;
        self.delete_sandbox(sandbox).await;
        Ok(())
    }

    async fn delete_session(&self, id: &str) -> Result<()> {
        let sandbox = self.db.delete_session(id).await?;
        self.delete_sandbox(sandbox).await;
        Ok(())
    }

    async fn put_file(&self, name: &str, media_type: &str, content: Vec<u8>) -> Result<String> {
        self.db.put_file(name, media_type, &content, None).await
    }

    async fn delete_file(&self, id: &str) -> Result<()> {
        self.db.delete_file(id).await
    }
}

impl Engine {
    /// A sandbox that cannot be deleted now is found by the next cleanup.
    async fn delete_sandbox(&self, id: Option<String>) {
        let Some(id) = id else { return };
        if let Err(error) = self.sandboxes.delete(&id).await {
            tracing::warn!(sandbox = %id, %error, "a sandbox was not deleted yet");
        }
    }
}
