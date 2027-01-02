//! Pods over one database with the chat platform in memory. Agents do what a test says.

use std::{collections::HashMap, sync::Arc, time::Duration};

use async_trait::async_trait;
use serde_json::{Value, json};
use switchboard_artifacts::testing::Shelf;
use switchboard_core::{
    Error, Result,
    agent::{Agent, Block, BlockKind, SandboxChoice, Source},
    event::EventBody,
    id::{Kind, new_id},
    message::{CardAction, FileRef, NewMessage, Sender},
    service::{EventQuery, IntegrationCall, NewLead, SandboxFiles, ToolOutput},
    setup::Deviations,
};
use switchboard_db::{Db, agents::NewSubagent, run::TurnEnd, testing::TestDb};

use super::{
    CHANNEL, FAST, MovedClock, address, agents::Agents, config, init_log, jane, team, world::World,
};
use crate::{
    attachments::IncomingAttachment,
    store::{Store, channels::ChannelEntry, threads::ThreadKey},
    switchboard::{Parts, Switchboard},
    tests::support::world::Post,
    threads::{Delivered, PersonMessage},
};

const ENGINE: &str = "engine";

pub struct Pod {
    pub sb: Arc<Switchboard>,
    pub agents: Arc<Agents>,
}

pub struct Bench {
    pub world: Arc<World>,
    pub clock: MovedClock,
    pub pods: Vec<Pod>,
    pub db: Db,
    pub sandbox: Sandbox,
    pub shelf: Arc<Shelf>,
    profession_id: String,
    space_id: String,
    _test: TestDb,
}

/// The files an agent finds.
#[derive(Default)]
pub struct Sandbox(pub HashMap<String, Vec<u8>>);

#[async_trait]
impl SandboxFiles for Sandbox {
    async fn read(&self, path: &str, limit: usize) -> Result<Vec<u8>> {
        let found = self.0.get(path);
        let found = found.ok_or_else(|| Error::not_found("the file"))?;
        if found.len() > limit {
            return Err(Error::invalid("the file is too large"));
        }
        Ok(found.clone())
    }
}

/// What an agent got.
#[derive(Debug, Clone)]
pub struct Received {
    pub header: String,
    pub from: Sender,
    pub text: String,
    pub files: Vec<FileRef>,
    pub card: Option<CardAction>,
}

/// Workspace, environment and profession, enough for agents to exist.
pub async fn profession(db: &Db, space_id: &str) -> String {
    let spec = json!({"name": "ops", "networking": {"type": "limited"}});
    let spec = serde_json::from_value(spec).expect("an environment");
    let environment = db.create_environment(space_id, &spec).await;
    let environment_id = environment.expect("an environment").id;
    let spec = serde_json::from_value(json!({
        "name": "Watcher", "environment_id": environment_id, "model": {"id": "sol", "effort": "high"},
        "system": "Watch.",
    }));
    let spec = spec.expect("a profession");
    let created = db.create_profession(space_id, &spec, &jane()).await;
    created.expect("a profession").id
}

pub async fn lead(db: &Db, space_id: &str, profession_id: &str, name: &str) -> Agent {
    let new = NewLead {
        space_id: space_id.to_owned(),
        name: Some(name.to_owned()),
        source: Source::Profession {
            profession_id: profession_id.to_owned(),
        },
        deviations: Deviations::default(),
        budget: None,
        started_by: Some(jane()),
        message: NewMessage::text(Sender::Person { person: jane() }, "Look after it"),
    };
    let lead = db.start_lead(&new).await.expect("an agent");
    let claimed = db
        .claim_crew(&lead.crew_id, ENGINE, Duration::from_secs(600))
        .await;
    assert!(claimed.expect("asked"));
    rest(db, &lead.id).await;
    lead
}

/// The agent reads what came and ends its turn.
pub async fn rest(db: &Db, agent_id: &str) {
    end_turn(db, agent_id, &TurnEnd::Done).await;
}

async fn end_turn(db: &Db, agent_id: &str, end: &TurnEnd) {
    let mut step = db.step(agent_id, ENGINE).await.expect("a step");
    step.take_messages().await.expect("messages");
    step.commit().await.expect("committed");
    db.end_turn(agent_id, ENGINE, end).await.expect("ended");
}

