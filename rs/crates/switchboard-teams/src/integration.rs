//! What Switchboard's other parts see of Teams: tools and registrations of agents, and the assignment of channels.

use async_trait::async_trait;
use switchboard_core::{
    Error as CoreError, Result,
    agent::Agent,
    channel::Channel,
    model::ToolSpec,
    service::{ChannelService, Integration, IntegrationCall, PostedFile, Registration, ToolOutput},
    space::Person,
};

use crate::{
    error::Error, store::channels::ChannelEntry, switchboard::Switchboard, teams::Teams,
    tools::definitions,
};

impl Switchboard {
    async fn registrations_of(
        &self,
        agent_ids: &[String],
    ) -> crate::error::Result<Vec<Registration>> {
        let mut registrations = Vec::new();
        for row in self.store.registered_threads(agent_ids).await? {
            let (Some(agent_id), Some(channel)) =
                (&row.agent_id, self.store.channel(&row.channel_id).await?)
            else {
                continue;
            };
            let url = self.message_url(&channel, &row.key(), &row.root_id).await;
            registrations.push(Registration {
                agent_id: agent_id.clone(),
                channel_id: row.channel_id.clone(),
                channel_name: row.channel_name.clone(),
                thread_id: row.key().to_string(),
                title: row.shown_title().to_owned(),
                url,
            });
        }
        Ok(registrations)
    }
}

#[async_trait]
impl Integration for Teams {
    async fn tools(&self, agent: &Agent) -> Result<Vec<ToolSpec>> {
        let has_channel = !self.channels_of(agent).await?.is_empty();
        Ok(if has_channel {
            definitions::tools()
        } else {
            Vec::new()
        })
    }

    async fn instructions(&self, agent: &Agent) -> Result<Option<String>> {
        let channels = self.channels_of(agent).await?;
        Ok((!channels.is_empty()).then(|| definitions::instructions(agent, &channels)))
    }

    async fn call(&self, call: IntegrationCall<'_>) -> Result<ToolOutput> {
        self.switchboard().call_tool(call).await
    }

    async fn registrations(&self, agent_ids: &[String]) -> Result<Vec<Registration>> {
        Ok(self.switchboard().registrations_of(agent_ids).await?)
    }

    async fn posted_file(&self, token: &str) -> Result<Option<PostedFile>> {
        let file = self.switchboard().store.posted_file(token).await;
        Ok(file.map_err(Error::from)?)
    }
}

impl Teams {
    async fn channels_of(&self, agent: &Agent) -> Result<Vec<ChannelEntry>> {
        let channels = self.switchboard().store.crew_channels(&agent.crew_id).await;
        Ok(channels.map_err(Error::from)?)
    }
}

#[async_trait]
impl ChannelService for Teams {
    async fn assign(
        &self,
        channel_id: &str,
        agent_id: Option<&str>,
        by: &Person,
    ) -> Result<Channel> {
        self.switchboard()
            .assign_channel(channel_id, agent_id, by)
            .await?;
        let channel = self.db().channel(channel_id).await?;
        channel.ok_or_else(|| CoreError::not_found("the channel"))
    }
}
