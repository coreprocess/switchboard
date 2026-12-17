//! Reading channels through Microsoft Graph, app-only with the bot's identity and the team's resource-specific
//! consent (`ChannelMessage.Read.Group`). Throttling and server errors are retried a few times: Switchboard only
//! reads, so a retry changes nothing.

use std::sync::Arc;

use reqwest::{Client, Response, StatusCode};
use serde::de::DeserializeOwned;
use switchboard_core::azure::TokenSource;
use url::Url;

use super::{
    graph_message::{GraphMessage, GraphPage},
    http::{Retries, call_failed, read_limited, refused},
};
use crate::platform::{Fetched, PlatformError, PlatformResult};

pub const GRAPH_BASE: &str = "https://graph.microsoft.com/v1.0";
const SCOPE: &str = "https://graph.microsoft.com/.default";
const SERVICE: &str = "Graph";

pub struct Graph {
    http: Client,
    tokens: Arc<dyn TokenSource>,
    base: Url,
    retries: Retries,
}

impl Graph {
    pub fn new(http: Client, tokens: Arc<dyn TokenSource>, base: Url, retries: Retries) -> Self {
        Self {
            http,
            tokens,
            base,
            retries,
        }
    }

    /// The Graph URL of a channel; every other URL the bot's token goes to must lie within it.
    pub fn channel_url(&self, group_id: &str, channel_id: &str) -> Url {
        extended(&self.base, &["teams", group_id, "channels", channel_id])
    }

    /// Carries out a read. `Ok(Err(status))` is an answer that depends on what was asked for.
    async fn get(&self, scope: &Url, url: &Url) -> PlatformResult<Result<Response, StatusCode>> {
        if !within(scope, url) {
            return Err(PlatformError::failed("Graph URL outside the channel"));
        }
        let mut attempt = 0;
        loop {
            let token = self.tokens.token(SCOPE).await.map_err(|error| {
                tracing::warn!(%error, "no token for Graph");
                PlatformError::failed("Switchboard could not sign in to Microsoft Graph")
            })?;
            let sent = self.http.get(url.clone()).bearer_auth(token).send().await;
            let retry = attempt < self.retries.count;
            let response = match sent {
                Ok(response) if retry && is_transient(response.status()) => Some(response),
                Err(_) if retry => None,
                Err(error) => return Err(call_failed(SERVICE, error)),
                Ok(response) => {
                    return match response.status() {
                        // the only reason Graph refuses channel reads to the bot: the team's consent is missing
                        StatusCode::FORBIDDEN => Err(PlatformError::ReadDenied),
                        status if status.is_success() => Ok(Ok(response)),
                        status => Ok(Err(status)),
                    };
                }
            };
            self.retries.wait(attempt, response.as_ref()).await;
            attempt += 1;
        }
    }

    async fn json<T: DeserializeOwned>(
        &self,
        scope: &Url,
        url: &Url,
    ) -> PlatformResult<Result<T, StatusCode>> {
        match self.get(scope, url).await? {
            Ok(response) => response
                .json()
                .await
                .map(Ok)
                .map_err(|error| call_failed(SERVICE, error)),
            Err(status) => Ok(Err(status)),
        }
    }

    pub async fn page(&self, scope: &Url, url: &Url) -> PlatformResult<GraphPage> {
        self.json(scope, url)
            .await?
            .map_err(|status| refused(SERVICE, status))
    }

    /// One message; `None` when there is none at this URL.
    pub async fn message(&self, scope: &Url, url: &Url) -> PlatformResult<Option<GraphMessage>> {
        match self.json(scope, url).await? {
            Ok(message) => Ok(Some(message)),
            Err(StatusCode::NOT_FOUND | StatusCode::BAD_REQUEST) => Ok(None),
            Err(status) => Err(refused(SERVICE, status)),
        }
    }

