//! One session with one MCP server.

use std::{
    collections::BTreeMap,
    sync::{
        Arc, PoisonError, RwLock,
        atomic::{AtomicI64, Ordering},
    },
    time::Duration,
};

use futures::StreamExt;
use reqwest::{Response, StatusCode, header};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, value::RawValue};
use switchboard_core::{
    credential::{Credential, CredentialAuth},
    mcp_configuration::{EXTENSION, PAGE_EXTENSION, PAGE_MIME_TYPE},
    sse::Parser,
};
use tokio::{runtime::Handle, sync::Mutex};
use tokio_util::sync::CancellationToken;

use super::{Breakdown, CLIENT_NAME, ConfigurationGap, Denial, McpError, McpHttp};
use crate::github;

const PROTOCOL_VERSION: &str = "2025-11-25";
const SESSION_HEADER: &str = "mcp-session-id";
const VERSION_HEADER: &str = "mcp-protocol-version";

/// For everything that is no tool call.
const SETUP_TIMEOUT: Duration = Duration::from_secs(60);
/// Queries over large databases and documents take minutes.
const CALL_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// For what a server is told without waiting for an answer.
const FAREWELL_TIMEOUT: Duration = Duration::from_secs(5);
/// An answer beyond this is an error of the server, not something to read.
const MAX_ANSWER_BYTES: usize = 64 * 1024 * 1024;
const MAX_TOOL_PAGES: usize = 50;
/// The JSON-RPC code of an error about a request's parameters.
const INVALID_PARAMS: i64 = -32602;

/// A tool as its server describes it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct McpTool {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub input_schema: Value,
    #[serde(default, rename = "_meta")]
    meta: Option<Value>,
}

/// Who may see and call a tool (`_meta.ui.visibility` of MCP Apps).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Visibility {
    model: bool,
    app: bool,
}

impl McpTool {
    /// A tool that says nothing is for models and pages. What cannot be read is for nobody.
    fn visibility(&self) -> Visibility {
        let ui = self.meta.as_ref().and_then(|meta| meta.get("ui"));
        let Some(listed) = ui.and_then(|ui| ui.get("visibility")) else {
            return Visibility {
                model: true,
                app: true,
            };
        };
        let nobody = Visibility {
            model: false,
            app: false,
        };
        let Some(listed) = listed.as_array() else {
            return nobody;
        };
        let mut visibility = nobody;
        for who in listed {
            match who.as_str() {
                Some("model") => visibility.model = true,
                Some("app") => visibility.app = true,
                _ => return nobody,
            }
        }
        visibility
    }

    /// Whether an agent's model sees the tool and may call it.
    pub fn is_for_models(&self) -> bool {
        self.visibility().model
    }

    /// Whether only a page of the server may call the tool, as the tools of a configuration page.
    pub fn is_for_pages_only(&self) -> bool {
        self.visibility()
            == Visibility {
                model: false,
                app: true,
            }
    }

    /// The page that belongs to the tool (`_meta.ui.resourceUri`).
    pub fn page_uri(&self) -> Option<&str> {
        let ui = self.meta.as_ref()?.get("ui")?;
        ui.get("resourceUri")?.as_str()
    }
}

/// What every request of a connection says about the server's configuration, in its `_meta`.
#[derive(Debug, Clone, Default)]
pub(crate) enum Sends {
    /// There is no configuration.
    #[default]
    Nothing,
    /// The configuration that applies, as the text its server wrote when it checked it.
    Value(Arc<RawValue>),
    /// A person is configuring: the server offers the tools of its configuration page and nothing else.
    Configuring,
}

/// The extension's member of a request's `_meta`.
#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum Field<'a> {
    Value(&'a RawValue),
    Configuring(bool),
}

impl Sends {
    fn field(&self) -> Option<Field<'_>> {
        match self {
            Self::Nothing => None,
            Self::Value(value) => Some(Field::Value(value)),
            Self::Configuring => Some(Field::Configuring(true)),
        }
    }
}

/// A request as it is written: what its sender asks for, and what the connection says about the configuration.
/// The sender's part has no `_meta`.
#[derive(Serialize)]
struct Request<'a, P> {
    jsonrpc: &'static str,
    id: i64,
    method: &'a str,
    params: Params<'a, P>,
}

#[derive(Serialize)]
struct Params<'a, P> {
    #[serde(flatten)]
    own: &'a P,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    meta: Option<BTreeMap<&'static str, Field<'a>>>,
}

