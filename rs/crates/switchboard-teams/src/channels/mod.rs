//! Channels: how Switchboard learns of them, whether it can read them, and who is assigned.

mod access;
mod assign;
mod learn;

use crate::{
    error::Result,
    platform::Mention,
    store::channels::{ChannelEntry, Problems},
    switchboard::Switchboard,
};

/// How long the channels of a team stay after the app was removed from it.
const DAYS_AFTER_REMOVAL: i32 = 7;

const TEAM_GONE: &str = "Switchboard was removed from this team. Install the app there again within a week, or the \
    channel and its assignment are forgotten.";
const NOT_LISTED: &str = "Teams does not list this channel (it is private or shared), so messages reach the agent \
    only when they mention Switchboard, and changes of the channel may go unnoticed.";

impl Switchboard {
    /// Brings the problems people see in the web app up to date, for a team or one of its channels.
    async fn note_problems(&self, team_id: &str, channel_id: Option<&str>) -> Result<()> {
        let problems = Problems {
            team_gone: TEAM_GONE,
            not_listed: NOT_LISTED,
            not_readable: self.platform.read_access_help(),
        };
        Ok(self
            .store
            .note_problems(team_id, channel_id, problems)
            .await?)
    }

    /// The configured admins of the channel's tenant.
    pub async fn admin_mentions(&self, channel: &ChannelEntry) -> Result<Vec<Mention>> {
        let team = self.store.team(&channel.team_id).await?;
        let tenant_id = team.map(|team| team.tenant_id).unwrap_or_default();
        let admins = self.config.admins.iter();
        Ok(admins
            .filter(|admin| admin.tenant == tenant_id)
            .map(|admin| Mention {
                id: admin.object_id.clone(),
                name: admin.label.clone().unwrap_or_else(|| "Admin".to_owned()),
            })
            .collect())
    }
}
