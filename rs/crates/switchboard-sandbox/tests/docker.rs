//! The Docker provider and the shell against the local Docker.

mod support;

use std::process::{Command, Stdio};

use switchboard_core::{id::random_token, sandbox::SandboxProvider};
use switchboard_sandbox::docker::{DockerConfig, DockerSandboxes};

/// Has bash, GNU coreutils and util-linux, which is all the shell needs. `SANDBOX_TEST_IMAGE` names another one.
const IMAGE: &str = "ubuntu:24.04";

fn docker_is_missing() -> bool {
    let missing = !Command::new("docker")
        .args(["version", "--format", "{{.Server.Version}}"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    if missing {
        eprintln!("SKIPPED: no running Docker on this machine");
    }
    missing
}

/// Containers of one test, removed when it ends, however it ends.
struct Containers(String);

impl Containers {
    fn provider(&self) -> DockerSandboxes {
        DockerSandboxes::new(DockerConfig {
            image: std::env::var("SANDBOX_TEST_IMAGE").unwrap_or_else(|_| IMAGE.to_owned()),
            owner: self.0.clone(),
        })
    }
}

impl Drop for Containers {
    fn drop(&mut self) {
        let remove = "docker ps --all --quiet --filter \"label=switchboard.owner=$1\" | xargs --no-run-if-empty docker rm --force";
        let _ = Command::new("sh")
            .args(["-c", remove, "sh", &self.0])
            .stdout(Stdio::null())
            .status();
    }
}

#[tokio::test]
async fn the_provider_keeps_its_contract() {
    if docker_is_missing() {
        return;
    }
    let containers = Containers(format!("test-{}", random_token(12)));
    let provider = containers.provider();
    let id = provider
        .create(&support::spec("agent_docker"))
        .await
        .expect("a container");
    support::check_provider(&provider, &id, "agent_docker").await;
    let paused = Command::new("docker").args(["pause", &id]).status();
    assert!(paused.expect("docker runs").success());
    support::check_waking(&provider, &id).await;
    support::check_gone(&provider, &id).await;
    assert_eq!(provider.list().await, Ok(Vec::new()));
}

#[tokio::test]
async fn the_shell_runs_commands() {
    if docker_is_missing() {
        return;
    }
    let containers = Containers(format!("test-{}", random_token(12)));
    let provider = containers.provider();
    let id = provider
        .create(&support::spec("agent_shell"))
        .await
        .expect("a container");
    support::check_shell(&provider, &id).await;
    support::check_flaky_provider(&provider, &id).await;
}
