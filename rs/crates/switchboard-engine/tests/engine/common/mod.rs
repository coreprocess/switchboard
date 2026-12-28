//! An engine with a scripted model, a database of its own and, where a test needs one, a Docker sandbox.

mod model;

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use serde_json::{Value, json};
use switchboard_artifacts::testing::Shelf;
use switchboard_core::{
    agent::{Agent, AgentStatus, BlockKind, Source},
    azure::{TokenError, TokenSource},
    content::text_of,
    environment::EnvironmentSpec,
    event::{Event, EventBody},
    id::random_token,
    message::{NewMessage, Sender},
    model::ModelRequest,
    profession::{Profession, ProfessionSpec},
    sandbox::SandboxProvider,
    service::{AgentService, EventQuery, Integration, NewLead},
    setup::Deviations,
    space::Person,
    usage::Usage,
};
use switchboard_db::{Db, calls::CallStatus, testing::TestDb, wake::Wake};
use switchboard_engine::{Engine, EngineConfig};
use switchboard_sandbox::docker::{DockerConfig, DockerSandboxes};
use tokio_util::sync::CancellationToken;

pub use model::{
    Answer, ScriptedModels, breaks_after, calls, hangs, is, latest, latest_raw, obedient, says,
};

/// Marks the containers of these tests; each stage adds a word of its own.
const OWNER: &str = "switchboard-engine-test";

pub struct Stage {
    pub test: TestDb,
    pub db: Db,
    pub engine: Engine,
    pub models: Arc<ScriptedModels>,
    pub shutdown: CancellationToken,
    pub space_id: String,
    /// Where the stage's agents work: every tool, any host.
    pub environment_id: String,
    sandboxes: Arc<dyn SandboxProvider>,
    owner: String,
}

/// How a tool call ended: its text, and whether it is an error.
pub type Outcome = (String, bool);

pub fn person(id: &str) -> Person {
    Person {
        id: id.to_owned(),
        name: id.to_uppercase(),
    }
}

pub fn from_person(text: &str) -> NewMessage {
    let from = Sender::Person {
        person: person("ada"),
    };
    NewMessage::text(from, text)
}

impl Stage {
    pub async fn new(script: impl Fn(&ModelRequest) -> Answer + Send + Sync + 'static) -> Self {
        Self::with_config(EngineConfig::default(), script).await
    }

    /// With a service that keeps artifacts.
    pub async fn with_shelf(
        script: impl Fn(&ModelRequest) -> Answer + Send + Sync + 'static,
    ) -> (Self, Arc<Shelf>) {
        let mut stage = Self::new(script).await;
        let shelf = Arc::new(Shelf::default());
        stage.engine = stage.engine.clone().with_artifacts(Some(shelf.clone()));
        (stage, shelf)
    }

    pub async fn with_config(
        config: EngineConfig,
        script: impl Fn(&ModelRequest) -> Answer + Send + Sync + 'static,
    ) -> Self {
        Self::with_sandboxes(config, script, |docker| Arc::new(docker)).await
    }

    /// With something between the engine and Docker.
    pub async fn with_sandboxes(
        config: EngineConfig,
        script: impl Fn(&ModelRequest) -> Answer + Send + Sync + 'static,
        wrap: impl FnOnce(DockerSandboxes) -> Arc<dyn SandboxProvider>,
    ) -> Self {
        let test = TestDb::new().await;
        let models = Arc::new(ScriptedModels::new(script));
        let space_id = test.space().await;
        let environment = environment("plain", json!({}));
        let environment = test.db.create_environment(&space_id, &environment).await;
        let owner = format!("{OWNER}-{}", random_token(8).to_lowercase());
        let sandboxes = wrap(DockerSandboxes::new(DockerConfig {
            owner: owner.clone(),
            ..DockerConfig::default()
        }));
        let engine = engine_on(&test.db, &sandboxes, &models, Arc::new(NoAzure), config);
        Self {
            db: test.db.clone(),
            test,
            engine,
            models,
            shutdown: CancellationToken::new(),
            space_id,
            environment_id: environment.expect("an environment").id,
            sandboxes,
            owner,
        }
    }

    /// Starts a pod that runs the agents.
    pub fn start(&self) -> tokio::task::JoinHandle<()> {
        self.start_with(Vec::new())
    }

