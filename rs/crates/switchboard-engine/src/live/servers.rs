//! The connections to the MCP servers of one environment that a crew uses.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use futures::future::try_join_all;
use switchboard_core::{Result, Timestamp, credential::Credential, environment::McpServer};
use switchboard_db::Db;
use tokio::sync::Mutex as AsyncMutex;

use crate::mcp::{McpConnection, McpError, McpHttp, McpTool};

/// How long a server that failed is left alone.
const RETRY_AFTER: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub(crate) struct ConnectedServer {
    pub connection: Arc<McpConnection>,
    pub tools: Arc<Vec<McpTool>>,
}

#[derive(Clone)]
pub(crate) struct FailedServer {
    pub error: McpError,
    /// Nobody has been told about this failure yet.
    pub is_news: bool,
    at: Instant,
}

pub(crate) type ServerState = std::result::Result<ConnectedServer, FailedServer>;

/// The credential a connection was opened with, and its last change.
type Stamp = Option<(String, Timestamp)>;

struct Known {
    state: ServerState,
    stamp: Stamp,
}

impl Known {
    /// Whether this still says how the server is reached with a credential of this stamp.
    fn is_current(&self, stamp: &Stamp) -> bool {
        self.stamp == *stamp
            && match &self.state {
                Ok(_) => true,
                Err(failed) => failed.at.elapsed() <= RETRY_AFTER,
            }
    }
}

pub(crate) struct Servers {
    db: Db,
    client: McpHttp,
    environment_id: String,
    /// By URL. Each server has a lock of its own, so that a slow one holds up nobody who needs another.
    known: Mutex<HashMap<String, Arc<AsyncMutex<Option<Known>>>>>,
}

impl Servers {
    pub fn new(db: Db, client: McpHttp, environment_id: String) -> Self {
        Self {
            db,
            client,
            environment_id,
            known: Mutex::default(),
        }
    }

    /// The state of each server, in the same order. Servers without a connection are connected now, and so are those
    /// whose credential changed.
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
        let stamp = stamp_of(credential.as_ref());
        let known = match slot.take().filter(|known| known.is_current(&stamp)) {
            Some(known) => slot.insert(known),
            None => slot.insert(self.open(url, credential, stamp).await?),
        };
        let seen = known.state.clone();
        if let Err(failed) = &mut known.state {
            failed.is_news = false;
        }
        Ok(seen)
    }

    async fn credential(&self, url: &str) -> Result<Option<Credential>> {
        self.db
            .credential_for_server(&self.environment_id, url)
            .await
    }

    async fn open(&self, url: &str, credential: Option<Credential>, stamp: Stamp) -> Result<Known> {
        let connected = async {
            let connection = self.client.connect(url, credential).await?;
            let tools = Arc::new(connection.tools().await?);
            Ok(ConnectedServer { connection, tools })
        };
        Ok(match connected.await {
            Ok(connected) => Known {
                state: Ok(connected),
                stamp,
            },
            Err(error) => Known {
                state: Err(FailedServer {
                    error,
                    is_news: true,
                    at: Instant::now(),
                }),
                // the failure may have marked the credential as unusable
                stamp: stamp_of(self.credential(url).await?.as_ref()),
            },
        })
    }
}

fn stamp_of(credential: Option<&Credential>) -> Stamp {
    credential.map(|credential| (credential.id.clone(), credential.updated_at))
}
