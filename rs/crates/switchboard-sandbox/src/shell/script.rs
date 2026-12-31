//! The scripts that start, watch and end a command inside the sandbox.

use std::time::Duration;

use super::{
    ROOT,
    disk::{LEAST_BYTES, LEAST_INODES},
};
use crate::command::quote;

const COMMON: &str = include_str!("scripts/common.sh");
const DISK: &str = include_str!("scripts/disk.sh");
const DIRECT: &str = include_str!("scripts/direct.sh");
const ATTACH: &str = include_str!("scripts/attach.sh");
const SUPERVISE: &str = include_str!("scripts/supervise.sh");
const RUN: &str = include_str!("scripts/run.sh");
const STOP: &str = include_str!("scripts/stop.sh");
const RESTART: &str = include_str!("scripts/restart.sh");

/// What every script knows: where Switchboard's files are, and when a disk counts as full.
fn common() -> String {
    format!("root={ROOT} least_bytes={LEAST_BYTES} least_inodes={LEAST_INODES}\n{COMMON}")
}

/// Starts the command if no earlier call did, and waits for its end. Repeating it is safe. What commands left that
/// ended longer than `keep` ago is removed when one starts.
pub(super) fn attach(
    session_dir: &str,
    command_dir: &str,
    wait: Duration,
    limit: usize,
    keep: Duration,
) -> String {
    format!(
        "dir={} session={} supervise={} run={} wait_ms={} limit={limit} keep_min={}\n{}\n{ATTACH}",
        quote(command_dir),
        quote(session_dir),
        quote(SUPERVISE),
        quote(RUN),
        wait.as_millis(),
        keep.as_secs() / 60,
        common(),
    )
}

/// Ends the command and reports what it wrote. Repeating it is safe.
pub(super) fn stop(command_dir: &str, limit: usize) -> String {
    format!(
        "dir={} limit={limit}\n{}\n{STOP}",
        quote(command_dir),
        common()
    )
}

pub(super) fn restart(session_dir: &str) -> String {
    format!("session={}\n{}\n{RESTART}", quote(session_dir), common())
}

/// Reports the state of the disk. Repeating it is safe.
pub(super) fn disk() -> String {
    format!("{}\n{DISK}", common())
}

/// Runs the command without any file in the sandbox, for at most `time`, and reports what it wrote. It runs once
/// with every call.
pub(super) fn direct(command: &str, time: Duration, limit: usize) -> String {
    format!(
        "command={} seconds={} limit={limit}\n{}\n{DIRECT}",
        quote(command),
        time.as_secs(),
        common()
    )
}
