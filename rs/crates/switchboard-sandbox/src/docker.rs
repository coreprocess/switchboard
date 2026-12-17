//! Sandboxes as containers of the local Docker, through its command line. For development only: the network is not
//! limited, and credentials are in the containers as they are.

use std::{
    process::{Output, Stdio},
    time::{Duration, Instant},
};

use async_trait::async_trait;
use switchboard_core::sandbox::{
    ExecOutput, NetworkPolicy, SandboxError, SandboxProvider, SandboxRecord, SandboxSpec,
};
use tokio::{io::AsyncWriteExt, process::Command};

use crate::command::{bounded, check_time};

const OWNER_LABEL: &str = "switchboard.owner";
const SESSION_LABEL: &str = "switchboard.session";

/// The exit code by which [`DockerSandboxes::read_file`]'s script says that there is no such file.
const NO_FILE: i32 = 44;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockerConfig {
    pub image: String,
    /// Marks the containers of this installation, like the same field of the Azure provider.
    pub owner: String,
}

impl Default for DockerConfig {
    /// The image built from `sandbox/`.
    fn default() -> Self {
        Self {
            image: "switchboard-sandbox".to_owned(),
            owner: "switchboard".to_owned(),
        }
    }
}

pub struct DockerSandboxes {
    config: DockerConfig,
}

impl DockerSandboxes {
    pub fn new(config: DockerConfig) -> Self {
        Self { config }
    }
}

/// Runs a script in the container; its arguments are `$1` and following.
async fn script(
    id: &str,
    script: &str,
    argument: &str,
    stdin: &[u8],
) -> Result<Output, SandboxError> {
    let mut command = docker(&[
        "exec",
        "-i",
        id,
        "/bin/bash",
        "-c",
        script,
        "bash",
        argument,
    ]);
    let output = run(&mut command, stdin).await?;
    daemon_error(&output)?;
    Ok(output)
}

fn docker(arguments: &[&str]) -> Command {
    let mut command = Command::new("docker");
    command.args(arguments);
    command
}

async fn run(command: &mut Command, stdin: &[u8]) -> Result<Output, SandboxError> {
    let failed = |error: std::io::Error| SandboxError::Failed(format!("docker: {error}"));
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(failed)?;
    let pipe = child.stdin.take();
    let write = async {
        if let Some(mut pipe) = pipe {
            // A command that ends without reading its input closes the pipe; its exit code says what happened
            let _ = pipe.write_all(stdin).await;
        }
    };
    let ((), output) = tokio::join!(write, child.wait_with_output());
    output.map_err(failed)
}

/// The standard output of a command of Docker itself.
async fn text(arguments: &[&str]) -> Result<String, SandboxError> {
    checked(run(&mut docker(arguments), &[]).await?)
}

fn checked(output: Output) -> Result<String, SandboxError> {
    daemon_error(&output)?;
    if !output.status.success() {
        let reason = String::from_utf8_lossy(&output.stderr);
        return Err(SandboxError::Failed(format!("docker: {}", reason.trim())));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Tells Docker's own failures from those of a command in the container.
fn daemon_error(output: &Output) -> Result<(), SandboxError> {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let Some(reason) = stderr.trim().strip_prefix("Error response from daemon: ") else {
        return Ok(());
    };
    if output.status.success() {
        return Ok(());
    }
    if reason.starts_with("No such container") {
        return Err(SandboxError::Gone);
    }
    Err(SandboxError::Failed(format!("docker: {reason}")))
}

#[async_trait]
impl SandboxProvider for DockerSandboxes {
    fn supports_egress_hook(&self) -> bool {
        false
    }

    async fn create(&self, spec: &SandboxSpec) -> Result<String, SandboxError> {
        if spec.hook.is_some() {
            return Err(SandboxError::Failed(
                "Docker sandboxes have no egress hook".to_owned(),
            ));
        }
        if spec.network != NetworkPolicy::Unrestricted {
            tracing::warn!(
                "Docker sandboxes do not limit the network; this one reaches every host"
            );
        }
        let owner = format!("{OWNER_LABEL}={}", self.config.owner);
        let session = format!("{SESSION_LABEL}={}", spec.session_id);
        // `--init` takes care of the processes commands leave behind
        let mut command = docker(&[
            "run", "--detach", "--init", "--label", &owner, "--label", &session,
        ]);
        for (name, value) in &spec.env {
            // Without its value, which Docker takes from its own environment: arguments are visible to everyone
            command.args(["--env", name]).env(name, value);
        }
        command.args([&self.config.image, "sleep", "infinity"]);
        checked(run(&mut command, &[]).await?)
    }

    async fn ensure_running(&self, id: &str) -> Result<(), SandboxError> {
        let state = text(&["container", "inspect", "--format", "{{.State.Status}}", id]).await?;
        match state.as_str() {
            "running" => Ok(()),
            "paused" => text(&["unpause", id]).await.map(drop),
            _ => text(&["start", id]).await.map(drop),
        }
    }

    async fn exec(
        &self,
        id: &str,
        command: &str,
        timeout: Duration,
    ) -> Result<ExecOutput, SandboxError> {
        let started = Instant::now();
        let output = script(id, &bounded(command, timeout), "", &[]).await?;
        // Without an exit code the docker command itself was killed
        let exit_code = output.status.code().unwrap_or(-1);
        check_time(exit_code, started.elapsed(), timeout)?;
        Ok(ExecOutput {
            exit_code,
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }

    async fn read_file(&self, id: &str, path: &str, limit: usize) -> Result<Vec<u8>, SandboxError> {
        let beyond = limit.saturating_add(1);
        let read = format!("[ -e \"$1\" ] || exit {NO_FILE}; head -c {beyond} -- \"$1\"");
        let output = script(id, &read, path, &[]).await?;
        if output.status.code() == Some(NO_FILE) {
            return Err(SandboxError::NoFile(path.to_owned()));
        }
        if !output.status.success() {
            let reason = String::from_utf8_lossy(&output.stderr);
            return Err(SandboxError::Failed(reason.trim().to_owned()));
        }
        if output.stdout.len() > limit {
            return Err(SandboxError::TooLarge(path.to_owned()));
        }
        Ok(output.stdout)
    }

    async fn write_file(&self, id: &str, path: &str, content: &[u8]) -> Result<(), SandboxError> {
        let write = r#"mkdir -p -- "$(dirname -- "$1")" && cat >"$1""#;
        checked(script(id, write, path, content).await?).map(drop)
    }

    async fn suspend(&self, id: &str) -> Result<(), SandboxError> {
        let state = text(&["container", "inspect", "--format", "{{.State.Status}}", id]).await?;
        if state != "running" {
            return Ok(());
        }
        text(&["pause", id]).await.map(drop)
    }

    async fn delete(&self, id: &str) -> Result<(), SandboxError> {
        match text(&["rm", "--force", "--volumes", id]).await {
            Err(SandboxError::Gone) => Ok(()),
            result => result.map(drop),
        }
    }

    async fn list(&self) -> Result<Vec<SandboxRecord>, SandboxError> {
        let filter = format!("label={OWNER_LABEL}={}", self.config.owner);
        let format = format!("{{{{.ID}}}} {{{{.Label \"{SESSION_LABEL}\"}}}}");
        let lines = text(&[
            "ps",
            "--all",
            "--no-trunc",
            "--filter",
            &filter,
            "--format",
            &format,
        ])
        .await?;
        Ok(lines
            .lines()
            .filter_map(|line| line.split_once(' '))
            .map(|(id, session_id)| SandboxRecord {
                id: id.to_owned(),
                session_id: session_id.to_owned(),
            })
            .collect())
    }
}