    pub fn start_with(
        &self,
        integrations: Vec<Arc<dyn Integration>>,
    ) -> tokio::task::JoinHandle<()> {
        let engine = self.engine.clone();
        tokio::spawn(engine.run(integrations, self.shutdown.clone()))
    }

    /// Another pod on the same database.
    pub async fn other_engine(&self) -> Engine {
        self.other_engine_with(&self.models).await
    }

    /// The same with models of its own, which tell what this pod asked.
    pub async fn other_engine_with(&self, models: &Arc<ScriptedModels>) -> Engine {
        let db = Db::connect(&self.test.url, TestDb::cipher()).await;
        let db = db.expect("a second connection");
        let config = EngineConfig::default();
        engine_on(&db, &self.sandboxes, models, Arc::new(NoAzure), config)
    }

    /// Gives the stage's pod an identity in Azure and, at this address, a stand-in for GitHub and Key Vault. For a
    /// pod that has not started yet.
    pub fn use_github(&mut self, address: &str, config: EngineConfig) {
        let identity = Arc::new(Identity);
        let engine = engine_on(&self.db, &self.sandboxes, &self.models, identity, config);
        self.engine = engine.with_github_at(address);
    }

    /// A pod that may sign in to these servers with its own identity.
    pub fn engine_with_identity(&self, servers: &[(String, &str)]) -> Engine {
        let servers = servers
            .iter()
            .map(|(url, app)| (url.clone(), (*app).to_owned()));
        let config = EngineConfig {
            mcp_identity_servers: servers.collect(),
            ..EngineConfig::default()
        };
        engine_on(
            &self.db,
            &self.sandboxes,
            &self.models,
            Arc::new(Identity),
            config,
        )
    }

    pub async fn environment(&self, name: &str, extra: Value) -> String {
        let environment = environment(name, extra);
        let created = self.db.create_environment(&self.space_id, &environment);
        created.await.expect("an environment").id
    }

    /// Changes fields of an environment.
    pub async fn change_environment(&self, id: &str, changes: Value) {
        let now = self.db.environment(id).await.expect("read").expect("there");
        let mut spec = serde_json::to_value(&now.spec).expect("json");
        merge(&mut spec, changes);
        let spec = serde_json::from_value(spec).expect("an environment");
        let changed = self.db.update_environment(id, now.updated_at, &spec).await;
        changed.expect("changed");
    }

    /// A profession in the stage's environment with the model `big`, unless `extra` says otherwise.
    pub async fn profession(&self, name: &str, extra: Value) -> Profession {
        let mut spec = json!({
            "name": name, "environment_id": self.environment_id, "model": {"id": "big"},
        });
        merge(&mut spec, extra);
        let spec: ProfessionSpec = serde_json::from_value(spec).expect("a profession");
        let by = person("ada");
        let created = self.db.create_profession(&self.space_id, &spec, &by);
        created.await.expect("a profession")
    }

    /// Changes fields of a profession.
    pub async fn change_profession(&self, id: &str, changes: Value) {
        let now = self.db.profession(id).await.expect("read").expect("there");
        let mut spec = serde_json::to_value(&now.spec).expect("json");
        merge(&mut spec, changes);
        let spec = serde_json::from_value(spec).expect("a profession");
        let by = person("ada");
        let changed = self.db.update_profession(id, now.version, &spec, &by);
        changed.await.expect("changed");
    }

    /// The lead of a new crew, from a profession.
    pub async fn begin(&self, profession: &Profession, text: &str) -> Agent {
        self.begin_with(profession, from_person(text)).await
    }

    pub async fn begin_with(&self, profession: &Profession, message: NewMessage) -> Agent {
        let new = NewLead {
            space_id: self.space_id.clone(),
            name: None,
            source: Source::Profession {
                profession_id: profession.id.clone(),
            },
            deviations: Deviations::default(),
            budget: None,
            started_by: Some(person("ada")),
            message,
        };
        self.engine.start(new).await.expect("an agent")
    }

    /// The same from a new profession called `lead`.
    pub async fn lead(&self, text: &str) -> Agent {
        let profession = self.profession("lead", json!({})).await;
        self.begin(&profession, text).await
    }

    pub async fn say(&self, agent: &Agent, text: &str) {
        let sent = self.engine.send(&agent.id, from_person(text)).await;
        sent.expect("sent");
    }

