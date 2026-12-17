//! What each event of a session means for its thread.

use std::collections::HashMap;

use switchboard_core::{
    content::text_of,
    event::{EventBody, SessionErrorKind, SessionEvent, StopReason},
};

use super::events::is_call;
use crate::{
    error::Result,
    moment::utc_day,
    store::{seen::Once, sessions::SessionEntry},
    switchboard::Switchboard,
    tools::CallState,
};

const RETRIES_EXHAUSTED: &str =
    "⚠️ The agent’s turn failed after several retries. Send a message to try again.";
const REFUSAL: &str = "⚠️ The agent declined to continue this turn.";

/// Reasons of Switchboard to stop a session that mean "archive it once it is idle".
pub const STOP_TO_ARCHIVE: [&str; 4] = ["disconnected", "retention", "inactive", "claim_lost"];

pub enum Step {
    Next,
    /// A tool call cannot be answered yet: the event is looked at again later.
    NotYet,
    Ended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Standing {
    /// Nothing is known yet.
    #[default]
    Unknown,
    /// A turn is open.
    Working,
    /// The session goes on by itself: its tool results were sent.
    Continuing,
    /// It waits for people, or for nothing.
    Resting,
}

/// The session's current turn, as far as it was seen.
#[derive(Debug, Default)]
pub struct Turn {
    /// The last text; the turn's answer unless a tool call follows.
    final_text: String,
    calls: HashMap<String, SessionEvent>,
    standing: Standing,
}

impl Turn {
    /// Whether a pod that takes over has to see events again.
    pub fn is_open(&self) -> bool {
        self.standing == Standing::Working
    }

    pub fn waits_for_people(&self) -> bool {
        self.standing == Standing::Resting
    }

    pub fn call(&self, event_id: &str) -> Option<SessionEvent> {
        self.calls.get(event_id).cloned()
    }

    /// An event that keeps failing is passed over; after a turn's end nothing of the turn counts any more.
    pub fn skip(&mut self, event: &SessionEvent) {
        if let EventBody::StatusIdle { .. } = event.body {
            self.settle(Standing::Continuing);
        }
    }

    fn settle(&mut self, standing: Standing) {
        self.final_text.clear();
        self.calls.clear();
        self.standing = standing;
    }
}

/// Who has to act after a pause.
enum Next {
    People,
    Agent,
    NotYet,
}

impl Switchboard {
    pub(super) async fn relay_event(
        &self,
        session_id: &str,
        event: &SessionEvent,
        turn: &mut Turn,
    ) -> Result<Step> {
        // a subagent's words are not the session's answer, but its calls wait for people and tools alike
        let of_subagent = event.session_thread_id.is_some();
        if is_call(&event.body) {
            turn.calls.insert(event.id.clone(), event.clone());
            turn.standing = Standing::Working;
        }
        match &event.body {
            EventBody::UserMessage { .. } => {
                // also a message from outside Teams ends the session's waits
                if event.processed_at.is_none() {
                    self.end_waits_of(session_id).await;
                }
            }
            EventBody::UserToolConfirmation {
                tool_use_id,
                result,
                ..
            } => self.confirmation_given(tool_use_id, *result).await?,
            EventBody::AgentCustomToolUse { name, input } => {
                // text before a tool call is not the turn's final answer
                if !of_subagent {
                    turn.final_text.clear();
                }
                self.answer_call(session_id, &event.id, name, input).await?;
            }
            EventBody::AgentToolUse { .. } | EventBody::AgentMcpToolUse { .. } if !of_subagent => {
                turn.final_text.clear();
            }
            EventBody::AgentMessage { content } if !of_subagent => {
                turn.standing = Standing::Working;
                let text = text_of(content);
                if !text.is_empty() {
                    turn.final_text = text;
                }
            }
            EventBody::StatusRunning {} if !of_subagent => {
                turn.standing = Standing::Working;
                // a turn that starts with a queued message has no "working…" message yet
                self.ensure_working(session_id).await?;
            }
            EventBody::StatusIdle { stop_reason } if !of_subagent => {
                return self
                    .turn_stopped(session_id, event.seq, stop_reason, turn)
                    .await;
            }
            EventBody::StatusTerminated {} if !of_subagent => {
                let Some(entry) = self.store.session_entry(session_id).await? else {
                    return Ok(Step::Ended);
                };
                let wanted = entry
                    .stopping
                    .as_deref()
                    .is_some_and(|why| STOP_TO_ARCHIVE.contains(&why));
                let reason = if wanted { "archived" } else { "terminated" };
                self.end_session(session_id, reason).await?;
                return Ok(Step::Ended);
            }
            EventBody::Error { error } => {
                tracing::info!(session_id, kind = ?error.kind, retrying = error.retrying, "session error");
                if error.kind == SessionErrorKind::McpAuthenticationFailed {
                    // only a notice: the session's answers do not wait for it, and the next error tries again
                    if let Err(error) = self.credential_notice(session_id).await {
                        tracing::warn!(%error, session_id, "credential notice not posted");
                    }
                }
            }
            _ => {}
        }
        Ok(Step::Next)
    }

