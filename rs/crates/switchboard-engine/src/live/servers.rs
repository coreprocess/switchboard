//! The connections to the MCP servers of one environment that a crew uses.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use futures::future::try_join_all;
use serde_json::value::RawValue;
use switchboard_core::{
    Result, Timestamp, credential::Credential, environment::McpServer, event::ProblemKind,
    mcp_configuration::is_required, text::clip,
};
use switchboard_db::Db;
use tokio::sync::Mutex as AsyncMutex;

use crate::mcp::{
    Breakdown, Cause, ConfigurationGap, McpConnection, McpError, McpHttp, McpTool, Sends,
};

/// What is said of a server that declares it and has no configuration, in place of words of the server.
const OFFERS_NOTHING: &str = "it offers nothing without one";
/// How long the reason of a server that is not available may be, in characters: enough for a sentence and a trace
/// ID. Most of it is somebody else's text (the server's error, an authorization server's description, GitHub's
/// message, a value of an unreadable answer), which may be as long as an answer may be, and none of them is
/// trusted with that much of what an agent is told, of its record and of its log.
pub(super) const MAX_REASON_CHARS: usize = 500;

#[derive(Clone)]
pub(crate) struct ConnectedServer {
    pub connection: Arc<McpConnection>,
    pub tools: Arc<Vec<McpTool>>,
}

/// A server without a connection. Who has been told of it is no part of this: every agent's own log knows what it
/// was shown (`Facts`), since the agents of a crew share the connections.
#[derive(Clone)]
pub(crate) struct FailedServer {
    /// Its text is not bounded: whatever is said of the failure comes from `reason`.
    error: McpError,
    at: Instant,
}

impl FailedServer {
    /// Why the server is not available, in words for the agent and for the readers of its log, at a length that
    /// does not depend on what anybody else wrote.
    pub fn reason(&self) -> String {
        clip(&self.error.to_string(), MAX_REASON_CHARS)
    }

    /// As what the readers of an agent's log are shown the failure, and what tells it from another failure.
    pub fn failure(&self) -> (ProblemKind, Cause) {
        let kind = match self.error {
            McpError::Unauthorized(..) => ProblemKind::McpAuthenticationFailed,
            _ => ProblemKind::McpConnectionFailed,
        };
        (kind, self.error.cause())
    }
}

pub(crate) type ServerState = std::result::Result<ConnectedServer, FailedServer>;

/// What a connection was opened with: the credential and its last change, and the revision of the configuration the
/// environment's workspace keeps for the server.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stamp {
    credential: Option<(String, Timestamp)>,
    configuration: Option<i64>,
}

struct Known {
    state: ServerState,
    stamp: Stamp,
}

impl Known {
    /// Whether this still says how the server is reached with a credential and a configuration of this stamp.
    fn is_current(&self, stamp: &Stamp, retry_after: Duration) -> bool {
        self.stamp == *stamp
            && match &self.state {
                Ok(_) => true,
                Err(failed) => failed.at.elapsed() <= retry_after,
            }
    }
}

pub(crate) struct Servers {
    db: Db,
    client: McpHttp,
    environment_id: String,
    /// How long a server that failed is left alone.
    retry_after: Duration,
    /// By URL. Each server has a lock of its own, so that a slow one holds up nobody who needs another.
    known: Mutex<HashMap<String, Arc<AsyncMutex<Option<Known>>>>>,
}

impl Servers {
    pub fn new(db: Db, client: McpHttp, environment_id: String, retry_after: Duration) -> Self {
        Self {
            db,
            client,
            environment_id,
            retry_after,
            known: Mutex::default(),
        }
    }

    /// The state of each server, in the same order. Servers without a connection are connected now, and so are those
    /// whose credential or configuration changed: a pod follows a new configuration before its next call.
    pub async fn connect(&self, servers: &[McpServer]) -> Result<Vec<ServerState>> {
        let states = servers.iter().map(|server| self.state(&server.url));
        try_join_all(states).await
    }

    async fn state(&self, url: &str) -> Result<ServerState> {
        let slot = {
            let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
            Arc::clone(known.entry(url.to_owned()).or_default())
        };
        let mut slot = slot.lock().await;
        let credential = self.credential(url).await?;
        let stamp = Stamp {
            credential: stamp_of(credential.as_ref()),
            configuration: self.configuration_revision(url).await?,
        };
        let current = slot
            .take()
            .filter(|known| known.is_current(&stamp, self.retry_after));
        let known = match current {
            Some(known) => slot.insert(known),
            None => slot.insert(self.open(url, credential).await?),
        };
        Ok(known.state.clone())
    }