/// The parameters of `tools/call`.
#[derive(Serialize)]
struct Call<'a, A> {
    name: &'a str,
    arguments: &'a A,
}

/// A message of a server. Its result stays the text the server wrote.
#[derive(Deserialize)]
struct Message<'a> {
    #[serde(default)]
    method: Option<Value>,
    #[serde(default)]
    id: Option<Value>,
    #[serde(default)]
    error: Option<Value>,
    #[serde(borrow, default)]
    result: Option<&'a RawValue>,
}

/// What a request says about the session it belongs to; empty for the request that opens one.
#[derive(Debug, Clone, Default)]
struct Negotiated {
    session: Option<String>,
    version: Option<String>,
    /// What the server's capabilities say under the name of the configuration extension.
    configuration: Option<Value>,
}

pub(crate) struct McpConnection {
    client: McpHttp,
    url: String,
    credential: Option<Credential>,
    sends: Sends,
    negotiated: RwLock<Negotiated>,
    /// Held while a lost session is replaced, so that parallel calls share the new one.
    renewal: Mutex<()>,
    next_id: AtomicI64,
}

/// What a request came to.
enum Answer {
    Result(Box<RawValue>),
    /// The server forgot the session; the request was not carried out.
    SessionLost,
}

impl McpHttp {
    /// Opens a session with the server. It ends when nobody holds the connection any more.
    pub(crate) async fn connect(
        &self,
        url: &str,
        credential: Option<Credential>,
    ) -> Result<Arc<McpConnection>, McpError> {
        self.connect_with(url, credential, Sends::Nothing).await
    }

    /// The same, for a connection whose requests say something about the server's configuration.
    pub(crate) async fn connect_with(
        &self,
        url: &str,
        credential: Option<Credential>,
        sends: Sends,
    ) -> Result<Arc<McpConnection>, McpError> {
        let connection = McpConnection {
            client: self.clone(),
            url: url.to_owned(),
            credential,
            sends,
            negotiated: RwLock::default(),
            renewal: Mutex::default(),
            next_id: AtomicI64::new(1),
        };
        tokio::time::timeout(SETUP_TIMEOUT, connection.start_session())
            .await
            .map_err(|_| McpError::too_slow())??;
        Ok(Arc::new(connection))
    }
}

/// A request the server works on. When it is dropped before the answer came, because somebody cancelled it or its time
/// was over, the server is told, so that it does not go on for nobody.
struct Pending {
    connection: Arc<McpConnection>,
    id: i64,
    negotiated: Negotiated,
    is_over: bool,
}

impl Drop for Pending {
    fn drop(&mut self) {
        if self.is_over {
            return;
        }
        let (connection, negotiated) = (self.connection.clone(), self.negotiated.clone());
        let body = json!({
            "jsonrpc": "2.0", "method": "notifications/cancelled",
            "params": {"requestId": self.id, "reason": "nobody waits for the answer any more"},
        });
        in_background(async move { connection.post(&body, &negotiated).await.map(drop) });
    }
}

/// Many servers hold memory for a session until they are told that it is over.
impl Drop for McpConnection {
    fn drop(&mut self) {
        let negotiated = self.negotiated();
        if negotiated.session.is_none() {
            return;
        }
        let (client, url) = (self.client.clone(), self.url.clone());
        let credential = self.credential.clone();
        in_background(async move {
            let token = match &credential {
                Some(credential) => Some(client.bearer(credential, None).await?),
                None => None,
            };
            let request = client.http.delete(&url);
            let request = with_headers(request, token.as_deref(), &negotiated);
            let sent = request.send().await;
            sent.map(drop).map_err(|error| McpError::unanswered(&error))
        });
    }
}

/// Tells a server something nobody waits for.
fn in_background(message: impl Future<Output = Result<(), McpError>> + Send + 'static) {
    // without a runtime the process ends
    let Ok(runtime) = Handle::try_current() else {
        return;
    };
    runtime.spawn(async move {
        match tokio::time::timeout(FAREWELL_TIMEOUT, message).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::debug!(%error, "an MCP server was not told"),
            Err(_) => tracing::debug!("an MCP server was not told in time"),
        }
    });
}

