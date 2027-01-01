//! A sandbox as one agent works in it: with a shell and a working directory of its own, and its messages' files.

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use switchboard_core::{
    Error, Result as CoreResult,
    sandbox::{ExecOutput, SandboxError},
    service::SandboxFiles,
};
use switchboard_sandbox::shell::{Disk, ShellOutput};
use tokio_util::sync::CancellationToken;

use super::{
    Note, Visit, WORKSPACE, Workspace, WorkspaceError, access::env_file, file_path, home_of,
    patiently, shell_word,
};
use crate::{
    crew::Member,
    flow::{Flow, Halt},
};

pub(crate) struct Desk {
    workspace: Arc<Workspace>,
    agent_id: String,
    home: String,
}

/// What a tool has to know about the sandbox it works in, for as long as it does.
pub(crate) struct Ready<'a> {
    _visit: Visit<'a>,
    /// The sandbox took the place of an older one just now.
    pub is_replaced: bool,
    /// What the model has to know about its memory files.
    pub notes: Vec<Note>,
}

impl Member {
    pub async fn desk(&self) -> Flow<Desk> {
        let worker = self.engine().db.worker(&self.id).await?;
        let worker = worker.ok_or(Halt::Gone)?;
        Ok(Desk {
            workspace: self.crew.workspace(&worker.sandbox_of),
            home: home_of(&worker.sandbox_of, &worker.id),
            agent_id: worker.id,
        })
    }
}

impl Desk {
    /// Makes sure that the sandbox runs, follows the setups and has the agent's files and the newest memory. Tools
    /// work in it while they hold the answer.
    pub async fn ready(&self) -> Result<Ready<'_>, WorkspaceError> {
        let visit = self.workspace.visit();
        let equipment = self
            .workspace
            .engine
            .equipment(&self.workspace.owner_id)
            .await?;
        let is_replaced = self
            .workspace
            .prepare(&self.agent_id, &self.home, &equipment)
            .await?;
        self.place_files().await?;
        let notes = self.workspace.pull_memory(equipment.mounts).await?;
        Ok(Ready {
            _visit: visit,
            is_replaced,
            notes,
        })
    }

    /// Runs a command of the model in the agent's own shell.
    pub async fn run(
        &self,
        command: &str,
        timeout: Duration,
        output_limit: usize,
        cancel: &CancellationToken,
    ) -> Result<ShellOutput, WorkspaceError> {
        let command = format!("{}\n{command}", self.prelude());
        self.workspace
            .run(&self.agent_id, &command, timeout, output_limit, cancel)
            .await
    }

    /// Runs a command of the model in a sandbox that could not be made ready, without any file in it: the way that is
    /// left when its disk is full.
    pub async fn run_directly(
        &self,
        command: &str,
        timeout: Duration,
        output_limit: usize,
        cancel: &CancellationToken,
    ) -> Result<ShellOutput, WorkspaceError> {
        let command = format!("{}\n{command}", self.prelude());
        self.workspace
            .run_directly(&command, timeout, output_limit, cancel)
            .await
    }

    /// The disk of the sandbox, when the sandbox is there and says that it is full.
    pub async fn full_disk(&self) -> Option<Disk> {
        self.workspace.full_disk().await
    }

    /// Gives the sandbox up, with its files and for everyone who works in it; the next call starts in a new one.
    pub async fn replace_sandbox(&self) -> Result<(), WorkspaceError> {
        self.workspace.replace().await
    }

    /// Brings a shell in line with what it cannot know: a new one begins in the owner's directory, and an older one
    /// has the variables of its time.
    fn prelude(&self) -> String {
        let env = env_file();
        let mut prelude = format!("[ -r {env} ] && . {env}");
        if self.home != WORKSPACE {
            let home = shell_word(&self.home);
            prelude.push_str(&format!(
                "; [ \"${{SWITCHBOARD_HOME-}}\" = {home} ] || {{ cd {home} && export SWITCHBOARD_HOME={home}; }}"
            ));
        }
        prelude
    }

    pub async fn restart_shell(&self) -> Result<(), WorkspaceError> {
        self.workspace.restart_shell(&self.agent_id).await
    }

    /// Runs a short command of Switchboard itself.
    pub async fn exec(&self, command: &str) -> Result<ExecOutput, WorkspaceError> {
        self.workspace.exec(command).await
    }

    /// Reads a file of at most `limit` bytes.
    pub async fn read_file(&self, path: &str, limit: usize) -> Result<Vec<u8>, WorkspaceError> {
        self.workspace.read_file(path, limit).await
    }

    pub async fn write_file(&self, path: &str, content: &[u8]) -> Result<(), WorkspaceError> {
        self.workspace.write_file(path, content).await
    }

    /// Stores what a tool changed in the memory; returns what the model has to know about it.
    pub async fn push_memory(&self) -> Result<Vec<Note>, WorkspaceError> {
        let equipment = self
            .workspace
            .engine
            .equipment(&self.workspace.owner_id)
            .await?;
        self.workspace
            .push_memory(equipment.mounts, &self.agent_id)
            .await
    }

    /// Relative paths start at the agent's working directory; `.` and `..` are resolved.
    pub fn absolute(&self, path: &str) -> String {
        absolute(&self.home, path)
    }

    /// Writes the files of the agent's messages the sandbox does not have yet.
    async fn place_files(&self) -> Result<(), WorkspaceError> {
        let workspace = &self.workspace;
        let sandbox_id = workspace.id().await?;
        // a call that runs at the same time must not find half a file
        let _placing = workspace.placing.lock().await;
        let db = &workspace.engine.db;
        for file in db.missing_files(&self.agent_id, &sandbox_id).await? {
            let Some((_, content)) = db.file(&file.id).await? else {
                continue;
            };
            let path = file_path(&file.id, &file.name);
            let sandboxes = &workspace.engine.sandboxes;
            let written = patiently(|| sandboxes.write_file(&sandbox_id, &path, &content)).await;
            workspace.seen(&sandbox_id, written).await?;
            db.set_file_placed(&self.agent_id, &file.id, &sandbox_id)
                .await?;
        }
        Ok(())
    }
}

#[async_trait]
impl SandboxFiles for Desk {
    async fn read(&self, path: &str, limit: usize) -> CoreResult<Vec<u8>> {
        let path = self.absolute(path);
        let read = async {
            let _ready = self.ready().await?;
            self.read_file(&path, limit).await
        };
        read.await.map_err(|error| match error {
            WorkspaceError::Internal(error) => error,
            WorkspaceError::Sandbox(SandboxError::NoFile(_)) => {
                Error::invalid(format!("there is no file {path} in the sandbox"))
            }
            WorkspaceError::Sandbox(SandboxError::TooLarge(_)) => {
                Error::invalid(format!("{path} has more than {limit} bytes"))
            }
            WorkspaceError::Sandbox(error) => Error::invalid(error.to_string()),
        })
    }
}

fn absolute(home: &str, path: &str) -> String {
    let full = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("{home}/{path}")
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in full.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    format!("/{}", parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_resolved() {
        assert_eq!(absolute("/workspace", "a/b.md"), "/workspace/a/b.md");
        assert_eq!(
            absolute("/workspace/agents/x", "a.md"),
            "/workspace/agents/x/a.md"
        );
        assert_eq!(
            absolute("/workspace", "../mnt/memory/x.md"),
            "/mnt/memory/x.md"
        );
        assert_eq!(absolute("/workspace", "/../../etc"), "/etc");
    }
}