    pub async fn bytes(&self, scope: &Url, url: &Url, max_bytes: usize) -> PlatformResult<Fetched> {
        let response = self
            .get(scope, url)
            .await?
            .map_err(|status| refused(SERVICE, status))?;
        read_limited(SERVICE, response, max_bytes).await
    }
}

fn is_transient(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::TOO_MANY_REQUESTS
            | StatusCode::INTERNAL_SERVER_ERROR
            | StatusCode::BAD_GATEWAY
            | StatusCode::SERVICE_UNAVAILABLE
            | StatusCode::GATEWAY_TIMEOUT
    )
}

/// A URL with more path segments.
pub fn extended(url: &Url, segments: &[&str]) -> Url {
    let mut url = url.clone();
    if let Ok(mut path) = url.path_segments_mut() {
        path.pop_if_empty().extend(segments);
    }
    url
}

/// Whether a URL lies within the channel's Graph URL: same origin, no credentials, and the channel's path segments
/// first. Segments are compared decoded (Graph writes channel IDs unencoded in its own URLs, such as image
/// sources), and a segment that decodes to a separator or a dot segment is refused, so nothing encoded can lead out
/// of the channel. Cursors and image references come from Graph's answers and from agents.
pub fn within(scope: &Url, url: &Url) -> bool {
    if url.origin() != scope.origin() || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    match (decoded_segments(scope), decoded_segments(url)) {
        (Some(base), Some(path)) => path.len() > base.len() && path.starts_with(&base),
        _ => false,
    }
}

/// `None` when a segment hides a separator or a dot segment.
fn decoded_segments(url: &Url) -> Option<Vec<String>> {
    url.path()
        .split('/')
        .filter(|segment| !segment.is_empty())
        .map(|segment| {
            let decoded = percent_decoded(segment)?;
            let hidden = decoded.contains(['/', '\\']) || decoded == "." || decoded == "..";
            (!hidden).then_some(decoded)
        })
        .collect()
}

/// `None` for broken escapes and text that is not UTF-8.
fn percent_decoded(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, tail @ ..] = rest {
        if *first != b'%' {
            bytes.push(*first);
            rest = tail;
            continue;
        }
        let digits = std::str::from_utf8(tail.get(..2)?).ok()?;
        if !digits.bytes().all(|digit| digit.is_ascii_hexdigit()) {
            return None;
        }
        bytes.push(u8::from_str_radix(digits, 16).ok()?);
        rest = &tail[2..];
    }
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).expect("a URL")
    }

    #[test]
    fn only_urls_of_the_channel_are_read() {
        let scope = extended(
            &url(GRAPH_BASE),
            &["teams", "group", "channels", "19:ops@thread.tacv2"],
        );
        let base = "https://graph.microsoft.com/v1.0/teams/group/channels";
        let allowed = |text: &str| within(&scope, &url(text));
        assert!(allowed(&format!(
            "{base}/19:ops@thread.tacv2/messages?$top=1"
        )));
        assert!(allowed(&format!(
            "{base}/19%3Aops%40thread.tacv2/messages/1/hostedContents/a/$value"
        )));
        assert!(!allowed(&format!("{base}/19:ops@thread.tacv2")));
        assert!(!allowed(&format!("{base}/19:other@thread.tacv2/messages")));
        assert!(!allowed(&format!(
            "{base}/19:ops@thread.tacv2/../19:other@thread.tacv2/messages"
        )));
        assert!(!allowed(&format!(
            "{base}/19:ops@thread.tacv2/%2e%2e%2f19:other/messages"
        )));
        assert!(!allowed(&format!(
            "{base}/19:ops@thread.tacv2/..%5cother/messages"
        )));
        assert!(!allowed(&format!(
            "{base}/19:ops@thread.tacv2/%zz/messages"
        )));
        assert!(!allowed(
            "https://example.com/v1.0/teams/group/channels/19:ops@thread.tacv2/messages"
        ));
        assert!(!allowed(
            "https://user:pw@graph.microsoft.com/v1.0/teams/group/channels/19:ops@thread.tacv2/messages"
        ));
    }
}
