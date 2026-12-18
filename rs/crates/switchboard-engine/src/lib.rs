//! The agent loop: everything between a message to a session and the agent's answer.
//!
//! A session is run by the pod that holds its lease. Nothing about a run is kept only in memory: what to do next
//! follows from the open tool calls and the last message of each thread, so any pod can go on where another stopped.

mod advisor;
mod calls;
mod check;
mod compaction;
pub mod egress;
mod files;
mod github;
pub mod mcp;
mod media;
mod model_call;
mod prompt;
mod resolve;
mod run;
mod runner;
mod service;
mod subagents;
mod toolbox;
mod tools;
mod transcript;
mod workspace;

use std::{collections::BTreeMap, sync::Arc};

use switchboard_core::{
    azure::TokenSource, id::random_token, model::Models, sandbox::SandboxProvider,
};
use switchboard_db::{Db, wake::Wake};

use crate::{github::GithubApps, mcp::McpHttp};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EngineConfig {
    /// Where sandboxes' egress proxies reach `POST /hooks/egress`. Without it, sessions whose vaults hold
    /// environment variables get no sandbox from a provider that supports the hook.
    pub egress_hook_url: Option<String>,
    /// The MCP servers that may get tokens of Switchboard's own identity: their addresses, and the client ID of the
    /// app registration each takes tokens for.
    pub mcp_identity_servers: BTreeMap<String, String>,
}

/// The engine of one pod. Cheap to clone.
#[derive(Clone)]
pub struct Engine {
    db: Db,
    wake: Wake,
    models: Arc<dyn Models>,
    sandboxes: Arc<dyn SandboxProvider>,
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
            config: Arc::new(config),
            owner: random_token(24).into(),
        }
    }

    /// Signing in to MCP servers.
    pub const fn mcp(&self) -> &McpHttp {
        &self.mcp
    }
}
