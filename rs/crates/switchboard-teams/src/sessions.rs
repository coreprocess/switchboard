//! Creating, messaging and ending sessions, and posting their answers into their threads.

use std::collections::BTreeMap;

use switchboard_core::{
    content::ContentBlock,
    event::IncomingEvent,
    id::{Kind, new_id},
    service::NewSession,
    session::{Resource, SessionStatus},
    text::clip,
};
use time::OffsetDateTime;

use crate::{
    conversations::Posting,
    deployments::system_appendix,
    error::{Error, Result},
    moment::local,
    platform::{Outbound, PlatformError},
    store::{
        bindings::Binding,
        posts::PostKind,
        sessions::{RunRef, SessionEntry, SessionKind, SessionState},
    },
    switchboard::Switchboard,
    text::{MAX_MESSAGE_UNITS, split_message},
    tools::definitions::tools_for,
};

/// Shown in the thread while a turn runs; replaced by the answer.
pub const WORKING_TEXT: &str = "⏳ Working…";

/// What metadata values and titles may hold.
const MAX_METADATA_CHARS: usize = 500;

/// Why a session is being created, and where it belongs.
pub struct CreateSession<'a> {
    pub binding: &'a Binding,
    pub kind: SessionKind,
    pub deployment_id: &'a str,
    /// Conversations: the thread.
    pub root_id: Option<&'a str>,
    /// Jobs: the run.
    pub run: Option<RunRef>,
    /// Number of the session in its thread.
    pub ordinal: i32,
    /// The thread's opening time (conversations) or the run's start (jobs).
    pub title_time: OffsetDateTime,
    /// Switchboard's part of the first message; it follows the deployment's.
    pub first_message: Vec<ContentBlock>,
    pub resources: Vec<Resource>,
}

pub fn end_notice(reason: &str) -> String {
    let why = match reason {
        "terminated" => "it was terminated",
        "deleted" => "it was deleted",
        "error" => "it stopped with an error",
        "budget_reached" => "it reached its budget",
        "archived" => "it was archived",
        other => other,
    };
    format!("ℹ️ The agent's session ended because {why}. The next message starts a new session.")
}

impl Switchboard {
    fn session_title(&self, new: &CreateSession<'_>) -> String {
        let time = local(new.title_time, &self.config.default_timezone);
        let base = format!(
            "{} · {} · {time}",
            new.binding.channel_name,
            new.kind.as_str()
        );
        if new.ordinal > 1 {
            format!("{base} · #{}", new.ordinal)
        } else {
            base
        }
    }

