//! Requests to Lighttable. Links for programs are secrets: no log and no error names one.

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use bytes::Bytes;
use futures::StreamExt;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::{Method, RequestBuilder, Response, StatusCode, header, redirect::Policy};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::json;
use switchboard_core::{
    Timestamp,
    artifact::{
        Actor, Address, Artifact, ArtifactError, ArtifactResult, Artifacts, Found, Link, LinkFor,
        Listing, Manifest, Outcome, Passed, Reach, Recipient, Right,
    },
    azure::TokenSource,
    space::Person,
    text::{clip, neutralise},
};
use url::Url;

use crate::address::Addresses;

/// Says for whom Switchboard acts, as percent-encoded JSON.
const ACTING: &str = "lighttable-acting";
/// What a Lighttable that nobody signs in to takes instead of a token.
const OPEN_TOKEN: &str = "dev:service";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// Large files take minutes.
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// Every request can be made again: it does the same, or finds that it is done.
const ATTEMPTS: u32 = 3;
const PAUSE: Duration = Duration::from_millis(500);
/// As many as Lighttable takes in one request.
const PASSED_AT_ONCE: usize = 50;
const MAX_REASON_CHARS: usize = 500;
/// The longest answer that is read as JSON; a manifest may name thousands of files.
const MAX_ANSWER_BYTES: usize = 16 * 1024 * 1024;

const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

/// Where the service is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Where people reach it: the beginning of every address of an artifact.
    pub public_url: Url,
    /// Where this process reaches it, if that is somewhere else.
    pub internal_url: Option<Url>,
    /// The app registration it takes tokens for; absent only for a service on this machine that nobody signs in to.
    pub client_id: Option<String>,
}

#[derive(Debug, thiserror::Error)]
#[error("the HTTP client does not start: {0}")]
pub struct Setup(#[from] reqwest::Error);

pub struct Lighttable {
    http: reqwest::Client,
    config: Config,
    tokens: Arc<dyn TokenSource>,
    addresses: Addresses,
}

#[derive(Deserialize)]
struct List<T> {
    data: Vec<T>,
}

#[derive(Deserialize)]
struct Page {
    data: Vec<Artifact>,
    #[serde(default)]
    next: Option<String>,
    #[serde(default)]
    is_incomplete: bool,
}

#[derive(Deserialize)]
struct Failure {
    error: Reason,
}

#[derive(Deserialize)]
struct Reason {
    message: String,
}

#[derive(Deserialize)]
struct End {
    expires_at: Timestamp,
}

#[derive(Deserialize)]
struct Completed {
    version: u32,
}

#[derive(Deserialize)]
struct PassAnswer {
    id: String,
    outcome: Outcome,
    #[serde(default)]
    right: Option<Right>,
    #[serde(default)]
    artifact: Option<Artifact>,
}

fn unavailable(why: impl Into<String>) -> ArtifactError {
    ArtifactError::Unavailable(why.into())
}

/// What went wrong, without the address, which may hold a secret.
fn broken(error: &reqwest::Error) -> ArtifactError {
    unavailable(if error.is_timeout() {
        "the artifact service took too long to answer"
    } else if error.is_connect() {
        "the artifact service cannot be reached"
    } else {
        "the connection to the artifact service broke"
    })
}

fn segment(text: &str) -> String {
    utf8_percent_encode(text, SEGMENT).to_string()
}

impl Lighttable {
    pub fn new(config: Config, tokens: Arc<dyn TokenSource>) -> Result<Self, Setup> {
        let http = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .redirect(Policy::none())
            .user_agent("switchboard")
            .build()?;
        Ok(Self {
            http,
            addresses: Addresses::new(&config.public_url),
            config,
            tokens,
        })
    }

    fn base(&self) -> &Url {
        let config = &self.config;
        config.internal_url.as_ref().unwrap_or(&config.public_url)
    }

    fn address(&self, path: &str) -> ArtifactResult<Url> {
        let address = self.base().join(path);
        address.map_err(|_| unavailable("the artifact service has no valid address"))
    }

    /// A request to the API on behalf of someone; `None` for what Switchboard asks for itself.
    async fn api(
        &self,
        by: Option<&Actor>,
        method: Method,
        path: &str,
    ) -> ArtifactResult<RequestBuilder> {
        let token = match &self.config.client_id {
            None => OPEN_TOKEN.to_owned(),
            Some(client_id) => {
                let token = self.tokens.token(&format!("{client_id}/.default")).await;
                token.map_err(|error| {
                    tracing::error!(%error, "Switchboard cannot sign in to the artifact service");
                    unavailable("Switchboard cannot sign in to the artifact service")
                })?
            }
        };
        let mut request = self
            .http
            .request(method, self.address(path)?)
            .timeout(REQUEST_TIMEOUT)
            .bearer_auth(token);
        if let Some(actor) = by {
            let actor = serde_json::to_string(actor).expect("plain data becomes JSON");
            request = request.header(ACTING, segment(&actor));
        }
        Ok(request)
    }

    /// A request to a link, at the address this process reaches.
    fn on_link(&self, link: &Link, method: Method, path: &str) -> ArtifactResult<RequestBuilder> {
        let foreign = || unavailable("the artifact service gave a link that leads elsewhere");
        let url = Url::parse(&link.url).map_err(|_| foreign())?;
        if url.origin() != self.config.public_url.origin() {
            return Err(foreign());
        }
        let address = self.address(&format!("{}/{path}", url.path().trim_end_matches('/')))?;
        Ok(self.http.request(method, address).timeout(TRANSFER_TIMEOUT))
    }

    async fn call<T: DeserializeOwned>(
        &self,
        by: Option<&Actor>,
        method: Method,
        path: &str,
        body: Option<&(impl Serialize + Sync)>,
    ) -> ArtifactResult<T> {
        let request = self.api(by, method, path).await?;
        json_of(send(with_body(request, body)).await?).await
    }

    /// The same where only success matters.
    async fn order(
        &self,
        by: Option<&Actor>,
        method: Method,
        path: &str,
        body: Option<&(impl Serialize + Sync)>,
    ) -> ArtifactResult<()> {
        let request = self.api(by, method, path).await?;
        send(with_body(request, body)).await.map(drop)
    }
}

const NOTHING: Option<&()> = None;

fn with_body(request: RequestBuilder, body: Option<&impl Serialize>) -> RequestBuilder {
    match body {
        Some(body) => request.json(body),
        None => request,
    }
}

/// The answer of a request that succeeded. One that failed for a passing reason is made again.
async fn send(request: RequestBuilder) -> ArtifactResult<Response> {
    let mut pause = PAUSE;
    for _ in 1..ATTEMPTS {
        let Some(again) = request.try_clone() else {
            break;
        };
        match attempt(again).await {
            Err(ArtifactError::Unavailable(why)) => {
                tracing::warn!(
                    why,
                    "a request to the artifact service failed; it is repeated"
                );
            }
            done => return done,
        }
        tokio::time::sleep(pause).await;
        pause *= 2;
    }
    attempt(request).await
}

async fn attempt(request: RequestBuilder) -> ArtifactResult<Response> {
    let response = request.send().await.map_err(|error| broken(&error))?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    if status == StatusCode::UNAUTHORIZED {
        tracing::error!("the artifact service refuses Switchboard's identity");
        return Err(unavailable(
            "the artifact service refuses Switchboard's identity",
        ));
    }
    let is_passing = status.is_server_error()
        || status == StatusCode::TOO_MANY_REQUESTS
        || status == StatusCode::REQUEST_TIMEOUT;
    let failure = json_of::<Failure>(response).await;
    let why = failure.map_or_else(
        |_| format!("the artifact service answered with status {status}"),
        |failure| neutralise(&clip(failure.error.message.trim(), MAX_REASON_CHARS)),
    );
    Err(if is_passing {
        ArtifactError::Unavailable(why)
    } else if status == StatusCode::GONE {
        ArtifactError::Ended(why)
    } else {
        ArtifactError::Refused(why)
    })
}

/// The body, unless it has more than `limit` bytes.
async fn read(response: Response, limit: usize) -> ArtifactResult<Option<Vec<u8>>> {
    let mut content = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| broken(&error))?;
        if content.len() + chunk.len() > limit {
            return Ok(None);
        }
        content.extend_from_slice(&chunk);
    }
    Ok(Some(content))
}

