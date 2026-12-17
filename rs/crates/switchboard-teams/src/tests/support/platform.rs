//! The port `ChannelPlatform` in memory.

use async_trait::async_trait;

use super::world::{Post, Reading, World};
use crate::platform::{
    Author, ChannelPlatform, ChannelRef, Fetched, ImageRef, Outbound, PlatformError,
    PlatformResult, PostedThread, ThreadMessage, ThreadMessages, ThreadPage, ThreadSummary,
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
        files: Vec::new(),
    }
}

fn summary(thread: &[Post]) -> Option<ThreadSummary> {
    let visible: Vec<&Post> = thread.iter().filter(|post| !post.deleted).collect();
    let root = visible.iter().find(|post| post.is_root())?;
    Some(ThreadSummary {
        root_id: root.id.clone(),
        url: url(&root.id, &root.id),
        root: message(root),
        reply_count: visible.len() - 1,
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
}

#[async_trait]
impl ChannelPlatform for World {
    async fn post_thread(
        &self,
        channel: &ChannelRef,
        content: &Outbound,
    ) -> PlatformResult<PostedThread> {
        self.try_post(None, content)?;
        let post = self.posted(&channel.channel_id, None, content);
        Ok(PostedThread {
            url: url(&post.id, &post.id),
            root_id: post.id,
        })
    }

    async fn reply(
        &self,
        channel: &ChannelRef,
        root_id: &str,
        content: &Outbound,
    ) -> PlatformResult<String> {
        self.try_post(Some(root_id), content)?;
        if matches!(content, Outbound::Text { text, .. } if self.refuses(text)) {
            return Err(PlatformError::failed("the platform does not answer"));
        }
        Ok(self.posted(&channel.channel_id, Some(root_id), content).id)
    }

    async fn update(
        &self,
        _channel: &ChannelRef,
        root_id: &str,
        message_id: &str,
        content: &Outbound,
    ) -> PlatformResult<()> {
        self.try_post(Some(root_id), content)?;
        self.changed(message_id, content)
            .then_some(())
            .ok_or(PlatformError::MessageGone)
    }

    async fn delete(
        &self,
        _channel: &ChannelRef,
        _root_id: &str,
        message_id: &str,
    ) -> PlatformResult<()> {
        Self::delete(self, message_id)
            .then_some(())
            .ok_or(PlatformError::MessageGone)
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
            .map_err(|_| PlatformError::InvalidCursor)?;
        let all = self.threads(&channel.channel_id);
        Ok(ThreadPage {
            cursor: (start + PAGE < all.len()).then(|| (start + PAGE).to_string()),
            threads: all
                .iter()
                .skip(start)
                .take(PAGE)
                .filter_map(|thread| summary(thread))
                .collect(),
        })
    }

    async fn thread(
        &self,
        channel: &ChannelRef,
        root_id: &str,
    ) -> PlatformResult<Option<ThreadSummary>> {
        self.try_read()?;
        Ok(summary(&self.thread(&channel.channel_id, root_id)))
    }

    async fn read_thread(
        &self,
        channel: &ChannelRef,
        root_id: &str,
        limit: usize,
    ) -> PlatformResult<ThreadMessages> {
        self.try_read()?;
        let all: Vec<ThreadMessage> = self
            .thread(&channel.channel_id, root_id)
            .iter()
            .filter(|post| !post.deleted)
            .map(message)
            .collect();
        let start = all.len().saturating_sub(limit);
        Ok(ThreadMessages {
            truncated: start > 0,
            messages: all.into_iter().skip(start).collect(),
        })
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