impl McpConnection {
    /// Replaces a session the server forgot, unless a parallel call has done so already.
    async fn renew_session(&self, lost: &Negotiated) -> Result<(), McpError> {
        let renewal = async {
            let _renewal = self.renewal.lock().await;
            if self.negotiated().session != lost.session {
                return Ok(());
            }
            self.start_session().await
        };
        tokio::time::timeout(SETUP_TIMEOUT, renewal)
            .await
            .map_err(|_| McpError::too_slow())?
    }

    /// Opens a session. Other requests see it once it is ready for them.
    async fn start_session(&self) -> Result<(), McpError> {
        let none = Negotiated::default();
        let mut extensions = json!({EXTENSION: {}});
        // a page is shown only by who configures
        if matches!(self.sends, Sends::Configuring) {
            extensions[PAGE_EXTENSION] = json!({"mimeTypes": [PAGE_MIME_TYPE]});
        }
        let params = json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {"extensions": extensions},
            "clientInfo": {"name": CLIENT_NAME, "version": env!("CARGO_PKG_VERSION")},
        });
        let id = self.next_id();
        let response = self.post(&request(id, "initialize", params), &none).await?;
        let session = response
            .headers()
            .get(SESSION_HEADER)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let result = read(&self.read_answer(response, id, &none).await?)?;
        let version = result
            .get("protocolVersion")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let configuration = result
            .get("capabilities")
            .and_then(|capabilities| capabilities.get("extensions"))
            .and_then(|extensions| extensions.get(EXTENSION))
            .cloned();
        let negotiated = Negotiated {
            session,
            version,
            configuration,
        };
        let body = json!({"jsonrpc": "2.0", "method": "notifications/initialized", "params": {}});
        self.post(&body, &negotiated).await?;
        self.set_negotiated(negotiated);
        Ok(())
    }

    pub async fn tools(self: &Arc<Self>) -> Result<Vec<McpTool>, McpError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Page {
            tools: Vec<McpTool>,
            next_cursor: Option<String>,
        }
        let mut tools = Vec::new();
        let mut cursor = None;
        for _ in 0..MAX_TOOL_PAGES {
            let params = match &cursor {
                Some(cursor) => json!({"cursor": cursor}),
                None => json!({}),
            };
            let result = self
                .request("tools/list", params, None, SETUP_TIMEOUT)
                .await?;
            let page: Page = serde_json::from_value(result).map_err(|error| {
                let unreadable = format!("the list of tools is not readable: {error}");
                McpError::Failed(Breakdown::AnswerUnreadable, unreadable)
            })?;
            tools.extend(page.tools);
            cursor = page.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        Ok(tools)
    }

    /// What the server declared about its configuration when the session was opened, as it wrote it.
    pub fn declared_configuration(&self) -> Option<Value> {
        self.negotiated().configuration
    }

    pub async fn read_resource(self: &Arc<Self>, uri: &str) -> Result<Value, McpError> {
        let params = json!({"uri": uri});
        self.request("resources/read", params, None, SETUP_TIMEOUT)
            .await
    }

    pub async fn call(
        self: &Arc<Self>,
        tool: &str,
        arguments: &Value,
        cancel: &CancellationToken,
    ) -> Result<Value, McpError> {
        let call = self.call_unread(tool, arguments, self.account_in(arguments));
        tokio::select! {
            result = call => read(&result?),
            () = cancel.cancelled() => Err(McpError::Cancelled),
        }
    }

    /// Calls a tool for somebody who passes the result on without reading it: it stays the text the server wrote.
    /// `account` is the account of GitHub the call is about, as `account_in` finds it.
    pub async fn call_unread<A: Serialize + Sync>(
        self: &Arc<Self>,
        tool: &str,
        arguments: &A,
        account: Option<&str>,
    ) -> Result<Box<RawValue>, McpError> {
        let params = Call {
            name: tool,
            arguments,
        };
        self.request_unread("tools/call", &params, account, CALL_TIMEOUT)
            .await
    }

    /// The account a call names, for a credential whose token depends on it.
    pub fn account_in<'a>(&self, arguments: &'a Value) -> Option<&'a str> {
        match self.credential.as_ref().map(|credential| &credential.auth) {
            Some(CredentialAuth::GithubApp(_)) => github::in_arguments(arguments),
            _ => None,
        }
    }

    /// Sends a request and reads its answer.
    async fn request(
        self: &Arc<Self>,
        method: &str,
        params: Value,
        account: Option<&str>,
        timeout: Duration,
    ) -> Result<Value, McpError> {
        let answer = self.request_unread(method, &params, account, timeout);
        read(&answer.await?)
    }

    /// Sends a request and waits for its answer, once more in a new session when the server forgot the old one.
    /// `params` is an object without `_meta`: what a request says about the configuration comes from the connection
    /// alone.
    async fn request_unread<P: Serialize + Sync>(
        self: &Arc<Self>,
        method: &str,
        params: &P,
        account: Option<&str>,
        timeout: Duration,
    ) -> Result<Box<RawValue>, McpError> {
        for _ in 0..2 {
            let id = self.next_id();
            let field = self.sends.field();
            let body = Request {
                jsonrpc: "2.0",
                id,
                method,
                params: Params {
                    own: params,
                    meta: field.map(|field| BTreeMap::from([(EXTENSION, field)])),
                },
            };
            let negotiated = self.negotiated();
            let attempt = self.attempt(id, &body, account, &negotiated);
            let answer = tokio::time::timeout(timeout, attempt);
            match answer.await.map_err(|_| McpError::too_slow())?? {
                Answer::Result(value) => return Ok(value),
                Answer::SessionLost => self.renew_session(&negotiated).await?,
            }
        }
        Err(McpError::failed(
            Breakdown::SessionLost,
            "the server keeps forgetting its session",
        ))
    }

    async fn attempt<B: Serialize + Sync>(
        self: &Arc<Self>,
        id: i64,
        body: &B,
        account: Option<&str>,
        negotiated: &Negotiated,
    ) -> Result<Answer, McpError> {
        let mut pending = Pending {
            connection: Arc::clone(self),
            id,
            negotiated: negotiated.clone(),
            is_over: false,
        };
        let answer = async {
            let response = self.send(body, account, negotiated).await?;
            if response.status() == StatusCode::NOT_FOUND && negotiated.session.is_some() {
                return Ok(Answer::SessionLost);
            }
            let response = checked(response).await?;
            let result = self.read_answer(response, id, negotiated).await?;
            Ok(Answer::Result(result))
        };
        let answer = answer.await;
        pending.is_over = true;
        answer
    }

    async fn post<B: Serialize + Sync>(
        &self,
        body: &B,
        negotiated: &Negotiated,
    ) -> Result<Response, McpError> {
        checked(self.send(body, None, negotiated).await?).await
    }

    /// Sends a message; when the server refuses the access token, once more with a fresh one.
    async fn send<B: Serialize + Sync>(
        &self,
        body: &B,
        account: Option<&str>,
        negotiated: &Negotiated,
    ) -> Result<Response, McpError> {
        let token = self.bearer(account).await?;
        let response = self.send_with(body, token.as_deref(), negotiated).await?;
        if response.status() != StatusCode::UNAUTHORIZED {
            return Ok(response);
        }
        let (Some(credential), Some(token)) = (&self.credential, token) else {
            return Err(McpError::Unauthorized(
                Denial::NoCredential,
                "the server wants a sign-in, and the environment holds no credential for it"
                    .to_owned(),
            ));
        };
        let renewed = self.client.renewed_bearer(credential, account, &token);
        let token = renewed.await?;
        let response = self.send_with(body, Some(&token), negotiated).await?;
        if response.status() == StatusCode::UNAUTHORIZED {
            let refused = format!(
                "the server refuses the credential '{}'",
                credential.display_name
            );
            return Err(McpError::Unauthorized(Denial::CredentialRefused, refused));
        }
        Ok(response)
    }

    async fn send_with<B: Serialize + Sync>(
        &self,
        body: &B,
        token: Option<&str>,
        negotiated: &Negotiated,
    ) -> Result<Response, McpError> {
        let request = self
            .client
            .http
            .post(&self.url)
            .json(body)
            .header(header::ACCEPT, "application/json, text/event-stream");
        with_headers(request, token, negotiated)
            .send()
            .await
            .map_err(|error| McpError::unanswered(&error))
    }

    async fn bearer(&self, account: Option<&str>) -> Result<Option<String>, McpError> {
        match &self.credential {
            Some(credential) => self.client.bearer(credential, account).await.map(Some),
            None => Ok(None),
        }
    }

    /// The answer to request `id`, out of a JSON body or an event stream, as the server wrote it.
    async fn read_answer(
        &self,
        response: Response,
        id: i64,
        negotiated: &Negotiated,
    ) -> Result<Box<RawValue>, McpError> {
        let is_stream = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|kind| kind.starts_with("text/event-stream"));
        let mut read = 0;
        let mut body = Vec::new();
        let mut events = Parser::default();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|error| McpError::unanswered(&error))?;
            read += chunk.len();
            if read > MAX_ANSWER_BYTES {
                return Err(McpError::failed(
                    Breakdown::AnswerTooLarge,
                    "the server's answer is too large",
                ));
            }
            if !is_stream {
                body.extend_from_slice(&chunk);
                continue;
            }
            for event in events.push(&chunk) {
                if let Some(result) = self.take_message(&event, id, negotiated).await {
                    return result;
                }
            }
        }
        let text = String::from_utf8_lossy(&body);
        let answer = self.take_message(&text, id, negotiated).await;
        answer.unwrap_or_else(|| {
            Err(McpError::failed(
                Breakdown::NoAnswer,
                "the server ended the connection without an answer",
            ))
        })
    }

    /// Looks at a message of the server: the answer to request `id` is returned, the server's own requests are
    /// answered, everything else is passed over.
    async fn take_message(
        &self,
        text: &str,
        id: i64,
        negotiated: &Negotiated,
    ) -> Option<Result<Box<RawValue>, McpError>> {
        let message: Message = serde_json::from_str(text).ok()?;
        if let Some(method) = message.method.as_ref().and_then(Value::as_str) {
            if let Some(request_id) = &message.id {
                self.answer_server(request_id, method, negotiated).await;
            }
            return None;
        }
        if message.id.as_ref().and_then(Value::as_i64) != Some(id) {
            return None;
        }
        if let Some(error) = &message.error {
            return Some(Err(refusal(error)));
        }
        Some(Ok(message.result.unwrap_or(RawValue::NULL).to_owned()))
    }

    async fn answer_server(&self, id: &Value, method: &str, negotiated: &Negotiated) {
        let body = if method == "ping" {
            json!({"jsonrpc": "2.0", "id": id, "result": {}})
        } else {
            json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "not supported"}})
        };
        if let Err(error) = self.post(&body, negotiated).await {
            tracing::debug!(%error, "a request of an MCP server was not answered");
        }
    }

    fn next_id(&self) -> i64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    fn negotiated(&self) -> Negotiated {
        self.negotiated
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn set_negotiated(&self, negotiated: Negotiated) {
        *self
            .negotiated
            .write()
            .unwrap_or_else(PoisonError::into_inner) = negotiated;
    }
}

