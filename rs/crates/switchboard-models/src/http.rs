//! Streaming requests to the model APIs.

use std::{collections::VecDeque, future::Future, time::Duration};

use reqwest::{Client, Response, redirect};
use serde_json::Value;
use switchboard_core::{model::ModelError, sse::Parser};
use url::Url;

use crate::{
    answer::Protocol,
    failure::{self, ProviderError},
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Summaries of the reasoning arrive while a model thinks: even at the highest effort neither API was silent for more
/// than some seconds. This long means a dead connection.
pub const MAX_SILENCE: Duration = Duration::from_secs(5 * 60);

/// A client without an overall timeout: an answer may take as long as it keeps coming.
pub fn client() -> reqwest::Result<Client> {
    Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        // A redirect would carry the conversation to a place nobody configured.
        .redirect(redirect::Policy::none())
        .build()
}

pub struct Endpoint<'a> {
    pub base: &'a Url,
    pub token: &'a str,
    pub max_silence: Duration,
}

/// Sends the request and returns its stream of events once the API accepted it.
pub async fn send(
    http: &Client,
    endpoint: &Endpoint<'_>,
    protocol: &impl Protocol,
) -> Result<EventStream, ModelError> {
    let base = endpoint.base.as_str().trim_end_matches('/');
    let mut request = http
        .post(format!("{base}{}", protocol.path()))
        .bearer_auth(endpoint.token)
        .json(protocol.body());
    for (name, value) in protocol.headers() {
        request = request.header(*name, *value);
    }
    let response = within(endpoint.max_silence, request.send()).await?;
    let request_id = request_id(&response).to_owned();
    if !response.status().is_success() {
        let error = refusal(response, endpoint.max_silence, protocol).await?;
        log(&request_id, &error, "a model refused a request");
        return Err(error);
    }
    tracing::debug!(request_id, "a model accepted a request");
    Ok(EventStream {
        response,
        request_id,
        parser: Parser::default(),
        events: VecDeque::new(),
        max_silence: endpoint.max_silence,
    })
}

async fn refusal(
    response: Response,
    max_silence: Duration,
    protocol: &impl Protocol,
) -> Result<ModelError, ModelError> {
    let status = response.status();
    let headers = response.headers().clone();
    let body = within(max_silence, response.bytes()).await?;
    let json = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let error = ProviderError::from_json(&json);
    if status.is_client_error()
        && let Some(recognised) = protocol.recognise(&error)
    {
        return Ok(recognised);
    }
    Ok(failure::from_status(status, &headers, error))
}

/// The provider's ID of the request, which its support asks for.
fn request_id(response: &Response) -> &str {
    ["request-id", "x-request-id", "apim-request-id"]
        .iter()
        .find_map(|name| response.headers().get(*name)?.to_str().ok())
        .unwrap_or_default()
}

/// Notes a failure without its message, which may quote the conversation. Of a rate limit it notes what tells the
/// provider's limits apart: its name for the error and the wait it asks for.
pub fn log(request_id: &str, error: &ModelError, what: &'static str) {
    let kind = kind(error);
    let ModelError::RateLimited {
        retry_after, code, ..
    } = error
    else {
        tracing::warn!(request_id, kind, "{what}");
        return;
    };
    let retry_after_ms =
        retry_after.map(|wait| u64::try_from(wait.as_millis()).unwrap_or(u64::MAX));
    tracing::warn!(request_id, kind, code, retry_after_ms, "{what}");
}

const fn kind(error: &ModelError) -> &'static str {
    match error {
        ModelError::Overloaded => "overloaded",
        ModelError::RateLimited { .. } => "rate_limited",
        ModelError::ContextTooLong => "context_too_long",
        ModelError::StaleReasoning(_) => "stale_reasoning",
        ModelError::Unauthorized(_) => "unauthorized",
        ModelError::Invalid(_) => "invalid",
        ModelError::Failed(_) => "failed",
        ModelError::Cancelled => "cancelled",
    }
}

pub struct EventStream {
    response: Response,
    request_id: String,
    parser: Parser,
    events: VecDeque<String>,
    max_silence: Duration,
}

impl EventStream {
    /// The provider's ID of the request this answers.
    pub fn request_id(&self) -> &str {
        &self.request_id
    }

    /// The data of the next event, or nothing at the end of the stream.
    pub async fn next(&mut self) -> Result<Option<String>, ModelError> {
        while self.events.is_empty() {
            match within(self.max_silence, self.response.chunk()).await? {
                Some(bytes) => self.events.extend(self.parser.push(&bytes)),
                None => return Ok(None),
            }
        }
        Ok(self.events.pop_front())
    }
}

async fn within<T>(
    max_silence: Duration,
    work: impl Future<Output = reqwest::Result<T>>,
) -> Result<T, ModelError> {
    match tokio::time::timeout(max_silence, work).await {
        Ok(result) => result.map_err(|error| ModelError::Failed(describe(error))),
        Err(_) => Err(ModelError::Failed(format!(
            "nothing arrived for {} seconds",
            max_silence.as_secs()
        ))),
    }
}

/// The error with its causes; reqwest's own message only says that sending or reading failed.
fn describe(error: reqwest::Error) -> String {
    let error = error.without_url();
    let mut description = error.to_string();
    let mut cause = std::error::Error::source(&error);
    while let Some(error) = cause {
        description.push_str(": ");
        description.push_str(&error.to_string());
        cause = error.source();
    }
    description
}
