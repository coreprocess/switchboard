//! Command lines for `/bin/bash`, the same for every provider.

use std::time::Duration;

use switchboard_core::sandbox::SandboxError;

/// What `timeout` reports when it killed the command: 128 + 9 from GNU, 124 from uutils.
const KILLED: [i32; 2] = [137, 124];

/// The text as one word of a bash command line.
pub fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// The command in `/workspace`, killed inside the sandbox when its time is over: closing the connection to the
/// provider would leave it running there. `/workspace` is created here because the sandbox may run any image, and
/// because a command may have deleted it.
///
/// The command is the leader of a process group of its own, and what is left of the group is killed here when
/// `timeout` ended the command: GNU's kills the whole group, the one of uutils only the process it started, so that
/// what the command started would run on. The signals a shell without job control ignores for a command in the
/// background are set back, and the shell's note about a killed `timeout` stays out of the output.
pub fn bounded(command: &str, timeout: Duration) -> String {
    format!(
        "mkdir -p /workspace && cd /workspace || exit; SECONDS=0; \
         (trap - INT QUIT; exec setsid timeout -s KILL {} /bin/bash -c {}) </dev/null & \
         wait $! 2>/dev/null; code=$?; \
         case $code in 124 | 137) [ \"$SECONDS\" -ge {} ] && kill -KILL -- -$! 2>/dev/null ;; esac; \
         exit $code",
        timeout.as_secs_f64(),
        quote(command),
        timeout.as_secs()
    )
}

/// The error when the time limit of [`bounded`] ended the command.
pub fn check_time(exit_code: i32, took: Duration, timeout: Duration) -> Result<(), SandboxError> {
    if KILLED.contains(&exit_code) && took >= timeout {
        return Err(SandboxError::Failed(format!(
            "the command took longer than {} s",
            timeout.as_secs_f64()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_stay_inside_the_word() {
        assert_eq!(quote("a b"), "'a b'");
        assert_eq!(quote("it's $HOME"), r"'it'\''s $HOME'");
    }

    #[test]
    fn only_a_kill_after_the_limit_counts_as_too_long() {
        let limit = Duration::from_secs(2);
        assert!(check_time(137, Duration::from_secs(1), limit).is_ok());
        assert!(check_time(0, Duration::from_secs(3), limit).is_ok());
        assert!(check_time(137, Duration::from_secs(2), limit).is_err());
        assert!(check_time(124, Duration::from_secs(2), limit).is_err());
    }
}
