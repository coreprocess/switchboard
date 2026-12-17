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
    sse::Parser,
    vault::{Credential, CredentialAuth},
};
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
    next_id: AtomicI64,
}

/// What a request came to.
enum Answer {
    Result(Value),
    /// The server forgot the session; the request was not carried out.
    SessionLost,
}

impl McpHttp {
    /// Opens a session with the server, with the credential the vaults hold for it.
    pub(crate) async fn connect(
        &self,
        url: &str,
        vault_ids: &[String],
    ) -> Result<McpConnection, McpError> {
        let credential = self
            .db
            .credential_for_server(vault_ids, url)
            .await
            .map_err(|error| McpError::Failed(error.to_string()))?;
        let connection = McpConnection {
            client: self.clone(),
            url: url.to_owned(),
            credential,
            negotiated: RwLock::default(),
            next_id: AtomicI64::new(1),
        };
        connection.initialize().await?;
        Ok(connection)
    }
}

impl McpConnection {
    async fn initialize(&self) -> Result<(), McpError> {
        tokio::time::timeout(SETUP_TIMEOUT, self.start_session())
            .await
            .map_err(|_| too_slow())?
    }

    async fn start_session(&self) -> Result<(), McpError> {
        self.set_negotiated(Negotiated::default());
        let params = json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": {"name": CLIENT_NAME, "version": env!("CARGO_PKG_VERSION")},
        });
        let id = self.next_id();
        let response = self.post(&request(id, "initialize", params)).await?;
        let session = response
            .headers()
            .get(SESSION_HEADER)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let result = self.read_answer(response, id).await?;
        let version = result
            .get("protocolVersion")
            .and_then(Value::as_str)
            .map(str::to_owned);
        self.set_negotiated(Negotiated { session, version });
        self.notify("notifications/initialized", json!({})).await
    }

    pub async fn tools(&self) -> Result<Vec<McpTool>, McpError> {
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

    /// Ends the session with the server; many servers hold memory for it.
    pub async fn close(&self) {
        if self.negotiated().session.is_none() {
            return;
        }
        let Ok(token) = self.bearer(None).await else {
            return;
        };
        let request = self.with_headers(self.client.http.delete(&self.url), token.as_deref());
        if let Err(error) = request.timeout(Duration::from_secs(5)).send().await {
            tracing::debug!(error = describe(&error), "an MCP session was not closed");
        }
    }

    /// Sends a request and waits for its answer, once more in a new session when the server forgot the old one.
    async fn request(
        &self,
        method: &str,
        params: Value,
        account: Option<&str>,
        timeout: Duration,
    ) -> Result<Value, McpError> {
        for _ in 0..2 {
            let id = self.next_id();
            let body = request(id, method, params.clone());
            let answer = tokio::time::timeout(timeout, self.attempt(id, &body, account));
            match answer.await.map_err(|_| too_slow())?? {
                Answer::Result(value) => return Ok(value),
                Answer::SessionLost => self.initialize().await?,
            }
        }
        Err(McpError::Failed(
            "the server keeps forgetting its session".to_owned(),
        ))
    }

    async fn attempt(
        &self,
        id: i64,
        body: &Value,
        account: Option<&str>,
    ) -> Result<Answer, McpError> {
        let response = self.send(body, account).await?;
        if response.status() == StatusCode::NOT_FOUND && self.negotiated().session.is_some() {
            return Ok(Answer::SessionLost);
        }
        let response = checked(response).await?;
        self.read_answer(response, id).await.map(Answer::Result)
    }

    async fn notify(&self, method: &str, params: Value) -> Result<(), McpError> {
        let body = json!({"jsonrpc": "2.0", "method": method, "params": params});
        self.post(&body).await.map(drop)
    }

    async fn post(&self, body: &Value) -> Result<Response, McpError> {
        checked(self.send(body, None).await?).await
    }

    /// Sends a message; when the server refuses the access token, once more with a fresh one.
    async fn send(&self, body: &Value, account: Option<&str>) -> Result<Response, McpError> {
        let token = self.bearer(account).await?;
        let response = self.send_with(body, token.as_deref()).await?;
        if response.status() != StatusCode::UNAUTHORIZED {
            return Ok(response);
        }
        let (Some(credential), Some(token)) = (&self.credential, token) else {
            return Err(McpError::Unauthorized(
                "the server wants a sign-in, and the session's vaults hold no credential for it"
                    .to_owned(),
            ));
        };
        let renewed = self.client.renewed_bearer(credential, account, &token);
        let token = renewed.await?;
        let response = self.send_with(body, Some(&token)).await?;
        if response.status() == StatusCode::UNAUTHORIZED {
            return Err(McpError::Unauthorized(format!(
                "the server refuses the credential '{}'",
                credential.display_name
            )));
        }
        Ok(response)
    }

    async fn send_with(&self, body: &Value, token: Option<&str>) -> Result<Response, McpError> {
        let request = self
            .client
            .http
            .post(&self.url)
            .json(body)
            .header(header::ACCEPT, "application/json, text/event-stream");
        self.with_headers(request, token)
            .send()
            .await
            .map_err(|error| McpError::Failed(describe(&error)))
    }

    fn with_headers(
        &self,
        mut request: reqwest::RequestBuilder,
        token: Option<&str>,
    ) -> reqwest::RequestBuilder {
        let Negotiated { session, version } = self.negotiated();
        if let Some(session) = session {
            request = request.header(SESSION_HEADER, session);
        }
        if let Some(version) = version {
            request = request.header(VERSION_HEADER, version);
        }
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        request
    }

    async fn bearer(&self, account: Option<&str>) -> Result<Option<String>, McpError> {
        match &self.credential {
            Some(credential) => self.client.bearer(credential, account).await.map(Some),
            None => Ok(None),
        }
    }

    /// The answer to request `id`, out of a JSON body or an event stream.
    async fn read_answer(&self, response: Response, id: i64) -> Result<Value, McpError> {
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
                if let Some(result) = self.take_message(&event, id).await {
                    return result;
                }
            }
        }
        let text = String::from_utf8_lossy(&body);
        self.take_message(&text, id).await.unwrap_or_else(|| {
            Err(McpError::Failed(
                "the server ended the connection without an answer".to_owned(),
            ))
        })
    }

    /// Looks at a message of the server: the answer to request `id` is returned, the server's own requests are
    /// answered, everything else is passed over.
    async fn take_message(&self, text: &str, id: i64) -> Option<Result<Value, McpError>> {
        let message: Value = serde_json::from_str(text).ok()?;
        if let Some(method) = message.get("method").and_then(Value::as_str) {
            if let Some(request_id) = message.get("id") {
                self.answer_server(request_id, method).await;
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

    async fn answer_server(&self, id: &Value, method: &str) {
        let body = if method == "ping" {
            json!({"jsonrpc": "2.0", "id": id, "result": {}})
        } else {
            json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "not supported"}})
        };
        if let Err(error) = self.post(&body).await {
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
