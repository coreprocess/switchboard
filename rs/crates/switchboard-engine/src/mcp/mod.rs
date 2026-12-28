//! Calls of MCP servers (Streamable HTTP). Switchboard makes them itself: the sandbox never sees a server's
//! credential.

mod cause;
pub mod configuring;
mod connection;
mod content;
mod credentials;
pub mod oauth;
#[cfg(feature = "testing")]
pub mod testing;

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use switchboard_core::azure::TokenSource;
use switchboard_db::Db;

use crate::github::GithubApps;

pub use cause::{
    Breakdown, Cause, Denial, GithubFailure, OauthError, Renewal, TokenRefusal, Transport,
};
pub(crate) use connection::{McpConnection, McpTool, Sends};
pub(crate) use content::tool_result;

/// Switchboard names itself to servers without saying where it runs.
const CLIENT_NAME: &str = "switchboard";
/// How long a connection that nobody uses is kept for the next request. Servers close idle connections by
/// themselves, some after five seconds, and a request that takes such a connection at that moment fails with a
/// connection that broke. So the client gives a connection up before a server does.
const IDLE_CONNECTION: Duration = Duration::from_secs(4);

/// What went wrong with a server. The text of each is for people and may hold what the server or somebody else wrote;
/// what stays the same from one try to the next is the `cause`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum McpError {
    /// The server wants a sign-in, or refuses the one it gets.
    #[error("{1}")]
    Unauthorized(Denial, String),
    /// The server could not be reached, or broke off. Whether a call had effects is unknown.
    #[error("{1}")]
    Failed(Breakdown, String),
    /// The server answered that it does not do this.
    #[error("{0}")]
    Refused(String),
    /// The server answered that it cannot work with the configuration the request carried, or without one.
    #[error("{gap}: {message}")]
    Unconfigured {
        gap: ConfigurationGap,
        /// What the server says about it.
        message: String,
    },
    #[error("the call was cancelled")]
    Cancelled,
}

impl McpError {
    /// What stays of a failure from one try to the next, so that it can be told from another one. No text of the
    /// failure is part of it. A server that waits for its configuration says so in words of its own, or Switchboard
    /// says it in its place: what it waits for is the same.
    pub(crate) fn cause(&self) -> Cause {
        match self {
            Self::Unauthorized(denial, _) => Cause::Unauthorized(*denial),
            Self::Failed(breakdown, _) => Cause::Failed(*breakdown),
            Self::Refused(_) => Cause::Refused,
            Self::Unconfigured { gap, .. } => Cause::Unconfigured(*gap),
            Self::Cancelled => Cause::Cancelled,
        }
    }

    /// A failure that Switchboard describes in its own words.
    pub(crate) fn failed(breakdown: Breakdown, words: &str) -> Self {
        Self::Failed(breakdown, words.to_owned())
    }

    /// A request that brought no answer from the server.
    fn unanswered(error: &reqwest::Error) -> Self {
        let transport = transport(error);
        Self::failed(Breakdown::Transport(transport), transport.words())
    }

    fn too_slow() -> Self {
        let transport = Transport::TooSlow;
        Self::failed(Breakdown::Transport(transport), transport.words())
    }
}

/// What is wrong with the configuration a request carried, as the server marks it (`spec/mcp-configuration.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigurationGap {
    /// The server cannot read the configuration.
    Invalid,
    /// The server offers nothing without a configuration, and there is none.
    Required,
}

impl std::fmt::Display for ConfigurationGap {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Invalid => {
                "the server cannot read its configuration, which an administrator has to renew in the web app"
            }
            Self::Required => {
                "the server needs a configuration, which an administrator sets in the web app"
            }
        })
    }
}

/// What calls of MCP servers need; shared by everything a pod runs.
#[derive(Clone)]
pub struct McpHttp {
    http: reqwest::Client,
    db: Db,
    github: GithubApps,
    azure: Arc<dyn TokenSource>,
    /// The servers that may get tokens of Switchboard's own identity, and the app registration of each.
    identity_servers: Arc<BTreeMap<String, String>>,
}

impl McpHttp {
    pub(crate) fn new(
        db: Db,
        github: GithubApps,
        azure: Arc<dyn TokenSource>,
        identity_servers: BTreeMap<String, String>,
    ) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .pool_idle_timeout(IDLE_CONNECTION)
            // a credential must not follow a redirect to another server
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(CLIENT_NAME)
            .build()
            .expect("the TLS library starts");
        Self {
            http,
            db,
            github,
            azure,
            identity_servers: Arc::new(identity_servers),
        }
    }
}

#[cfg(feature = "testing")]
impl McpHttp {
    /// The same with other tokens of GitHub Apps.
    pub(crate) fn with_github(mut self, github: GithubApps) -> Self {
        self.github = github;
        self
    }
}

/// How a request ended that brought no answer. What the libraries say about it goes to the log, without the URL,
/// whose query may hold secrets.
fn transport(error: &reqwest::Error) -> Transport {
    let mut cause = std::error::Error::source(error);
    while let Some(inner) = cause {
        tracing::debug!(cause = %inner, "a request to an MCP server failed");
        cause = inner.source();
    }
    if error.is_timeout() {
        Transport::TooSlow
    } else if error.is_connect() {
        Transport::Unreachable
    } else {
        Transport::Broke
    }
}

/// What went wrong, in words for people.
fn describe(error: &reqwest::Error) -> String {
    transport(error).words().to_owned()
}
