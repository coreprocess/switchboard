//! What every provider must do, checked against the real thing.

use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

use async_trait::async_trait;
use switchboard_core::sandbox::{
    ExecOutput, NetworkPolicy, SandboxError, SandboxProvider, SandboxRecord, SandboxSpec,
};
use switchboard_sandbox::shell::{Shell, ShellOutput};
use tokio_util::sync::CancellationToken;

const LIMIT: usize = 10_000;
const MINUTE: Duration = Duration::from_secs(60);

pub fn spec(agent_id: &str) -> SandboxSpec {
    SandboxSpec {
        agent_id: agent_id.to_owned(),
        network: NetworkPolicy::Unrestricted,
        hook: None,
        env: BTreeMap::from([("GREETING".to_owned(), "it's \"$HOME\"".to_owned())]),
    }
}

/// Files, short commands and the list. Leaves the sandbox running, with a file and a process for [`check_waking`].
pub async fn check_provider(provider: &dyn SandboxProvider, id: &str, agent_id: &str) {
    let second = Duration::from_secs(1);
    let output = provider
        .exec(
            id,
            "pwd; echo \"$GREETING\"; id -u; echo oops >&2; exit 3",
            second * 20,
        )
        .await
        .expect("a short command");
    assert_eq!(output.exit_code, 3);
    assert_eq!(output.stdout, "/workspace\nit's \"$HOME\"\n0\n");
    assert_eq!(output.stderr, "oops\n");

    let error = provider.exec(id, "sleep 30", second * 2).await;
    assert!(matches!(error, Err(SandboxError::Failed(_))), "{error:?}");

    // what the command started ends with it, whichever `timeout` the image has
    let error = provider
        .exec(id, "sleep 333 >/dev/null 2>&1 & wait", second * 2)
        .await;
    assert!(matches!(error, Err(SandboxError::Failed(_))), "{error:?}");
    let left = provider
        .exec(
            id,
            "grep -lz '^333$' /proc/[0-9]*/cmdline 2>/dev/null | wc -l",
            second * 20,
        )
        .await
        .expect("a count of processes");
    assert_eq!(left.stdout, "0\n", "nothing runs on after the time limit");

    let content: Vec<u8> = (0..=255).cycle().take(100_000).collect();
    let path = "/workspace/new folder/ü 'x'.bin";
    provider
        .write_file(id, path, &content)
        .await
        .expect("a written file");
    let size = content.len();
    assert_eq!(
        provider.read_file(id, path, size).await.as_ref(),
        Ok(&content)
    );
    assert_eq!(
        provider.read_file(id, path, size - 1).await,
        Err(SandboxError::TooLarge(path.to_owned()))
    );
    provider
        .write_file(id, path, b"")
        .await
        .expect("an empty file");
    assert_eq!(provider.read_file(id, path, size).await, Ok(Vec::new()));
    let missing = "/workspace/missing".to_owned();
    assert_eq!(
        provider.read_file(id, &missing, size).await,
        Err(SandboxError::NoFile(missing))
    );

    provider
        .exec(
            id,
            "echo kept > /root/kept; setsid sleep 1000 >/dev/null 2>&1 &",
            second * 20,
        )
        .await
        .expect("a process in the background");

    let record = SandboxRecord {
        id: id.to_owned(),
        agent_id: agent_id.to_owned(),
    };
    let listed = provider.list().await.expect("a list");
    assert!(listed.contains(&record), "{listed:?}");
}

/// A sandbox that was suspended after [`check_provider`] goes on where it was.
pub async fn check_waking(provider: &dyn SandboxProvider, id: &str) {
    provider
        .ensure_running(id)
        .await
        .expect("a resumed sandbox");
    provider
        .ensure_running(id)
        .await
        .expect("a running sandbox");
    let output = provider
        .exec(
            id,
            "cat /root/kept; grep -lz '^1000$' /proc/[0-9]*/cmdline 2>/dev/null | wc -l",
            Duration::from_secs(20),
        )
        .await
        .expect("a command after resuming");
    assert_eq!(output.stdout, "kept\n1\n", "files and processes are kept");
}

/// A deleted sandbox is gone for every call, and deleting it again is fine.
pub async fn check_gone(provider: &dyn SandboxProvider, id: &str) {
    provider.delete(id).await.expect("a deleted sandbox");
    provider.delete(id).await.expect("deleting twice");
    assert_eq!(provider.ensure_running(id).await, Err(SandboxError::Gone));
    assert_eq!(
        provider.exec(id, "true", MINUTE).await,
        Err(SandboxError::Gone)
    );
    assert_eq!(
        provider.read_file(id, "/etc/passwd", 10_000).await,
        Err(SandboxError::Gone)
    );
    assert_eq!(
        provider.write_file(id, "/tmp/x", b"x").await,
        Err(SandboxError::Gone)
    );
}

