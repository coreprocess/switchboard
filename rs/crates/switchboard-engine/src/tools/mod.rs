//! The built-in tools. They all work inside the agent's sandbox.

mod fetch;
mod files;
pub(crate) mod input;
mod search;
mod shell;
mod specs;
mod transfer;

use std::time::Duration;

use serde::de::DeserializeOwned;
use serde_json::Value;
use switchboard_core::{Error, event::ProblemKind, message::FileRef};
use switchboard_db::calls::ToolCall;
use tokio_util::sync::CancellationToken;

use crate::{
    calls::{CallEnd, INTERRUPTED},
    crew::Member,
    flow::{Flow, Halt},
    workspace::{Desk, MEMORY_ROOT, Note, WorkspaceError, plain_name},
};
pub(crate) use specs::spec;

/// A command that is stopped may take a moment to end.
const STOPPING: Duration = Duration::from_secs(20);
const MAX_SHARED_BYTES: usize = 30 * 1024 * 1024;

/// What a tool returns; the error is text for the model.
pub(crate) type ToolResult = Result<CallEnd, ToolError>;

pub(crate) enum ToolError {
    /// The call cannot be carried out as it is.
    Refused(String),
    Workspace(WorkspaceError),
    /// The agent's work ends, and the call with it.
    Halt(Halt),
}

impl From<WorkspaceError> for ToolError {
    fn from(error: WorkspaceError) -> Self {
        Self::Workspace(error)
    }
}

impl From<Halt> for ToolError {
    fn from(halt: Halt) -> Self {
        Self::Halt(halt)
    }
}

/// What the database refuses is told to the model; only unexpected errors end the call.
impl From<Error> for ToolError {
    fn from(error: Error) -> Self {
        match error {
            Error::Internal(_) => Self::Halt(error.into()),
            error => Self::Refused(format!("{error}.")),
        }
    }
}

pub(crate) fn refused(reason: impl Into<String>) -> ToolError {
    ToolError::Refused(reason.into())
}

/// The result of a tool as the model gets it.
pub(crate) fn ended(result: ToolResult) -> Flow<CallEnd> {
    match result {
        Ok(end) => Ok(end),
        Err(ToolError::Refused(reason)) => Ok(CallEnd::error(reason)),
        Err(ToolError::Workspace(error)) => Ok(CallEnd::error(error.for_model()?)),
        Err(ToolError::Halt(halt)) => Err(halt),
    }
}

pub(crate) fn parse<T: DeserializeOwned>(input: &Value) -> Result<T, ToolError> {
    serde_json::from_value(input.clone())
        .map_err(|error| refused(format!("The input is not valid: {error}")))
}

impl Member {
    pub async fn run_tool(&self, call: &ToolCall, cancel: &CancellationToken) -> Flow<CallEnd> {
        let desk = self.desk().await?;
        let ready = tokio::select! {
            ready = desk.ready() => ready,
            () = cancel.cancelled() => return Ok(CallEnd::error(INTERRUPTED)),
        };
        let ready = match ready {
            Ok(ready) => ready,
            Err(error) => {
                let text = error.for_model()?;
                self.report(ProblemKind::SandboxFailed, text.clone(), false)
                    .await?;
                return Ok(CallEnd::error(format!("The call was not started: {text}")));
            }
        };
        let mut end = ended(self.dispatch(&desk, call, cancel).await)?;
        if ready.is_replaced {
            end.notes.push(format!(
                "[switchboard:sandbox] You have a new sandbox, since your environment changed: files outside \
                 {MEMORY_ROOT} are gone."
            ));
        }
        let is_changed = may_write(&call.name, &call.input, |path| desk.absolute(path));
        self.save_memory(&desk, ready.notes, is_changed, &mut end)
            .await?;
        Ok(end)
    }

    /// Stores what the tool changed in the memory, and tells the model what it has to know about its files there.
    async fn save_memory(
        &self,
        desk: &Desk,
        mut notes: Vec<Note>,
        is_changed: bool,
        end: &mut CallEnd,
    ) -> Flow<()> {
        if is_changed {
            match desk.push_memory().await {
                Ok(more) => notes.extend(more),
                Err(error) => {
                    let reason = error.for_model()?;
                    end.notes.push(format!(
                        "[switchboard:memory]\nChanges in {MEMORY_ROOT} may not be saved yet; they are saved with the \
                         next call. {reason}"
                    ));
                }
            }
        }
        if notes.is_empty() {
            return Ok(());
        }
        for note in notes.iter().filter(|note| note.is_conflict) {
            self.report(ProblemKind::MemoryConflict, note.text.clone(), false)
                .await?;
        }
        let lines: Vec<String> = notes.into_iter().map(|note| note.text).collect();
        end.notes
            .push(format!("[switchboard:memory]\n{}", lines.join("\n")));
        Ok(())
    }