    /// Creates the session from its deployment (it starts working at once) and starts following it: the creating pod
    /// holds its lease. The session is recorded before it exists, so one whose pod dies meanwhile is followed by
    /// another pod, or its end is noticed when it was never created.
    pub async fn create_session(&self, new: CreateSession<'_>) -> Result<SessionEntry> {
        self.require_deployment(new.deployment_id, new.kind).await?;
        let mut metadata = BTreeMap::from([
            (
                "switchboard_binding".to_owned(),
                clip(&new.binding.channel_id, MAX_METADATA_CHARS),
            ),
            ("switchboard_kind".to_owned(), new.kind.as_str().to_owned()),
        ]);
        if let Some(root_id) = new.root_id {
            metadata.insert(
                "switchboard_conversation".to_owned(),
                clip(root_id, MAX_METADATA_CHARS),
            );
        }
        if let Some(run) = &new.run {
            metadata.insert(
                "switchboard_job_run".to_owned(),
                clip(
                    &format!("{}/{}", run.job_id, run.run_key),
                    MAX_METADATA_CHARS,
                ),
            );
        }
        let title = clip(&self.session_title(&new), MAX_METADATA_CHARS);
        let now = self.now();
        let (job_id, run_key) = new.run.map(|run| (run.job_id, run.run_key)).unzip();
        let entry = SessionEntry {
            session_id: new_id(Kind::Session),
            team_id: new.binding.team_id.clone(),
            channel_id: new.binding.channel_id.clone(),
            kind: new.kind,
            root_id: new.root_id.map(str::to_owned),
            job_id,
            run_key,
            deployment_id: new.deployment_id.to_owned(),
            ordinal: new.ordinal,
            state: SessionState::Active,
            end_reason: None,
            ended_at: None,
            watermark: 0,
            lease_owner: Some(self.pod_id.clone()),
            lease_until: Some(now + self.timing.lease),
            working_message_id: None,
            stopping: None,
            created_at: now,
            last_activity: now,
        };
        self.store.insert_session(&entry).await?;
        let created = self
            .sessions
            .create_session(NewSession {
                id: Some(entry.session_id.clone()),
                deployment_id: entry.deployment_id.clone(),
                title: Some(title),
                metadata,
                system_appendix: Some(system_appendix()),
                extra_tools: tools_for(new.kind),
                extra_resources: new.resources,
                first_message: new.first_message,
                uploads: Vec::new(),
                sender: None,
            })
            .await;
        let session = match created {
            Ok(session) => session,
            Err(error) => {
                if let Err(error) = self.forget_session(&entry.session_id).await {
                    tracing::warn!(%error, session_id = entry.session_id, "failed session not removed");
                }
                return Err(error.into());
            }
        };
        // meanwhile the channel may have been disconnected, which ended the record
        if let Ok(Some(known)) = self.store.session_entry(&entry.session_id).await
            && !known.is_active()
        {
            self.forget_session(&entry.session_id).await?;
            return Err(Error::refused("the session was ended while it started"));
        }
        tracing::info!(
            session_id = entry.session_id,
            kind = entry.kind.as_str(),
            channel_id = entry.channel_id,
            agent_version = session.agent.version,
            "session created"
        );
        self.wake(&entry.session_id);
        Ok(entry)
    }

    /// Deletes a session with everything about it; one that does not exist (any more) loses its record.
    pub async fn forget_session(&self, session_id: &str) -> Result<()> {
        self.sessions.delete_session(session_id).await?;
        Ok(self.store.delete_session_entry(session_id).await?)
    }

    /// Sends a message to a session, which always takes it: an idle session starts a turn with it, any other reads
    /// it after its turn.
    pub async fn send_message(
        &self,
        entry: &SessionEntry,
        content: Vec<ContentBlock>,
    ) -> Result<()> {
        self.send_event(entry, IncomingEvent::Message { content })
            .await
    }

    /// Sends a message or a confirmation, records the activity and follows the session. A message ends the waits
    /// of the session, so its turn can end and it reads the message.
    pub async fn send_event(&self, entry: &SessionEntry, event: IncomingEvent) -> Result<()> {
        self.store
            .touch_session(&entry.session_id, self.now())
            .await?;
        let is_message = matches!(event, IncomingEvent::Message { .. });
        self.sessions.send(&entry.session_id, vec![event]).await?;
        if is_message {
            self.end_waits_of(&entry.session_id).await;
        }
        self.wake(&entry.session_id);
        Ok(())
    }

    /// Posts the "working…" message in the session's thread unless one is shown already. It is a status, not a
    /// message of the conversation: it is not attributed and becomes one only when the answer replaces it. Only
    /// the session's follower posts it, when it sees a turn start: anyone else could be later than the answer.
    pub async fn ensure_working(&self, session_id: &str) -> Result<()> {
        let Some(entry) = self.store.session_entry(session_id).await? else {
            return Ok(());
        };
        let Some(root_id) = entry.root_id.as_deref().filter(|_| entry.is_active()) else {
            return Ok(());
        };
        if entry.working_message_id.is_some() {
            return Ok(());
        }
        let channel = entry.channel();
        let posted = self
            .platform
            .reply(&channel, root_id, &Outbound::text(WORKING_TEXT))
            .await;
        let message_id = match posted {
            Ok(message_id) => message_id,
            Err(error) => {
                tracing::warn!(%error, session_id, "working message not posted");
                return Ok(());
            }
        };
        if !self
            .store
            .set_working_message(session_id, &message_id)
            .await?
        {
            self.remove_message(&entry, root_id, &message_id).await;
        }
        Ok(())
    }