    /// Takes note that the server refused a call for its configuration: it needs one now, or cannot read the one it
    /// gets any more, so it is not what this connection was opened with. From the next step on the server counts as
    /// failed, which is told, shown and tried again like any failure.
    pub async fn refused_for_configuration(
        &self,
        url: &str,
        connection: &Arc<McpConnection>,
        error: McpError,
    ) {
        let slot = {
            let known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
            known.get(url).cloned()
        };
        let Some(slot) = slot else { return };
        let mut slot = slot.lock().await;
        let Some(known) = slot.as_mut() else { return };
        // somebody else may have opened another connection meanwhile, which says how the server is now
        let is_this =
            matches!(&known.state, Ok(connected) if Arc::ptr_eq(&connected.connection, connection));
        if is_this {
            known.state = Err(FailedServer {
                error,
                at: Instant::now(),
            });
        }
    }

    async fn credential(&self, url: &str) -> Result<Option<Credential>> {
        self.db
            .credential_for_server(&self.environment_id, url)
            .await
    }

    async fn configuration_revision(&self, url: &str) -> Result<Option<i64>> {
        self.db
            .mcp_configuration_revision(&self.environment_id, url)
            .await
    }

    /// Opens a connection whose requests carry the configuration as it is now, and lists the tools it gives. A server
    /// that declares to offer nothing without a configuration, and has none, is not asked: its empty lists would
    /// make it look like a server that works and has no tools.
    async fn open(&self, url: &str, credential: Option<Credential>) -> Result<Known> {
        let stored = self
            .db
            .mcp_configuration_for(&self.environment_id, url)
            .await?;
        let configuration = stored.as_ref().map(|stored| stored.revision);
        let mut stamp = Stamp {
            credential: stamp_of(credential.as_ref()),
            configuration,
        };
        let connected = async {
            let sends = match &stored {
                Some(stored) => Sends::Value(read_value(&stored.value)?),
                None => Sends::Nothing,
            };
            let connection = self.client.connect_with(url, credential, sends).await?;
            let declared = connection.declared_configuration();
            if stored.is_none() && declared.as_ref().is_some_and(is_required) {
                return Err(McpError::Unconfigured {
                    gap: ConfigurationGap::Required,
                    message: OFFERS_NOTHING.to_owned(),
                });
            }
            let tools = Arc::new(connection.tools().await?);
            Ok(ConnectedServer { connection, tools })
        };
        let state = match connected.await {
            Ok(connected) => Ok(connected),
            Err(error) => {
                // the failure may have marked the credential as unusable
                stamp.credential = stamp_of(self.credential(url).await?.as_ref());
                Err(FailedServer {
                    error,
                    at: Instant::now(),
                })
            }
        };
        Ok(Known { state, stamp })
    }
}

/// The configuration as requests carry it: the text the server returned when it checked it, unread.
fn read_value(text: &str) -> std::result::Result<Arc<RawValue>, McpError> {
    let value: Box<RawValue> = serde_json::from_str(text).map_err(|_| {
        McpError::failed(
            Breakdown::StoredConfiguration,
            "the stored configuration of the server is not JSON",
        )
    })?;
    Ok(Arc::from(value))
}

fn stamp_of(credential: Option<&Credential>) -> Option<(String, Timestamp)> {
    credential.map(|credential| (credential.id.clone(), credential.updated_at))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reason_of(words: &str) -> String {
        let failed = FailedServer {
            error: McpError::Refused(words.to_owned()),
            at: Instant::now(),
        };
        failed.reason()
    }

    #[test]
    fn the_reason_of_a_failure_has_a_length_nobody_else_decides() {
        let fits = "x".repeat(MAX_REASON_CHARS);
        assert_eq!(reason_of(&fits), fits);
        // one more, and the last place says that something is missing
        let cut = format!("{}…", "x".repeat(MAX_REASON_CHARS - 1));
        assert_eq!(reason_of(&format!("{fits}x")), cut);
        // the length counts characters, and none is cut in two
        let wide = "ä€😀".repeat(MAX_REASON_CHARS / 3 + 1);
        assert_eq!(wide.chars().count(), MAX_REASON_CHARS + 1);
        let kept: String = wide.chars().take(MAX_REASON_CHARS - 1).collect();
        assert_eq!(reason_of(&wide), format!("{kept}…"));
        assert_eq!(reason_of(&wide).chars().count(), MAX_REASON_CHARS);
        let fits: String = wide.chars().take(MAX_REASON_CHARS).collect();
        assert_eq!(reason_of(&fits), fits);
        // whatever the length of what a server wrote
        let endless = "x".repeat(300_000);
        assert_eq!(reason_of(&endless), cut);
    }
}
