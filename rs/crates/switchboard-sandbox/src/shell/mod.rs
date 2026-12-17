//! Commands that may take many minutes, over providers that run only short ones.
//!
//! A command runs detached in the sandbox, as a process group of its own, with its output and its exit code in files.
//! Short calls wait for its end from inside the sandbox, so a call that fails costs nothing but itself: the next one
//! finds the command where it is.

mod output;
mod script;

use std::time::{Duration, Instant};

use switchboard_core::{
    id::random_token,
    sandbox::{SandboxError, SandboxProvider},
};
use tokio_util::sync::CancellationToken;

use output::{End, Report};

const ROOT: &str = "/tmp/switchboard";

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
    /// The file in the sandbox with the full output.
    pub output_path: String,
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
    pub async fn run(
        &self,
        session: &str,
        command: &str,
        timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<ShellOutput, SandboxError> {
        let session_dir = session_dir(session)?;
        let command_dir = format!("{session_dir}/{}", random_token(12));
        let ended = tokio::select! {
            ended = self.follow(&session_dir, &command_dir, command, timeout) => ended?,
            () = cancel.cancelled() => None,
        };
        let report = match ended {
            Some(report) => report,
            None => self.stop(&command_dir).await?,
        };
        let output_path = format!("{command_dir}/output");
        Ok(ShellOutput {
            exit_code: match report.end {
                End::Done { exit_code } => Some(exit_code),
                End::Killed | End::Lost => None,
            },
            output: report.text(&output_path),
            truncated: report.truncated(),
            timed_out: report.end == End::Killed && !cancel.is_cancelled(),
            output_path,
        })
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

    /// Starts the command and waits for its end; nothing when the time is over first.
    async fn follow(
        &self,
        session_dir: &str,
        command_dir: &str,
        command: &str,
        timeout: Duration,
    ) -> Result<Option<Report>, SandboxError> {
        let started = Instant::now();
        let file = format!("{command_dir}/command");
        let mut patience = Patience::default();
        while let Err(error) = self
            .provider
            .write_file(self.sandbox_id, &file, command.as_bytes())
            .await
        {
            patience.after(error).await?;
        }

        let mut patience = Patience::default();
        loop {
            let left = timeout.saturating_sub(started.elapsed());
            if left.is_zero() {
                return Ok(None);
            }
            let wait = left.min(WAIT);
            let script = script::attach(session_dir, command_dir, wait, self.output_limit);
            match self.call(&script, wait).await {
                Ok(answer) => {
                    if let Some(report) = Report::parse(&answer)? {
                        return Ok(Some(report));
                    }
                    patience = Patience::default();
                }
                Err(error) => patience.after(error).await?,
            }
        }
    }

    async fn stop(&self, command_dir: &str) -> Result<Report, SandboxError> {
        let script = script::stop(command_dir, self.output_limit);
        let mut patience = Patience::default();
        loop {
            match self.call(&script, Duration::ZERO).await {
                Ok(answer) => {
                    return Report::parse(&answer)?.ok_or_else(|| {
                        SandboxError::Failed("the command does not end".to_owned())
                    });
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
            SandboxError::Gone | SandboxError::NoFile(_) => Duration::ZERO,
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
    use super::*;

    #[test]
    fn a_session_name_is_one_directory() {
        assert_eq!(
            session_dir("sthr_01AB").as_deref(),
            Ok("/tmp/switchboard/sthr_01AB")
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
