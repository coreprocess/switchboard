//! The first message of a thread's session: what the thread held before, then the message that starts it.

use switchboard_core::{
    content::{ContentBlock, Source},
    session::Resource,
    text::neutralise,
};

use super::{
    delivery::Trigger,
    history::History,
    history_text::{self, HISTORY_MOUNT_PATH, Placement},
};
use crate::{
    error::{Error, Result},
    platform::{ChannelRef, PlatformError},
    store::{
        bindings::Binding,
        conversations::{Conversation, Origin},
        files::{FileKind, StoredFile},
    },
    switchboard::Switchboard,
    text::{continuation_header, conversation_start_header},
};

const HISTORY_FILE: &str = "conversation-history.md";
const MARKDOWN: &str = "text/markdown";

pub(super) struct FirstMessage {
    pub content: Vec<ContentBlock>,
    pub resources: Vec<Resource>,
}

impl Switchboard {
    /// The first message of a new session. A new root post arrives on its own; in every other case the thread has
    /// content already, which comes first, read from the platform.
    pub(super) async fn first_message(
        &self,
        binding: &Binding,
        conversation: &Conversation,
        trigger: &Trigger,
    ) -> Result<FirstMessage> {
        if trigger.message_id == conversation.root_id {
            return Ok(FirstMessage {
                content: std::iter::once(ContentBlock::text(trigger.text.as_str()))
                    .chain(trigger.images.iter().cloned())
                    .collect(),
                resources: Vec::new(),
            });
        }
        let opened_by_session =
            conversation.origin == Origin::StartNewConversation && conversation.session_count == 0;
        let header = if opened_by_session {
            let from = conversation.origin_session.as_deref().unwrap_or("none");
            conversation_start_header(from, conversation.created_at)
        } else {
            continuation_header(
                conversation.previous_session.as_deref().unwrap_or("none"),
                conversation
                    .previous_reason
                    .as_deref()
                    .unwrap_or("first_session"),
                self.now(),
            )
        };
        let (lines, images) = self.history_before(binding, conversation, trigger).await;
        let (history, resources) =
            match history_text::place(&lines, self.config.history_inline_limit_bytes) {
                Placement::Inline(text) => (text, Vec::new()),
                Placement::File { file, text } => {
                    let resource = self.store_history(conversation, file).await?;
                    (text, vec![resource])
                }
            };
        let text = [header.as_str(), &history, &trigger.text].join("\n");
        Ok(FirstMessage {
            content: std::iter::once(ContentBlock::text(text))
                .chain(images)
                .chain(trigger.images.iter().cloned())
                .collect(),
            resources,
        })
    }

    async fn store_history(&self, conversation: &Conversation, file: String) -> Result<Resource> {
        let size_bytes = file.len();
        let file_id = self
            .sessions
            .put_file(HISTORY_FILE, MARKDOWN, file.into_bytes())
            .await?;
        let stored = StoredFile {
            file_id: file_id.clone(),
            channel_id: conversation.channel_id.clone(),
            root_id: conversation.root_id.clone(),
            kind: FileKind::History,
            media_type: MARKDOWN.to_owned(),
            name: HISTORY_FILE.to_owned(),
            size_bytes,
        };
        self.store.record_file(&stored, self.now()).await?;
        Ok(Resource::File {
            file_id,
            mount_path: Some(HISTORY_MOUNT_PATH.to_owned()),
        })
    }

    /// The thread up to the message being delivered (which follows with its own header), and the images of its
    /// latest messages. When the thread cannot be read, the session starts without it and the thread gets a note.
    async fn history_before(
        &self,
        binding: &Binding,
        conversation: &Conversation,
        trigger: &Trigger,
    ) -> (Vec<String>, Vec<ContentBlock>) {
        let channel = binding.channel();
        let root_id = &conversation.root_id;
        match self.thread_history(&channel, root_id).await {
            Ok(mut history) => {
                history.entries.retain(|entry| {
                    entry.message_id.as_deref() != Some(trigger.message_id.as_str())
                        && entry.at <= trigger.at
                });
                let images = self.history_images(&channel, root_id, &history).await;
                (history_text::lines(&history), images)
            }
            Err(error) => {
                tracing::warn!(%error, channel_id = channel.channel_id, root_id, "thread history not read");
                let why = match error {
                    Error::Platform(PlatformError::ReadDenied) => {
                        " (Switchboard is not allowed to read this channel)"
                    }
                    _ => "",
                };
                self.note(
                    &channel,
                    root_id,
                    &format!(
                        "ℹ️ The earlier messages of this thread could not be read{why}; the agent starts \
                         without them."
                    ),
                )
                .await;
                let mut lines =
                    vec!["The earlier messages of this thread could not be read.".to_owned()];
                lines.extend(conversation.briefing.as_ref().map(|briefing| {
                    format!("Briefing (not shown in Teams):\n{}", neutralise(briefing))
                }));
                (lines, Vec::new())
            }
        }
    }

    /// The images of the latest messages as content: fetched from the platform and stored with the conversation.
    /// Images that cannot be fetched are skipped.
    async fn history_images(
        &self,
        channel: &ChannelRef,
        root_id: &str,
        history: &History,
    ) -> Vec<ContentBlock> {
        let mut blocks = Vec::new();
        for image in history.latest_images() {
            let fetched = self
                .read(
                    channel,
                    self.platform
                        .fetch_image(channel, image, self.config.attachment_max_bytes),
                )
                .await;
            let fetched = match fetched {
                Ok(fetched) => fetched,
                Err(error) => {
                    tracing::warn!(%error, root_id, "history image not passed on");
                    continue;
                }
            };
            if let Some(file_id) = self
                .store_image(&channel.channel_id, root_id, &image.name, fetched.data)
                .await
            {
                blocks.push(ContentBlock::Image {
                    source: Source::File { file_id },
                });
            }
        }
        blocks
    }
}
