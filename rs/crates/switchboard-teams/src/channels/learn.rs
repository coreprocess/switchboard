//! Learning of channels: from every activity, from the list of a team's channels, and from a regular look at both.

use std::time::Duration;

use time::OffsetDateTime;

use super::DAYS_AFTER_REMOVAL;
use crate::{
    error::{Error, Result},
    header::Header,
    platform::{ChannelRef, PlatformError},
    store::{
        channels::{ChannelEntry, SeenChannel},
        seen::Once,
        teams::{Heard, Team},
    },
    switchboard::Switchboard,
    text::one_line,
};

const MAX_NAME_CHARS: usize = 100;
/// A channel this new may be missing in a list that was made moments ago.
const TOO_NEW_TO_VANISH: Duration = Duration::from_secs(60);

impl Switchboard {
    /// An activity came from this team. The first one brings all of its channels.
    pub async fn heard_from(&self, team: &Team) -> Result<()> {
        if self.store.remember_team(team).await? == Heard::Arrived {
            self.look_at_team_quietly(&team.team_id).await;
        }
        Ok(())
    }

    /// Brings the channels of a team in line with the team's own list.
    pub async fn look_at_team(&self, team_id: &str) -> Result<()> {
        let known_at = OffsetDateTime::now_utc() - TOO_NEW_TO_VANISH;
        let listed = self.platform.list_channels(team_id).await?;
        if listed.is_empty() {
            return Err(PlatformError::failed("the team's list of channels is empty").into());
        }
        let ids: Vec<String> = listed
            .iter()
            .map(|channel| channel.channel_id.clone())
            .collect();
        for channel in listed {
            let address = ChannelRef {
                team_id: team_id.to_owned(),
                channel_id: channel.channel_id,
            };
            self.save_channel(address, &channel.name, true).await?;
        }
        for vanished in self
            .store
            .vanished_channels(team_id, &ids, known_at)
            .await?
        {
            self.remove_channel(&vanished).await?;
        }
        self.note_problems(team_id, None).await
    }

    /// The next regular look makes up for one that failed.
    pub async fn look_at_team_quietly(&self, team_id: &str) {
        if let Err(error) = self.look_at_team(team_id).await {
            tracing::warn!(%error, team_id, "channels of a team not read");
        }
    }

    async fn save_channel(&self, address: ChannelRef, name: &str, is_listed: bool) -> Result<()> {
        let team = self.store.team(&address.team_id).await?;
        let team_name = team.and_then(|team| team.name);
        let name = one_line(name, MAX_NAME_CHARS);
        let seen = SeenChannel {
            url: self.platform.channel_url(&address, &name).await?,
            group_name: one_line(team_name.as_deref().unwrap_or("Team"), MAX_NAME_CHARS),
            address,
            name,
            is_listed,
        };
        Ok(self.store.save_channel(&seen).await?)
    }

    /// The channel an activity came from. One nobody knew is looked up; the team's list does not have every channel.
    pub async fn channel_of(
        &self,
        address: &ChannelRef,
        name: Option<&str>,
    ) -> Result<ChannelEntry> {
        if let Some(known) = self.store.channel_at(address).await? {
            return Ok(known);
        }
        self.look_at_team_quietly(&address.team_id).await;
        if let Some(listed) = self.store.channel_at(address).await? {
            return Ok(listed);
        }
        self.save_channel(address.clone(), name.unwrap_or("Private channel"), false)
            .await?;
        self.note_problems(&address.team_id, None).await?;
        let saved = self.store.channel_at(address).await?;
        saved.ok_or_else(|| Error::refused("Switchboard could not record this channel"))
    }

    /// A channel was created, renamed or restored.
    pub async fn channel_changed(&self, address: &ChannelRef, name: Option<&str>) -> Result<()> {
        self.look_at_team_quietly(&address.team_id).await;
        let known = self.store.channel_at(address).await?;
        // the list, which has just been read, does not name this one
        if let (Some(name), Some(false)) = (name, known.map(|channel| channel.is_listed)) {
            self.save_channel(address.clone(), name, false).await?;
        }
        Ok(())
    }

    pub async fn channel_deleted(&self, address: &ChannelRef) -> Result<()> {
        match self.store.channel_at(address).await? {
            Some(channel) => self.remove_channel(&channel).await,
            None => Ok(()),
        }
    }

    /// The app was removed from the team; its channels stay for a while, since updating the app can look the same.
    pub async fn left_team(&self, team_id: &str) -> Result<()> {
        self.store.set_team_gone(team_id).await?;
        tracing::info!(team_id, "the app was removed from a team");
        self.note_problems(team_id, None).await
    }

    /// The team is gone for good.
    pub async fn forget_team(&self, team_id: &str) -> Result<()> {
        for channel in self.store.team_channels(team_id).await? {
            self.remove_channel(&channel).await?;
        }
        Ok(self.store.delete_team(team_id).await?)
    }

    async fn remove_channel(&self, channel: &ChannelEntry) -> Result<()> {
        // only the pod that removes it tells the agent
        if !self.store.delete_channel(&channel.id).await? {
            return Ok(());
        }
        tracing::info!(channel_id = channel.id, "channel removed");
        let Some(agent_id) = &channel.agent_id else {
            return Ok(());
        };
        let header = Header::new()
            .with("channel", &channel.place())
            .with("channel_id", &channel.id)
            .with("event", "channel-removed");
        let text = "This channel is gone from Teams, or Switchboard was removed from it. You do not have it any more, \
                    and every registration for its threads has ended.";
        self.tell(agent_id, channel, header, text);
        Ok(())
    }

    /// The regular look at all teams and channels, by one pod per interval.
    pub async fn check_channels(&self) -> Result<()> {
        let now = self.now();
        let interval = self.timing.channel_check.as_millis().max(1);
        let slot = now.unix_timestamp_nanos() / 1_000_000 / interval.cast_signed();
        let is_first = self
            .store
            .first_time(Once::ChannelCheck, &slot.to_string(), now)
            .await?;
        if !is_first {
            return Ok(());
        }
        for team_id in self.store.teams_gone_for(DAYS_AFTER_REMOVAL).await? {
            self.forget_team(&team_id).await?;
        }
        for team_id in self.store.teams().await? {
            self.look_at_team_quietly(&team_id).await;
            for channel in self.store.team_channels(&team_id).await? {
                if self.stopping.is_cancelled() {
                    return Ok(());
                }
                if let Err(error) = self.check_access(&channel).await {
                    tracing::warn!(%error, channel_id = channel.id, "read access not checked");
                }
            }
        }
        Ok(())
    }
}