    /// Deletes a status message; one that stays is only untidy.
    async fn remove_message(&self, entry: &SessionEntry, root_id: &str, message_id: &str) {
        match self
            .platform
            .delete(&entry.channel(), root_id, message_id)
            .await
        {
            Ok(()) | Err(PlatformError::MessageGone) => {}
            Err(error) => {
                tracing::warn!(%error, session_id = entry.session_id, "working message not removed");
            }
        }
    }

    /// Posts the final answer of a turn, which replaces the "working…" message; an empty one only removes that. `seq`
    /// is the turn's end: when its answer was posted in part before (an error, a pod that died), the rest follows.
    pub async fn post_answer(&self, entry: &SessionEntry, seq: i64, text: &str) -> Result<()> {
        let Some(root_id) = &entry.root_id else {
            return Ok(());
        };
        let channel = entry.channel();
        let posting = Posting {
            kind: PostKind::Answer,
            session_id: Some(&entry.session_id),
        };
        let mut working = self.store.take_working_message(&entry.session_id).await?;
        let posted = self.store.posted_parts(&entry.session_id, seq).await?;
        for chunk in split_message(text, MAX_MESSAGE_UNITS)
            .into_iter()
            .skip(posted)
        {
            let content = Outbound::text(chunk);
            if let Some(message_id) = working.take() {
                match self
                    .publish_message(&channel, root_id, &message_id, &content, posting)
                    .await
                {
                    Ok(()) => {
                        self.store.count_posted_part(&entry.session_id, seq).await?;
                        continue;
                    }
                    // someone deleted the "working…" message: the answer is posted instead
                    Err(Error::Platform(PlatformError::MessageGone)) => {}
                    Err(error) => {
                        // the next attempt replaces it again
                        self.store
                            .set_working_message(&entry.session_id, &message_id)
                            .await?;
                        return Err(error);
                    }
                }
            }
            self.post_message(&channel, root_id, &content, posting)
                .await?;
            self.store.count_posted_part(&entry.session_id, seq).await?;
        }
        if let Some(message_id) = working {
            self.remove_message(entry, root_id, &message_id).await;
        }
        Ok(())
    }

    /// Posts an update during a turn and returns its message ID. The "working…" message moves below it, so the
    /// answer ends up after the updates.
    pub async fn post_update(&self, entry: &SessionEntry, text: &str) -> Result<Option<String>> {
        let Some(root_id) = &entry.root_id else {
            return Ok(None);
        };
        let channel = entry.channel();
        let posting = Posting {
            kind: PostKind::Update,
            session_id: Some(&entry.session_id),
        };
        let working = self.store.take_working_message(&entry.session_id).await?;
        if let Some(message_id) = &working {
            self.remove_message(entry, root_id, message_id).await;
        }
        let mut first = None;
        for chunk in split_message(text, MAX_MESSAGE_UNITS) {
            let message_id = self
                .post_message(&channel, root_id, &Outbound::text(chunk), posting)
                .await?;
            first.get_or_insert(message_id);
        }
        if working.is_some() {
            self.ensure_working(&entry.session_id).await?;
        }
        Ok(first)
    }

