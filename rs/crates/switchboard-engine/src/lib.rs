//! The agent loop: everything between a message to an agent and what it does.
//!
//! A crew is run by the pod that holds its lease. Nothing about a run is kept only in memory: what to do next follows
//! from the open tool calls, the unread messages and the last message of each agent's transcript, so any pod can go on
//! where another stopped.

mod calls;
pub mod check;
mod compaction;
mod crew;
pub mod egress;
mod files;
mod flow;
mod github;
mod housekeeping;
mod inbox;
mod live;
pub mod mcp;
mod media;
mod model_call;
mod passing;
mod platform;
mod record;
mod retry;
mod runner;
mod service;
mod tools;
mod transcript;
mod turn;
mod workspace;

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use switchboard_core::{
    artifact::Artifacts, azure::TokenSource, id::random_token, model::Models,
    sandbox::SandboxProvider,
};
use switchboard_db::{Db, wake::Wake};

use crate::{github::GithubApps, mcp::McpHttp};

/// Stand-ins for what the engine reaches outside, for tests.
#[cfg(feature = "testing")]
pub mod testing {
    pub use crate::github::fake as github;
}

/// How long an agent waits for the calls of one answer before it goes on without their results.
const CALL_GRACE: Duration = Duration::from_secs(60);
const MCP_RETRY: Duration = Duration::from_secs(60);
/// How long a request is sent again to a model whose provider limits its rate or is overloaded.
const MODEL_PATIENCE: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineConfig {
    /// Where people reach the web app, for the links agents pass on.
    pub public_url: String,
    /// Where sandboxes' egress proxies reach `POST /hooks/egress`. Without it, agents whose environments hold
    /// variables with secrets get no sandbox from a provider that supports the hook.
    pub egress_hook_url: Option<String>,
    /// The MCP servers that may get tokens of Switchboard's own identity: their addresses, and the client ID of the
    /// app registration each takes tokens for.
    pub mcp_identity_servers: BTreeMap<String, String>,
    /// How often a loop may come back at most.
    pub min_loop_minutes: u32,
    /// The time zone agents are told the time in and loops follow, unless they name another one.
    pub timezone: String,
    /// How long an agent waits for its tool calls before it goes on without their results.
    pub call_grace: Duration,
    /// How long an MCP server that failed is left alone before it is asked again.
    pub mcp_retry: Duration,
    /// How long a request is sent again to a model whose provider limits its rate or is overloaded, before the agent
    /// is blocked.
    pub model_patience: Duration,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            public_url: "http://localhost".to_owned(),
            egress_hook_url: None,
            mcp_identity_servers: BTreeMap::new(),
            min_loop_minutes: 1,
            timezone: "UTC".to_owned(),
            call_grace: CALL_GRACE,
            mcp_retry: MCP_RETRY,
            model_patience: MODEL_PATIENCE,
        }
    }
}

/// The engine of one pod. Cheap to clone.
#[derive(Clone)]
pub struct Engine {
    db: Db,
    wake: Wake,
    models: Arc<dyn Models>,
    sandboxes: Arc<dyn SandboxProvider>,
    /// The service that keeps artifacts, if there is one.
    artifacts: Option<Arc<dyn Artifacts>>,
    mcp: McpHttp,
    github: GithubApps,
    config: Arc<EngineConfig>,
    /// Names this pod as the holder of leases; new with every start.
    owner: Arc<str>,
}

impl Engine {
    pub fn new(
        db: Db,
        wake: Wake,
        models: Arc<dyn Models>,
        sandboxes: Arc<dyn SandboxProvider>,
        azure: Arc<dyn TokenSource>,
        config: EngineConfig,
    ) -> Self {
        let github = GithubApps::new(Arc::clone(&azure));
        let identity_servers = config.mcp_identity_servers.clone();
        Self {
            mcp: McpHttp::new(db.clone(), github.clone(), azure, identity_servers),
            github,
            db,
            wake,
            models,
            sandboxes,
            artifacts: None,
            config: Arc::new(config),
            owner: random_token(24).into(),
        }
    }

    /// Offers agents the tools for artifacts, and lets crews use those whose addresses people send them.
    #[must_use]
    pub fn with_artifacts(mut self, artifacts: Option<Arc<dyn Artifacts>>) -> Self {
        self.artifacts = artifacts;
        self
    }

    /// Puts one stand-in at this address in the place of GitHub and of every Key Vault.
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn with_github_at(mut self, address: &str) -> Self {
        self.github = self.github.with_stand_in(address);
        self.mcp = self.mcp.with_github(self.github.clone());
        self
    }

    /// Signing in to MCP servers.
    pub const fn mcp(&self) -> &McpHttp {
        &self.mcp
    }
}
