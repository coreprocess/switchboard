//! The Docker provider and the shell against the local Docker.

mod support;

use std::{
    process::{Command, Stdio},
    time::Duration,
};

use switchboard_core::{
    id::random_token,
    sandbox::{SandboxError, SandboxProvider},
};
use switchboard_sandbox::{
    docker::{DockerConfig, DockerSandboxes},
    shell::{Shell, ShellOutput},
};
use tokio_util::sync::CancellationToken;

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
            image: image(),
            owner: self.0.clone(),
        })
    }
}

fn image() -> String {
    std::env::var("SANDBOX_TEST_IMAGE").unwrap_or_else(|_| IMAGE.to_owned())
}

/// A container of the test's own whose `/tmp`, where the shell keeps its files, is a small disk. The provider takes
/// its name for the ID. Stopped, and with that removed, when the test ends.
struct SmallDisk(&'static str);

impl SmallDisk {
    fn start(name: &'static str, disk: &str) -> Self {
        let docker = |arguments: &[&str]| {
            let status = Command::new("docker")
                .args(arguments)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            status.expect("docker runs").success()
        };
        // what a run that was cut off left; its name is free once it is removed
        docker(&["stop", name]);
        for _ in 0..100 {
            if !docker(&["container", "inspect", name]) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let tmp = format!("/tmp:rw,{disk}");
        let image = image();
        let run = [
            "run", "--detach", "--rm", "--init", "--name", name, "--tmpfs", &tmp, &image, "sleep",
            "infinity",
        ];
        assert!(docker(&run), "no container {name}");
        Self(name)
    }
}

impl Drop for SmallDisk {
    fn drop(&mut self) {
        let _ = Command::new("docker")
            .args(["stop", "--time", "1", self.0])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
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
    support::check_full_disk(&provider, &id).await;
}

/// How the small disk under `/tmp` is filled.
struct Filling {
    /// Leaves nothing free, in `/tmp/fill`, and tries to change the state of the shell.
    fill: &'static str,
    /// Gives back room for the file of a command, but less than a command may count on.
    nearly: &'static str,
}

/// On a disk that is full indeed, commands run without files, and in the ordinary way again when there is room. So
/// none of the scripts may need a file, and what the sandbox says about its disk is true.
async fn check_full_disk(provider: &DockerSandboxes, id: &str, filling: &Filling) {
    const LIMIT: usize = 10_000;
    let shell = Shell::new(provider, id, LIMIT);
    let cancel = CancellationToken::new();
    let run_for = |command: &'static str, seconds: u64| {
        let (shell, cancel) = (&shell, &cancel);
        async move {
            let timeout = Duration::from_secs(seconds);
            let output = shell.run("real", command, timeout, cancel).await;
            output.unwrap_or_else(|error| panic!("{command}: {error}"))
        }
    };
    let run = |command: &'static str| run_for(command, 60);
    // ran without files, and its output says that the disk is full
    let is_limited = |output: &ShellOutput| {
        assert!(output.direct && output.output_path.is_none(), "{output:?}");
        assert_eq!(
            (output.exit_code, output.output.as_str()),
            (Some(3), "/workspace\nkept: no\nerr\n")
        );
        assert!(output.disk.is_some_and(|disk| disk.is_full()), "{output:?}");
    };

    let disk = shell.disk().await.expect("an answer");
    assert!(disk.is_some_and(|disk| !disk.is_full()), "{disk:?}");
    let roomy = run("cd /tmp; export KEPT=yes; echo roomy").await;
    assert!(!roomy.direct && roomy.output == "roomy\n", "{roomy:?}");

    // the command that fills the disk cannot leave its exit code, and says why
    let filled = run(filling.fill).await;
    assert!(!filled.direct && !filled.timed_out, "{filled:?}");
    assert_eq!(filled.exit_code, None, "{filled:?}");
    assert!(filled.disk.is_some_and(|disk| disk.is_full()), "{filled:?}");
    assert!(
        filled.output.starts_with("filling\n") && filled.output.ends_with("the disk is full]"),
        "{filled:?}"
    );
    let disk = shell.disk().await.expect("an answer");
    assert!(disk.is_some_and(|disk| disk.is_full()), "{disk:?}");
    let refused = provider.write_file(id, "/tmp/new/file", b"content").await;
    let Err(SandboxError::Failed(reason)) = refused else {
        panic!("a full disk takes no file: {refused:?}");
    };
    assert!(reason.contains("No space left on device"), "{reason}");

    // the file of the command is refused, and the sandbox says why
    let see = "pwd; echo \"kept: ${KEPT-no}\"; echo err >&2; exit 3";
    is_limited(&run(see).await);
    // the file of a command fits now, and the script that would start it says that the disk is full
    let nearly = run(filling.nearly).await;
    assert!(nearly.direct && nearly.exit_code == Some(0), "{nearly:?}");
    let written = provider.write_file(id, "/tmp/new/file", b"content").await;
    assert_eq!(written, Ok(()));
    is_limited(&run(see).await);

    let long = run("seq 1 100000").await;
    assert!(
        long.direct && long.truncated && long.exit_code == Some(0),
        "{long:?}"
    );
    let slow = run_for("echo before; sleep 444", 2).await;
    assert!(
        slow.direct && slow.timed_out && slow.output == "before\n",
        "{slow:?}"
    );

    // this is what the mode is for; the state of the shell is the last one that could be written
    let freed = run("rm -rf /tmp/fill /tmp/new").await;
    assert!(freed.direct && freed.exit_code == Some(0), "{freed:?}");
    assert!(freed.disk.is_some_and(|disk| !disk.is_full()), "{freed:?}");
    let output = run("pwd; echo \"kept: $KEPT\"").await;
    assert!(!output.direct, "{output:?}");
    assert_eq!(output.output, "/tmp\nkept: yes\n");
    let path = output.output_path.as_deref().expect("a file");
    let kept = provider.read_file(id, path, LIMIT).await;
    assert_eq!(kept.as_deref(), Ok(output.output.as_bytes()));
}

#[tokio::test]
async fn commands_run_on_a_disk_without_space() {
    if docker_is_missing() {
        return;
    }
    let container = SmallDisk::start("switchboard-test-disk-without-space", "size=8m");
    let provider = Containers(format!("test-{}", random_token(12))).provider();
    let filling = Filling {
        fill: "echo filling; mkdir /tmp/fill; head -c 20000000 /dev/zero > /tmp/fill/zero; cd /; export KEPT=no",
        nearly: "head -c 7864320 /dev/zero > /tmp/fill/zero",
    };
    check_full_disk(&provider, container.0, &filling).await;
}

#[tokio::test]
async fn commands_run_on_a_disk_without_inodes() {
    if docker_is_missing() {
        return;
    }
    let container = SmallDisk::start(
        "switchboard-test-disk-without-inodes",
        "size=8m,nr_inodes=200",
    );
    let provider = Containers(format!("test-{}", random_token(12))).provider();
    let filling = Filling {
        fill: "echo filling; mkdir /tmp/fill; i=0; while : > /tmp/fill/$i; do i=$((i + 1)); done 2>/dev/null; \
               cd /; export KEPT=no",
        nearly: "rm /tmp/fill/[0-9] /tmp/fill/1[0-3]",
    };
    check_full_disk(&provider, container.0, &filling).await;
}