async fn json_of<T: DeserializeOwned>(response: Response) -> ArtifactResult<T> {
    let content = read(response, MAX_ANSWER_BYTES).await?;
    let content = content.ok_or_else(|| unavailable("the artifact service answered too much"))?;
    serde_json::from_slice(&content).map_err(|error| {
        tracing::warn!(%error, "an answer of the artifact service could not be read");
        unavailable("the artifact service gave an answer Switchboard does not understand")
    })
}

fn of_artifact(id: &str, rest: &str) -> String {
    format!("/v1/artifacts/{}{rest}", segment(id))
}

fn of_file(path: &str) -> String {
    let segments: Vec<String> = path.split('/').map(segment).collect();
    format!("files/{}", segments.join("/"))
}

#[async_trait]
impl Artifacts for Lighttable {
    fn addresses(&self, text: &str) -> Vec<Address> {
        self.addresses.find(text)
    }

    async fn list(&self, by: &Actor, text: &str) -> ArtifactResult<Listing> {
        let path = format!("/v1/artifacts?q={}", segment(text));
        let page: Page = self.call(Some(by), Method::GET, &path, NOTHING).await?;
        Ok(Listing {
            has_more: page.next.is_some(),
            is_incomplete: page.is_incomplete,
            artifacts: page.data,
        })
    }

    async fn get(&self, by: &Actor, id: &str) -> ArtifactResult<Artifact> {
        self.call(Some(by), Method::GET, &of_artifact(id, ""), NOTHING)
            .await
    }

    async fn create(
        &self,
        by: &Actor,
        title: &str,
        keep_hours: Option<u32>,
        key: &str,
    ) -> ArtifactResult<Artifact> {
        let new = json!({"title": title, "keep_hours": keep_hours, "key": key});
        self.call(Some(by), Method::POST, "/v1/artifacts", Some(&new))
            .await
    }