struct Runner<'a> {
    shell: Shell<'a>,
    cancel: CancellationToken,
}

impl Runner<'_> {
    async fn run(&self, session: &str, command: &str) -> ShellOutput {
        self.run_for(session, command, MINUTE).await
    }

    async fn run_for(&self, session: &str, command: &str, timeout: Duration) -> ShellOutput {
        self.shell
            .run(session, command, timeout, &self.cancel)
            .await
            .unwrap_or_else(|error| panic!("{command}: {error}"))
    }

    async fn prints(&self, session: &str, command: &str, expected: &str) {
        let output = self.run(session, command).await;
        assert_eq!(
            (output.exit_code, output.output.as_str()),
            (Some(0), expected),
            "{command}"
        );
    }
}

pub async fn check_shell(provider: &dyn SandboxProvider, id: &str) {
    let runner = Runner {
        shell: Shell::new(provider, id, LIMIT),
        cancel: CancellationToken::new(),
    };
    check_commands(&runner).await;
    check_state(&runner).await;
    check_background(&runner).await;
    check_output(&runner, provider, id).await;
    check_ends(&runner).await;
    check_leftovers(&runner, provider, id).await;
}

/// A short command of the test itself.
async fn succeeds(provider: &dyn SandboxProvider, id: &str, command: &str) {
    let output = provider.exec(id, command, MINUTE).await;
    assert_eq!(output.map(|output| output.exit_code), Ok(0), "{command}");
}

/// The file with the full output of a command that ran the ordinary way.
fn path_of(output: &ShellOutput) -> &str {
    assert!(!output.direct, "{output:?}");
    output.output_path.as_deref().expect("a file")
}

/// What a command left is removed a day after its end, when another one starts, unless something of it still runs.
async fn check_leftovers(runner: &Runner<'_>, provider: &dyn SandboxProvider, id: &str) {
    let done = runner.run("leftovers", "cd /tmp; echo done").await;
    let killed = runner
        .run_for("leftovers", "sleep 555", Duration::from_secs(1))
        .await;
    assert!(killed.timed_out);
    let busy = runner.run("leftovers", "sleep 666 & echo busy").await;
    let fresh = runner.run("other-leftovers", "echo fresh").await;
    assert!(done.disk.is_some_and(|disk| !disk.is_full()), "{done:?}");

    let dir = |output: &ShellOutput| path_of(output).trim_end_matches("/output").to_owned();
    let age = |outputs: &[&ShellOutput]| {
        let dirs: Vec<String> = outputs.iter().map(|output| dir(output)).collect();
        format!("touch -d '25 hours ago' {}", dirs.join(" "))
    };
    let exists =
        |output: &ShellOutput| format!("[ -e {} ] && echo there || echo gone", dir(output));
    succeeds(provider, id, &age(&[&done, &killed, &busy])).await;

    // a command of any session tidies up for all of them, and the session keeps its state
    runner.prints("other-leftovers", "true", "").await;
    for (output, expected) in [
        (&done, "gone\n"),
        (&killed, "gone\n"),
        (&busy, "there\n"),
        (&fresh, "there\n"),
    ] {
        runner.prints("other", &exists(output), expected).await;
    }
    runner.prints("leftovers", "pwd", "/tmp\n").await;

    runner
        .shell
        .restart("leftovers")
        .await
        .expect("a new shell");
    succeeds(provider, id, &age(&[&busy])).await;
    runner.prints("other-leftovers", "true", "").await;
    runner.prints("other", &exists(&busy), "gone\n").await;
}

/// The program that has `stat` say, to whoever asks about a filesystem, that 40 kB of 20 GiB are free.
const FULL_DISK: &str = "#!/bin/bash\nfor word; do [ \"$word\" = -f ] && echo '4096 5242880 10 1310720 900000' && \
                         exit; done\nexec /usr/bin/stat.real \"$@\"\n";
const FAKE_STAT: &str = "/tmp/fake-stat";
const TELL_FULL: &str = "chmod +x /tmp/fake-stat && mv /usr/bin/stat /usr/bin/stat.real && mv /tmp/fake-stat /usr/bin/stat";
const TELL_THE_TRUTH: &str = "mv -f /usr/bin/stat.real /usr/bin/stat";

