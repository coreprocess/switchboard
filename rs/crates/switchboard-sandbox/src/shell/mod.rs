//! Commands that may take many minutes, over providers that run only short ones.
//!
//! A command runs detached in the sandbox, as a process group of its own, with its output and its exit code in files.
//! Short calls wait for its end from inside the sandbox, so a call that fails costs nothing but itself: the next one
//! finds the command where it is.
//!
//! All of this needs files in the sandbox. On a disk that has no room for them a command runs directly instead: with
//! one call, for a short time and without the state of a session, which is enough to make room.

mod disk;
mod output;
mod script;

use std::time::{Duration, Instant};

use switchboard_core::{
    id::random_token,
    sandbox::{SandboxError, SandboxProvider},
};
use tokio_util::sync::CancellationToken;

pub use disk::Disk;
use output::{Answer, End, Report};

const ROOT: &str = "/tmp/switchboard";

/// How long what a command left is kept after its end: its directory with the full output.
const KEEP: Duration = Duration::from_secs(24 * 60 * 60);

/// How long a command may take that runs directly: one call of a provider carries it, and those are short.
pub const DIRECT_TIME: Duration = Duration::from_secs(30);

/// How long one call waits inside the sandbox. Far below the 60 s after which Azure cuts a call off.
const WAIT: Duration = Duration::from_secs(20);
/// What a call may take beyond its waiting.
const MARGIN: Duration = Duration::from_secs(15);

const FIRST_PAUSE: Duration = Duration::from_millis(200);
const LONGEST_PAUSE: Duration = Duration::from_secs(3);

/// Output beyond this is always cut: providers limit the answer of a call, Azure to 1 MiB.
const LARGEST_OUTPUT: usize = 500_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellOutput {
    /// Absent when the command did not end by itself.
    pub exit_code: Option<i32>,
    /// Standard output and standard error, in the order they were written.
    pub output: String,
    /// Whether `output` holds only the head and the tail.
    pub truncated: bool,
    pub timed_out: bool,
    /// The file in the sandbox with the full output; none when the command ran directly.
    pub output_path: Option<String>,
    /// How full the disk was when the command ended; absent when the sandbox could not say.
    pub disk: Option<Disk>,
    /// The command ran without files in the sandbox, because its disk is full: for at most [`DIRECT_TIME`], in
    /// `/workspace`, without the state of its session, and what it left running was ended.
    pub direct: bool,
}

/// How far a command got that was started the ordinary way.
enum Followed {
    Ended(Report),
    /// It still runs, and its time is over.
    Overdue,
    /// It was not started: the disk has no room for its files.
    Full,
}

/// The shell of one sandbox.
pub struct Shell<'a> {
    provider: &'a dyn SandboxProvider,
    sandbox_id: &'a str,
    output_limit: usize,
}

impl<'a> Shell<'a> {
    /// Output beyond `output_limit` bytes is cut in the middle.
    pub fn new(
        provider: &'a dyn SandboxProvider,
        sandbox_id: &'a str,
        output_limit: usize,
    ) -> Self {
        Self {
            provider,
            sandbox_id,
            output_limit: output_limit.min(LARGEST_OUTPUT),
        }
    }

