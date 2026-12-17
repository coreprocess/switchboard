//! Calls to Microsoft's services: waiting between retries, and bodies of limited size.

use std::time::Duration;

use futures::StreamExt;
use reqwest::{Client, Response, StatusCode, header::RETRY_AFTER};

use crate::platform::{Fetched, PlatformError, PlatformResult};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const TIMEOUT: Duration = Duration::from_secs(60);
/// A longer `Retry-After` is cut short: someone waits for the answer.
const MAX_RETRY_WAIT: Duration = Duration::from_secs(30);

pub fn client() -> reqwest::Result<Client> {
    Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(TIMEOUT)
        .build()
}

/// How often a call is repeated, and the first wait when the service names none; it doubles with every retry.
#[derive(Debug, Clone, Copy)]
pub struct Retries {
    pub count: u32,
    pub delay: Duration,
}

impl Default for Retries {
    fn default() -> Self {
        Self {
            count: 3,
            delay: Duration::from_secs(1),
        }
    }
}

impl Retries {
    /// Waits before the next attempt: what the service asks for (`Retry-After` in seconds), else longer each time.
    pub async fn wait(self, attempt: u32, response: Option<&Response>) {
        let asked = response
            .and_then(|response| response.headers().get(RETRY_AFTER))
            .and_then(|value| value.to_str().ok())
            .and_then(|text| text.trim().parse().ok())
            .map(Duration::from_secs);
        let wait = asked.unwrap_or_else(|| self.delay * 2_u32.saturating_pow(attempt));
        tokio::time::sleep(wait.min(MAX_RETRY_WAIT)).await;
    }
}

/// An error of the HTTP client as people may read it: without the address, which can carry IDs.
pub fn call_failed(service: &str, error: reqwest::Error) -> PlatformError {
    PlatformError::Failed(format!("{service}: {}", error.without_url()))
}

/// What a status that is no success means. Sign-in, permissions and limits can be back in order later; what else the
/// service refuses about a request stays refused.
pub fn refused(service: &str, status: StatusCode) -> PlatformError {
    let text = format!("{service}: HTTP {}", status.as_u16());
    let may_pass = matches!(
        status,
        StatusCode::UNAUTHORIZED
            | StatusCode::FORBIDDEN
            | StatusCode::REQUEST_TIMEOUT
            | StatusCode::PRECONDITION_FAILED
            | StatusCode::TOO_MANY_REQUESTS
    );
    if status.is_client_error() && !may_pass {
        return PlatformError::Rejected(text);
    }
    PlatformError::Failed(text)
}

/// Reads a body of at most `max_bytes`.
pub async fn read_limited(
    service: &str,
    response: Response,
    max_bytes: usize,
) -> PlatformResult<Fetched> {
    let media_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .map(|value| value.trim().to_owned());
    let mut data = Vec::new();
    let mut chunks = response.bytes_stream();
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk.map_err(|error| call_failed(service, error))?;
        if data.len() + chunk.len() > max_bytes {
            return Err(PlatformError::TooLarge);
        }
        data.extend_from_slice(&chunk);
    }
    Ok(Fetched { data, media_type })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_some_refusals_last() {
        for status in [400, 404, 413] {
            let status = StatusCode::from_u16(status).expect("a status");
            let error = refused("Teams", status);
            assert!(matches!(error, PlatformError::Rejected(_)), "{status}");
        }
        for status in [401, 403, 408, 412, 429, 500, 502, 503, 504] {
            let status = StatusCode::from_u16(status).expect("a status");
            let error = refused("Teams", status);
            assert!(matches!(error, PlatformError::Failed(_)), "{status}");
        }
    }
}