/// On a full disk commands run without files, in a limited way, and in the ordinary way again when there is room.
/// The disk is not filled: the sandbox is told that it is full.
pub async fn check_full_disk(provider: &dyn SandboxProvider, id: &str) {
    let runner = Runner {
        shell: Shell::new(provider, id, LIMIT),
        cancel: CancellationToken::new(),
    };
    runner
        .prints("full", "cd /tmp; export KEPT=yes; echo roomy", "roomy\n")
        .await;
    let written = provider.write_file(id, FAKE_STAT, FULL_DISK.as_bytes());
    written.await.expect("a program");
    succeeds(provider, id, TELL_FULL).await;
    let disk = runner.shell.disk().await.expect("an answer");
    assert!(disk.is_some_and(|disk| disk.is_full()), "{disk:?}");

    let output = runner
        .run(
            "full",
            "pwd; echo \"kept: ${KEPT-no}\"; echo err >&2; exit 3",
        )
        .await;
    assert!(output.direct && output.output_path.is_none(), "{output:?}");
    assert_eq!(
        (output.exit_code, output.output.as_str()),
        (Some(3), "/workspace\nkept: no\nerr\n")
    );
    assert!(output.disk.is_some_and(|disk| disk.is_full()), "{output:?}");
    assert_eq!(runner.run("full", "kill -9 $$").await.exit_code, Some(137));

    let long = runner.run("full", "seq 1 100000").await;
    assert!(long.direct && long.truncated && long.exit_code == Some(0));
    assert!(long.output.starts_with("1\n2\n3\n"), "{}", long.output);
    assert!(
        long.output.ends_with(&format!(
            "[{} bytes after this were not kept]",
            588_895 - LIMIT
        )),
        "{}",
        &long.output[long.output.len() - 100..]
    );

    // what a command leaves running is ended with it, and its time is short
    let count = "grep -lz '^444$' /proc/[0-9]*/cmdline 2>/dev/null | wc -l";
    let started = Instant::now();
    let left = runner.run("full", "sleep 444 & echo started").await;
    assert_eq!(left.output, "started\n");
    let slow = runner
        .run_for("full", "echo before; sleep 444", Duration::from_secs(2))
        .await;
    assert!(slow.timed_out && slow.exit_code.is_none(), "{slow:?}");
    assert_eq!(slow.output, "before\n");
    assert!(
        started.elapsed() < Duration::from_secs(15),
        "{:?}",
        started.elapsed()
    );
    runner.prints("full", count, "0\n").await;

    // this is what the mode is for
    let freed = runner.run("full", TELL_THE_TRUTH).await;
    assert!(freed.direct && freed.exit_code == Some(0), "{freed:?}");
    let output = runner.run("full", "pwd; echo \"kept: $KEPT\"").await;
    assert!(!output.direct, "{output:?}");
    assert_eq!(output.output, "/tmp\nkept: yes\n");
}

async fn check_commands(runner: &Runner<'_>) {
    runner
        .prints(
            "plain",
            "echo out; echo err >&2; echo \"$GREETING\"",
            "out\nerr\nit's \"$HOME\"\n",
        )
        .await;
    runner
        .prints(
            "plain",
            "printf '%s\\n' \"a  'b'\" 'c \"d\"' $'e\\nf'",
            "a  'b'\nc \"d\"\ne\nf\n",
        )
        .await;
    runner
        .prints(
            "plain",
            "cat <<'END'\n$HOME `id`\n  ü\nEND",
            "$HOME `id`\n  ü\n",
        )
        .await;
    runner
        .prints(
            "plain",
            "cat <<END | tr a-z A-Z\n$((1 + 2)) x\nEND\n\n# the end",
            "3 X\n",
        )
        .await;
    runner.prints("plain", "", "").await;
    runner
        .prints("plain", "cat; echo no input", "no input\n")
        .await;
    runner
        .prints(
            "plain",
            "printf '\\377\\376x\\000y'",
            "\u{fffd}\u{fffd}x\u{fffd}y",
        )
        .await;
    // Longer than an argument of a process may be
    let long = format!("cat <<'END' | wc -c\n{}\nEND", "x".repeat(300_000));
    runner.prints("plain", &long, "300001\n").await;

    for (command, code) in [
        ("echo a; exit 3", 3),
        ("false", 1),
        ("set -e; false; echo not reached", 1),
        ("no-such-command", 127),
        ("if then", 2),
        ("exec bash -c 'exit 5'", 5),
        ("trap 'echo trapped' EXIT; exit 6", 6),
        ("kill -9 $$", 137),
    ] {
        let output = runner.run("plain", command).await;
        assert_eq!(output.exit_code, Some(code), "{command}: {}", output.output);
        assert!(!output.timed_out && !output.truncated);
    }
}

