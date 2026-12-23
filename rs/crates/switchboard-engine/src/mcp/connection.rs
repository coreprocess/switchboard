//! One session with one MCP server.

use std::{
    sync::{
        Arc, PoisonError, RwLock,
        atomic::{AtomicI64, Ordering},
    },
    time::Duration,
};

use futures::StreamExt;
use reqwest::{Response, StatusCode, header};
use serde::Deserialize;
use serde_json::{Value, json};
use switchboard_core::{
    credential::{Credential, CredentialAuth},
    sse::Parser,
};
use tokio::{runtime::Handle, sync::Mutex};
use tokio_util::sync::CancellationToken;

use super::{CLIENT_NAME, McpError, McpHttp, describe};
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

/// A tool as its server describes it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct McpTool {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub input_schema: Value,
}

/// What a request says about the session it belongs to; empty for the request that opens one.
#[derive(Debug, Clone, Default)]
struct Negotiated {
    session: Option<String>,
    version: Option<String>,
}

pub(crate) struct McpConnection {
    client: McpHttp,
    url: String,
    credential: Option<Credential>,
    negotiated: RwLock<Negotiated>,
    /// Held while a lost session is replaced, so that parallel calls share the new one.
    renewal: Mutex<()>,
    next_id: AtomicI64,
}

/// What a request came to.
enum Answer {
    Result(Value),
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
        let connection = McpConnection {
            client: self.clone(),
            url: url.to_owned(),
            credential,
            negotiated: RwLock::default(),
            renewal: Mutex::default(),
            next_id: AtomicI64::new(1),
        };
        tokio::time::timeout(SETUP_TIMEOUT, connection.start_session())
            .await
            .map_err(|_| too_slow())??;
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
            sent.map(drop)
                .map_err(|error| McpError::Failed(describe(&error)))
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
            .map_err(|_| too_slow())?
    }

    /// Opens a session. Other requests see it once it is ready for them.
    async fn start_session(&self) -> Result<(), McpError> {
        let none = Negotiated::default();
        let params = json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": {"name": CLIENT_NAME, "version": env!("CARGO_PKG_VERSION")},
        });
        let id = self.next_id();
        let response = self.post(&request(id, "initialize", params), &none).await?;
        let session = response
            .headers()
            .get(SESSION_HEADER)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let result = self.read_answer(response, id, &none).await?;
        let version = result
            .get("protocolVersion")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let negotiated = Negotiated { session, version };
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
                McpError::Failed(format!("the list of tools is not readable: {error}"))
            })?;
            tools.extend(page.tools);
            cursor = page.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        Ok(tools)
    }

    pub async fn call(
        self: &Arc<Self>,
        tool: &str,
        arguments: &Value,
        cancel: &CancellationToken,
    ) -> Result<Value, McpError> {
        let params = json!({"name": tool, "arguments": arguments});
        let account = match self.credential.as_ref().map(|credential| &credential.auth) {
            Some(CredentialAuth::GithubApp(app)) => Some(github::of_arguments(app, arguments)),
            _ => None,
        };
        tokio::select! {
            result = self.request("tools/call", params, account, CALL_TIMEOUT) => result,
            () = cancel.cancelled() => Err(McpError::Cancelled),
        }
    }

    /// Sends a request and waits for its answer, once more in a new session when the server forgot the old one.
    async fn request(
        self: &Arc<Self>,
        method: &str,
        params: Value,
        account: Option<&str>,
        timeout: Duration,
    ) -> Result<Value, McpError> {
        for _ in 0..2 {
            let id = self.next_id();
            let body = request(id, method, params.clone());
            let negotiated = self.negotiated();
            let attempt = self.attempt(id, &body, account, &negotiated);
            let answer = tokio::time::timeout(timeout, attempt);
            match answer.await.map_err(|_| too_slow())?? {
                Answer::Result(value) => return Ok(value),
                Answer::SessionLost => self.renew_session(&negotiated).await?,
            }
        }
        Err(McpError::Failed(
            "the server keeps forgetting its session".to_owned(),
        ))
    }

    async fn attempt(
        self: &Arc<Self>,
        id: i64,
        body: &Value,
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

    async fn post(&self, body: &Value, negotiated: &Negotiated) -> Result<Response, McpError> {
        checked(self.send(body, None, negotiated).await?).await
    }

    /// Sends a message; when the server refuses the access token, once more with a fresh one.
    async fn send(
        &self,
        body: &Value,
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
                "the server wants a sign-in, and the environment holds no credential for it"
                    .to_owned(),
            ));
        };
        let renewed = self.client.renewed_bearer(credential, account, &token);
        let token = renewed.await?;
        let response = self.send_with(body, Some(&token), negotiated).await?;
        if response.status() == StatusCode::UNAUTHORIZED {
            return Err(McpError::Unauthorized(format!(
                "the server refuses the credential '{}'",
                credential.display_name
            )));
        }
        Ok(response)
    }

    async fn send_with(
        &self,
        body: &Value,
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
            .map_err(|error| McpError::Failed(describe(&error)))
    }

    async fn bearer(&self, account: Option<&str>) -> Result<Option<String>, McpError> {
        match &self.credential {
            Some(credential) => self.client.bearer(credential, account).await.map(Some),
            None => Ok(None),
        }
    }

    /// The answer to request `id`, out of a JSON body or an event stream.
    async fn read_answer(
        &self,
        response: Response,
        id: i64,
        negotiated: &Negotiated,
    ) -> Result<Value, McpError> {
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
            let chunk = chunk.map_err(|error| McpError::Failed(describe(&error)))?;
            read += chunk.len();
            if read > MAX_ANSWER_BYTES {
                return Err(McpError::Failed(
                    "the server's answer is too large".to_owned(),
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
            Err(McpError::Failed(
                "the server ended the connection without an answer".to_owned(),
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
    ) -> Option<Result<Value, McpError>> {
        let message: Value = serde_json::from_str(text).ok()?;
        if let Some(method) = message.get("method").and_then(Value::as_str) {
            if let Some(request_id) = message.get("id") {
                self.answer_server(request_id, method, negotiated).await;
            }
            return None;
        }
        if message.get("id").and_then(Value::as_i64) != Some(id) {
            return None;
        }
        if let Some(error) = message.get("error") {
            let text = error.get("message").and_then(Value::as_str);
            return Some(Err(McpError::Refused(
                text.unwrap_or("the server reported an error").to_owned(),
            )));
        }
        Some(Ok(message.get("result").cloned().unwrap_or(Value::Null)))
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

fn too_slow() -> McpError {
    McpError::Failed("the server took too long to answer".to_owned())
}

async fn checked(response: Response) -> Result<Response, McpError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    Err(match status {
        StatusCode::FORBIDDEN => {
            McpError::Unauthorized("the server denies access (403)".to_owned())
        }
        _ => McpError::Failed(format!(
            "the server answered with status {}",
            status.as_u16()
        )),
    })
}
