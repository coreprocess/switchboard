//! The port `AgentService` over the real tables, without an engine: tests decide what agents do.

use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};

use async_trait::async_trait;
use serde_json::Value;
use switchboard_core::{
    Error, Result,
    agent::Agent,
    event::Event,
    message::{FileRef, NewMessage},
    service::{AgentService, EventQuery, NewLead, Signal},
};
use switchboard_db::{Db, agents::By, wake::Wake};
use tokio::sync::broadcast;

use super::Meanwhile;

pub struct Agents {
    db: Db,
    wake: Wake,
    /// So many messages are refused before one is taken.
    pub outages: AtomicUsize,
    /// So many messages are taken, but the answer says that they were not.
    pub lost_answers: AtomicUsize,
    /// Before a message is taken, and after it.
    pub before_send: Meanwhile,
    pub after_send: Meanwhile,
    /// Before a file is taken.
    pub before_file: Meanwhile,
    /// The cards people clicked, as they saw them.
    pub clicked: Mutex<Vec<Value>>,
}

impl Agents {
    pub fn new(db: Db) -> Self {
        Self {
            wake: Wake::start(&db),
            db,
            outages: AtomicUsize::new(0),
            lost_answers: AtomicUsize::new(0),
            before_send: Meanwhile::default(),
            after_send: Meanwhile::default(),
            before_file: Meanwhile::default(),
            clicked: Mutex::default(),
        }
    }
}

fn one_of(count: &AtomicUsize) -> bool {
    let taken = count.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
        left.checked_sub(1)
    });
    taken.is_ok()
}

#[async_trait]
impl AgentService for Agents {
    async fn start(&self, new: NewLead) -> Result<Agent> {
        self.db.start_lead(&new).await
    }

    async fn agent(&self, id: &str) -> Result<Option<Agent>> {
        self.db.agent(id).await
    }

    async fn send(&self, agent_id: &str, message: NewMessage) -> Result<String> {
        self.before_send.happen().await;
        if one_of(&self.outages) {
            return Err(Error::internal("the service does not answer"));
        }
        let clicked = message.card_content.clone();
        self.clicked.lock().expect("no poison").extend(clicked);
        let id = self.db.send(agent_id, &message, By::Outside).await?;
        self.after_send.happen().await;
        if one_of(&self.lost_answers) {
            return Err(Error::internal("the connection broke"));
        }
        Ok(id)
    }

    async fn stop(&self, agent_id: &str) -> Result<()> {
        self.db.stop_agent(agent_id, By::Outside).await
    }

    async fn delete(&self, agent_id: &str) -> Result<()> {
        self.db.delete_agent(agent_id, By::Outside).await.map(drop)
    }

    async fn events(&self, agent_id: &str, query: EventQuery) -> Result<Vec<Event>> {
        self.db.events(agent_id, &query).await
    }

    fn watch(&self) -> broadcast::Receiver<Signal> {
        self.wake.events()
    }

    async fn put_file(&self, name: &str, media_type: &str, content: &[u8]) -> Result<FileRef> {
        self.before_file.happen().await;
        self.db.put_file(name, media_type, content, None).await
    }

    async fn file(&self, id: &str) -> Result<Option<(FileRef, Vec<u8>)>> {
        self.db.file(id).await
    }
}