    /// Runs a command with bash and waits for its end. The working directory and the exported variables carry over to
    /// the next command of the same `session` (letters, digits, `-` and `_`).
    ///
    /// The timeout and `cancel` end the command with everything it started; what it wrote until then is returned.
    /// Dropping the future only stops the waiting.
    ///
    /// On a full disk the command runs directly instead ([`Self::run_directly`]), and the output says so.
    pub async fn run(
        &self,
        session: &str,
        command: &str,
        timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<ShellOutput, SandboxError> {
        let session_dir = session_dir(session)?;
        let command_dir = format!("{session_dir}/{}", random_token(12));
        let followed = tokio::select! {
            followed = self.follow(&session_dir, &command_dir, command, timeout) => followed?,
            () = cancel.cancelled() => Followed::Overdue,
        };
        let report = match followed {
            Followed::Ended(report) => report,
            Followed::Overdue => self.stop(&command_dir).await?,
            Followed::Full => return self.run_directly(command, timeout, cancel).await,
        };
        Ok(output(
            &report,
            Some(format!("{command_dir}/output")),
            cancel,
        ))
    }

    /// Runs a command with bash without any file in the sandbox, which works on a full disk, too: with one call of
    /// the provider, for at most [`DIRECT_TIME`], in `/workspace` and without the state of a session. What it leaves
    /// running is ended, and output beyond the limit is not kept.
    ///
    /// The call is made once: after a failure nobody knows whether the command ran. `cancel` only stops the waiting;
    /// the command ends by itself or with its time.
    pub async fn run_directly(
        &self,
        command: &str,
        timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<ShellOutput, SandboxError> {
        let time = timeout.clamp(Duration::from_secs(1), DIRECT_TIME);
        let script = script::direct(command, time, self.output_limit);
        let report = tokio::select! {
            answer = self.call(&script, time) => Report::parse(&answer?)?,
            () = cancel.cancelled() => Report::unfinished(),
        };
        Ok(ShellOutput {
            direct: true,
            ..output(&report, None, cancel)
        })
    }

    /// How full the disk is; nothing when the sandbox cannot say.
    pub async fn disk(&self) -> Result<Option<Disk>, SandboxError> {
        let script = script::disk();
        let mut patience = Patience::default();
        loop {
            match self.call(&script, Duration::ZERO).await {
                Ok(answer) => return Ok(Disk::parse(answer.split_whitespace())),
                Err(error) => patience.after(error).await?,
            }
        }
    }

    /// Ends what the session's commands left running and forgets its working directory and variables.
    pub async fn restart(&self, session: &str) -> Result<(), SandboxError> {
        let script = script::restart(&session_dir(session)?);
        let mut patience = Patience::default();
        loop {
            match self.call(&script, Duration::ZERO).await {
                Ok(_) => return Ok(()),
                Err(error) => patience.after(error).await?,
            }
        }
    }

    /// Starts the command and waits for its end, for as long as its time lasts.
    async fn follow(
        &self,
        session_dir: &str,
        command_dir: &str,
        command: &str,
        timeout: Duration,
    ) -> Result<Followed, SandboxError> {
        let started = Instant::now();
        let file = format!("{command_dir}/command");
        let mut patience = Patience::default();
        while let Err(error) = self
            .provider
            .write_file(self.sandbox_id, &file, command.as_bytes())
            .await
        {
            if let Err(error) = patience.after(error).await {
                return self.unless_full(error).await;
            }
        }

        let mut patience = Patience::default();
        loop {
            let left = timeout.saturating_sub(started.elapsed());
            if left.is_zero() {
                return Ok(Followed::Overdue);
            }
            let wait = left.min(WAIT);
            let script = script::attach(session_dir, command_dir, wait, self.output_limit, KEEP);
            match self.call(&script, wait).await {
                Ok(answer) => match Answer::parse(&answer)? {
                    Answer::Ended(report) => return Ok(Followed::Ended(report)),
                    Answer::Full => return Ok(Followed::Full),
                    Answer::Running => patience = Patience::default(),
                },
                Err(error) => patience.after(error).await?,
            }
        }
    }

    /// What became of a command whose file could not be written: on a full disk that is why, and there is another
    /// way to run it; otherwise the error stands. Nothing was started, so nothing can run twice.
    async fn unless_full(&self, error: SandboxError) -> Result<Followed, SandboxError> {
        if error == SandboxError::Gone {
            return Err(error);
        }
        match self.disk().await {
            Ok(Some(disk)) if disk.is_full() => Ok(Followed::Full),
            _ => Err(error),
        }
    }

    async fn stop(&self, command_dir: &str) -> Result<Report, SandboxError> {
        let script = script::stop(command_dir, self.output_limit);
        let mut patience = Patience::default();
        loop {
            match self.call(&script, Duration::ZERO).await {
                Ok(answer) => {
                    return match Answer::parse(&answer)? {
                        Answer::Ended(report) => Ok(report),
                        Answer::Running | Answer::Full => {
                            Err(SandboxError::Failed("the command does not end".to_owned()))
                        }
                    };
                }
                Err(error) => patience.after(error).await?,
            }
        }
    }

    /// One call of the provider; its standard output.
    async fn call(&self, script: &str, wait: Duration) -> Result<String, SandboxError> {
        let output = self
            .provider
            .exec(self.sandbox_id, script, wait + MARGIN)
            .await?;
        if output.exit_code != 0 {
            return Err(SandboxError::Failed(format!(
                "the shell failed with exit code {}: {}",
                output.exit_code,
                output.stderr.trim()
            )));
        }
        Ok(output.stdout)
    }
}

/// What the caller gets of a report.
fn output(report: &Report, output_path: Option<String>, cancel: &CancellationToken) -> ShellOutput {
    ShellOutput {
        exit_code: match report.end {
            End::Done { exit_code } => Some(exit_code),
            End::Killed | End::Lost => None,
        },
        output: report.text(output_path.as_deref()),
        truncated: report.truncated(),
        timed_out: report.end == End::Killed && !cancel.is_cancelled(),
        output_path,
        disk: report.disk,
        direct: false,
    }
}

fn session_dir(session: &str) -> Result<String, SandboxError> {
    let valid = (1..=128).contains(&session.len())
        && session
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    if !valid {
        return Err(SandboxError::Failed(format!(
            "'{session}' cannot name a shell session"
        )));
    }
    Ok(format!("{ROOT}/{session}"))
}

/// Bears failures of the provider for a while: every script can be repeated, and a command that has run for an hour
/// is worth more than a quick error.
struct Patience {
    failing_since: Option<Instant>,
    pause: Duration,
}

impl Default for Patience {
    fn default() -> Self {
        Self {
            failing_since: None,
            pause: FIRST_PAUSE,
        }
    }
}

impl Patience {
    /// Waits before the next try, or gives the error back when it has lasted too long.
    async fn after(&mut self, error: SandboxError) -> Result<(), SandboxError> {
        let bearable = match error {
            SandboxError::Busy(_) => Duration::from_secs(120),
            // Mostly final, but a service has bad moments it calls by this name
            SandboxError::Failed(_) => Duration::from_secs(5),
            _ => Duration::ZERO,
        };
        let since = *self.failing_since.get_or_insert_with(Instant::now);
        if since.elapsed() >= bearable {
            return Err(error);
        }
        tokio::time::sleep(self.pause).await;
        self.pause = (self.pause * 2).min(LONGEST_PAUSE);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;
    use switchboard_core::sandbox::{ExecOutput, SandboxRecord, SandboxSpec};

    use super::*;

    const FULL: &str = "21474836480 4096 1310720 900000";
    const ROOMY: &str = "21474836480 9999999999 1310720 900000";

    /// A sandbox that answers the scripts the way one with these properties would, and counts what it was asked.
    #[derive(Default)]
    struct Scripted {
        /// What writing a file comes to; it works when there is nothing.
        write: Option<SandboxError>,
        disk: &'static str,
        /// What the script says that would start a command.
        attach: &'static str,
        direct: Option<SandboxError>,
        calls: Mutex<Vec<&'static str>>,
    }

    impl Scripted {
        fn calls(&self) -> Vec<&'static str> {
            self.calls.lock().expect("no test panics with it").clone()
        }

        fn note(&self, call: &'static str) {
            self.calls
                .lock()
                .expect("no test panics with it")
                .push(call);
        }
    }

    #[async_trait]
    impl SandboxProvider for Scripted {
        fn supports_egress_hook(&self) -> bool {
            false
        }
        async fn create(&self, _: &SandboxSpec) -> Result<String, SandboxError> {
            Err(SandboxError::Gone)
        }
        async fn set_network(&self, _: &str, _: &SandboxSpec) -> Result<(), SandboxError> {
            Ok(())
        }
        async fn ensure_running(&self, _: &str) -> Result<(), SandboxError> {
            Ok(())
        }
        async fn exec(
            &self,
            _: &str,
            command: &str,
            _: Duration,
        ) -> Result<ExecOutput, SandboxError> {
            let answer = |stdout: &str| {
                Ok(ExecOutput {
                    exit_code: 0,
                    stdout: stdout.to_owned(),
                    stderr: String::new(),
                })
            };
            if command == script::disk() {
                self.note("disk");
                return answer(self.disk);
            }
            if command.starts_with("command=") {
                self.note("direct");
                return match &self.direct {
                    Some(error) => Err(error.clone()),
                    None => answer(&format!("done 0 3 {FULL}\naGkK\n\n")),
                };
            }
            self.note("attach");
            answer(self.attach)
        }
        async fn read_file(&self, _: &str, path: &str, _: usize) -> Result<Vec<u8>, SandboxError> {
            Err(SandboxError::NoFile(path.to_owned()))
        }
        async fn write_file(&self, _: &str, _: &str, _: &[u8]) -> Result<(), SandboxError> {
            self.note("write");
            self.write.clone().map_or(Ok(()), Err)
        }
        async fn delete(&self, _: &str) -> Result<(), SandboxError> {
            Ok(())
        }
        async fn list(&self) -> Result<Vec<SandboxRecord>, SandboxError> {
            Ok(Vec::new())
        }
    }

    async fn run(sandbox: &Scripted) -> Result<ShellOutput, SandboxError> {
        let shell = Shell::new(sandbox, "sandbox", 1000);
        let cancel = CancellationToken::new();
        shell
            .run("agent", "echo hi", Duration::from_secs(60), &cancel)
            .await
    }

    fn refused() -> SandboxError {
        SandboxError::NoFile("the answer of a provider that refuses the file".to_owned())
    }

    #[tokio::test]
    async fn a_command_runs_directly_when_a_full_disk_takes_no_file() {
        let sandbox = Scripted {
            write: Some(refused()),
            disk: FULL,
            ..Scripted::default()
        };
        let output = run(&sandbox).await.expect("the output");
        assert_eq!(sandbox.calls(), ["write", "disk", "direct"]);
        assert!(output.direct && output.output_path.is_none());
        assert_eq!(
            (output.exit_code, output.output.as_str()),
            (Some(0), "hi\n")
        );
        assert!(output.disk.is_some_and(|disk| disk.is_full()));
    }

    #[tokio::test]
    async fn a_file_that_is_refused_for_another_reason_fails_the_command() {
        for disk in [ROOMY, ""] {
            let sandbox = Scripted {
                write: Some(refused()),
                disk,
                ..Scripted::default()
            };
            assert_eq!(run(&sandbox).await, Err(refused()), "{disk}");
            assert_eq!(sandbox.calls(), ["write", "disk"]);
        }
        let gone = Scripted {
            write: Some(SandboxError::Gone),
            disk: FULL,
            ..Scripted::default()
        };
        assert_eq!(run(&gone).await, Err(SandboxError::Gone));
        assert_eq!(gone.calls(), ["write"]);
    }

    #[tokio::test]
    async fn a_command_runs_directly_when_the_sandbox_starts_none() {
        let sandbox = Scripted {
            attach: "full\n",
            ..Scripted::default()
        };
        let output = run(&sandbox).await.expect("the output");
        assert_eq!(sandbox.calls(), ["write", "attach", "direct"]);
        assert!(output.direct);

        let started = Scripted {
            attach: "done 0 3 21474836480 9999999999 1310720 900000\naGkK\n\n",
            ..Scripted::default()
        };
        let output = run(&started).await.expect("the output");
        assert_eq!(started.calls(), ["write", "attach"]);
        assert!(!output.direct && output.output_path.is_some());
        assert!(output.disk.is_some_and(|disk| !disk.is_full()));
    }

    /// After a failure nobody knows whether the command ran, whatever the provider calls the failure.
    #[tokio::test]
    async fn a_direct_command_is_never_repeated() {
        for error in [
            SandboxError::Busy("no answer".to_owned()),
            SandboxError::Failed("500".to_owned()),
        ] {
            let sandbox = Scripted {
                attach: "full\n",
                direct: Some(error.clone()),
                ..Scripted::default()
            };
            assert_eq!(run(&sandbox).await, Err(error));
            assert_eq!(sandbox.calls(), ["write", "attach", "direct"]);
        }
    }

    #[test]
    fn a_session_name_is_one_directory() {
        assert_eq!(
            session_dir("agent_01AB").as_deref(),
            Ok("/tmp/switchboard/agent_01AB")
        );
        for bad in ["", "..", "a/b", "a b", "$(id)", "ä"] {
            assert!(session_dir(bad).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn what_is_gone_is_not_waited_for() {
        let busy = || SandboxError::Busy("later".to_owned());
        let mut patience = Patience::default();
        assert_eq!(patience.after(busy()).await, Ok(()));
        assert_eq!(
            patience.after(SandboxError::Gone).await,
            Err(SandboxError::Gone)
        );
    }
}
