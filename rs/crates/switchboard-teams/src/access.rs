//! Read access: the platform can stop letting Switchboard read a channel while posting still works (for Teams: the
//! team's consent is lost when the app is updated in place). Nothing fails loudly then: messages simply stop
//! arriving. So one pod per interval checks every bound channel, and every read the platform refuses counts as a
//! check too. While reading is denied, Switchboard warns in the channel and notifies the admins, at most once per
//! channel and day; when it works again, it says so in the latest warning thread.

use time::OffsetDateTime;

use crate::{
    conversations::NewThread,
    error::Result,
    moment::{local, utc_day},
    platform::ChannelRef,
    store::{bindings::Binding, conversations::Origin, seen::Once},
    switchboard::Switchboard,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadAccess {
    Readable,
    Denied,
    /// The platform could not tell (an outage); nothing changes.
    Unknown,
}

impl Switchboard {
    /// Checks every bound channel, unless another pod has checked them in this interval.
    pub async fn check_all_access(&self) -> Result<()> {
        let now = self.now();
        let interval = self.timing.access_check.as_millis().max(1);
        let slot = now.unix_timestamp_nanos() / 1_000_000 / interval.cast_signed();
        if !self
            .store
            .first_time(Once::AccessCheck, &slot.to_string(), now)
            .await?
        {
            return Ok(());
        }
        for binding in self.store.bindings().await? {
            if let Err(error) = self.check_access(&binding).await {
                tracing::warn!(%error, channel_id = binding.channel_id, "read access not checked");
            }
        }
        Ok(())
    }

    /// Checks one channel (also for `status`).
    pub async fn check_access(&self, binding: &Binding) -> Result<ReadAccess> {
        match self.platform.can_read(&binding.channel()).await {
            Ok(true) => {
                self.read_works(binding).await?;
                Ok(ReadAccess::Readable)
            }
            Ok(false) => {
                self.read_denied(binding).await?;
                Ok(ReadAccess::Denied)
            }
            Err(error) => {
                tracing::warn!(%error, channel_id = binding.channel_id, "read access not checked");
                Ok(ReadAccess::Unknown)
            }
        }
    }

    /// The platform refused a read in the channel.
    pub async fn read_refused(&self, channel: &ChannelRef) {
        let handled = async {
            match self.store.binding(channel).await? {
                Some(binding) => self.read_denied(&binding).await,
                None => Ok(()),
            }
        };
        if let Err(error) = handled.await {
            tracing::warn!(%error, channel_id = channel.channel_id, "read access denial not handled");
        }
    }

    async fn read_denied(&self, binding: &Binding) -> Result<()> {
        let now = self.now();
        let channel = binding.channel();
        let Some(since) = self.store.access_denied(&channel, now).await? else {
            return Ok(());
        };
        let key = format!("{}|{}", binding.channel_id, utc_day(now));
        if !self
            .store
            .first_time(Once::AccessWarning, &key, now)
            .await?
        {
            return Ok(());
        }
        let warned = self.warn_access(binding, since).await;
        if warned.is_err() {
            // a later check posts it
            self.store.forget_seen(Once::AccessWarning, &key).await?;
        }
        warned
    }

    async fn warn_access(&self, binding: &Binding, since: OffsetDateTime) -> Result<()> {
        let text = format!(
            "⚠️ **Switchboard cannot read this channel**\n\n\
             Reading this channel’s messages has been refused since {}; posting still works.\n\n\
             {}\n\n\
             Switchboard checks again regularly, says so here once reading works again, and repeats this warning \
             at most once a day while the problem lasts.",
            local(since, &self.config.default_timezone),
            self.platform.read_access_help()
        );
        let opened = self
            .open_thread(NewThread {
                mentions: self.admin_mentions(binding),
                ..NewThread::new(binding, text, Origin::Notice)
            })
            .await?;
        self.store
            .set_access_warning(&binding.channel(), &opened.root_id)
            .await?;
        tracing::warn!(
            channel_id = binding.channel_id,
            "read access denied: warning posted"
        );
        Ok(())
    }

    /// Reading works: after a denial, the pod that records the change says so in the latest warning thread.
    async fn read_works(&self, binding: &Binding) -> Result<()> {
        let channel = binding.channel();
        let before = self.store.access_granted(&channel, self.now()).await?;
        let Some(denial) = before.filter(|access| !access.readable) else {
            return Ok(());
        };
        tracing::info!(channel_id = binding.channel_id, "read access restored");
        if let Some(root_id) = denial.warning_root_id {
            self.note(
                &channel,
                &root_id,
                "✅ Switchboard can read this channel again.",
            )
            .await;
        }
        Ok(())
    }
}
