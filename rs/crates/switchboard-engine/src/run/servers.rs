//! The connections to MCP servers one run of a session uses.

use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use futures::future::join_all;
use switchboard_core::agent::McpServer;
use tokio::sync::Mutex;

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

pub(crate) type ServerState = Result<ConnectedServer, FailedServer>;

pub(crate) struct Servers {
    client: McpHttp,
    vault_ids: Vec<String>,
    /// By URL: subagents often use the same servers as the agent that starts them.
    known: Mutex<HashMap<String, ServerState>>,
}

impl Servers {
    pub fn new(client: McpHttp, vault_ids: Vec<String>) -> Self {
        Self {
            client,
            vault_ids,
            known: Mutex::default(),
        }
    }

    /// The state of each server, in the same order; servers that are not connected yet are connected now.
    pub async fn connect(&self, servers: &[McpServer]) -> Vec<ServerState> {
        let mut known = self.known.lock().await;
        let missing: Vec<&McpServer> = servers
            .iter()
            .filter(|server| match known.get(&server.url) {
                None => true,
                Some(Ok(_)) => false,
                Some(Err(failed)) => failed.at.elapsed() > RETRY_AFTER,
            })
            .collect();
        let opened = join_all(missing.iter().map(|server| self.open(&server.url))).await;
        for (server, opened) in missing.into_iter().zip(opened) {
            let was_failed = matches!(known.get(&server.url), Some(Err(_)));
            let state = opened.map_err(|error| FailedServer {
                error,
                is_news: !was_failed,
                at: Instant::now(),
            });
            known.insert(server.url.clone(), state);
        }
        servers
            .iter()
            .filter_map(|server| {
                let state = known.get_mut(&server.url)?;
                let seen = state.clone();
                if let Err(failed) = state {
                    failed.is_news = false;
                }
                Some(seen)
            })
            .collect()
    }

    pub async fn close(&self) {
        let known = self.known.lock().await;
        let connections = known.values().filter_map(|state| state.as_ref().ok());
        join_all(connections.map(|server| server.connection.close())).await;
    }

    async fn open(&self, url: &str) -> Result<ConnectedServer, McpError> {
        let connection = self.client.connect(url, &self.vault_ids).await?;
        let tools = connection.tools().await?;
        Ok(ConnectedServer {
            connection: Arc::new(connection),
            tools: Arc::new(tools),
        })
    }
}
