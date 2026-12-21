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
    content::{Block, Message},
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

/// Repeats what it was told last. Some words make it do something else: `work` says so and uses a tool, `integrate`
/// calls a custom tool, `hand back` shares the files that came with it, `recall` repeats the conversation's first message, `hang` goes on until it is interrupted.
struct Echo;

fn echo(messages: &[Message]) -> (Vec<Block>, ModelStop) {
    let text = messages.last().expect("a message").text();
    let calls = |name: &str, input: Value| Block::ToolUse {
        id: format!("call_{}", messages.len()),
        name: name.to_owned(),
        input,
    };
    let says = |text: &str| Block::Text {
        text: text.to_owned(),
    };
    if text.starts_with("hand back") {
        let paths = text
            .lines()
            .filter_map(|line| line.strip_prefix("- ")?.rsplit_once(" ("))
            .enumerate();
        let content = paths.map(|(index, (path, _))| Block::ToolUse {
            id: format!("call_{}_{index}", messages.len()),
            name: "share_file".to_owned(),
            input: json!({"file_path": path}),
        });
        return (content.collect(), ModelStop::ToolUse);
    }
    match text.as_str() {
        "" => (vec![says("Done.")], ModelStop::EndTurn),
        "work" => {
            let content = vec![
                says("Let me look."),
                calls("bash", json!({"command": "true"})),
            ];
            (content, ModelStop::ToolUse)
        }
        "integrate" => (vec![calls("order", json!({}))], ModelStop::ToolUse),
        "recall" => (vec![says(&messages[0].text())], ModelStop::EndTurn),
        _ => (vec![says(&text)], ModelStop::EndTurn),
    }
}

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
        cancel: &CancellationToken,
    ) -> Result<ModelResponse, ModelError> {
        let text = request.messages.last().expect("a message").text();
        if text == "hang" {
            cancel.cancelled().await;
            return Err(ModelError::Cancelled);
        }
        let (content, stop) = echo(&request.messages);
        if let Some(Block::Text { text }) = content.first() {
            sink.text(text);
        }
        Ok(ModelResponse {
            content,
            thinking_summary: None,
            stop,
            usage: Usage::default(),
        })
    }
}

pub struct Server {
    app: Router,
    pub token: Option<String>,
    stop: CancellationToken,
    pub test_db: Arc<TestDb>,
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
        Self::on(Arc::new(TestDb::new().await), variables, authenticator)
    }

    /// Another pod may use the same database.
    pub fn on(
        test_db: Arc<TestDb>,
        variables: &[(&str, &str)],
        authenticator: impl FnOnce(&SignIn) -> Authenticator,
    ) -> Self {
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
        let engine_config = EngineConfig {
            mcp_identity_servers: config.mcp_identity_servers.clone(),
            ..EngineConfig::default()
        };
        let engine = Engine::new(
            db.clone(),
            wake.clone(),
            Arc::clone(&models),
            Arc::new(DockerSandboxes::new(DockerConfig::default())),
            Arc::new(NoAzure),
            engine_config,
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
            test_db,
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
        read(self.send(method, path, body).await).await
    }

    /// A request that has to succeed.
    pub async fn ok(&self, method: &str, path: &str, body: Option<Value>) -> Value {
        let (status, value) = self.call(method, path, body).await;
        assert!(status.is_success(), "{method} {path}: {status} {value}");
        value
    }

    /// An agent that repeats everything, ready to start; returns the deployment's ID.
    pub async fn deploy(&self) -> String {
        self.deploy_agent(json!({"name": "echo", "model": {"id": "echo"}}))
            .await
    }

    /// The same, for local agents to talk to.
    pub async fn deploy_open(&self) -> String {
        self.deploy_agent_open(json!({"name": "echo", "model": {"id": "echo"}}))
            .await
    }

    pub async fn deploy_agent_open(&self, agent: Value) -> String {
        let deployment = self.deploy_agent(agent).await;
        self.open_to_local_agents(&deployment, true).await;
        deployment
    }

    pub async fn deploy_agent(&self, agent: Value) -> String {
        let space = self.space().await;
        self.deploy_in(&space, agent).await
    }

    /// The same in a workspace of one's choice.
    pub async fn deploy_in(&self, space: &str, agent: Value) -> String {
        let create = |path: &'static str, mut body: Value| async move {
            body["space_id"] = json!(space);
            self.ok("POST", path, Some(body)).await
        };
        let agent = create("/v1/agents", agent).await;
        let environment =
            json!({"name": agent["name"], "config": {"networking": {"type": "unrestricted"}}});
        let environment = create("/v1/environments", environment).await;
        let deployment = json!({
            "name": agent["name"], "agent": {"id": agent["id"]}, "environment_id": environment["id"],
        });
        let deployment = create("/v1/deployments", deployment).await;
        deployment["id"].as_str().expect("an ID").to_owned()
    }

    /// Lets local agents reach the deployment, which only an admin's request does.
    pub async fn open_to_local_agents(&self, deployment: &str, is_open: bool) {
        let path = format!("/v1/deployments/{deployment}");
        let mut spec = self.ok("GET", &path, None).await;
        spec["for_local_agents"] = json!(is_open);
        self.ok("PUT", &path, Some(spec)).await;
    }

    /// The workspace every database starts with.
    pub async fn space(&self) -> String {
        self.test_db.space().await
    }

    /// Creates something in the first workspace.
    pub async fn create(&self, path: &str, mut body: Value) -> Value {
        body["space_id"] = json!(self.space().await);
        self.ok("POST", path, Some(body)).await
    }
}

/// An MCP tool's result: Switchboard's facts and the agent's words.
pub struct ToolResult {
    pub facts: Value,
    pub words: String,
}

impl Server {
    /// A request of the Model Context Protocol, as clients of its current revision send it.
    pub async fn mcp(&self, method: &str, mut params: Value) -> (StatusCode, Value) {
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientCapabilities": {},
        });
        let mut request = Request::post("/mcp")
            .header("MCP-Protocol-Version", "2026-07-28")
            .header("Mcp-Method", method);
        if let Some(name) = params["name"].as_str() {
            request = request.header("Mcp-Name", name);
        }
        if let Some(token) = &self.token {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let request = request.body(Body::from(body.to_string()));
        read(self.raw(request.expect("a request")).await).await
    }

    async fn tool_texts(&self, name: &str, arguments: Value) -> (Vec<String>, bool) {
        let params = json!({"name": name, "arguments": arguments});
        let (status, answer) = self.mcp("tools/call", params).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let result = &answer["result"];
        assert_eq!(result["resultType"], "complete");
        let texts = result["content"].as_array().expect("content").iter();
        let texts = texts.map(|part| part["text"].as_str().expect("text").to_owned());
        (texts.collect(), result["isError"] == true)
    }

    /// A call that has to succeed.
    pub async fn tool(&self, name: &str, arguments: Value) -> ToolResult {
        let (mut texts, is_error) = self.tool_texts(name, arguments).await;
        assert!(!is_error, "{name}: {texts:?}");
        let facts = serde_json::from_str(&texts.remove(0)).expect("facts");
        ToolResult {
            facts,
            words: texts.join("\n"),
        }
    }

    /// A call that has to fail; returns why.
    pub async fn refused_tool(&self, name: &str, arguments: Value) -> String {
        let (texts, is_error) = self.tool_texts(name, arguments).await;
        assert!(is_error, "{name}: {texts:?}");
        texts.join("\n")
    }
}

pub async fn read(response: Response) -> (StatusCode, Value) {
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("a body");
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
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