    async fn dispatch(
        &self,
        desk: &Desk,
        call: &ToolCall,
        cancel: &CancellationToken,
    ) -> ToolResult {
        let input = &call.input;
        let quick = async {
            match call.name.as_str() {
                "read" => files::read(desk, parse(input)?).await,
                "write" => files::write(desk, parse(input)?).await,
                "edit" => files::edit(desk, parse(input)?).await,
                "glob" => search::glob(desk, parse(input)?).await,
                "grep" => search::grep(desk, parse(input)?).await,
                "web_fetch" => fetch::web_fetch(desk, parse(input)?).await,
                "share_file" => self.share_file(desk, parse(input)?).await,
                "mcp_download" | "mcp_upload" => {
                    let http = &self.engine().mcp;
                    let (_, servers) = self.allowed_servers().await?;
                    let input = parse(input)?;
                    if call.name == "mcp_download" {
                        transfer::download(desk, http, &servers, input).await
                    } else {
                        transfer::upload(desk, http, &servers, input).await
                    }
                }
                other => Err(refused(format!("There is no tool '{other}'."))),
            }
        };
        if call.name != "bash" {
            return tokio::select! {
                end = quick => end,
                () = cancel.cancelled() => Ok(CallEnd::error(INTERRUPTED)),
            };
        }
        // the command is ended in the sandbox, too, and what it wrote until then is kept
        let ends_late = async {
            cancel.cancelled().await;
            tokio::time::sleep(STOPPING).await;
        };
        tokio::select! {
            end = shell::bash(desk, parse(input)?, cancel) => end,
            () = ends_late => Ok(CallEnd::error(INTERRUPTED)),
        }
    }

    async fn share_file(&self, desk: &Desk, input: files::PathInput) -> ToolResult {
        let path = desk.absolute(&input.file_path);
        let content = files::load(desk, &path, MAX_SHARED_BYTES).await?;
        let name = plain_name(&path);
        let mut step = self.step().await?;
        let file = step
            .offer_file(&name, files::kind_of(&path, &content), &content)
            .await?;
        step.commit().await?;
        Ok(CallEnd::text(format!(
            "{} is offered in your conversation ({} bytes).",
            file.name, file.size_bytes
        )))
    }

    /// Stores files of the agent's sandbox, so that a message can take them along.
    pub async fn store_files(&self, paths: &[String]) -> Result<Vec<FileRef>, ToolError> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let desk = self.desk().await?;
        let _ready = desk.ready().await?;
        let mut stored = Vec::with_capacity(paths.len());
        for path in paths {
            let path = desk.absolute(path);
            let content = files::load(&desk, &path, MAX_SHARED_BYTES).await?;
            let kind = files::kind_of(&path, &content);
            let name = plain_name(&path);
            stored.push(
                self.engine()
                    .db
                    .put_file(&name, kind, &content, None)
                    .await?,
            );
        }
        Ok(stored)
    }
}

/// Only after these tools the memory is looked through for changes.
fn may_write(tool: &str, input: &Value, absolute: impl Fn(&str) -> String) -> bool {
    match tool {
        "bash" => true,
        "write" | "edit" | "mcp_download" => ["file_path", "path"]
            .iter()
            .find_map(|name| input.get(name).and_then(Value::as_str))
            .is_some_and(|path| absolute(path).starts_with(MEMORY_ROOT)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn absolute_for_test(path: &str) -> String {
        path.strip_prefix("..").unwrap_or(path).to_owned()
    }

    #[test]
    fn memory_is_saved_after_every_tool_that_writes_there() {
        for (name, input) in [
            ("bash", json!({"command": "true"})),
            ("write", json!({"file_path": "/mnt/memory/notes/a.md"})),
            ("edit", json!({"path": "../mnt/memory/notes/a.md"})),
            (
                "mcp_download",
                json!({"url": "https://a.example.com/r/x", "file_path": "/mnt/memory/n/b.csv"}),
            ),
        ] {
            assert!(may_write(name, &input, absolute_for_test), "{name}");
        }
        for (name, input) in [
            ("write", json!({"file_path": "a.md"})),
            (
                "mcp_download",
                json!({"url": "https://a.example.com/mnt/memory/x", "file_path": "b.csv"}),
            ),
            (
                "mcp_upload",
                json!({"url": "https://a.example.com/u/x", "file_path": "/mnt/memory/n/b.csv"}),
            ),
            ("read", json!({"file_path": "/mnt/memory/notes/a.md"})),
        ] {
            assert!(!may_write(name, &input, absolute_for_test), "{name}");
        }
    }
}
