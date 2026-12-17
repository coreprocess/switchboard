//! `bash`.

use std::time::Duration;

use serde::Deserialize;
use tokio_util::sync::CancellationToken;

use super::{ToolResult, input, refused};
use crate::{calls::CallEnd, workspace::Workspace};

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const LONGEST_TIMEOUT: Duration = Duration::from_secs(60 * 60);
const OUTPUT_LIMIT: usize = 30_000;

#[derive(Deserialize)]
pub(super) struct BashInput {
    command: Option<String>,
    /// Claude's own name for it is `timeout`.
    #[serde(default, alias = "timeout", deserialize_with = "input::number")]
    timeout_ms: Option<u64>,
    #[serde(default, deserialize_with = "input::flag")]
    restart: bool,
}

pub(super) async fn bash(
    workspace: &Workspace,
    thread_id: &str,
    input: BashInput,
    cancel: &CancellationToken,
) -> ToolResult {
    if input.restart {
        workspace.restart_shell(thread_id).await?;
    }
    let command = input.command.unwrap_or_default();
    if command.trim().is_empty() {
        return if input.restart {
            Ok(CallEnd::text("The shell was restarted."))
        } else {
            Err(refused("The command is empty."))
        };
    }
    let timeout = input
        .timeout_ms
        .map_or(DEFAULT_TIMEOUT, Duration::from_millis)
        .clamp(Duration::from_secs(1), LONGEST_TIMEOUT);
    let result = workspace
        .run(thread_id, &command, timeout, OUTPUT_LIMIT, cancel)
        .await?;

    let output = result.output.trim_end();
    let end = match result.exit_code {
        Some(0) if output.is_empty() => Some("(no output)".to_owned()),
        Some(0) => None,
        Some(code) => Some(format!("[exit code {code}]")),
        None if result.timed_out => Some(format!(
            "[stopped after {} seconds: the time was over]",
            timeout.as_secs()
        )),
        None if cancel.is_cancelled() => Some("[stopped: the user interrupted it]".to_owned()),
        None => Some("[the command did not end by itself]".to_owned()),
    };
    let parts: Vec<&str> = [Some(output), end.as_deref()]
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect();
    let text = parts.join("\n");
    // a command that fails says so itself; many use exit codes for ordinary answers
    Ok(if result.exit_code.is_some() {
        CallEnd::text(text)
    } else {
        CallEnd::error(text)
    })
}
