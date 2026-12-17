//! Pods that share one database, one in-memory platform and one set of in-memory sessions.

use std::{sync::Arc, time::Duration};

use serde_json::{Map, Value};
use time::OffsetDateTime;

use super::{
    AGENT, CHANNEL, CONVERSATION_DEPLOYMENT, FAST, JOB_DEPLOYMENT, MovedClock, TEAM, TENANT,
    channel, config,
    database::TestDatabase,
    eventually, init_log, jane,
    sessions::FakeSessions,
    world::{Outage, Post, World},
};
use crate::{
    attachments::IncomingAttachment,
    cards::{CardClick, ClickAnswer},
    conversations::PersonMessage,
    platform::{ChannelPlatform, PlatformError},
    store::{Store, bindings::Binding, conversations::Conversation, jobs::Job},
    switchboard::{Parts, Switchboard, Timing},
    text::Person,
};

pub struct Options<'a> {
    pub pods: usize,
    /// Whether the background work runs; without it, tests do single steps.
    pub running: bool,
    pub env: &'a [(&'a str, &'a str)],
    pub timing: Timing,
}

impl Default for Options<'_> {
    fn default() -> Self {
        Self {
            pods: 1,
            running: true,
            env: &[],
            timing: FAST,
        }
    }
}

pub struct Bench {
    pub world: Arc<World>,
    pub sessions: Arc<FakeSessions>,
    pub pods: Vec<Arc<Switchboard>>,
    pub clock: MovedClock,
    _database: TestDatabase,
}

/// One bound channel (`ops`), a deployment for conversations and one for jobs.
pub async fn bench(options: Options<'_>) -> Bench {
    init_log();
    let database = TestDatabase::new().await;
    let clock = MovedClock::default();
    let world_clock = clock.clone();
    let world = Arc::new(World::new(move || world_clock.now()));
    let sessions = FakeSessions::new();
    add_deployments(&sessions);
    let config = Arc::new(config(options.env));
    let pods: Vec<Arc<Switchboard>> = (0..options.pods)
        .map(|index| {
            let platform: Arc<dyn ChannelPlatform> = Arc::clone(&world) as _;
            let mut parts = Parts::new(
                Arc::clone(&config),
                Store::new(database.pool.clone()),
                Arc::clone(&sessions) as _,
                platform,
            );
            parts.clock = clock.as_clock();
            parts.timing = options.timing;
            parts.pod_id = format!("pod-{index}");
            Switchboard::new(parts)
        })
        .collect();
    let bench = Bench {
        world,
        sessions,
        pods,
        clock,
        _database: database,
    };
    bench
        .sb()
        .store
        .save_binding(&bench.binding())
        .await
        .expect("stored");
    if options.running {
        bench.pods.iter().for_each(|pod| pod.start());
    }
    bench
}

pub fn add_deployments(sessions: &FakeSessions) {
    sessions.add_agent(AGENT, "Ops Agent", &[]);
    sessions.add_deployment(
        CONVERSATION_DEPLOYMENT,
        "ops-conversation",
        AGENT,
        "This is a conversation in ops.",
    );
    sessions.add_deployment(
        JOB_DEPLOYMENT,
        "ops-hourly-check",
        AGENT,
        "Run the hourly check.",
    );
}

/// A person's post on its way to a pod.
pub struct Said<'a> {
    pub root_id: Option<&'a str>,
    pub text: &'a str,
    pub attachments: Vec<IncomingAttachment>,
    pub from: Person,
}

impl<'a> Said<'a> {
    pub fn new(text: &'a str) -> Self {
        Self {
            root_id: None,
            text,
            attachments: Vec::new(),
            from: jane(),
        }
    }

    pub fn reply(root_id: &'a str, text: &'a str) -> Self {
        Self {
            root_id: Some(root_id),
            ..Self::new(text)
        }
    }
}

impl Bench {
    pub fn sb(&self) -> &Arc<Switchboard> {
        &self.pods[0]
    }

    pub fn binding(&self) -> Binding {
        let now = self.clock.now();
        Binding {
            team_id: TEAM.to_owned(),
            channel_id: CHANNEL.to_owned(),
            tenant_id: TENANT.to_owned(),
            deployment_id: CONVERSATION_DEPLOYMENT.to_owned(),
            team_name: Some("Dev Agents".to_owned()),
            channel_name: "ops".to_owned(),
            channel_note: None,
            created_by: "test".to_owned(),
            created_at: now,
            updated_by: "test".to_owned(),
            updated_at: now,
        }
    }

    /// Gives the channel a job and returns it as stored.
    pub async fn add_job(&self, cron: &str, enabled: bool) -> Job {
        let job = Job {
            job_id: "job_test".to_owned(),
            team_id: TEAM.to_owned(),
            channel_id: CHANNEL.to_owned(),
            deployment_id: JOB_DEPLOYMENT.to_owned(),
            cron: cron.to_owned(),
            timezone: "Europe/Berlin".to_owned(),
            enabled,
            active_run: None,
            updated_by: "test".to_owned(),
            updated_at: self.clock.now(),
        };
        self.sb().store.save_job(&job).await.expect("stored");
        self.job().await
    }

    pub async fn job(&self) -> Job {
        let job = self.sb().store.channel_job(CHANNEL).await.expect("read");
        job.expect("the channel has a job")
    }

