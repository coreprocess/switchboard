//! Read access: the platform can stop letting Switchboard read a channel while posting still works (for Teams: the
//! team's consent is lost when the app is updated in place). Nothing fails loudly then: messages simply stop
//! arriving. So every channel is checked regularly, and every read the platform refuses counts as a check, too. The web
//! app shows the problem. A channel with an agent also gets a warning that mentions the admins, at most once a day, and
//! hears when reading works again.

use crate::{
    error::Result,
    moment::{iso, utc_day},
    platform::{Outbound, PlatformError, PlatformResult},
    store::{channels::ChannelEntry, posts::PostKind, seen::Once, threads::ThreadKey},
    switchboard::Switchboard,
};

impl Switchboard {
    /// Checks one channel. When the platform cannot tell (an outage), nothing changes.
    pub async fn check_access(&self, channel: &ChannelEntry) -> Result<()> {
        match self.platform.can_read(&channel.address()).await {
            Ok(true) => self.read_works(channel).await,
            Ok(false) => self.read_denied(channel).await,
            Err(error) => {
                tracing::warn!(%error, channel_id = channel.id, "read access not checked");
                Ok(())
            }
        }
    }

    /// Passes on what a read of the channel came to; a refused one is a check of its own.
    pub async fn noticing_denial<T>(
        &self,
        channel: &ChannelEntry,
        read: PlatformResult<T>,
    ) -> Result<T> {
        if matches!(read, Err(PlatformError::ReadDenied))
            && let Err(error) = self.read_denied(channel).await
        {
            tracing::warn!(%error, channel_id = channel.id, "read access denial not handled");
        }
        Ok(read?)
    }

    async fn read_denied(&self, channel: &ChannelEntry) -> Result<()> {
        let Some(since) = self.store.read_denied(&channel.id).await? else {
            return Ok(());
        };
        self.note_problems(&channel.team_id, Some(&channel.id))
            .await?;
        // the team's consent does not cover channels its list does not have: nothing was lost there
        if channel.agent_id.is_none() || !channel.is_listed {
            return Ok(());
        }
        let now = self.now();
        let key = format!("{}|{}", channel.id, utc_day(now));
        if !self
            .store
            .first_time(Once::AccessWarning, &key, now)
            .await?
        {
            return Ok(());
        }
        let text = format!(
            "⚠️ **Switchboard cannot read this channel**\n\n\
             Reading this channel’s messages has been refused since {}; posting still works.\n\n\
             {}\n\n\
             Switchboard checks again regularly, says so here once reading works again, and repeats this warning \
             at most once a day while the problem lasts.",
            iso(since),
            self.platform.read_access_help()
        );
        let warned = self.warn(channel, text).await;
        if warned.is_err() {
            // a later check posts it
            self.store.forget_seen(Once::AccessWarning, &key).await?;
        }
        warned
    }

    async fn warn(&self, channel: &ChannelEntry, text: String) -> Result<()> {
        let content = Outbound::Text {
            text,
            mentions: self.admin_mentions(channel).await?,
            pictures: Vec::new(),
        };
        let thread = self
            .open_thread(channel, &content, PostKind::Note, None)
            .await?;
        self.store
            .set_access_warning(&channel.id, &thread.root_id)
            .await?;
        tracing::warn!(
            channel_id = channel.id,
            "read access denied: warning posted"
        );
        Ok(())
    }

    /// Reading works: after a denial, the pod that records the change says so in the latest warning thread.
    async fn read_works(&self, channel: &ChannelEntry) -> Result<()> {
        let Some(denial) = self.store.read_granted(&channel.id).await? else {
            return Ok(());
        };
        tracing::info!(channel_id = channel.id, "read access restored");
        self.note_problems(&channel.team_id, Some(&channel.id))
            .await?;
        if let Some(root_id) = denial.warning_root_id {
            let thread = ThreadKey::new(&channel.id, root_id);
            self.note(
                channel,
                &thread,
                "✅ Switchboard can read this channel again.",
            )
            .await;
        }
        Ok(())
    }
}
