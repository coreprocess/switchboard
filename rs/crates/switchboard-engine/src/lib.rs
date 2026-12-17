//! The agent loop: everything between a message to a session and the agent's answer.
//!
//! A session is run by the pod that holds its lease. Nothing about a run is kept only in memory: what to do next
//! follows from the open tool calls and the last message of each thread, so any pod can go on where another stopped.

mod advisor;
mod calls;
mod compaction;
pub mod egress;
mod files;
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

use std::sync::Arc;

use switchboard_core::{id::random_token, model::Models, sandbox::SandboxProvider};
use switchboard_db::{Db, wake::Wake};

use crate::mcp::McpHttp;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EngineConfig {
    /// Where sandboxes' egress proxies reach `POST /hooks/egress`. Without it, sessions whose vaults hold
    /// environment variables get no sandbox from a provider that supports the hook.
    pub egress_hook_url: Option<String>,
}

/// The engine of one pod. Cheap to clone.
#[derive(Clone)]
pub struct Engine {
    db: Db,
    wake: Wake,
    models: Arc<dyn Models>,
    sandboxes: Arc<dyn SandboxProvider>,
    mcp: McpHttp,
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
        config: EngineConfig,
    ) -> Self {
        Self {
            mcp: McpHttp::new(db.clone()),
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
