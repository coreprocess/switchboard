//! Calls of the data plane of one sandbox group.

use std::{sync::Arc, time::Duration};

use reqwest::{Method, StatusCode, header::ACCEPT};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;
use switchboard_core::{
    azure::{TokenError, TokenSource},
    sandbox::SandboxError,
};
use url::Url;

use super::config::GroupId;

const API_VERSION: &str = "2026-09-01-preview";
const SCOPE: &str = "https://dynamicsessions.io/.default";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

pub(super) struct Client {
    http: reqwest::Client,
    tokens: Arc<dyn TokenSource>,
    group_url: Url,
}

pub(super) enum Body<'a> {
    Empty,
    Json(&'a Value),
    Bytes(&'a [u8]),
}

pub(super) struct Call<'a> {
    pub method: Method,
    /// Below the sandbox group.
    pub path: &'a [&'a str],
    pub query: &'a [(&'a str, &'a str)],
    pub body: Body<'a>,
    pub timeout: Duration,
    /// The most an answer may have, in bytes.
    pub limit: usize,
}

pub(super) enum CallError {
    /// The service refused the call.
    Refused {
        status: StatusCode,
        code: String,
        message: String,
    },
    /// No answer; the service may have done what was asked.
    Transport(reqwest::Error),
    /// The answer has more bytes than the call allows.
    TooLarge,
    Token(TokenError),
}

impl CallError {
    /// Whether the service answered with this error code.
    pub fn is(&self, expected: &str) -> bool {
        matches!(self, Self::Refused { code, .. } if code == expected)
    }
}

impl From<CallError> for SandboxError {
    fn from(error: CallError) -> Self {
        if error.is("SandboxNotFound") {
            return Self::Gone;
        }
        let locked = error.is("ResourceLocked");
        match error {
            CallError::Refused {
                status,
                code,
                message,
            } => {
                let text = format!("{status} {code}: {message}");
                // Not 500: the service also answers so to what can never work, such as too long a command
                let passing = matches!(status.as_u16(), 408 | 429 | 502 | 503 | 504);
                if locked || passing {
                    Self::Busy(text)
                } else {
                    Self::Failed(text)
                }
            }
            // The URL names the subscription and the sandbox; it adds nothing a reader needs
            CallError::Transport(error) => {
                Self::Busy(format!("no answer: {}", error.without_url()))
            }
            CallError::TooLarge => Self::Failed("the answer is too large".to_owned()),
            CallError::Token(error) => Self::Failed(error.to_string()),
        }
    }
}

#[derive(Deserialize)]
struct ErrorBody {
    error: ErrorDetail,
}

#[derive(Deserialize)]
struct ErrorDetail {
    #[serde(default)]
    code: String,
    #[serde(default)]
    message: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page<T> {
    value: Vec<T>,
    next_link: Option<String>,
}

impl Client {
    pub fn new(
        sandbox_group: &str,
        region: &str,
        tokens: Arc<dyn TokenSource>,
    ) -> Result<Self, SandboxError> {
        let failed = |reason: String| SandboxError::Failed(reason);
        let group = GroupId::parse(sandbox_group)?;
        if region.is_empty() || !region.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
            return Err(failed(format!("'{region}' is not an Azure region")));
        }
        let mut group_url = Url::parse(&format!("https://management.{region}.azuredevcompute.io"))
            .map_err(|error| failed(error.to_string()))?;
        group_url
            .path_segments_mut()
            .map_err(|()| failed("the endpoint takes no path".to_owned()))?
            .extend([
                "subscriptions",
                group.subscription,
                "resourceGroups",
                group.resource_group,
                "sandboxGroups",
                group.name,
            ]);
        let http = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(|error| failed(error.to_string()))?;
        Ok(Self {
            http,
            tokens,
            group_url,
        })
    }

    pub async fn send(&self, call: &Call<'_>) -> Result<Vec<u8>, CallError> {
        let mut url = self.group_url.clone();
        if let Ok(mut segments) = url.path_segments_mut() {
            segments.extend(call.path);
        }
        url.query_pairs_mut()
            .append_pair("api-version", API_VERSION)
            .extend_pairs(call.query);
        self.request(call.method.clone(), url, &call.body, call)
            .await
    }

    pub async fn json<T: DeserializeOwned>(&self, call: &Call<'_>) -> Result<T, SandboxError> {
        parse(&self.send(call).await?)
    }

    /// The items of all pages.
    pub async fn pages<T: DeserializeOwned>(
        &self,
        call: &Call<'_>,
    ) -> Result<Vec<T>, SandboxError> {
        let mut page: Page<T> = self.json(call).await?;
        let mut items = page.value;
        while let Some(next) = page.next_link.filter(|link| !link.is_empty()) {
            let url = self
                .group_url
                .join(&next)
                .map_err(|error| SandboxError::Failed(format!("the next page: {error}")))?;
            // The request carries a token: it goes nowhere but to the service itself
            if url.origin() != self.group_url.origin() {
                return Err(SandboxError::Failed(
                    "the next page is on another host".to_owned(),
                ));
            }
            let body = self.request(Method::GET, url, &Body::Empty, call).await?;
            page = parse(&body)?;
            items.append(&mut page.value);
        }
        Ok(items)
    }

    async fn request(
        &self,
        method: Method,
        url: Url,
        body: &Body<'_>,
        Call { timeout, limit, .. }: &Call<'_>,
    ) -> Result<Vec<u8>, CallError> {
        let token = self.tokens.token(SCOPE).await.map_err(CallError::Token)?;
        let request = self
            .http
            .request(method, url)
            .bearer_auth(token)
            .header(ACCEPT, "application/json, application/octet-stream")
            .timeout(*timeout);
        let request = match body {
            Body::Empty => request,
            Body::Json(value) => request.json(value),
            Body::Bytes(bytes) => request.body(bytes.to_vec()),
        };
        let mut response = request.send().await.map_err(CallError::Transport)?;
        let status = response.status();
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(CallError::Transport)? {
            if body.len() + chunk.len() > *limit {
                return Err(CallError::TooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        if status.is_success() {
            return Ok(body);
        }
        let ErrorDetail { code, message } = serde_json::from_slice::<ErrorBody>(&body)
            .map(|body| body.error)
            .unwrap_or(ErrorDetail {
                code: String::new(),
                message: "without an explanation".to_owned(),
            });
        Err(CallError::Refused {
            status,
            code,
            message,
        })
    }
}

pub(super) fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T, SandboxError> {
    serde_json::from_slice(body)
        .map_err(|error| SandboxError::Failed(format!("an unexpected answer: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(status: u16, code: &str) -> SandboxError {
        CallError::Refused {
            status: StatusCode::from_u16(status).expect("a status"),
            code: code.into(),
            message: "text".into(),
        }
        .into()
    }

    #[test]
    fn only_a_missing_sandbox_is_gone() {
        assert_eq!(refused(404, "SandboxNotFound"), SandboxError::Gone);
        assert!(matches!(
            refused(404, "SandboxGroupNotFound"),
            SandboxError::Failed(_)
        ));
    }

    #[test]
    fn passing_failures_are_worth_another_try() {
        for (status, code) in [(429, ""), (503, ""), (409, "ResourceLocked")] {
            assert!(
                matches!(refused(status, code), SandboxError::Busy(_)),
                "{status}"
            );
        }
        for (status, code) in [
            (400, "InvalidRequest"),
            (500, "InternalError"),
            (403, ""),
            (409, "Other"),
        ] {
            assert!(
                matches!(refused(status, code), SandboxError::Failed(_)),
                "{status}"
            );
        }
    }
}
