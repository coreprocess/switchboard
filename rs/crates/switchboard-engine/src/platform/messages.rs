//! `send_message`.

use serde::Deserialize;
use serde_json::json;
use switchboard_core::{agent::AgentStatus, message::NewMessage, model::ToolSpec, text::quoted};

use super::{Said, crew::describe_state};
use crate::{crew::Member, tools::refused};

pub(super) fn spec() -> ToolSpec {
    super::spec(
        "send_message",
        "Writes to another agent of your crew. An agent that rests begins to work; one that works reads the message \
         between two steps. The answer of an agent below you comes to you as a message.",
        json!({
            "agent": {"type": "string", "description": "ID or name of the agent."},
            "text": {"type": "string"},
            "files": {
                "type": "array",
                "items": {"type": "string"},
                "description": "Files of your sandbox that go along, by path.",
            },
        }),
        &["agent"],
    )
}

#[derive(Deserialize)]
pub(super) struct MessageInput {
    agent: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    files: Vec<String>,
}

impl Member {
    pub(super) async fn send_message(&self, input: MessageInput) -> Said {
        let family = self.family().await?;
        let to = family.find(&input.agent)?;
        if to.id == self.id {
            return Err(refused("That is you."));
        }
        if input.text.trim().is_empty() && input.files.is_empty() {
            return Err(refused("The message is empty."));
        }
        let files = self.store_files(&input.files).await?;
        let message = NewMessage {
            file_ids: files.into_iter().map(|file| file.id).collect(),
            ..NewMessage::text(self.as_sender().await?, input.text)
        };
        self.engine().db.send(&to.id, &message, self.by()).await?;
        // one whose block ends only by itself stays blocked with the message unread
        let waits = to
            .blocked
            .as_ref()
            .is_some_and(|block| block.kind.ends_by_itself());
        let then = match to.status {
            _ if waits => "It reads the message when it can go on.",
            AgentStatus::Working => "It reads the message between two steps.",
            AgentStatus::Sleeping | AgentStatus::Blocked => "It begins to work on the message now.",
        };
        Ok(format!(
            "Sent. {} ({}) {} {then}",
            quoted(&to.name),
            to.id,
            describe_before(&describe_state(to)),
        ))
    }
}

/// The recipient's state when the message was written.
fn describe_before(state: &str) -> String {
    format!("{state} (before this message).")
}
