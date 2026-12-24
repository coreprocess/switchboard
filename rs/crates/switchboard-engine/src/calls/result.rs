//! Storing what a call came to.

use switchboard_core::{
    Error,
    content::ContentBlock,
    text::cut_bytes,
    tool::{BUILT_IN_TOOLS, uses_sandbox},
};
use switchboard_db::calls::{Outcome, ToolCall};

use super::{CallEnd, STORE_ATTEMPTS, STORE_PAUSE};
use crate::{
    crew::Member,
    flow::{Flow, Halt},
    inbox::name_files,
    transcript::storable_content,
};

/// Text of a result beyond this goes to a file in the sandbox.
pub(crate) const MAX_RESULT_BYTES: usize = 100_000;
/// What the model still sees of such a result.
const EXCERPT_BYTES: usize = 20_000;

impl Member {
    /// Stores the result, which wakes the agent if it did not wait for it.
    pub(super) async fn store_result(&self, call: &ToolCall, end: CallEnd) -> Flow<()> {
        let end = CallEnd {
            content: self.offload(call, storable_content(end.content)).await,
            ..end
        };
        let mut attempt = 1;
        loop {
            match self.try_store(call, &end).await {
                Err(Halt::Error(error @ Error::Internal(_))) if attempt < STORE_ATTEMPTS => {
                    tracing::warn!(agent = %self.id, call = %call.id, %error, "storing a result is tried again");
                    tokio::time::sleep(STORE_PAUSE).await;
                    attempt += 1;
                }
                result => return result,
            }
        }
    }

    async fn try_store(&self, call: &ToolCall, end: &CallEnd) -> Flow<()> {
        let mut outcome = Outcome {
            content: end.content.clone(),
            notes: end.notes.clone(),
            is_error: end.is_error,
        };
        let mut step = self.step().await?;
        if !end.file_ids.is_empty() {
            match step.take_files(&end.file_ids).await {
                Ok(files) => outcome.notes.push(name_files(&files)),
                Err(Error::Invalid(reason)) => {
                    // the transaction is of no use after this, and its locks have to go before the next one
                    drop(step);
                    step = self.step().await?;
                    outcome.content.push(ContentBlock::text(format!(
                        "The files that came with the result are missing: {reason}."
                    )));
                    outcome.is_error = true;
                }
                Err(error) => return Err(error.into()),
            }
        }
        step.finish_call(&call.id, outcome).await?;
        step.commit().await?;
        Ok(())
    }

    /// Puts a text that is too long for the conversation into a file, where the agent can search it.
    async fn offload(&self, call: &ToolCall, content: Vec<ContentBlock>) -> Vec<ContentBlock> {
        let mut kept = Vec::with_capacity(content.len());
        for (index, block) in content.into_iter().enumerate() {
            let text = match block {
                ContentBlock::Text { text } if text.len() > MAX_RESULT_BYTES => text,
                other => {
                    kept.push(other);
                    continue;
                }
            };
            let path = format!("/tmp/tool-results/{}-{index}.txt", call.id);
            let place = if self.save(&path, text.as_bytes()).await {
                format!("the complete text is in {path}")
            } else {
                "ask for less to see the rest".to_owned()
            };
            kept.push(ContentBlock::text(format!(
                "{}\n\n[The result is {} bytes long and cut here; {place}.]",
                cut_bytes(&text, EXCERPT_BYTES),
                text.len()
            )));
        }
        kept
    }

    async fn save(&self, path: &str, content: &[u8]) -> bool {
        let saved = async {
            if !self.has_sandbox().await? {
                return Ok(false);
            }
            let desk = self.desk().await?;
            let written = async {
                let _ready = desk.ready().await?;
                desk.write_file(path, content).await
            };
            Flow::Ok(written.await.is_ok())
        };
        saved.await.unwrap_or(false)
    }

    /// Whether the agent has a tool that works in a sandbox.
    async fn has_sandbox(&self) -> Flow<bool> {
        let db = &self.engine().db;
        let setup = db.setup(&self.id).await?;
        let environment = db.environment(&setup.environment_id).await?;
        Ok(environment.is_some_and(|environment| {
            BUILT_IN_TOOLS.iter().any(|name| {
                uses_sandbox(name) && self.engine().permission(&environment, name).is_some()
            })
        }))
    }
}