fn with_headers(
    mut request: reqwest::RequestBuilder,
    token: Option<&str>,
    negotiated: &Negotiated,
) -> reqwest::RequestBuilder {
    if let Some(session) = &negotiated.session {
        request = request.header(SESSION_HEADER, session);
    }
    if let Some(version) = &negotiated.version {
        request = request.header(VERSION_HEADER, version);
    }
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    request
}

fn request(id: i64, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

/// What a JSON-RPC error of the server means. An error about the configuration carries a marker.
fn refusal(error: &Value) -> McpError {
    let message = error.get("message").and_then(Value::as_str);
    let message = message.unwrap_or("the server reported an error").to_owned();
    let marker = error
        .get("data")
        .and_then(|data| data.get(EXTENSION))
        .and_then(Value::as_str);
    let is_about_params = error.get("code").and_then(Value::as_i64) == Some(INVALID_PARAMS);
    let gap = match marker.filter(|_| is_about_params) {
        Some("invalid") => ConfigurationGap::Invalid,
        Some("required") => ConfigurationGap::Required,
        _ => return McpError::Refused(message),
    };
    McpError::Unconfigured { gap, message }
}

/// Reads what a server wrote.
fn read(answer: &RawValue) -> Result<Value, McpError> {
    serde_json::from_str(answer.get()).map_err(|_| {
        McpError::failed(
            Breakdown::AnswerUnreadable,
            "the server's answer is not readable",
        )
    })
}

async fn checked(response: Response) -> Result<Response, McpError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    Err(match status {
        StatusCode::FORBIDDEN => McpError::Unauthorized(
            Denial::Forbidden,
            "the server denies access (403)".to_owned(),
        ),
        _ => McpError::Failed(
            Breakdown::Status(status.as_u16()),
            format!("the server answered with status {}", status.as_u16()),
        ),
    })
}
