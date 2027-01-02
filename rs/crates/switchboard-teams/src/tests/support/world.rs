//! The chat platform's side in memory: channels with threads, as people see them. `platform` offers it as the port
//! `ChannelPlatform`, `server` as the HTTP services of Teams.

use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard},
};

use time::OffsetDateTime;

use super::{CHANNEL, Meanwhile, OTHER_CHANNEL, TEAM};
use crate::platform::{
    CardJson, Fetched, ImageRef, ListedChannel, Mention, Outbound, Picture, PlatformError,
    PlatformResult,
};

#[derive(Debug, Clone)]
pub struct Post {
    pub channel_id: String,
    pub root_id: String,
    pub id: String,
    /// The person who wrote it, with their object ID; absent for Switchboard's posts.
    pub person: Option<(String, String)>,
    pub subject: Option<String>,
    pub text: String,
    pub mentions: Vec<Mention>,
    pub card: Option<CardJson>,
    pub pictures: Vec<Picture>,
    pub images: Vec<ImageRef>,
    /// Names of files attached to it, which lie in SharePoint.
    pub files: Vec<String>,
    pub at: OffsetDateTime,
    pub deleted: bool,
}

impl Post {
    pub fn is_root(&self) -> bool {
        self.id == self.root_id
    }

    /// Its text, `[card] …` for cards.
    pub fn shown(&self) -> String {
        match &self.card {
            Some(card) => format!("[card] {}", serde_json::to_string(card).expect("JSON")),
            None => self.text.clone(),
        }
    }
}

/// What is wrong with reading the channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Reading {
    #[default]
    Works,
    /// The app's permission is missing.
    Denied,
    /// The service does not answer.
    Down,
}

/// While set, posts and changes of posts fail.
#[derive(Debug, Clone)]
pub struct Outage {
    /// In this thread only, if one is named.
    pub root_id: Option<String>,
    /// Only those that begin like this.
    pub beginning: &'static str,
    pub error: PlatformError,
}

pub fn listed(channel_id: &str, name: &str) -> ListedChannel {
    ListedChannel {
        channel_id: channel_id.to_owned(),
        name: name.to_owned(),
    }
}

pub struct World {
    /// What the team's list shows; private channels are missing there.
    pub listed: Mutex<Vec<ListedChannel>>,
    posts: Mutex<Vec<Post>>,
    /// Switchboard's reactions: the message and the emoji's name.
    reactions: Mutex<Vec<(String, String)>>,
    pub images: Mutex<HashMap<String, Fetched>>,
    reading: Mutex<Reading>,
    /// How often a channel was read.
    reads: Mutex<usize>,
    outage: Mutex<Option<Outage>>,
    /// While Switchboard's next post or change is under way: people see it already, or it failed.
    pub meanwhile: Meanwhile,
    /// How many posts failed because of an outage.
    failed_posts: Mutex<usize>,
    last_id: Mutex<i128>,
    clock: Box<dyn Fn() -> OffsetDateTime + Send + Sync>,
}

impl World {
    pub fn new(clock: impl Fn() -> OffsetDateTime + Send + Sync + 'static) -> Self {
        Self {
            listed: Mutex::new(vec![
                listed(TEAM, "General"),
                listed(CHANNEL, "ops"),
                listed(OTHER_CHANNEL, "logs"),
            ]),
            posts: Mutex::default(),
            reactions: Mutex::default(),
            images: Mutex::default(),
            reading: Mutex::default(),
            reads: Mutex::default(),
            outage: Mutex::default(),
            meanwhile: Meanwhile::default(),
            failed_posts: Mutex::default(),
            last_id: Mutex::default(),
            clock: Box::new(clock),
        }
    }

    pub fn now(&self) -> OffsetDateTime {
        (self.clock)()
    }

    /// A message ID, as Teams gives them: the time in milliseconds.
    pub fn new_id(&self) -> String {
        let mut last = self.last_id.lock().expect("no poison");
        let now = self.now().unix_timestamp_nanos() / 1_000_000;
        *last = now.max(*last + 1);
        last.to_string()
    }

