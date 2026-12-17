//! The `wait` tool: a session pauses until its deadline, a new message in a conversation it watches, or a message
//! for itself. A waiting call is a stored tool call; nobody follows the session meanwhile. Every pod's timer
//! answers due waits, and the pod that sees a message answers the waits on its conversation. Each wait is ended
//! once: the change from `waiting` to `done` is a conditional write.
//!
//! A session only reads a message for itself after its turn has ended, so a wait never pauses over one: the sender
//! ends it, and a wait that starts while a message is queued ends at once.

use std::sync::Arc;

use serde_json::json;
use switchboard_core::{
    service::{EventQuery, Order},
    text::{clip, neutralise},
};
use time::OffsetDateTime;

use crate::{
    error::Result,
    moment::iso,
    store::tool_calls::{ToolCall, Waiting, Watched},
    switchboard::Switchboard,
};

pub const MAX_WAIT_MINUTES: u32 = 5;

/// The newest messages of a session looked at for a queued one.
const QUEUED_MESSAGES: i64 = 20;

/// Tells a waiting agent how to get its message.
const OWN_MESSAGE_HINT: &str = "A message for you is waiting. End your turn to receive it.";

/// A message as a waiting session learns about it, in brief.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeenMessage {
    pub from: String,
    pub at: OffsetDateTime,
    pub text: String,
}

impl Switchboard {
    pub async fn wait_loop(self: Arc<Self>) {
        while self.pause(self.timing.wait_tick).await {
            self.end_due_waits().await;
        }
    }

    /// Answers the waits whose deadline has passed, and those that ended without their session hearing of it.
    async fn end_due_waits(&self) {
        let timeout = json!({ "reason": "timeout" }).to_string();
        self.end_waits(Waiting::Due(self.now()), &timeout).await;
        match self.store.unanswered_waits().await {
            Ok(calls) => self.send_ended(calls).await,
            Err(error) => tracing::warn!(%error, "unanswered waits not read"),
        }
    }

    /// A new message in a conversation: the waits watching it end. Best effort: whoever reports the message has
    /// posted or delivered it already, and a wait that is not ended here ends at its deadline.
    pub async fn end_waits_watching(&self, channel_id: &str, root_id: &str, message: &SeenMessage) {
        let result = json!({
            "reason": "conversation_message",
            "conversation_id": root_id,
            "message": {
                "from": clip(&neutralise(&message.from), 200),
                "at": iso(message.at),
                "text": clip(&neutralise(&message.text), 500),
            },
        });
        let watched = Watched {
            channel_id: channel_id.to_owned(),
            root_id: root_id.to_owned(),
        };
        self.end_waits(Waiting::Watching(&watched), &result.to_string())
            .await;
    }

    /// A message for the session itself (a reply, a click, a session message): its waits end.
    pub async fn end_waits_of(&self, session_id: &str) {
        let result = json!({ "reason": "own_message", "hint": OWN_MESSAGE_HINT });
        self.end_waits(Waiting::Session(session_id), &result.to_string())
            .await;
    }

    /// A wait was stored: it ends at once when a message for the session is queued already.
    pub async fn end_wait_for_queued_message(&self, session_id: &str) -> Result<()> {
        let query = EventQuery {
            types: vec!["user.message".to_owned()],
            order: Order::NewestFirst,
            limit: QUEUED_MESSAGES,
            ..EventQuery::default()
        };
        let messages = self.sessions.events(session_id, query).await?;
        if messages
            .iter()
            .any(|message| message.processed_at.is_none())
        {
            self.end_waits_of(session_id).await;
        }
        Ok(())
    }

    async fn end_waits(&self, waiting: Waiting<'_>, result: &str) {
        match self.store.end_waits(waiting, result).await {
            Ok(calls) => self.send_ended(calls).await,
            Err(error) => tracing::warn!(%error, "waits not ended"),
        }
    }

    /// Sends the results of ended waits; one that cannot be sent now is sent by a later tick.
    async fn send_ended(&self, calls: Vec<ToolCall>) {
        for call in calls {
            match self.send_result(&call).await {
                Ok(()) => {
                    tracing::info!(session_id = call.session_id, "wait ended");
                    self.wake(&call.session_id);
                }
                Err(error) => {
                    tracing::warn!(%error, session_id = call.session_id, "wait result not sent");
                }
            }
        }
    }
}
