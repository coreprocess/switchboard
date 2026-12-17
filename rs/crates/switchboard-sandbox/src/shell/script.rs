//! The scripts that start, watch and end a command inside the sandbox.

use std::time::Duration;

use crate::command::quote;

const COMMON: &str = include_str!("scripts/common.sh");
const ATTACH: &str = include_str!("scripts/attach.sh");
const SUPERVISE: &str = include_str!("scripts/supervise.sh");
const RUN: &str = include_str!("scripts/run.sh");
const STOP: &str = include_str!("scripts/stop.sh");
const RESTART: &str = include_str!("scripts/restart.sh");

/// Starts the command if no earlier call did, and waits for its end. Repeating it is safe.
pub(super) fn attach(session_dir: &str, command_dir: &str, wait: Duration, limit: usize) -> String {
    format!(
        "dir={} session={} supervise={} run={} wait_ms={} limit={limit}\n{COMMON}\n{ATTACH}",
        quote(command_dir),
        quote(session_dir),
        quote(SUPERVISE),
        quote(RUN),
        wait.as_millis(),
    )
}

/// Ends the command and reports what it wrote. Repeating it is safe.
pub(super) fn stop(command_dir: &str, limit: usize) -> String {
    format!("dir={} limit={limit}\n{COMMON}\n{STOP}", quote(command_dir))
}

pub(super) fn restart(session_dir: &str) -> String {
    format!("session={}\n{COMMON}\n{RESTART}", quote(session_dir))
}
