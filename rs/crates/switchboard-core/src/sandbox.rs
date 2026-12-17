//! The port to sandboxes: isolated machines agents run commands in.

use std::{collections::BTreeMap, time::Duration};

use async_trait::async_trait;

/// What a sandbox may reach.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetworkPolicy {
    Unrestricted,
    /// Only these hosts (exact names or `*.` patterns).
    Limited {
        hosts: Vec<String>,
    },
}

/// Requests to these hosts pass Switchboard's egress hook, which puts credentials into their headers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EgressHook {
    pub url: String,
    /// Sent as `Authorization: Bearer …` with every call of the hook; belongs to one sandbox.
    pub token: String,
    pub hosts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxSpec {
    pub session_id: String,
    pub network: NetworkPolicy,
    pub hook: Option<EgressHook>,
    /// Environment variables of every command.
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecOutput {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// A sandbox the provider still has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxRecord {
    pub id: String,
    pub session_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SandboxError {
    /// The sandbox is gone; its files are lost.
    #[error("the sandbox no longer exists")]
    Gone,
    #[error("there is no file {0}")]
    NoFile(String),
    #[error("the file {0} is too large")]
    TooLarge(String),
    /// The provider takes no more requests for now; worth another try.
    #[error("the sandbox provider is busy: {0}")]
    Busy(String),
    #[error("the sandbox failed: {0}")]
    Failed(String),
}

/// A provider of sandboxes. All paths are absolute; commands run with `/bin/bash` as root in `/workspace`.
#[async_trait]
pub trait SandboxProvider: Send + Sync {
    /// Whether [`SandboxSpec::hook`] works here. Without it, `env` must carry real secrets.
    fn supports_egress_hook(&self) -> bool;

    /// Creates and starts a sandbox and returns its ID.
    async fn create(&self, spec: &SandboxSpec) -> Result<String, SandboxError>;

    /// Resumes the sandbox if it is suspended; returns once it takes commands.
    async fn ensure_running(&self, id: &str) -> Result<(), SandboxError>;

    /// Runs a short command (at most 50 seconds) and waits for it.
    async fn exec(
        &self,
        id: &str,
        command: &str,
        timeout: Duration,
    ) -> Result<ExecOutput, SandboxError>;

    /// Reads a file of at most `limit` bytes; a larger one is an error and never in memory as a whole.
    async fn read_file(&self, id: &str, path: &str, limit: usize) -> Result<Vec<u8>, SandboxError>;

    /// Writes a file, creating its directories.
    async fn write_file(&self, id: &str, path: &str, content: &[u8]) -> Result<(), SandboxError>;

    /// Stops the sandbox but keeps its memory and files; does nothing when it is suspended already.
    async fn suspend(&self, id: &str) -> Result<(), SandboxError>;

    /// Deletes the sandbox; a sandbox that is gone already counts as deleted.
    async fn delete(&self, id: &str) -> Result<(), SandboxError>;

    /// All sandboxes Switchboard created, so that forgotten ones can be deleted.
    async fn list(&self) -> Result<Vec<SandboxRecord>, SandboxError>;
}
