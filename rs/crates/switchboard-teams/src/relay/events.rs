//! Reading a followed session's events, in order, and keeping the watermark.

use switchboard_core::{
    event::{EventBody, SessionEvent},
    service::{EventQuery, Order},
    session::SessionStatus,
};
use tokio::sync::Notify;

use super::turn::{Step, Turn};
use crate::{error::Result, store::sessions::SessionEntry, switchboard::Switchboard};

/// What the relay acts on; everything else in a session's log is left out.
const RELEVANT: [&str; 10] = [
    "user.message",
    "user.tool_confirmation",
    "agent.message",
    "agent.tool_use",
    "agent.mcp_tool_use",
    "agent.custom_tool_use",
    "session.status_running",
    "session.status_idle",
    "session.status_terminated",
    "session.error",
];
const PAGE: i64 = 200;

/// An event that fails this often in a row is skipped, so it cannot block the session for good (for example a
/// thread deleted in Teams).
const MAX_FAILURES: u32 = 3;

/// Why the relay of a session stopped.
pub enum Relayed {
    /// It waits for people or for the end of a `wait`; the last event seen.
    Quiet(i64),
    /// The session is over.
    Ended,
}

fn relevant() -> Vec<String> {
    RELEVANT.iter().map(|name| (*name).to_owned()).collect()
}

/// How far a follower is.
struct Progress {
    /// The last event that was handled; on this pod only.
    seen: i64,
    turn: Turn,
    /// How often the next event failed.
    failures: u32,
}

enum Pass {
    /// Every event was handled; whether there were any.
    Done {
        any: bool,
    },
    /// An event cannot be handled yet.
    Blocked,
    Ended,
}

impl Switchboard {
    /// The last event the relay would act on; 0 when there is none.
    pub async fn latest_event(&self, session_id: &str) -> Result<i64> {
        let query = EventQuery {
            types: relevant(),
            order: Order::NewestFirst,
            limit: 1,
            ..EventQuery::default()
        };
        let latest = self.sessions.events(session_id, query).await?;
        Ok(latest.first().map_or(0, |event| event.seq))
    }

    /// Handles the session's events as they come, until nothing more is expected.
    pub(super) async fn relay_events(&self, entry: SessionEntry, signal: &Notify) -> Relayed {
        let session_id = &entry.session_id;
        let mut progress = Progress {
            seen: entry.watermark,
            turn: Turn::default(),
            failures: 0,
        };
        loop {
            let pass = self.relay_pass(session_id, &mut progress).await;
            let quiet = match pass {
                Ok(Pass::Ended) => return Relayed::Ended,
                Ok(Pass::Done { .. }) if progress.turn.waits_for_people() => true,
                Ok(Pass::Done { any: false }) => match self.look_at_quiet(session_id).await {
                    Ok(Quiet::Ended) => return Relayed::Ended,
                    Ok(Quiet::Idle) => true,
                    Ok(Quiet::Working) => false,
                    Err(error) => {
                        tracing::warn!(%error, session_id, "session not read");
                        false
                    }
                },
                Ok(Pass::Done { any: true } | Pass::Blocked) => false,
                Err(error) => {
                    tracing::warn!(%error, session_id, "session events not relayed");
                    false
                }
            };
            if quiet || self.stopping.is_cancelled() {
                return Relayed::Quiet(progress.seen);
            }
            tokio::select! {
                () = self.stopping.cancelled() => {}
                () = signal.notified() => {}
                () = tokio::time::sleep(self.timing.drain) => {}
            }
        }
    }

    /// Handles the events since the last pass. A failure is tried again with the next pass.
    async fn relay_pass(&self, session_id: &str, progress: &mut Progress) -> Result<Pass> {
        let mut any = false;
        loop {
            let query = EventQuery {
                after_seq: Some(progress.seen),
                types: relevant(),
                limit: PAGE,
                ..EventQuery::default()
            };
            let events = self.sessions.events(session_id, query).await?;
            if events.is_empty() {
                return Ok(Pass::Done { any });
            }
            any = true;
            for event in &events {
                if self.stopping.is_cancelled() {
                    return Ok(Pass::Blocked);
                }
                match self
                    .relay_event(session_id, event, &mut progress.turn)
                    .await
                {
                    Ok(Step::Next) => {}
                    Ok(Step::NotYet) => return Ok(Pass::Blocked),
                    Ok(Step::Ended) => return Ok(Pass::Ended),
                    Err(error) => {
                        progress.failures += 1;
                        if progress.failures < MAX_FAILURES {
                            return Err(error);
                        }
                        tracing::warn!(
                            %error,
                            session_id,
                            event_id = event.id,
                            event_type = event.body.type_name(),
                            "session event skipped"
                        );
                        progress.turn.skip(event);
                    }
                }
                progress.failures = 0;
                progress.seen = event.seq;
                // in the middle of a turn the mark stays, so a pod that takes over sees the whole turn
                if !progress.turn.is_open() {
                    self.store
                        .advance_watermark(session_id, &self.pod_id, event.seq)
                        .await?;
                }
            }
        }
    }

    /// Nothing new happened in a session that was expected to go on: it may be idle, or over without an event.
    async fn look_at_quiet(&self, session_id: &str) -> Result<Quiet> {
        let Some(entry) = self.store.session_entry(session_id).await? else {
            return Ok(Quiet::Ended);
        };
        if !entry.is_active() {
            return Ok(Quiet::Ended);
        }
        let session = self.sessions.session(session_id).await?;
        let reason = match session {
            None => "deleted",
            Some(session)
                if session.archived_at.is_some() || session.status == SessionStatus::Terminated =>
            {
                entry.unnoticed_end()
            }
            Some(session) if session.status == SessionStatus::Running => return Ok(Quiet::Working),
            Some(_) => return Ok(Quiet::Idle),
        };
        self.end_session(session_id, reason).await?;
        Ok(Quiet::Ended)
    }

    /// The events with these IDs; the turn's own ones are known, others are looked up in the latest ones.
    pub(super) async fn events_by_id(
        &self,
        session_id: &str,
        turn: &Turn,
        ids: &[String],
    ) -> Result<Vec<SessionEvent>> {
        let mut found: Vec<SessionEvent> = ids.iter().filter_map(|id| turn.call(id)).collect();
        if found.len() == ids.len() {
            return Ok(found);
        }
        let query = EventQuery {
            types: [
                "agent.custom_tool_use",
                "agent.tool_use",
                "agent.mcp_tool_use",
            ]
            .map(str::to_owned)
            .to_vec(),
            order: Order::NewestFirst,
            limit: PAGE,
            ..EventQuery::default()
        };
        let latest = self.sessions.events(session_id, query).await?;
        let missing = latest.into_iter().filter(|event| {
            ids.contains(&event.id) && !found.iter().any(|known| known.id == event.id)
        });
        let missing: Vec<SessionEvent> = missing.collect();
        found.extend(missing);
        Ok(found)
    }
}

enum Quiet {
    Idle,
    Working,
    Ended,
}

impl SessionEntry {
    /// The end of a session that ended without its follower seeing it happen.
    pub(super) fn unnoticed_end(&self) -> &'static str {
        if self.stopping.is_some() {
            "archived"
        } else {
            "terminated"
        }
    }
}

/// Whether the event is a call that may wait for a result or a confirmation.
pub(super) const fn is_call(body: &EventBody) -> bool {
    matches!(
        body,
        EventBody::AgentCustomToolUse { .. }
            | EventBody::AgentToolUse { .. }
            | EventBody::AgentMcpToolUse { .. }
    )
}
