//! The engine as the integrations and the HTTP API see it.

use async_trait::async_trait;
use switchboard_core::{
    Result,
    agent::Agent,
    event::Event,
    message::{FileRef, NewMessage},
    service::{AgentService, EventQuery, NewLead, Signal},
};
use switchboard_db::agents::{By, Deleted};
use tokio::sync::broadcast;

use crate::Engine;

#[async_trait]
impl AgentService for Engine {
    async fn start(&self, new: NewLead) -> Result<Agent> {
        let agent = self.db.start_lead(&new).await?;
        tracing::info!(agent = %agent.id, crew = %agent.crew_id, "a crew was started");
        Ok(agent)
    }

    async fn agent(&self, id: &str) -> Result<Option<Agent>> {
        self.db.agent(id).await
    }

    async fn send(&self, agent_id: &str, message: NewMessage) -> Result<String> {
        self.db.send(agent_id, &message, By::Outside).await
    }

    async fn stop(&self, agent_id: &str) -> Result<()> {
        self.db.stop_agent(agent_id, By::Outside).await
    }

    async fn delete(&self, agent_id: &str) -> Result<()> {
        self.delete_agent(agent_id, By::Outside).await
    }

    async fn events(&self, agent_id: &str, query: EventQuery) -> Result<Vec<Event>> {
        self.db.events(agent_id, &query).await
    }

    fn watch(&self) -> broadcast::Receiver<Signal> {
        self.wake.events()
    }

    async fn put_file(&self, name: &str, media_type: &str, content: &[u8]) -> Result<FileRef> {
        self.db.put_file(name, media_type, content, None).await
    }

    async fn file(&self, id: &str) -> Result<Option<(FileRef, Vec<u8>)>> {
        self.db.file(id).await
    }
}

impl Engine {
    /// Removes the agent with everyone below it and their sandboxes.
    pub(crate) async fn delete_agent(&self, id: &str, by: By<'_>) -> Result<()> {
        let deleted = self.db.delete_agent(id, by).await?;
        self.delete_sandboxes(deleted).await;
        Ok(())
    }

    pub(crate) async fn delete_sandboxes(&self, deleted: Deleted) {
        for sandbox in deleted.sandboxes {
            // one that cannot be deleted now is found by the next cleanup
            if let Err(error) = self.sandboxes.delete(&sandbox).await {
                tracing::warn!(%sandbox, %error, "a sandbox was not deleted yet");
            }
        }
    }
}