    async fn rename(&self, by: &Actor, id: &str, title: &str) -> ArtifactResult<()> {
        let change = json!({"title": title});
        self.order(Some(by), Method::PATCH, &of_artifact(id, ""), Some(&change))
            .await
    }

    async fn extend(&self, by: &Actor, id: &str, hours: Option<u32>) -> ArtifactResult<Timestamp> {
        let path = of_artifact(id, "/extend");
        let extension = json!({"hours": hours});
        let end: End = self
            .call(Some(by), Method::POST, &path, Some(&extension))
            .await?;
        Ok(end.expires_at)
    }

    async fn delete(&self, by: &Actor, id: &str) -> ArtifactResult<()> {
        let path = of_artifact(id, "");
        match self.order(Some(by), Method::DELETE, &path, NOTHING).await {
            // also after an answer that was lost on its way
            Err(ArtifactError::Ended(_)) => Ok(()),
            done => done,
        }
    }

    async fn share(
        &self,
        by: &Actor,
        id: &str,
        with: &Recipient,
        right: Option<Right>,
        crew_name: Option<&str>,
    ) -> ArtifactResult<()> {
        let mut grant = serde_json::to_value(with).expect("plain data becomes JSON");
        let Some(right) = right else {
            let field = |name: &str| segment(grant[name].as_str().unwrap_or_default());
            let query = format!("/grants?kind={}&id={}", field("kind"), field("id"));
            let path = of_artifact(id, &query);
            return self.order(Some(by), Method::DELETE, &path, NOTHING).await;
        };
        grant["right"] = right.name().into();
        grant["name"] = crew_name.into();
        let path = of_artifact(id, "/grants");
        self.order(Some(by), Method::PUT, &path, Some(&grant)).await
    }

    async fn find(&self, by: &Actor, text: &str) -> ArtifactResult<Found> {
        let path = format!("/v1/directory?q={}", segment(text));
        self.call(Some(by), Method::GET, &path, NOTHING).await
    }

    async fn link(&self, by: &Actor, id: &str, link_for: &LinkFor) -> ArtifactResult<Link> {
        let path = of_artifact(id, "/links");
        self.call(Some(by), Method::POST, &path, Some(link_for))
            .await
    }

    async fn manifest(&self, link: &Link) -> ArtifactResult<Manifest> {
        json_of(send(self.on_link(link, Method::GET, "manifest.json")?).await?).await
    }

    async fn read_file(&self, link: &Link, path: &str, limit: usize) -> ArtifactResult<Vec<u8>> {
        let response = send(self.on_link(link, Method::GET, &of_file(path))?).await?;
        let content = read(response, limit).await?;
        content
            .ok_or_else(|| ArtifactError::Refused(format!("the file has more than {limit} bytes")))
    }

    async fn write_file(&self, link: &Link, path: &str, content: Vec<u8>) -> ArtifactResult<()> {
        let request = self
            .on_link(link, Method::PUT, &of_file(path))?
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .body(Bytes::from(content));
        send(request).await.map(drop)
    }

    async fn complete(&self, link: &Link, files: usize, bytes: u64) -> ArtifactResult<u32> {
        let request = self
            .on_link(link, Method::POST, "complete")?
            .json(&json!({"files": files, "bytes": bytes}));
        let completed: Completed = json_of(send(request).await?).await?;
        Ok(completed.version)
    }

    async fn pass(
        &self,
        sender: &Person,
        crew_id: &str,
        crew_name: &str,
        addresses: &[Address],
    ) -> ArtifactResult<Vec<Passed>> {
        let by = Actor::Person(sender.clone());
        let path = format!("/v1/crews/{}/passes", segment(crew_id));
        let mut passed = Vec::with_capacity(addresses.len());
        for some in addresses.chunks(PASSED_AT_ONCE) {
            let message = json!({"crew_name": crew_name, "artifacts": some});
            let answers: List<PassAnswer> = self
                .call(Some(&by), Method::POST, &path, Some(&message))
                .await?;
            passed.extend(some.iter().map(|address| {
                let answer = answers.data.iter().find(|answer| answer.id == address.id);
                let given =
                    answer.and_then(|answer| Some((answer.right?, answer.artifact.clone()?)));
                let outcome = answer.map_or(Outcome::Unavailable, |answer| answer.outcome);
                Passed {
                    address: address.clone(),
                    outcome,
                    given: given.filter(|_| outcome == Outcome::Given),
                }
            }));
        }
        Ok(passed)
    }

    async fn reach(
        &self,
        by: &Actor,
        ids: &[String],
        people: &[String],
        groups: &[String],
    ) -> ArtifactResult<Vec<Reach>> {
        let audience = json!({"artifacts": ids, "people": people, "groups": groups});
        let list: List<Reach> = self
            .call(Some(by), Method::POST, "/v1/reach", Some(&audience))
            .await?;
        Ok(list.data)
    }

    async fn forget_crew(&self, crew_id: &str) -> ArtifactResult<()> {
        let path = format!("/v1/crews/{}", segment(crew_id));
        self.order(None, Method::DELETE, &path, NOTHING).await
    }
}