    async fn turn_stopped(
        &self,
        session_id: &str,
        seq: i64,
        stop: &StopReason,
        turn: &mut Turn,
    ) -> Result<Step> {
        let entry = self.store.session_entry(session_id).await?;
        let Some(entry) = entry.filter(SessionEntry::is_active) else {
            return Ok(Step::Ended);
        };
        if !matches!(stop, StopReason::RequiresAction { .. }) {
            self.close_confirmations(session_id).await?;
        }
        let next = match stop {
            StopReason::EndTurn => {
                // ending the run can be repeated, so it comes first: a retry then posts the answer once
                self.job_turn_ended(&entry, &turn.final_text).await?;
                self.post_answer(&entry, seq, &turn.final_text).await?;
                Next::People
            }
            StopReason::RequiresAction { event_ids } => {
                self.answer_calls(&entry, event_ids, turn).await?
            }
            StopReason::BudgetReached => {
                if !turn.final_text.is_empty() {
                    self.post_answer(&entry, seq, &turn.final_text).await?;
                }
                self.end_session(session_id, "budget_reached").await?;
                return Ok(Step::Ended);
            }
            StopReason::RetriesExhausted => {
                self.turn_failed(&entry, seq, turn, "retries_exhausted", RETRIES_EXHAUSTED)
                    .await?;
                Next::People
            }
            StopReason::Refusal { .. } => {
                self.turn_failed(&entry, seq, turn, "refusal", REFUSAL)
                    .await?;
                Next::People
            }
        };
        match next {
            Next::NotYet => return Ok(Step::NotYet),
            Next::Agent => {
                turn.settle(Standing::Continuing);
                return Ok(Step::Next);
            }
            Next::People => turn.settle(Standing::Resting),
        }
        // the reason may have come up during this turn
        let entry = self.store.session_entry(session_id).await?;
        let Some(entry) = entry.filter(SessionEntry::is_active) else {
            return Ok(Step::Ended);
        };
        if let Some(why) = entry
            .stopping
            .as_deref()
            .filter(|why| STOP_TO_ARCHIVE.contains(why))
            && self.archive_session(&entry, why).await?
        {
            return Ok(Step::Ended);
        }
        Ok(Step::Next)
    }

    async fn turn_failed(
        &self,
        entry: &SessionEntry,
        seq: i64,
        turn: &Turn,
        reason: &str,
        notice: &str,
    ) -> Result<()> {
        self.job_turn_failed(entry, reason).await?;
        if let Some(root_id) = &entry.root_id {
            self.post_answer(entry, seq, &turn.final_text).await?;
            self.note(&entry.channel(), root_id, notice).await;
        }
        Ok(())
    }

    /// The session waits for tool results (Switchboard answers its own), for confirmations (people answer) or for
    /// the end of a `wait`. While anything stays open the session waits for the outside world: its lease is
    /// released, and whoever answers wakes it.
    async fn answer_calls(
        &self,
        entry: &SessionEntry,
        event_ids: &[String],
        turn: &Turn,
    ) -> Result<Next> {
        let events = self
            .events_by_id(&entry.session_id, turn, event_ids)
            .await?;
        let mut confirmations = Vec::new();
        let mut pending = false;
        let mut waiting = false;
        for event in &events {
            let EventBody::AgentCustomToolUse { name, input } = &event.body else {
                confirmations.push(event);
                continue;
            };
            let state = self
                .answer_call(&entry.session_id, &event.id, name, input)
                .await?;
            pending |= state == CallState::Pending;
            waiting |= state == CallState::Waiting;
        }
        if pending {
            return Ok(Next::NotYet);
        }
        if confirmations.is_empty() {
            return Ok(if waiting { Next::People } else { Next::Agent });
        }
        // a background session needs a thread where people can decide
        let moved = match entry.root_id {
            Some(_) => None,
            None => self.move_to_thread(entry, "needs_confirmation").await?,
        };
        let entry = moved.as_ref().unwrap_or(entry);
        for event in confirmations {
            self.ask_confirmation(entry, event).await?;
        }
        Ok(Next::People)
    }

    /// An MCP server refused a credential that could not be refreshed: the channel learns of it, at most once a
    /// day per channel and vaults.
    async fn credential_notice(&self, session_id: &str) -> Result<()> {
        let Some(entry) = self.store.session_entry(session_id).await? else {
            return Ok(());
        };
        let Some(binding) = self.store.binding(&entry.channel()).await? else {
            return Ok(());
        };
        let vaults = self
            .sessions
            .session(session_id)
            .await?
            .map(|session| session.vault_ids)
            .unwrap_or_default();
        let now = self.now();
        let key = format!("{}|{}|{}", entry.channel_id, utc_day(now), vaults.join(","));
        if !self
            .store
            .first_time(Once::CredentialNotice, &key, now)
            .await?
        {
            return Ok(());
        }
        let names: Vec<String> = vaults.iter().map(|vault| format!("`{vault}`")).collect();
        let place = match names.as_slice() {
            [] => String::new(),
            [only] => format!(" in vault {only}"),
            several => format!(" in one of the vaults {}", several.join(", ")),
        };
        let text = format!(
            "⚠️ A credential{place} could not be refreshed. Agent sessions of this channel may fail to reach the \
             service it signs in to until the credential is renewed in Switchboard’s web interface."
        );
        let posted = self.channel_notice(&binding, &text).await;
        if posted.is_err() {
            self.store.forget_seen(Once::CredentialNotice, &key).await?;
        }
        posted
    }
}