/// What the agent got from Teams, oldest first.
pub async fn received(db: &Db, agent_id: &str) -> Vec<Received> {
    let query = EventQuery {
        limit: 500,
        ..EventQuery::default()
    };
    let events = db.events(agent_id, &query).await.expect("events");
    events
        .into_iter()
        .filter_map(|event| match event.body {
            EventBody::MessageReceived {
                from: from @ Sender::Integration { .. },
                text,
                files,
                card,
                ..
            } => Some(Received {
                header: from.header(""),
                from,
                text,
                files,
                card,
            }),
            _ => None,
        })
        .collect()
}

impl Bench {
    /// Pods that know the team's channels, without background work.
    pub async fn new(pods: usize) -> Self {
        init_log();
        let test = TestDb::new().await;
        let clock = MovedClock::default();
        let world_clock = clock.clone();
        let world = Arc::new(World::new(move || world_clock.now()));
        let shelf = Arc::new(Shelf::default());
        let mut running = Vec::new();
        for _ in 0..pods {
            let db = Db::connect(&test.url, TestDb::cipher())
                .await
                .expect("a connection");
            let agents = Arc::new(Agents::new(db.clone()));
            let mut parts = Parts::new(
                Arc::new(config(&[])),
                Store::new(db.pool().clone()),
                Arc::clone(&agents) as _,
                Arc::clone(&world) as _,
            );
            parts.clock = clock.as_clock();
            parts.timing = FAST;
            parts.artifacts = Some(Arc::clone(&shelf) as _);
            let sb = Switchboard::new(parts);
            running.push(Pod { sb, agents });
        }
        running[0].sb.heard_from(&team()).await.expect("heard");
        let space_id = test.space().await;
        Self {
            profession_id: profession(&test.db, &space_id).await,
            db: test.db.clone(),
            world,
            clock,
            pods: running,
            sandbox: Sandbox::default(),
            shelf,
            space_id,
            _test: test,
        }
    }

    /// The same with their background work.
    pub async fn running(pods: usize) -> Self {
        let bench = Self::new(pods).await;
        for pod in &bench.pods {
            pod.sb.start();
        }
        bench
    }

    pub async fn stop(&self) {
        for pod in &self.pods {
            pod.sb.stop().await;
        }
    }

    pub fn sb(&self) -> &Arc<Switchboard> {
        &self.pods[0].sb
    }

    pub fn store(&self) -> &Store {
        &self.sb().store
    }

    pub async fn lead(&self, name: &str) -> Agent {
        lead(&self.db, &self.space_id, &self.profession_id, name).await
    }

    /// An agent of the same crew.
    pub async fn helper(&self, caller: &Agent, name: &str) -> Agent {
        let new = NewSubagent {
            name: Some(name.to_owned()),
            source: Source::Caller,
            deviations: Deviations::default(),
            sandbox: SandboxChoice::Shared,
            message: NewMessage::text(
                Sender::Agent {
                    agent_id: caller.id.clone(),
                    name: caller.name.clone(),
                },
                "Help",
            ),
        };
        let started = self.db.start_subagent(&caller.id, ENGINE, &new).await;
        let (id, _) = started.expect("a subagent");
        self.rest(&id).await;
        self.rest(&caller.id).await;
        self.agent(&id).await
    }

    pub async fn agent(&self, id: &str) -> Agent {
        self.db.agent(id).await.expect("read").expect("an agent")
    }

    pub async fn rest(&self, agent_id: &str) {
        rest(&self.db, agent_id).await;
    }

    pub async fn block(&self, agent_id: &str, kind: BlockKind, reason: &str) {
        let block = Block {
            kind,
            reason: reason.to_owned(),
        };
        let end = TurnEnd::Blocked { block, seen_seq: 0 };
        end_turn(&self.db, agent_id, &end).await;
    }

    pub async fn received(&self, agent_id: &str) -> Vec<Received> {
        received(&self.db, agent_id).await
    }

    pub async fn channel(&self) -> ChannelEntry {
        self.channel_named(CHANNEL).await
    }

    pub async fn channel_named(&self, teams_id: &str) -> ChannelEntry {
        let found = self.store().channel_at(&address(teams_id)).await;
        found.expect("read").expect("a channel")
    }

    /// A lead that has the ops channel, and has read so.
    pub async fn assigned_lead(&self) -> Agent {
        let lead = self.lead("Otto").await;
        self.assign(Some(&lead)).await;
        self.told(&lead, 1).await;
        self.rest(&lead.id).await;
        lead
    }

    pub async fn assign(&self, agent: Option<&Agent>) {
        let channel = self.channel().await;
        let agent_id = agent.map(|agent| agent.id.as_str());
        self.sb()
            .assign_channel(&channel.id, agent_id, &jane())
            .await
            .expect("assigned");
    }

