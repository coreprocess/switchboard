//! An engine with a scripted model, a database of its own and (where a test needs one) a Docker sandbox.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use serde_json::{Value, json};
use switchboard_core::{
    agent::AgentSpec,
    azure::{TokenError, TokenSource},
    content::{Block, ContentBlock},
    deployment::DeploymentSpec,
    environment::EnvironmentSpec,
    event::{EventBody, IncomingEvent, SessionEvent, StopReason},
    model::{
        ModelError, ModelInfo, ModelRequest, ModelResponse, ModelStop, Models, Price, Processing,
        Provider, TextSink,
    },
    money::Usd,
    service::{EventQuery, NewSession, SessionService},
    session::{Session, SessionStatus, Usage},
};
use switchboard_db::{testing::TestDb, wake::Wake};
use switchboard_engine::{Engine, EngineConfig};
use switchboard_sandbox::docker::{DockerConfig, DockerSandboxes};
use tokio_util::sync::CancellationToken;

type Script = dyn Fn(&ModelRequest) -> Result<ModelResponse, ModelError> + Send + Sync;

/// A model that answers as the test says.
pub struct ScriptedModels {
    script: Box<Script>,
    pub requests: Mutex<Vec<ModelRequest>>,
}

#[async_trait]
impl Models for ScriptedModels {
    async fn list(&self) -> Result<Vec<ModelInfo>, ModelError> {
        let model = |id: &str, context_window: i64, price: Option<Price>| ModelInfo {
            id: id.to_owned(),
            provider: Provider::Anthropic,
            model: id.to_owned(),
            version: "1".to_owned(),
            resource: "test".to_owned(),
            processing: Processing::Eu,
            context_window,
            max_output_tokens: 1_000,
            price,
        };
        let price = Price {
            input: Usd::from_micros(1_000_000),
            cached_input: Usd::from_micros(1_000_000),
            cache_write: Usd::from_micros(1_000_000),
            output: Usd::from_micros(1_000_000),
        };
        Ok(vec![
            model("big", 1_000_000, Some(price)),
            model("free", 1_000_000, None),
            model("small", 1_000, Some(price)),
        ])
    }

    async fn respond(
        &self,
        request: ModelRequest,
        sink: &dyn TextSink,
        cancel: &CancellationToken,
    ) -> Result<ModelResponse, ModelError> {
        self.requests
            .lock()
            .expect("no panic")
            .push(request.clone());
        let response = (self.script)(&request)?;
        if response.thinking_summary.as_deref() == Some("forever") {
            cancel.cancelled().await;
            return Err(ModelError::Cancelled);
        }
        for block in &response.content {
            if let Block::Text { text } = block {
                sink.text(text);
            }
        }
        Ok(response)
    }
}

fn response(content: Vec<Block>, stop: ModelStop) -> ModelResponse {
    ModelResponse {
        content,
        thinking_summary: None,
        stop,
        usage: Usage {
            input_tokens: 100,
            output_tokens: 10,
            list_cost_usd: Usd::from_micros(110),
            ..Usage::default()
        },
    }
}

pub fn says(text: &str) -> Result<ModelResponse, ModelError> {
    let text = Block::Text {
        text: text.to_owned(),
    };
    Ok(response(vec![text], ModelStop::EndTurn))
}

pub fn calls(tools: &[(&str, Value)]) -> Result<ModelResponse, ModelError> {
    let content = tools
        .iter()
        .enumerate()
        .map(|(index, (name, input))| Block::ToolUse {
            id: format!("call_{index}"),
            name: (*name).to_owned(),
            input: input.clone(),
        })
        .collect();
    Ok(response(content, ModelStop::ToolUse))
}

/// A request that ends only when it is cancelled.
pub fn hangs() -> Result<ModelResponse, ModelError> {
    let mut endless = response(Vec::new(), ModelStop::EndTurn);
    endless.thinking_summary = Some("forever".to_owned());
    Ok(endless)
}

/// The text of the latest message, results of tools included.
pub fn latest(request: &ModelRequest) -> String {
    let message = request.messages.last().expect("a message");
    let parts: Vec<String> = message
        .content
        .iter()
        .map(|block| match block {
            Block::Text { text } => text.clone(),
            Block::ToolResult { content, .. } => switchboard_core::content::text_of(content),
            other => format!("{other:?}"),
        })
        .collect();
    parts.join("\n")
}

pub struct Stage {
    pub test_db: TestDb,
    pub engine: Engine,
    pub models: Arc<ScriptedModels>,
    pub shutdown: CancellationToken,
    environment_id: String,
}

