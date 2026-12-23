//! The chat platform behind Switchboard (Teams today, `crate::teams`). The platform's threads are the truth for
//! what was said; Switchboard posts into them and reads them back. Channels, threads, cards and tools use only
//! this port, so another platform could be added.

use async_trait::async_trait;
use serde_json::{Map, Value};
use time::OffsetDateTime;

/// An Adaptive Card: a JSON object with `"type": "AdaptiveCard"`.
pub type CardJson = Map<String, Value>;

/// A person a message notifies (for Teams: an @mention by Entra object ID).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mention {
    pub id: String,
    pub name: String,
}

/// A picture that shows in a message.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    pub name: String,
    pub media_type: &'static str,
    pub data: Vec<u8>,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "Picture({} bytes)", self.data.len())
    }
}

/// What a picture has to be like. One within these limits stays as it is; a larger one is scaled down and encoded again.
#[derive(Debug, Clone, Copy)]
pub struct ImageLimits {
    pub types: &'static [&'static str],
    pub bytes: usize,
    pub side: u32,
    /// The longer side of an image that is scaled down.
    pub scaled_side: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outbound {
    Text {
        /// Markdown.
        text: String,
        mentions: Vec<Mention>,
        pictures: Vec<Picture>,
    },
    Card(CardJson),
}

impl Outbound {
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            mentions: Vec::new(),
            pictures: Vec::new(),
        }
    }
}

/// A channel as the platform addresses it: its team and the channel itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelRef {
    pub team_id: String,
    pub channel_id: String,
}

/// A channel as the list of its team shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedChannel {
    pub channel_id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Author {
    Person {
        name: String,
        aad_object_id: Option<String>,
    },
    /// An app, Switchboard's own posts included.
    App { name: String },
}

/// An image in a message, fetched on demand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageRef {
    /// The platform's reference (for Teams: the Graph hosted-content URL).
    pub reference: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ThreadMessage {
    pub message_id: String,
    pub at: OffsetDateTime,
    pub author: Author,
    /// The post's subject line, if it has one (root posts).
    pub subject: Option<String>,
    /// The text as Markdown.
    pub text: String,
    /// Adaptive Cards in the message, as they show now.
    pub cards: Vec<CardJson>,
    pub images: Vec<ImageRef>,
    /// Names of files attached as references, which Switchboard cannot open.
    pub files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ThreadSummary {
    pub root_id: String,
    pub root: ThreadMessage,
    /// The time of the latest message in the thread.
    pub last_activity: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ThreadPage {
    pub threads: Vec<ThreadSummary>,
    /// Threads whose opening post was deleted.
    pub gone: Vec<String>,
    /// Pass back to continue; absent on the last page.
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ThreadMessages {
    /// Opening post and replies, oldest first.
    pub messages: Vec<ThreadMessage>,
    /// The thread has earlier messages.
    pub has_earlier: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetched {
    pub data: Vec<u8>,
    pub media_type: Option<String>,
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum PlatformError {
    /// Someone deleted the message Switchboard wanted to change, or its thread.
    #[error("the message was deleted in Teams")]
    MessageGone,
    /// Switchboard may not read the channel: a permission is missing. Posting may still work.
    #[error("Switchboard is not allowed to read this channel")]
    ReadDenied,
    #[error("the content is larger than allowed")]
    TooLarge,
    /// The platform refused the call for a reason that lasts: the same call would be refused again.
    #[error("{0}")]
    Rejected(String),
    /// Anything else; the same call may work later.
    #[error("{0}")]
    Failed(String),
}

impl PlatformError {
    pub fn failed(text: impl Into<String>) -> Self {
        Self::Failed(text.into())
    }
}

pub type PlatformResult<T> = Result<T, PlatformError>;

#[async_trait]
pub trait ChannelPlatform: Send + Sync {
    /// Whether the platform can show the card; an error says what the agent has to change.
    fn check_card(&self, card: &CardJson) -> Result<(), String>;

    /// Splits text into messages the platform takes; empty text into none.
    fn split_text<'a>(&self, text: &'a str) -> Vec<&'a str>;

    /// What pictures within a message have to be like.
    fn picture_limits(&self) -> ImageLimits;

    /// Starts a new thread in the channel; returns the ID of its opening post.
    async fn post_thread(&self, channel: &ChannelRef, content: &Outbound)
    -> PlatformResult<String>;

    /// Replies in a thread; returns the new message's ID.
    async fn reply(
        &self,
        channel: &ChannelRef,
        root_id: &str,
        content: &Outbound,
    ) -> PlatformResult<String>;

    /// Changes one of Switchboard's messages; `MessageGone` when it was deleted.
    async fn update(
        &self,
        channel: &ChannelRef,
        root_id: &str,
        message_id: &str,
        content: &Outbound,
    ) -> PlatformResult<()>;

    /// Adds Switchboard's reaction to a message, or takes it away; doing it twice changes nothing. `MessageGone` when
    /// there is no such message.
    async fn react(
        &self,
        channel: &ChannelRef,
        root_id: &str,
        message_id: &str,
        reaction: &str,
        remove: bool,
    ) -> PlatformResult<()>;

    /// The channels of a team, as far as the team's list has them.
    async fn list_channels(&self, team_id: &str) -> PlatformResult<Vec<ListedChannel>>;

    /// Link to a channel in the platform's client.
    async fn channel_url(&self, channel: &ChannelRef, name: &str) -> PlatformResult<String>;

    /// Link to a message in the platform's client.
    async fn message_url(
        &self,
        channel: &ChannelRef,
        root_id: &str,
        message_id: &str,
    ) -> PlatformResult<String>;

    /// The channel's threads, latest activity first.
    async fn list_threads(
        &self,
        channel: &ChannelRef,
        cursor: Option<&str>,
    ) -> PlatformResult<ThreadPage>;

    /// The thread's latest messages, at most `limit`, or the latest ones before the message `before`; `None` when
    /// the channel has no such thread.
    async fn read_thread(
        &self,
        channel: &ChannelRef,
        root_id: &str,
        before: Option<&str>,
        limit: usize,
    ) -> PlatformResult<Option<ThreadMessages>>;

    /// Fetches an image of at most `max_bytes`.
    async fn fetch_image(
        &self,
        channel: &ChannelRef,
        image: &ImageRef,
        max_bytes: usize,
    ) -> PlatformResult<Fetched>;

    /// Whether Switchboard may read the channel; an error when that cannot be told.
    async fn can_read(&self, channel: &ChannelRef) -> PlatformResult<bool>;

    /// What it means here that reading is refused, and how people restore it (Markdown, for warnings).
    fn read_access_help(&self) -> &'static str;
}
