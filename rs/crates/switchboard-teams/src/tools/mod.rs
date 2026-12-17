//! Switchboard's tools for agents. They act in the session's own channel only. Each call is carried out at most
//! once: its row is inserted before it runs and its result is stored, so a pod that takes over a session answers
//! pending calls from the stored result instead of repeating them.

pub mod definitions;
mod handlers;
mod inputs;
mod reading;
pub mod waits;

use serde_json::Value;
use switchboard_core::{content::ContentBlock, event::IncomingEvent};
use time::OffsetDateTime;

use crate::{
    error::{Error, Result},
    platform::PlatformError,
    store::{
        bindings::Binding,
        sessions::SessionEntry,
        tool_calls::{CallStatus, ToolCall, Watched},
    },
    switchboard::Switchboard,
};
use definitions::ToolName;

const READ_ACCESS_DENIED: &str = "Switchboard is currently not allowed to read this channel’s messages. \
    Switchboard has warned the channel and notified its admins, so there is no need to report it. Posting (your \
    answers, send_update, start_new_conversation) still works.";
const INTERRUPTED: &str = "Switchboard was restarted while carrying out this call; it may or may not have taken \
    effect. Check before repeating it.";

/// The calling session and its channel.
pub struct ToolContext {
    pub entry: SessionEntry,
    pub binding: Binding,
}

/// What a tool call comes to.
enum Reply {
    /// A result for the agent.
    Value(Value),
    /// A `wait`, answered later: until when at the latest, and the conversation it watches.
    Wait {
        until: OffsetDateTime,
        watched: Option<Watched>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallState {
    Answered,
    /// A `wait` call; it is answered when the wait ends.
    Waiting,
    /// Another pod started the call moments ago and its result is not stored yet; look again later.
    Pending,
}

impl Switchboard {
    /// Answers a call, carrying it out the first time.
    pub async fn answer_call(
        &self,
        session_id: &str,
        event_id: &str,
        tool: &str,
        input: &Value,
    ) -> Result<CallState> {
        if !self
            .store
            .start_call(session_id, event_id, tool, self.now())
            .await?
        {
            return self.answer_known_call(session_id, event_id).await;
        }
        let (result, is_error) = match self.run_call(session_id, tool, input).await {
            Ok(Reply::Value(value)) => (value.to_string(), false),
            Ok(Reply::Wait { until, watched }) => {
                self.store
                    .start_wait(session_id, event_id, until, watched.as_ref())
                    .await?;
                tracing::info!(session_id, watching = watched.is_some(), "wait started");
                self.end_wait_for_queued_message(session_id).await?;
                return Ok(CallState::Waiting);
            }
            Err(error) => (failure(tool, &error), true),
        };
        tracing::info!(session_id, tool, is_error, "tool call carried out");
        let finished = self
            .store
            .finish_call(session_id, event_id, &result, is_error)
            .await?;
        if let Some(call) = finished {
            self.send_result(&call).await?;
        }
        Ok(CallState::Answered)
    }

    /// A call seen before: its result is sent unless it reached the session already.
    async fn answer_known_call(&self, session_id: &str, event_id: &str) -> Result<CallState> {
        let Some(call) = self.store.call(session_id, event_id).await? else {
            return Ok(CallState::Pending);
        };
        match call.status {
            CallStatus::Waiting => return Ok(CallState::Waiting),
            CallStatus::Done => {
                self.send_result(&call).await?;
                return Ok(CallState::Answered);
            }
            CallStatus::Started => {}
        }
        // only the pod with the lease carries out calls; a started call without a result for longer than a lease
        // was cut off (its pod died): it is answered as interrupted rather than carried out twice
        if call.started_at + self.timing.lease > self.now() {
            return Ok(CallState::Pending);
        }
        let interrupted = self
            .store
            .finish_call(session_id, event_id, INTERRUPTED, true)
            .await?;
        let Some(call) = interrupted else {
            return Ok(CallState::Pending);
        };
        self.send_result(&call).await?;
        Ok(CallState::Answered)
    }

    /// Sends a finished call's result to its session, once.
    pub async fn send_result(&self, call: &ToolCall) -> Result<()> {
        if call.answered_at.is_some() {
            return Ok(());
        }
        let result = IncomingEvent::CustomToolResult {
            custom_tool_use_id: call.event_id.clone(),
            content: vec![ContentBlock::text(
                call.result.as_deref().unwrap_or_default(),
            )],
            is_error: call.is_error,
        };
        match self.sessions.send(&call.session_id, vec![result]).await {
            Ok(_) | Err(switchboard_core::Error::NotFound(_)) => {}
            // a session waits for the result from the moment its log shows the call, so it was answered another way:
            // by an interrupt, or by an admin in the web app
            Err(switchboard_core::Error::Conflict(_)) => {
                tracing::info!(
                    session_id = call.session_id,
                    "tool result not needed any more"
                );
            }
            Err(error) => return Err(error.into()),
        }
        self.store
            .set_answered(&call.session_id, &call.event_id, self.now())
            .await?;
        Ok(())
    }

    async fn run_call(&self, session_id: &str, tool: &str, input: &Value) -> Result<Reply> {
        let name = ToolName::parse(tool)
            .ok_or_else(|| Error::refused(format!("unknown tool '{tool}'")))?;
        let entry = self
            .store
            .session_entry(session_id)
            .await?
            .filter(SessionEntry::is_active)
            .ok_or_else(|| Error::refused("this session has ended"))?;
        // after a disconnect nothing reaches the channel any more, also not from sessions still running
        let binding =
            self.store.binding(&entry.channel()).await?.ok_or_else(|| {
                Error::refused("the channel is no longer connected to Switchboard")
            })?;
        self.run_tool(name, &ToolContext { entry, binding }, input)
            .await
    }
}

/// A failure as the agent reads it, so it can act on it.
fn failure(tool: &str, error: &Error) -> String {
    match error {
        Error::Refused(reason) => format!("{tool}: {reason}"),
        Error::Platform(PlatformError::InvalidCursor) => format!("{tool}: {error}"),
        Error::Platform(PlatformError::ReadDenied) => {
            format!("{tool} failed: {READ_ACCESS_DENIED}")
        }
        _ => {
            tracing::warn!(%error, tool, "tool call failed");
            format!("{tool} failed: {}", error.reason())
        }
    }
}