    pub async fn agent(&self, id: &str) -> Agent {
        self.db.agent(id).await.expect("read").expect("the agent")
    }

    /// The agent with this name in the crew, once there is one.
    pub async fn named(&self, lead: &Agent, name: &str) -> Agent {
        for _ in 0..600 {
            let crew = std::slice::from_ref(&lead.crew_id);
            let agents = self.db.agents_of_crews(crew).await.expect("read");
            if let Some(agent) = agents.into_iter().find(|agent| agent.name == name) {
                return agent;
            }
            pause().await;
        }
        panic!("there is no {name}");
    }

    /// Waits until the agent does not work any more.
    pub async fn rests(&self, agent: &Agent) -> Agent {
        for _ in 0..600 {
            let now = self.agent(&agent.id).await;
            if now.status != AgentStatus::Working {
                return now;
            }
            pause().await;
        }
        panic!("the agent does not rest: {:#?}", self.log(agent).await);
    }

    /// Waits until nobody of the crew works any more and no answer is on its way.
    pub async fn crew_rests(&self, lead: &Agent) {
        for _ in 0..600 {
            let crew = std::slice::from_ref(&lead.crew_id);
            let agents = self.db.agents_of_crews(crew).await.expect("read");
            if agents
                .iter()
                .all(|agent| agent.status != AgentStatus::Working)
            {
                return;
            }
            pause().await;
        }
        panic!("the crew does not rest");
    }

    /// What the agent's crew used.
    pub async fn usage(&self, agent: &Agent) -> Usage {
        let crew = self.db.crew(&agent.crew_id).await.expect("read");
        crew.expect("the crew").usage
    }

    pub async fn is_blocked(&self, agent: &Agent) -> BlockKind {
        let now = self.rests(agent).await;
        now.blocked.expect("a block").kind
    }

    pub async fn events(&self, agent: &Agent) -> Vec<Event> {
        let events = self.db.events(&agent.id, &EventQuery::default()).await;
        events.expect("events")
    }

    pub async fn log(&self, agent: &Agent) -> Vec<EventBody> {
        let events = self.events(agent).await;
        events.into_iter().map(|event| event.body).collect()
    }

    pub async fn types(&self, agent: &Agent) -> Vec<&'static str> {
        let log = self.log(agent).await;
        log.iter().map(EventBody::type_name).collect()
    }

    /// What the agent was told about changes of its setup, one list for each time.
    pub async fn changes(&self, agent: &Agent) -> Vec<Vec<String>> {
        let log = self.log(agent).await;
        log.into_iter()
            .filter_map(|body| match body {
                EventBody::SetupChanged { changes } => Some(changes),
                _ => None,
            })
            .collect()
    }

    /// What the agent said.
    pub async fn texts(&self, agent: &Agent) -> Vec<String> {
        let log = self.log(agent).await;
        log.into_iter()
            .filter_map(|body| match body {
                EventBody::AgentText { text } => Some(text),
                _ => None,
            })
            .collect()
    }

    /// Waits until the agent said something with these words.
    pub async fn hears(&self, agent: &Agent, words: &str) -> String {
        for _ in 0..600 {
            let texts = self.texts(agent).await;
            if let Some(text) = texts.into_iter().find(|text| text.contains(words)) {
                return text;
            }
            pause().await;
        }
        panic!("it did not say \"{words}\": {:#?}", self.log(agent).await);
    }

    /// Waits for the first event of this type.
    pub async fn wait_for(&self, agent: &Agent, kind: &str) -> Event {
        for _ in 0..600 {
            let events = self.events(agent).await;
            if let Some(event) = events
                .into_iter()
                .find(|event| event.body.type_name() == kind)
            {
                return event;
            }
            pause().await;
        }
        panic!("there was no {kind}: {:#?}", self.log(agent).await);
    }

    /// Waits until a call of the agent is being carried out.
    pub async fn call_runs(&self, agent: &Agent) {
        for _ in 0..600 {
            let open = self.db.open_calls(&agent.id).await.expect("read");
            if open.iter().any(|call| call.status == CallStatus::Running) {
                return;
            }
            pause().await;
        }
        panic!("no call runs: {:#?}", self.log(agent).await);
    }

    /// Waits until the model got this many requests.
    pub async fn asked(&self, count: usize) {
        while self.models.requests().len() < count {
            pause().await;
        }
    }

    /// Has an obedient agent call these tools in one answer and waits for what came of them.
    pub async fn run(&self, agent: &Agent, tools: &[(&str, Value)]) -> Vec<Outcome> {
        self.rests(agent).await;
        let before = self.events(agent).await.last().map_or(0, |event| event.seq);
        let lines: Vec<String> = tools
            .iter()
            .map(|(tool, input)| format!("> {tool} {input}"))
            .collect();
        self.say(agent, &lines.join("\n")).await;
        for _ in 0..1_200 {
            let events = self.events(agent).await;
            let new: Vec<&Event> = events.iter().filter(|event| event.seq > before).collect();
            let outcomes: Vec<Outcome> = new
                .iter()
                .filter(|event| matches!(event.body, EventBody::CallStarted { .. }))
                .filter_map(|started| new.iter().find_map(|event| outcome_of(started, event)))
                .collect();
            if outcomes.len() == tools.len() {
                self.rests(agent).await;
                return outcomes;
            }
            pause().await;
        }
        panic!("the tools did not end: {:#?}", self.log(agent).await);
    }

    /// One call, whose text is returned.
    pub async fn call(&self, agent: &Agent, tool: &str, input: Value) -> String {
        self.run(agent, &[(tool, input)]).await.remove(0).0
    }

    /// The containers of this stage.
    pub async fn containers(&self) -> Vec<String> {
        let listed = tokio::process::Command::new("docker")
            .args(["ps", "-aq", "--no-trunc", "--filter", &self.label()])
            .output()
            .await
            .expect("docker runs");
        let text = String::from_utf8(listed.stdout).expect("text");
        text.lines().map(str::to_owned).collect()
    }

    fn label(&self) -> String {
        format!("label=switchboard.owner={}", self.owner)
    }
}