async fn check_state(runner: &Runner<'_>) {
    runner.prints("state", "pwd", "/workspace\n").await;
    runner
        .run(
            "state",
            "mkdir -p '/tmp/a b' && cd '/tmp/a b' && export MULTI=$'line 1\\nit'\\''s \"2\"' && unset GREETING && local_only=1; exit 4",
        )
        .await;
    runner
        .prints(
            "state",
            "pwd; echo \"$MULTI\"; echo \"${GREETING-unset} ${local_only-unset}\"",
            "/tmp/a b\nline 1\nit's \"2\"\nunset unset\n",
        )
        .await;
    runner
        .prints(
            "state",
            "cd - >/dev/null; pwd; cd - ",
            "/workspace\n/tmp/a b\n",
        )
        .await;
    runner
        .prints(
            "other",
            "pwd; echo \"${MULTI-unset}\"",
            "/workspace\nunset\n",
        )
        .await;

    // The options of one command do not reach the next, and the saving does not show in its trace
    runner
        .prints("state", "set -eux; echo x", "++ echo x\nx\n")
        .await;
    runner
        .prints("state", "false; echo \"$no_such_variable\"", "\n")
        .await;

    let output = runner.run("state", "rm -rf '/tmp/a b'").await;
    assert_eq!(output.exit_code, Some(0));
    let output = runner.run("state", "pwd").await;
    assert!(
        output.output.contains("no longer exists"),
        "{}",
        output.output
    );
    assert!(output.output.ends_with("/workspace\n"), "{}", output.output);

    // Of two commands that overlap, the one that began later leaves its state, whichever ends first
    for (first, second) in [(3, 0), (2, 3)] {
        let first = format!("sleep {first}; cd /usr; export FIRST=1");
        let second = format!("sleep {second}; cd /etc; export SECOND=1");
        let first = runner.run("state", &first);
        let later = async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            runner.run("state", &second).await
        };
        tokio::join!(first, later);
        let look = "pwd; echo \"${FIRST-unset} $SECOND\"; unset SECOND; cd /tmp";
        runner.prints("state", look, "/etc\nunset 1\n").await;
    }

    runner.run("state", "export KEPT=1; cd /tmp").await;
    runner.shell.restart("state").await.expect("a new shell");
    runner
        .prints(
            "state",
            "pwd; echo \"${KEPT-unset} ${GREETING:+set}\"",
            "/workspace\nunset set\n",
        )
        .await;
    runner
        .shell
        .restart("never-used")
        .await
        .expect("nothing to restart");
}

async fn check_background(runner: &Runner<'_>) {
    let started = Instant::now();
    let output = runner
        .run(
            "background",
            "(sleep 3; echo late; exec sleep 777) & echo started",
        )
        .await;
    assert_eq!(output.output, "started\n");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
    let late = format!("sleep 4; cat {}", path_of(&output));
    runner.prints("background", &late, "started\nlate\n").await;

    let count = "grep -lz '^777$' /proc/[0-9]*/cmdline 2>/dev/null | wc -l";
    runner.prints("other", count, "1\n").await;
    runner
        .shell
        .restart("background")
        .await
        .expect("a new shell");
    runner.prints("other", count, "0\n").await;
}

async fn check_output(runner: &Runner<'_>, provider: &dyn SandboxProvider, id: &str) {
    let output = runner.run("large", "seq 1 1000000").await;
    assert!(output.truncated);
    assert!(output.output.starts_with("1\n2\n3\n"));
    assert!(output.output.ends_with("\n999999\n1000000\n"));
    assert!(output.output.contains(path_of(&output)));
    assert!(output.output.len() < LIMIT + 300, "{}", output.output.len());
    let full = provider
        .read_file(id, path_of(&output), 10_000_000)
        .await
        .expect("the full output");
    assert_eq!(full.len(), 6_888_896);

    let shell = Shell::new(provider, id, usize::MAX);
    let output = shell
        .run("large", "seq 1 1000000", MINUTE, &CancellationToken::new())
        .await
        .expect("as much output as an answer takes");
    assert!(output.truncated && output.output.len() > 400_000);
}

