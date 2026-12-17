//! A server without a port: requests go straight into its router.

use std::sync::Arc;

use async_trait::async_trait;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
    response::Response,
};
use serde_json::{Value, json};
use switchboard_core::{
    azure::{TokenError, TokenSource},
    content::Block,
    model::{
        ModelError, ModelInfo, ModelRequest, ModelResponse, ModelStop, Models, Processing,
        Provider, TextSink,
    },
    session::Usage,
};
use switchboard_db::{testing::TestDb, wake::Wake};
use switchboard_engine::{Engine, EngineConfig};
use switchboard_sandbox::docker::{DockerConfig, DockerSandboxes};
use switchboard_server::{
    AppState, app,
    config::{Config, SignIn},
    identity::Authenticator,
};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

/// Repeats what it was told last.
struct Echo;

#[async_trait]
impl Models for Echo {
    async fn list(&self) -> Result<Vec<ModelInfo>, ModelError> {
        Ok(vec![ModelInfo {
            id: "echo".to_owned(),
            provider: Provider::Openai,
            model: "echo".to_owned(),
            version: "1".to_owned(),
            resource: "test".to_owned(),
            processing: Processing::Eu,
            context_window: 100_000,
            max_output_tokens: 1_000,
            price: None,
        }])
    }

    async fn respond(
        &self,
        request: ModelRequest,
        sink: &dyn TextSink,
        _cancel: &CancellationToken,
    ) -> Result<ModelResponse, ModelError> {
        let text = request.messages.last().expect("a message").text();
        sink.text(&text);
        Ok(ModelResponse {
            content: vec![Block::Text { text }],
            thinking_summary: None,
            stop: ModelStop::EndTurn,
            usage: Usage::default(),
        })
    }
}

pub struct Server {
    app: Router,
    pub token: Option<String>,
    stop: CancellationToken,
    _db: TestDb,
}

impl Server {
    /// A server that lets everyone in, as an admin.
    pub async fn open() -> Self {
        Self::with(&[("SIGN_IN", "open")], |sign_in| {
            Authenticator::new(sign_in).expect("set up")
        })
        .await
    }

    pub async fn with(
        variables: &[(&str, &str)],
        authenticator: impl FnOnce(&SignIn) -> Authenticator,
    ) -> Self {
        let test_db = TestDb::new().await;
        let base = [
            ("PUBLIC_URL", "http://localhost:8080"),
            ("SANDBOX_PROVIDER", "docker"),
            ("DATABASE_URL", test_db.url.as_str()),
            ("MASTER_KEY", "unused"),
        ];
        let config = Config::from_lookup(|name| {
            base.iter()
                .chain(variables)
                .find(|(known, _)| *known == name)
                .map(|(_, value)| (*value).to_owned())
        })
        .expect("a configuration");
        let db = test_db.db.clone();
        let wake = Wake::start(&db);
        let models: Arc<dyn Models> = Arc::new(Echo);
        let engine = Engine::new(
            db.clone(),
            wake.clone(),
            Arc::clone(&models),
            Arc::new(DockerSandboxes::new(DockerConfig::default())),
            Arc::new(NoAzure),
            EngineConfig::default(),
        );
        let stop = CancellationToken::new();
        tokio::spawn(engine.clone().run(stop.clone()));
        let state = AppState {
            authenticator: authenticator(&config.sign_in),
            config,
            db,
            wake,
            engine,
            models,
        };
        Self {
            app: app(Arc::new(state), None),
            token: None,
            stop,
            _db: test_db,
        }
    }

    pub async fn send(&self, method: &str, path: &str, body: Option<Value>) -> Response {
        let mut request = Request::builder().method(method).uri(path);
        if let Some(token) = &self.token {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let request = match body {
            Some(body) => request
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string())),
            None => request.body(Body::empty()),
        };
        self.raw(request.expect("a request")).await
    }

    pub async fn raw(&self, request: Request<Body>) -> Response {
        self.app.clone().oneshot(request).await.expect("an answer")
    }

    pub async fn call(&self, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let response = self.send(method, path, body).await;
        let status = response.status();
        let bytes = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("a body");
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    /// A request that has to succeed.
    pub async fn ok(&self, method: &str, path: &str, body: Option<Value>) -> Value {
        let (status, value) = self.call(method, path, body).await;
        assert!(status.is_success(), "{method} {path}: {status} {value}");
        value
    }

    /// An agent that repeats everything, ready to start; returns the deployment's ID.
    pub async fn deploy(&self) -> String {
        let agent = json!({"name": "echo", "model": {"id": "echo"}});
        let agent = self.ok("POST", "/v1/agents", Some(agent)).await;
        let environment =
            json!({"name": "open", "config": {"networking": {"type": "unrestricted"}}});
        let environment = self.ok("POST", "/v1/environments", Some(environment)).await;
        let deployment = json!({
            "name": "echo", "agent": {"id": agent["id"]}, "environment_id": environment["id"],
        });
        let deployment = self.ok("POST", "/v1/deployments", Some(deployment)).await;
        deployment["id"].as_str().expect("an ID").to_owned()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

struct NoAzure;

#[async_trait]
impl TokenSource for NoAzure {
    async fn token(&self, _scope: &str) -> Result<String, TokenError> {
        Err(TokenError("there is no Azure in tests".into()))
    }
}
