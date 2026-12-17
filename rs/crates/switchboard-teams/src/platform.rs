//! The chat platform behind Switchboard (Teams today, `crate::teams`). The platform's threads are the truth for
//! what was said; Switchboard posts into them and reads them back. Sessions, conversations, tools, cards and jobs
//! use only this port, so another platform could be added.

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

#[derive(Debug, Clone, PartialEq)]
pub enum Outbound {
    Text {
        text: String,
        mentions: Vec<Mention>,
    },
    Card(CardJson),
}

impl Outbound {
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            mentions: Vec::new(),
        }
    }
}

/// A channel: its team and the channel itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelRef {
    pub team_id: String,
    pub channel_id: String,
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
    /// Names of files attached as references (not passed on).
    pub files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ThreadSummary {
    pub root_id: String,
    pub url: String,
    pub root: ThreadMessage,
    pub reply_count: usize,
    /// The time of the latest message in the thread.
    pub last_activity: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ThreadPage {
    pub threads: Vec<ThreadSummary>,
    /// Pass back to continue; absent on the last page.
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ThreadMessages {
    /// Root and replies, oldest first.
    pub messages: Vec<ThreadMessage>,
    /// The thread is longer than what was read.
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetched {
    pub data: Vec<u8>,
    pub media_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostedThread {
    pub root_id: String,
    pub url: String,
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum PlatformError {
    /// Someone deleted the message Switchboard wanted to change, or its thread.
    #[error("the message was deleted in Teams")]
    MessageGone,
    /// Switchboard may not read the channel: a permission is missing. Posting may still work.
    #[error("Switchboard is not allowed to read this channel")]
    ReadDenied,
    /// The platform did not hand out this cursor (agents pass cursors back).
    #[error("the cursor is not valid")]
    InvalidCursor,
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
    /// Starts a new thread in the channel.
    async fn post_thread(
        &self,
        channel: &ChannelRef,
        content: &Outbound,
    ) -> PlatformResult<PostedThread>;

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

    /// Deletes one of Switchboard's messages; `MessageGone` when it was deleted already.
    async fn delete(
        &self,
        channel: &ChannelRef,
        root_id: &str,
        message_id: &str,
    ) -> PlatformResult<()>;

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

    /// One thread's summary; `None` when it does not exist in the channel.
    async fn thread(
        &self,
        channel: &ChannelRef,
        root_id: &str,
    ) -> PlatformResult<Option<ThreadSummary>>;

    /// The thread's messages, at most the latest `limit`.
    async fn read_thread(
        &self,
        channel: &ChannelRef,
        root_id: &str,
        limit: usize,
    ) -> PlatformResult<ThreadMessages>;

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