impl Stage {
    pub async fn new(
        script: impl Fn(&ModelRequest) -> Result<ModelResponse, ModelError> + Send + Sync + 'static,
    ) -> Self {
        let test_db = TestDb::new().await;
        let models = Arc::new(ScriptedModels {
            script: Box::new(script),
            requests: Mutex::default(),
        });
        let environment: EnvironmentSpec = serde_json::from_value(
            json!({"name": "plain", "config": {"networking": {"type": "unrestricted"}}}),
        )
        .expect("an environment");
        let space = test_db.space().await;
        let environment = test_db
            .db
            .create_environment(&space, &environment)
            .await
            .expect("stored");
        let engine = engine(&test_db, models.clone());
        Self {
            engine,
            models,
            shutdown: CancellationToken::new(),
            environment_id: environment.id,
            test_db,
        }
    }

    /// Starts a pod that runs the sessions.
    pub fn start(&self) -> tokio::task::JoinHandle<()> {
        tokio::spawn(self.engine.clone().run(self.shutdown.clone()))
    }

    /// Another pod on the same database.
    pub fn other_engine(&self) -> Engine {
        engine(&self.test_db, self.models.clone())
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
            &self.test_db,
            self.models.clone(),
            Arc::new(Identity),
            config,
        )
    }

    /// Stores an agent with a deployment of the same name; returns the deployment's ID.
    pub async fn deploy(&self, agent: Value, extra: Value) -> String {
        let agent: AgentSpec = serde_json::from_value(agent).expect("an agent");
        let space = self.test_db.space().await;
        // the workspace allows whatever the tests' agents name
        let servers: Vec<&str> = agent
            .mcp_servers
            .iter()
            .map(|server| server.url.as_str())
            .collect();
        self.test_db.allow_servers(&servers).await;
        let agent = self
            .test_db
            .db
            .create_agent(&space, &agent)
            .await
            .expect("stored");
        let mut spec = json!({
            "name": agent.spec.name,
            "agent": {"id": agent.id},
            "environment_id": self.environment_id,
        });
        for (name, value) in extra.as_object().expect("an object") {
            spec[name] = value.clone();
        }
        let spec: DeploymentSpec = serde_json::from_value(spec).expect("a deployment");
        self.test_db
            .db
            .create_deployment(&space, &spec)
            .await
            .expect("stored")
            .id
    }

    pub async fn begin(&self, deployment_id: &str, text: &str) -> Session {
        self.engine
            .create_session(NewSession {
                deployment_id: deployment_id.to_owned(),
                first_message: vec![ContentBlock::text(text)],
                metadata: BTreeMap::new(),
                ..NewSession::default()
            })
            .await
            .expect("a session")
    }

    pub async fn say(&self, session: &Session, text: &str) {
        let message = IncomingEvent::Message {
            content: vec![ContentBlock::text(text)],
        };
        self.engine
            .send(&session.id, vec![message])
            .await
            .expect("sent");
    }

    /// Waits until the session is idle and returns why.
    pub async fn idle(&self, session: &Session) -> StopReason {
        for _ in 0..600 {
            let now = self.session(session).await;
            if now.status == SessionStatus::Idle {
                return now.stop_reason.expect("a reason");
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!(
            "the session did not become idle: {:#?}",
            self.events(session).await
        );
    }

    pub async fn session(&self, session: &Session) -> Session {
        let found = self.engine.session(&session.id).await.expect("read");
        found.expect("the session")
    }

    pub async fn events(&self, session: &Session) -> Vec<SessionEvent> {
        self.engine
            .events(&session.id, EventQuery::default())
            .await
            .expect("events")
    }

    /// Waits until the model got this many requests.
    pub async fn asked(&self, count: usize) {
        while self.models.requests.lock().expect("no panic").len() < count {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Waits for an event of this type.
    pub async fn wait_for(&self, session: &Session, kind: &str) -> SessionEvent {
        for _ in 0..600 {
            let events = self.events(session).await;
            if let Some(event) = events
                .into_iter()
                .find(|event| event.body.type_name() == kind)
            {
                return event;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("there was no {kind}: {:#?}", self.events(session).await);
    }

    /// What the session's agent said, without its subagents.
    pub async fn messages(&self, session: &Session) -> Vec<String> {
        self.events(session)
            .await
            .into_iter()
            .filter(|event| event.session_thread_id.is_none())
            .filter_map(|event| match event.body {
                EventBody::AgentMessage { content } => {
                    Some(switchboard_core::content::text_of(&content))
                }
                _ => None,
            })
            .collect()
    }

    pub async fn types(&self, session: &Session) -> Vec<&'static str> {
        let events = self.events(session).await;
        events.iter().map(|event| event.body.type_name()).collect()
    }
}

fn engine(test_db: &TestDb, models: Arc<ScriptedModels>) -> Engine {
    engine_on(test_db, models, Arc::new(NoAzure), EngineConfig::default())
}

fn engine_on(
    test_db: &TestDb,
    models: Arc<ScriptedModels>,
    azure: Arc<dyn TokenSource>,
    config: EngineConfig,
) -> Engine {
    let db = test_db.db.clone();
    let wake = Wake::start(&db);
    let sandboxes = DockerSandboxes::new(DockerConfig::default());
    Engine::new(db, wake, models, Arc::new(sandboxes), azure, config)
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