    /// Waits until the agent has got so many messages from Teams.
    pub async fn told(&self, agent: &Agent, count: usize) -> Received {
        super::eventually(&format!("{count} messages"), async || {
            self.received(&agent.id).await.len() >= count
        })
        .await;
        self.received(&agent.id).await.swap_remove(count - 1)
    }

    /// A person's post in the ops channel; `root_id` for a reply. Returns the thread.
    pub async fn write(&self, root_id: Option<&str>, text: &str) -> ThreadKey {
        self.write_with(root_id, text, Vec::new()).await.0
    }

    pub async fn write_with(
        &self,
        root_id: Option<&str>,
        text: &str,
        attachments: Vec<IncomingAttachment>,
    ) -> (ThreadKey, Delivered) {
        let message = self.message(root_id, text, attachments).await;
        let thread = message.thread.clone();
        let delivered = self.sb().deliver(message).await;
        (thread, delivered.expect("delivered"))
    }

    /// A person's post as it is given to `Switchboard::deliver`.
    pub async fn message(
        &self,
        root_id: Option<&str>,
        text: &str,
        attachments: Vec<IncomingAttachment>,
    ) -> PersonMessage {
        let channel = self.channel().await;
        let id = self.show(CHANNEL, root_id, text);
        PersonMessage {
            thread: ThreadKey::new(&channel.id, root_id.unwrap_or(&id)),
            channel,
            from: jane(),
            at: self.clock.now(),
            text: text.to_owned(),
            attachments,
            activity: format!("message {id}"),
            message_id: id,
        }
    }

    /// A person's post Switchboard does not hear of; returns its ID.
    pub fn show(&self, teams_id: &str, root_id: Option<&str>, text: &str) -> String {
        let id = self.world.new_id();
        self.world.person_posted(Post {
            channel_id: teams_id.to_owned(),
            root_id: root_id.unwrap_or(&id).to_owned(),
            id: id.clone(),
            person: Some((jane().name, jane().id)),
            subject: None,
            text: text.to_owned(),
            mentions: Vec::new(),
            card: None,
            pictures: Vec::new(),
            images: Vec::new(),
            files: Vec::new(),
            at: self.clock.now(),
            deleted: false,
        });
        id
    }

    pub async fn call_on(&self, pod: usize, agent: &Agent, tool: &str, input: Value) -> ToolOutput {
        // like the engine, which reads the agent anew for every call
        let agent = self.agent(&agent.id).await;
        self.pods[pod]
            .sb
            .call_tool(IntegrationCall {
                agent: &agent,
                tool,
                input: &input,
                sandbox: &self.sandbox,
            })
            .await
            .expect("no internal error")
    }

    /// A call that works; returns what it says.
    #[track_caller]
    pub fn call(&self, agent: &Agent, tool: &str, input: Value) -> impl Future<Output = String> {
        let caller = std::panic::Location::caller();
        async move {
            let output = self.call_on(0, agent, tool, input).await;
            let text = text_of(&output);
            assert!(!output.is_error, "{caller}: {tool}: {text}");
            text
        }
    }

    /// A call that is refused; returns why.
    #[track_caller]
    pub fn refused(&self, agent: &Agent, tool: &str, input: Value) -> impl Future<Output = String> {
        let caller = std::panic::Location::caller();
        async move {
            let output = self.call_on(0, agent, tool, input).await;
            let text = text_of(&output);
            assert!(output.is_error, "{caller}: {tool}: {text}");
            text
        }
    }

    pub async fn registered(&self, thread: &ThreadKey) -> Option<String> {
        let row = self.store().thread(thread).await.expect("read");
        row.and_then(|row| row.agent_id)
    }

    pub async fn is_waiting(&self, thread: &ThreadKey) -> bool {
        let row = self.store().thread(thread).await.expect("read");
        row.is_some_and(|row| row.waiting_since.is_some())
    }

    /// Runs SQL for what tests cannot wait for.
    pub async fn sql(&self, query: &'static str) {
        sqlx::raw_sql(query)
            .execute(self.db.pool())
            .await
            .expect("valid SQL");
    }
}

pub fn text_of(output: &ToolOutput) -> String {
    output
        .content
        .iter()
        .filter_map(|block| block.as_text())
        .collect::<Vec<_>>()
        .join("\n")
}

/// An agent ID nobody has.
pub fn unknown_agent() -> String {
    new_id(Kind::Agent)
}