async fn check_ends(runner: &Runner<'_>) {
    let left = "grep -lz '^888$' /proc/[0-9]*/cmdline 2>/dev/null | wc -l";

    let started = Instant::now();
    let output = runner
        .run_for(
            "ends",
            "echo before; sleep 888 & sleep 888",
            Duration::from_secs(2),
        )
        .await;
    assert!(output.timed_out);
    assert_eq!(
        (output.exit_code, output.output.as_str()),
        (None, "before\n")
    );
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "{:?}",
        started.elapsed()
    );
    runner.prints("ends", left, "0\n").await;

    // Ignores the polite signal
    let output = runner
        .run_for(
            "ends",
            "trap '' TERM; echo stubborn; sleep 888; sleep 888",
            Duration::from_secs(1),
        )
        .await;
    assert!(output.timed_out);
    runner.prints("ends", left, "0\n").await;

    let cancel = CancellationToken::new();
    let started = Instant::now();
    let (output, ()) = tokio::join!(
        runner
            .shell
            .run("ends", "echo before; sleep 888", MINUTE, &cancel),
        async {
            tokio::time::sleep(Duration::from_secs(2)).await;
            cancel.cancel();
        }
    );
    let output = output.expect("the output so far");
    assert!(!output.timed_out);
    assert_eq!(
        (output.exit_code, output.output.as_str()),
        (None, "before\n")
    );
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "{:?}",
        started.elapsed()
    );
    runner.prints("ends", left, "0\n").await;

    let cancelled = runner
        .shell
        .run("ends", "echo never", MINUTE, &cancel)
        .await;
    assert_eq!(cancelled.expect("nothing").output, "");
}

/// A provider that fails two of three calls, half of them after doing what was asked.
pub struct Flaky<'a> {
    inner: &'a dyn SandboxProvider,
    calls: AtomicUsize,
}

impl<'a> Flaky<'a> {
    pub fn new(inner: &'a dyn SandboxProvider) -> Self {
        Self {
            inner,
            calls: AtomicUsize::new(0),
        }
    }

    async fn pass<T: Send>(
        &self,
        call: impl Future<Output = Result<T, SandboxError>> + Send,
    ) -> Result<T, SandboxError> {
        let busy = Err(SandboxError::Busy("a bad moment".to_owned()));
        match self.calls.fetch_add(1, Ordering::Relaxed) % 3 {
            0 => busy,
            1 => {
                call.await?;
                busy
            }
            _ => call.await,
        }
    }
}

#[async_trait]
impl SandboxProvider for Flaky<'_> {
    fn supports_egress_hook(&self) -> bool {
        self.inner.supports_egress_hook()
    }
    async fn create(&self, spec: &SandboxSpec) -> Result<String, SandboxError> {
        self.inner.create(spec).await
    }
    async fn set_network(&self, id: &str, spec: &SandboxSpec) -> Result<(), SandboxError> {
        self.inner.set_network(id, spec).await
    }
    async fn ensure_running(&self, id: &str) -> Result<(), SandboxError> {
        self.inner.ensure_running(id).await
    }
    async fn exec(
        &self,
        id: &str,
        command: &str,
        timeout: Duration,
    ) -> Result<ExecOutput, SandboxError> {
        self.pass(self.inner.exec(id, command, timeout)).await
    }
    async fn read_file(&self, id: &str, path: &str, limit: usize) -> Result<Vec<u8>, SandboxError> {
        self.pass(self.inner.read_file(id, path, limit)).await
    }
    async fn write_file(&self, id: &str, path: &str, content: &[u8]) -> Result<(), SandboxError> {
        self.pass(self.inner.write_file(id, path, content)).await
    }
    async fn delete(&self, id: &str) -> Result<(), SandboxError> {
        self.inner.delete(id).await
    }
    async fn list(&self) -> Result<Vec<SandboxRecord>, SandboxError> {
        self.inner.list().await
    }
}

/// Failures of the provider neither lose a command nor run it twice.
pub async fn check_flaky_provider(provider: &dyn SandboxProvider, id: &str) {
    let flaky = Flaky::new(provider);
    let shell = Shell::new(&flaky, id, LIMIT);
    let cancel = CancellationToken::new();
    for count in 1..=4 {
        let output = shell
            .run(
                "flaky",
                "echo run >> /tmp/runs; sleep 1; wc -l < /tmp/runs",
                MINUTE,
                &cancel,
            )
            .await
            .expect("the command survives");
        assert_eq!(output.output.trim(), count.to_string());
    }
    let output = shell
        .run("flaky", "sleep 100", Duration::from_secs(1), &cancel)
        .await
        .expect("the command is stopped");
    assert!(output.timed_out);
}
