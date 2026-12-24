//! A server without a port: requests go straight into its router. No engine runs behind it: `pod` plays that part, so
//! that a test decides what agents do.

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
    response::Response,
};
use serde_json::{Value, json};
use switchboard_artifacts::testing::{self, Shelf};
use switchboard_core::{
    Timestamp,
    azure::{TokenError, TokenSource},
    model::{
        ModelError, ModelInfo, ModelRequest, ModelResponse, Models, Processing, Provider, TextSink,
    },
};
use switchboard_db::{Db, testing::TestDb, wake::Wake};
use switchboard_engine::{Engine, EngineConfig};
use switchboard_sandbox::docker::{DockerConfig, DockerSandboxes};
use switchboard_server::{
    AppState, app,
    config::{Config, SignIn},
    identity::Authenticator,
};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

use crate::teams::Teams;

/// Two models nobody asks anything.
struct Deployed;

#[async_trait]
impl Models for Deployed {
    async fn list(&self) -> Result<Vec<ModelInfo>, ModelError> {
        let model = |id: &str, processing| ModelInfo {
            id: id.to_owned(),
            provider: Provider::Openai,
            model: id.to_owned(),
            version: "1".to_owned(),
            resource: "test".to_owned(),
            processing,
            context_window: 100_000,
            max_output_tokens: 1_000,
            price: None,
        };
        let region = Processing::Region {
            name: "swedencentral".to_owned(),
        };
        Ok(vec![model("sol", Processing::Eu), model("luna", region)])
    }

    async fn respond(
        &self,
        _request: ModelRequest,
        _sink: &dyn TextSink,
        _cancel: &CancellationToken,
    ) -> Result<ModelResponse, ModelError> {
        panic!("no engine runs");
    }
}

pub struct Server {
    app: Router,
    pub token: Option<String>,
    pub test_db: Arc<TestDb>,
    pub shelf: Arc<Shelf>,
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
            ("LIGHTTABLE_URL", testing::URL),
            (
                "LIGHTTABLE_CLIENT_ID",
                "00000000-0000-0000-0000-000000000000",
            ),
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
        let models: Arc<dyn Models> = Arc::new(Deployed);
        let engine_config = EngineConfig {
            mcp_identity_servers: config.mcp_identity_servers.clone(),
            ..EngineConfig::default()
        };
        let shelf = Arc::new(Shelf::default());
        let engine = Engine::new(
            db.clone(),
            wake.clone(),
            Arc::clone(&models),
            Arc::new(DockerSandboxes::new(DockerConfig::default())),
            Arc::new(NoAzure),
            engine_config,
        )
        .with_artifacts(Some(Arc::clone(&shelf) as _));
        let teams = Arc::new(Teams { db: db.clone() });
        let state = AppState {
            authenticator: authenticator(&config.sign_in),
            config,
            db,
            wake,
            engine,
            models,
            integrations: vec![teams.clone()],
            channels: Some(teams),
        };
        Self {
            app: app(Arc::new(state), Router::new()),
            token: None,
            test_db,
            shelf,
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

    pub fn db(&self) -> &Db {
        &self.test_db.db
    }

    /// A new environment in the workspace; returns its ID.
    pub async fn environment(&self, space: &str, name: &str) -> String {
        let environment =
            json!({"space_id": space, "name": name, "networking": {"type": "limited"}});
        id_of(&self.ok("POST", "/v1/environments", Some(environment)).await)
    }

    /// A new environment in the first workspace; returns the path of its credentials.
    pub async fn credentials(&self) -> String {
        let environment = self.environment(&self.space().await, "main").await;
        format!("/v1/environments/{environment}/credentials")
    }

    /// Lets a person begin a sign-in to the credential's MCP server.
    pub async fn begin_sign_in(&self, state: &str, credential_id: &str, person_id: &str) {
        let flow = json!({
            "verifier": "x", "redirect_uri": "x", "issuer": "x", "issuer_in_response": false,
            "token_endpoint": "https://mcp.example.com/token", "client_id": "x", "resource": "x",
        });
        let soon = Timestamp::now() + Duration::from_secs(60);
        let started = self
            .db()
            .start_flow(state, credential_id, person_id, &flow, soon)
            .await;
        started.expect("started");
    }

    /// A profession in the first workspace, with an environment of its own; returns its ID.
    pub async fn profession(&self, name: &str, extra: Value) -> String {
        let space = self.space().await;
        self.profession_in(&space, name, extra).await
    }

    pub async fn profession_in(&self, space: &str, name: &str, extra: Value) -> String {
        let environment = self.environment(space, name).await;
        let mut profession = json!({
            "space_id": space, "name": name, "environment_id": environment, "model": {"id": "sol"},
            "system": "Be brief.",
        });
        for (field, value) in extra.as_object().expect("an object") {
            profession[field] = value.clone();
        }
        id_of(&self.ok("POST", "/v1/professions", Some(profession)).await)
    }

    /// Starts an agent from a profession of the first workspace; returns its ID.
    pub async fn start(&self, profession: &str, text: &str) -> String {
        let start = start_of(&self.space().await, profession, text);
        id_of(&self.ok("POST", "/v1/crews", Some(start)).await)
    }

    /// Opens a profession to MCP clients, or closes it.
    pub async fn set_reachable(&self, profession: &str, is_reachable: bool) {
        let path = format!("/v1/professions/{profession}");
        let mut spec = self.ok("GET", &path, None).await;
        spec["based_on"] = spec["version"].clone();
        spec["reachable_over_mcp"] = json!(is_reachable);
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

pub fn id_of(thing: &Value) -> String {
    thing["id"].as_str().expect("an ID").to_owned()
}

/// The body that starts a crew from a profession.
pub fn start_of(space: &str, profession: &str, text: &str) -> Value {
    json!({
        "space_id": space, "source": {"type": "profession", "profession_id": profession},
        "message": {"text": text},
    })
}

/// The entries of a list.
pub fn data_of(list: &Value) -> &Vec<Value> {
    list["data"].as_array().expect("a list")
}

/// An MCP tool's result: Switchboard's facts, and what was said.
pub struct ToolResult {
    pub facts: Value,
    pub said: Vec<Value>,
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
        let said = texts.first().map(|text| {
            let (warning, entries) = text.split_once("\n\n").expect("a warning first");
            assert!(warning.contains("another program"), "{warning}");
            serde_json::from_str(entries).expect("entries")
        });
        ToolResult {
            facts,
            said: said.unwrap_or_default(),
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

struct NoAzure;

#[async_trait]
impl TokenSource for NoAzure {
    async fn token(&self, _scope: &str) -> Result<String, TokenError> {
        Err(TokenError("there is no Azure in tests".into()))
    }
}