/// Removes the stage's containers, and only those.
impl Drop for Stage {
    fn drop(&mut self) {
        self.shutdown.cancel();
        let docker = |arguments: &[&str]| {
            let output = std::process::Command::new("docker")
                .args(arguments)
                .output();
            output.map_or_else(
                |_| String::new(),
                |output| String::from_utf8_lossy(&output.stdout).into_owned(),
            )
        };
        let listed = docker(&["ps", "-aq", "--filter", &self.label()]);
        let ids: Vec<&str> = listed.lines().collect();
        if !ids.is_empty() {
            docker(&[&["rm", "-f"], ids.as_slice()].concat());
        }
    }
}

fn outcome_of(started: &Event, event: &Event) -> Option<Outcome> {
    match &event.body {
        EventBody::CallFinished {
            call_id,
            content,
            is_error,
        } if *call_id == started.id => Some((text_of(content), *is_error)),
        _ => None,
    }
}

pub async fn pause() {
    tokio::time::sleep(Duration::from_millis(50)).await;
}

fn merge(value: &mut Value, changes: Value) {
    for (key, change) in changes.as_object().expect("an object") {
        value[key] = change.clone();
    }
}

fn environment(name: &str, extra: Value) -> EnvironmentSpec {
    let mut spec = json!({"name": name, "networking": {"type": "unrestricted"}});
    merge(&mut spec, extra);
    serde_json::from_value(spec).expect("an environment")
}

fn engine_on(
    db: &Db,
    sandboxes: &Arc<dyn SandboxProvider>,
    models: &Arc<ScriptedModels>,
    azure: Arc<dyn TokenSource>,
    config: EngineConfig,
) -> Engine {
    let wake = Wake::start(db);
    let models = Arc::clone(models);
    Engine::new(
        db.clone(),
        wake,
        models,
        Arc::clone(sandboxes),
        azure,
        config,
    )
}

/// Its tokens name the scope they are for.
struct Identity;

#[async_trait]
impl TokenSource for Identity {
    async fn token(&self, scope: &str) -> Result<String, TokenError> {
        Ok(format!("token for {scope}"))
    }
}

struct NoAzure;

#[async_trait]
impl TokenSource for NoAzure {
    async fn token(&self, _scope: &str) -> Result<String, TokenError> {
        Err(TokenError("there is no Azure in tests".into()))
    }
}