    /// Whether the session is over although its entry is active, and why.
    pub async fn session_over(&self, entry: &SessionEntry) -> Result<Option<&'static str>> {
        let session = self.sessions.session(&entry.session_id).await?;
        Ok(match session {
            None => Some("deleted"),
            Some(session) if session.archived_at.is_some() => Some("archived"),
            Some(session) if session.status == SessionStatus::Terminated => Some("terminated"),
            Some(_) => None,
        })
    }

    /// A session ended (terminated, deleted, budget, or archived by Switchboard). It leaves its thread, its cards
    /// close for good, and the thread gets a notice, except after an archive.
    pub async fn end_session(&self, session_id: &str, reason: &str) -> Result<()> {
        let state = if reason == "archived" {
            SessionState::Archived
        } else {
            SessionState::Ended
        };
        let Some(ended) = self
            .store
            .end_session_entry(session_id, state, reason, self.now())
            .await?
        else {
            return Ok(());
        };
        tracing::info!(session_id, reason, "session ended");
        let notify = state == SessionState::Ended && ended.stopping.is_none();
        self.leave_thread(&ended, reason, notify).await?;
        self.job_session_ended(&ended, reason).await
    }

    /// Detaches the session from its thread and closes its cards; optionally posts the end notice.
    async fn leave_thread(&self, entry: &SessionEntry, reason: &str, notify: bool) -> Result<()> {
        let Some(root_id) = &entry.root_id else {
            return Ok(());
        };
        if let Some(working) = self.store.take_working_message(&entry.session_id).await? {
            self.remove_message(entry, root_id, &working).await;
        }
        self.store
            .detach_session(&entry.channel_id, root_id, &entry.session_id, reason)
            .await?;
        self.close_cards(&entry.session_id).await?;
        // a thread deleted by people stays deleted: a notice would show it again
        if notify && !self.thread_deleted(entry, root_id).await {
            self.note(&entry.channel(), root_id, &end_notice(reason))
                .await;
        }
        Ok(())
    }

    /// When it cannot be told, the thread was not deleted.
    async fn thread_deleted(&self, entry: &SessionEntry, root_id: &str) -> bool {
        let channel = entry.channel();
        let thread = self
            .read(&channel, self.platform.thread(&channel, root_id))
            .await;
        matches!(thread, Ok(None))
    }

    /// Interrupts the session's current turn; `why` is kept, so its end can be told from others.
    pub async fn interrupt_session(&self, entry: &SessionEntry, why: &str) -> Result<()> {
        self.store.set_stopping(&entry.session_id, why).await?;
        let sent = self
            .sessions
            .send(&entry.session_id, vec![IncomingEvent::Interrupt {}])
            .await
            .map_err(Error::from);
        match sent {
            Err(error) if !error.session_took_nothing() => return Err(error),
            // a session that takes nothing has nothing to interrupt
            _ => {}
        }
        self.wake(&entry.session_id);
        Ok(())
    }

    /// Archives an idle session and treats it as ended without a notice. A running session is interrupted instead
    /// and archived once it is idle; returns whether it was archived.
    pub async fn archive_session(&self, entry: &SessionEntry, why: &str) -> Result<bool> {
        let session = self.sessions.session(&entry.session_id).await?;
        let status = session.as_ref().map(|session| session.status);
        if status == Some(SessionStatus::Running) {
            self.interrupt_session(entry, why).await?;
            return Ok(false);
        }
        self.store.set_stopping(&entry.session_id, why).await?;
        let open = session.is_some_and(|session| {
            session.status == SessionStatus::Idle && session.archived_at.is_none()
        });
        if open {
            match self.sessions.archive_session(&entry.session_id).await {
                Ok(()) | Err(switchboard_core::Error::NotFound(_)) => {}
                // it began to work again just now
                Err(switchboard_core::Error::Conflict(_)) => {
                    self.interrupt_session(entry, why).await?;
                    return Ok(false);
                }
                Err(error) => return Err(error.into()),
            }
        }
        self.end_session(&entry.session_id, "archived").await?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::end_notice;

    #[test]
    fn people_read_why_a_session_ended() {
        assert_eq!(
            end_notice("budget_reached"),
            "ℹ️ The agent's session ended because it reached its budget. The next message starts a new session."
        );
    }
}