    pub fn posts(&self) -> MutexGuard<'_, Vec<Post>> {
        self.posts.lock().expect("no poison")
    }

    pub fn set_reading(&self, reading: Reading) {
        *self.reading.lock().expect("no poison") = reading;
    }

    /// Notes a read, and says whether it works.
    pub fn read(&self) -> Reading {
        *self.reads.lock().expect("no poison") += 1;
        *self.reading.lock().expect("no poison")
    }

    pub fn reads(&self) -> usize {
        *self.reads.lock().expect("no poison")
    }

    pub fn set_outage(&self, outage: Option<Outage>) {
        *self.outage.lock().expect("no poison") = outage;
    }

    pub fn failed_posts(&self) -> usize {
        *self.failed_posts.lock().expect("no poison")
    }

    /// Fails during an outage that concerns this post; a new thread has no root.
    pub fn try_post(&self, root_id: Option<&str>, content: &Outbound) -> PlatformResult<()> {
        let outage = self.outage.lock().expect("no poison").clone();
        let Some(outage) = outage else { return Ok(()) };
        let text = match content {
            Outbound::Text { text, .. } => text.as_str(),
            Outbound::Card(_) => "",
        };
        let elsewhere = outage.root_id.is_some() && outage.root_id.as_deref() != root_id;
        if elsewhere || !text.starts_with(outage.beginning) {
            return Ok(());
        }
        *self.failed_posts.lock().expect("no poison") += 1;
        Err(outage.error)
    }

    /// Switchboard posts; a new thread without a root.
    pub fn posted(&self, channel_id: &str, root_id: Option<&str>, content: &Outbound) -> Post {
        let id = self.new_id();
        let mut post = Post {
            channel_id: channel_id.to_owned(),
            root_id: root_id.unwrap_or(&id).to_owned(),
            id,
            person: None,
            subject: None,
            text: String::new(),
            mentions: Vec::new(),
            card: None,
            pictures: Vec::new(),
            images: Vec::new(),
            files: Vec::new(),
            at: self.now(),
            deleted: false,
        };
        set_content(&mut post, content);
        self.posts().push(post.clone());
        post
    }

    /// A person's post; each is registered once, so a test can register a special one before delivering it.
    pub fn person_posted(&self, post: Post) {
        let mut posts = self.posts();
        if !posts.iter().any(|known| known.id == post.id) {
            posts.push(post);
        }
    }

    /// Changes one of Switchboard's posts; `false` when it was deleted.
    pub fn changed(&self, id: &str, content: &Outbound) -> bool {
        let mut posts = self.posts();
        let Some(post) = posts.iter_mut().find(|post| post.id == id && !post.deleted) else {
            return false;
        };
        set_content(post, content);
        true
    }

    /// Switchboard reacts; `false` when there is no such message in the thread.
    pub fn react(&self, root_id: &str, id: &str, reaction: &str, remove: bool) -> bool {
        let is_there = |post: &Post| post.id == id && post.root_id == root_id && !post.deleted;
        if !self.posts().iter().any(is_there) {
            return false;
        }
        let mut reactions = self.reactions.lock().expect("no poison");
        reactions.retain(|(message, name)| message != id || name != reaction);
        if !remove {
            reactions.push((id.to_owned(), reaction.to_owned()));
        }
        true
    }

    /// Switchboard's reactions to a message.
    pub fn reactions(&self, id: &str) -> Vec<String> {
        let reactions = self.reactions.lock().expect("no poison");
        let of_message = reactions.iter().filter(|(message, _)| message == id);
        of_message.map(|(_, reaction)| reaction.clone()).collect()
    }

    pub fn delete(&self, id: &str) -> bool {
        let mut posts = self.posts();
        let Some(post) = posts.iter_mut().find(|post| post.id == id && !post.deleted) else {
            return false;
        };
        post.deleted = true;
        true
    }

    /// As a person would in Teams: the root post and every reply.
    pub fn delete_thread(&self, root_id: &str) {
        for post in self
            .posts()
            .iter_mut()
            .filter(|post| post.root_id == root_id)
        {
            post.deleted = true;
        }
    }

    /// Every post of a thread, oldest first.
    pub fn thread(&self, channel_id: &str, root_id: &str) -> Vec<Post> {
        let mut found: Vec<Post> = self
            .posts()
            .iter()
            .filter(|post| post.channel_id == channel_id && post.root_id == root_id)
            .cloned()
            .collect();
        found.sort_by_key(|post| post.at);
        found
    }

    /// The channel's threads with their posts, latest activity first.
    pub fn threads(&self, channel_id: &str) -> Vec<Vec<Post>> {
        let roots: Vec<String> = self
            .posts()
            .iter()
            .filter(|post| post.channel_id == channel_id && post.is_root())
            .map(|post| post.id.clone())
            .collect();
        let mut threads: Vec<Vec<Post>> = roots
            .iter()
            .map(|root_id| self.thread(channel_id, root_id))
            .collect();
        threads.sort_by_key(|thread| std::cmp::Reverse(thread.last().map(|post| post.at)));
        threads
    }

    /// What Switchboard's posts in a thread show.
    pub fn shown(&self, root_id: &str) -> Vec<String> {
        self.own_posts(|post| post.root_id == root_id)
            .iter()
            .map(Post::shown)
            .collect()
    }

    /// Switchboard's posts that are still there.
    pub fn own_posts(&self, wanted: impl Fn(&Post) -> bool) -> Vec<Post> {
        self.posts()
            .iter()
            .filter(|post| post.person.is_none() && !post.deleted && wanted(post))
            .cloned()
            .collect()
    }

    /// Switchboard's threads that start like this.
    pub fn own_threads(&self, start: &str) -> Vec<Post> {
        self.own_posts(|post| post.is_root() && post.text.starts_with(start))
    }
}

fn set_content(post: &mut Post, content: &Outbound) {
    match content {
        Outbound::Text {
            text,
            mentions,
            pictures,
        } => {
            post.pictures.clone_from(pictures);
            post.text.clone_from(text);
            post.mentions.clone_from(mentions);
            post.card = None;
        }
        Outbound::Card(card) => {
            post.text.clear();
            post.card = Some(card.clone());
        }
    }
}
