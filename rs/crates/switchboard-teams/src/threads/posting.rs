//! Switchboard's posts: answers of agents, cards, signs and notes.

use crate::{
    error::Result,
    platform::Outbound,
    store::{channels::ChannelEntry, posts::PostKind, threads::ThreadKey},
    switchboard::Switchboard,
};

impl Switchboard {
    /// Posts into a thread and remembers who did; returns the message's ID.
    pub async fn post(
        &self,
        channel: &ChannelEntry,
        thread: &ThreadKey,
        content: &Outbound,
        kind: PostKind,
        agent_id: Option<&str>,
    ) -> Result<String> {
        let message_id = self
            .platform
            .reply(&channel.address(), &thread.root_id, content)
            .await?;
        self.record_post(thread, &message_id, kind, agent_id).await;
        Ok(message_id)
    }

    /// Starts a thread.
    pub async fn open_thread(
        &self,
        channel: &ChannelEntry,
        content: &Outbound,
        kind: PostKind,
        agent_id: Option<&str>,
    ) -> Result<ThreadKey> {
        let root_id = self
            .platform
            .post_thread(&channel.address(), content)
            .await?;
        let thread = ThreadKey::new(&channel.id, root_id);
        self.record_post(&thread, &thread.root_id, kind, agent_id)
            .await;
        Ok(thread)
    }

    /// The message is in Teams already, so failing now would only make it appear twice.
    async fn record_post(
        &self,
        thread: &ThreadKey,
        message_id: &str,
        kind: PostKind,
        agent_id: Option<&str>,
    ) {
        let recorded = self
            .store
            .record_post(thread, message_id, kind, agent_id, self.now())
            .await;
        if let Err(error) = recorded {
            tracing::warn!(%error, message_id, "a post was not recorded");
        }
    }

    /// A line of Switchboard's own, which nothing depends on.
    pub async fn note(&self, channel: &ChannelEntry, thread: &ThreadKey, text: &str) {
        let content = Outbound::text(text);
        if let Err(error) = self
            .post(channel, thread, &content, PostKind::Note, None)
            .await
        {
            tracing::warn!(%error, channel_id = channel.id, "a note was not posted");
        }
    }

    /// Link to a message; a missing one keeps nobody from going on.
    pub async fn message_url(
        &self,
        channel: &ChannelEntry,
        thread: &ThreadKey,
        message_id: &str,
    ) -> Option<String> {
        self.platform
            .message_url(&channel.address(), &thread.root_id, message_id)
            .await
            .ok()
    }
}
