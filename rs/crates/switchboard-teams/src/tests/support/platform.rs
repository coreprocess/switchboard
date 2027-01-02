//! The port `ChannelPlatform` in memory.

use async_trait::async_trait;

use super::world::{Post, Reading, World};
use crate::{
    platform::{
        Author, CardJson, ChannelPlatform, ChannelRef, Fetched, ImageLimits, ImageRef,
        ListedChannel, Outbound, PlatformError, PlatformResult, ThreadMessage, ThreadMessages,
        ThreadPage, ThreadSummary,
    },
    teams::limits,
};

const PAGE: usize = 20;

fn url(root_id: &str, message_id: &str) -> String {
    format!("https://chat.example.com/{root_id}/{message_id}")
}

fn message(post: &Post) -> ThreadMessage {
    let author = match &post.person {
        Some((name, aad_object_id)) => Author::Person {
            name: name.clone(),
            aad_object_id: Some(aad_object_id.clone()),
        },
        None => Author::App {
            name: "Switchboard".to_owned(),
        },
    };
    ThreadMessage {
        message_id: post.id.clone(),
        at: post.at,
        author,
        subject: post.subject.clone(),
        text: post.text.clone(),
        cards: post.card.clone().into_iter().collect(),
        images: post.images.clone(),
        files: post.files.clone(),
    }
}

fn summary(thread: &[Post]) -> Option<ThreadSummary> {
    let visible: Vec<&Post> = thread.iter().filter(|post| !post.deleted).collect();
    let root = visible.iter().find(|post| post.is_root())?;
    Some(ThreadSummary {
        root_id: root.id.clone(),
        root: message(root),
        last_activity: visible.last()?.at,
    })
}

impl World {
    fn try_read(&self) -> PlatformResult<()> {
        match self.read() {
            Reading::Works => Ok(()),
            Reading::Denied => Err(PlatformError::ReadDenied),
            Reading::Down => Err(PlatformError::failed("the platform does not answer")),
        }
    }

    fn try_reply(
        &self,
        channel: &ChannelRef,
        root_id: &str,
        content: &Outbound,
    ) -> PlatformResult<String> {
        self.try_post(Some(root_id), content)?;
        let thread = self.thread(&channel.channel_id, root_id);
        if thread.iter().all(|post| post.deleted) {
            return Err(PlatformError::MessageGone);
        }
        Ok(self.posted(&channel.channel_id, Some(root_id), content).id)
    }
}

#[async_trait]
impl ChannelPlatform for World {
    fn check_card(&self, card: &CardJson) -> Result<(), String> {
        limits::check_card(card)
    }

    fn split_text<'a>(&self, text: &'a str) -> Vec<&'a str> {
        limits::split_text(text)
    }

    fn picture_limits(&self) -> ImageLimits {
        limits::PICTURES
    }

    async fn post_thread(
        &self,
        channel: &ChannelRef,
        content: &Outbound,
    ) -> PlatformResult<String> {
        let posted = self.try_post(None, content);
        let posted = posted.map(|()| self.posted(&channel.channel_id, None, content).id);
        self.meanwhile.happen().await;
        posted
    }

    async fn reply(
        &self,
        channel: &ChannelRef,
        root_id: &str,
        content: &Outbound,
    ) -> PlatformResult<String> {
        let posted = self.try_reply(channel, root_id, content);
        self.meanwhile.happen().await;
        posted
    }

    async fn update(
        &self,
        _channel: &ChannelRef,
        root_id: &str,
        message_id: &str,
        content: &Outbound,
    ) -> PlatformResult<()> {
        let updated = self.try_post(Some(root_id), content).and_then(|()| {
            self.changed(message_id, content)
                .then_some(())
                .ok_or(PlatformError::MessageGone)
        });
        self.meanwhile.happen().await;
        updated
    }

    async fn react(
        &self,
        _channel: &ChannelRef,
        root_id: &str,
        message_id: &str,
        reaction: &str,
        remove: bool,
    ) -> PlatformResult<()> {
        Self::react(self, root_id, message_id, reaction, remove)
            .then_some(())
            .ok_or(PlatformError::MessageGone)
    }

    async fn list_channels(&self, _team_id: &str) -> PlatformResult<Vec<ListedChannel>> {
        Ok(self.listed.lock().expect("no poison").clone())
    }

    async fn channel_url(&self, channel: &ChannelRef, _name: &str) -> PlatformResult<String> {
        Ok(format!("https://chat.example.com/{}", channel.channel_id))
    }

    async fn message_url(
        &self,
        _channel: &ChannelRef,
        root_id: &str,
        message_id: &str,
    ) -> PlatformResult<String> {
        Ok(url(root_id, message_id))
    }

    async fn list_threads(
        &self,
        channel: &ChannelRef,
        cursor: Option<&str>,
    ) -> PlatformResult<ThreadPage> {
        self.try_read()?;
        let start: usize = cursor
            .unwrap_or("0")
            .parse()
            .map_err(|_| PlatformError::Rejected("the cursor is not valid".to_owned()))?;
        let all = self.threads(&channel.channel_id);
        let page = all.iter().skip(start).take(PAGE);
        Ok(ThreadPage {
            gone: page
                .clone()
                .filter(|thread| summary(thread).is_none())
                .map(|thread| thread[0].root_id.clone())
                .collect(),
            cursor: (start + PAGE < all.len()).then(|| (start + PAGE).to_string()),
            threads: page.filter_map(|thread| summary(thread)).collect(),
        })
    }

    async fn read_thread(
        &self,
        channel: &ChannelRef,
        root_id: &str,
        before: Option<&str>,
        limit: usize,
    ) -> PlatformResult<Option<ThreadMessages>> {
        self.try_read()?;
        if summary(&self.thread(&channel.channel_id, root_id)).is_none() {
            return Ok(None);
        }
        let all: Vec<ThreadMessage> = self
            .thread(&channel.channel_id, root_id)
            .iter()
            .filter(|post| !post.deleted && before.is_none_or(|before| post.id.as_str() < before))
            .map(message)
            .collect();
        let start = all.len().saturating_sub(limit);
        Ok(Some(ThreadMessages {
            has_earlier: start > 0,
            messages: all.into_iter().skip(start).collect(),
        }))
    }

    async fn fetch_image(
        &self,
        _channel: &ChannelRef,
        image: &ImageRef,
        max_bytes: usize,
    ) -> PlatformResult<Fetched> {
        self.try_read()?;
        let images = self.images.lock().expect("no poison");
        let found = images
            .get(&image.reference)
            .cloned()
            .ok_or_else(|| PlatformError::failed("no such image"))?;
        if found.data.len() > max_bytes {
            return Err(PlatformError::TooLarge);
        }
        Ok(found)
    }

    async fn can_read(&self, _channel: &ChannelRef) -> PlatformResult<bool> {
        match self.try_read() {
            Ok(()) => Ok(true),
            Err(PlatformError::ReadDenied) => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn read_access_help(&self) -> &'static str {
        "Grant the permission to read again."
    }
}