    /// A person's post in the channel as the platform keeps it.
    pub fn person_post(&self, root_id: Option<&str>, text: &str, from: &Person) -> Post {
        let id = self.world.new_id();
        Post {
            channel_id: CHANNEL.to_owned(),
            root_id: root_id.unwrap_or(&id).to_owned(),
            id,
            person: Some((
                from.name.clone().unwrap_or_default(),
                from.aad_object_id.clone(),
            )),
            subject: None,
            text: text.to_owned(),
            mentions: Vec::new(),
            card: None,
            images: Vec::new(),
            at: self.clock.now(),
            deleted: false,
        }
    }

    /// Delivers a post that the platform has already.
    pub async fn deliver(&self, pod: usize, post: &Post, attachments: Vec<IncomingAttachment>) {
        let (name, aad_object_id) = post.person.clone().expect("a person's post");
        self.pods[pod]
            .deliver_from_person(PersonMessage {
                binding: self.binding(),
                root_id: post.root_id.clone(),
                message_id: post.id.clone(),
                from: Person {
                    name: Some(name),
                    aad_object_id,
                },
                at: post.at,
                text: post.text.clone(),
                attachments,
            })
            .await
            .expect("delivered");
    }

    /// A person posts in the channel, and the pod hears of it; returns the thread's root.
    pub async fn say_to(&self, pod: usize, said: Said<'_>) -> String {
        let post = self.person_post(said.root_id, said.text, &said.from);
        self.world.person_posted(post.clone());
        self.deliver(pod, &post, said.attachments).await;
        post.root_id
    }

    /// A person starts a thread in which nothing that begins like this can be posted.
    pub async fn say_during_outage(
        &self,
        text: &str,
        beginning: &'static str,
        error: PlatformError,
    ) -> String {
        let post = self.person_post(None, text, &jane());
        self.world.person_posted(post.clone());
        self.world.set_outage(Some(Outage {
            root_id: Some(post.id.clone()),
            beginning,
            error,
        }));
        self.deliver(0, &post, Vec::new()).await;
        eventually("a failed post", async || self.world.failed_posts() > 0).await;
        post.id
    }

    pub async fn say(&self, text: &str) -> String {
        self.say_to(0, Said::new(text)).await
    }

    pub async fn reply(&self, root_id: &str, text: &str) {
        self.say_to(0, Said::reply(root_id, text)).await;
    }

    pub async fn shows(&self, root_id: &str, text: &str) {
        eventually(&format!("\"{text}\" in the thread"), async || {
            self.world.shown(root_id).iter().any(|shown| shown == text)
        })
        .await;
    }

    /// Starts a thread and waits for the echo of the default agent.
    pub async fn answered(&self, text: &str) -> String {
        let root_id = self.say(text).await;
        self.shows(&root_id, &format!("Echo: {text}")).await;
        root_id
    }

    pub async fn conversation(&self, root_id: &str) -> Option<Conversation> {
        let store = &self.sb().store;
        store.conversation(CHANNEL, root_id).await.expect("read")
    }

    /// Waits until everything of the thread's session is relayed and nobody follows it any more.
    pub async fn rests(&self, root_id: &str) {
        let session_id = self.owner(root_id).await;
        eventually("the session rests", async || {
            let entry = self.sb().store.session_entry(&session_id).await;
            let entry = entry.expect("read").expect("known");
            let latest = self.sb().latest_event(&session_id).await.expect("read");
            entry.lease_owner.is_none() && entry.watermark >= latest
        })
        .await;
    }

    /// The session that owns the thread; empty while there is none.
    pub async fn owner(&self, root_id: &str) -> String {
        self.conversation(root_id)
            .await
            .and_then(|conversation| conversation.owning_session)
            .unwrap_or_default()
    }

    /// Switchboard's part of the first message of the latest session.
    pub fn latest_first_text(&self) -> String {
        let session_id = self.sessions.ids().pop().expect("a session");
        self.sessions.inspect(&session_id, |stored| {
            let first = stored.created_with.first_message.first();
            let text = first.and_then(|block| block.as_text());
            text.unwrap_or_default().to_owned()
        })
    }

    pub async fn created(&self, count: usize) {
        eventually(&format!("{count} sessions"), async || {
            self.sessions.count() >= count
        })
        .await;
        assert_eq!(self.sessions.count(), count, "sessions");
    }

    pub async fn click(
        &self,
        pod: usize,
        post: &Post,
        card_id: &str,
        verb: &str,
        data: Value,
    ) -> ClickAnswer {
        self.pods[pod]
            .click_card(click(post, card_id, verb, data))
            .await
            .expect("handled")
    }

    /// The post that shows a card with this in it.
    pub fn card_post(&self, part: &str) -> Post {
        let posts = self
            .world
            .own_posts(|post| post.card.is_some() && post.shown().contains(part));
        posts.last().expect("the card is posted").clone()
    }

    pub fn advance(&self, by: Duration) {
        self.clock.advance(by);
    }

    pub async fn stop(self) {
        for pod in &self.pods {
            pod.stop().await;
        }
    }
}

pub fn click(post: &Post, card_id: &str, verb: &str, data: Value) -> CardClick {
    let data: Map<String, Value> = serde_json::from_value(data).expect("an object");
    CardClick {
        card_id: card_id.to_owned(),
        verb: verb.to_owned(),
        data,
        by: jane(),
        channel: channel(),
        root_id: Some(post.root_id.clone()),
    }
}

/// What an answer to a click shows.
pub fn clicked(answer: &ClickAnswer) -> String {
    match answer {
        ClickAnswer::Card(card) => serde_json::to_string(card).expect("JSON"),
        ClickAnswer::Message(text) => text.clone(),
    }
}

pub fn at(text: &str) -> OffsetDateTime {
    crate::moment::parse_iso(text).expect("a time")
}
