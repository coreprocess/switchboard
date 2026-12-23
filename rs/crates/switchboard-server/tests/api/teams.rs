//! A stand-in for an integration with channels.

use async_trait::async_trait;
use switchboard_core::{
    Error, Result,
    agent::Agent,
    channel::Channel,
    model::ToolSpec,
    service::{ChannelService, Integration, IntegrationCall, PostedFile, Registration, ToolOutput},
    space::Person,
};
use switchboard_db::Db;

/// The token in the link of a file that was posted.
pub const POSTED: &str = "posted";

pub struct Teams {
    pub db: Db,
}

#[async_trait]
impl Integration for Teams {
    async fn tools(&self, _agent: &Agent) -> Result<Vec<ToolSpec>> {
        Ok(Vec::new())
    }

    async fn instructions(&self, _agent: &Agent) -> Result<Option<String>> {
        Ok(None)
    }

    async fn call(&self, _call: IntegrationCall<'_>) -> Result<ToolOutput> {
        Err(Error::invalid("there are no tools"))
    }

    async fn registrations(&self, agent_ids: &[String]) -> Result<Vec<Registration>> {
        let one = |agent_id: &String| Registration {
            agent_id: agent_id.clone(),
            channel_id: "chan_ops".to_owned(),
            channel_name: "ops".to_owned(),
            thread_id: "thread_1".to_owned(),
            title: "Night watch".to_owned(),
            url: None,
        };
        Ok(agent_ids.iter().map(one).collect())
    }

    async fn posted_file(&self, token: &str) -> Result<Option<PostedFile>> {
        Ok((token == POSTED).then(|| PostedFile {
            name: "report.json".to_owned(),
            content: b"[1, 2]".to_vec(),
        }))
    }
}

#[async_trait]
impl ChannelService for Teams {
    async fn assign(
        &self,
        channel_id: &str,
        agent_id: Option<&str>,
        _by: &Person,
    ) -> Result<Channel> {
        sqlx::query("update channels set agent_id = $2 where id = $1")
            .bind(channel_id)
            .bind(agent_id)
            .execute(self.db.pool())
            .await
            .map_err(Error::internal)?;
        let channel = self.db.channel(channel_id).await?;
        channel.ok_or_else(|| Error::not_found("the channel"))
    }
}

impl Teams {
    /// The bot was added to a channel.
    pub async fn joins(db: &Db, name: &str) -> String {
        let id = format!("chan_{name}");
        sqlx::query("insert into channels (id, name, group_name) values ($1, $2, 'Operations')")
            .bind(&id)
            .bind(name)
            .execute(db.pool())
            .await
            .expect("a channel");
        id
    }
}
