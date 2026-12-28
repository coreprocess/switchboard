//! Calls of MCP servers (Streamable HTTP). Switchboard makes them itself: the sandbox never sees a server's
//! credential.

mod connection;
mod content;
mod credentials;
pub mod oauth;

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use switchboard_core::azure::TokenSource;
use switchboard_db::Db;

use crate::github::GithubApps;

pub(crate) use connection::{McpConnection, McpTool};
pub(crate) use content::tool_result;

/// Switchboard names itself to servers without saying where it runs.
const CLIENT_NAME: &str = "switchboard";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum McpError {
    /// The server wants a sign-in, or refuses the one it gets.
    #[error("{0}")]
    Unauthorized(String),
    /// The server could not be reached, or broke off. Whether a call had effects is unknown.
    #[error("{0}")]
    Failed(String),
    /// The server answered that it does not do this.
    #[error("{0}")]
    Refused(String),
    #[error("the call was cancelled")]
    Cancelled,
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

/// What went wrong, in words for people. The causes go to the log, without the URL, whose query may hold secrets.
fn describe(error: &reqwest::Error) -> String {
    let mut cause = std::error::Error::source(error);
    while let Some(inner) = cause {
        tracing::debug!(cause = %inner, "a request to an MCP server failed");
        cause = inner.source();
    }
    let kind = if error.is_timeout() {
        "the server took too long to answer"
    } else if error.is_connect() {
        "the server cannot be reached"
    } else {
        "the connection to the server broke"
    };
    kind.to_owned()
}
