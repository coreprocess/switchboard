//! The port `SessionService` of the in-memory sessions.

use std::collections::HashMap;

use async_trait::async_trait;
use serde_json::json;
use switchboard_core::{
    Error, Result, Timestamp,
    agent::Agent,
    deployment::Deployment,
    event::{EventBody, IncomingEvent, SessionEvent},
    service::{EventQuery, NewSession, Order, SessionService},
    session::{Session, SessionStatus},
};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use super::sessions::{FakeSessions, Stored};

#[async_trait]
impl SessionService for FakeSessions {
    async fn deployments(&self) -> Result<Vec<Deployment>> {
        let state = self.state();
        let mut all: Vec<Deployment> = state
            .deployments
            .values()
            .filter(|deployment| deployment.archived_at.is_none())
            .cloned()
            .collect();
        all.sort_by(|a, b| a.spec.name.cmp(&b.spec.name));
        Ok(all)
    }

    async fn deployment(&self, id: &str) -> Result<Option<Deployment>> {
        Ok(self.state().deployments.get(id).cloned())
    }

    async fn agent(&self, id: &str, version: Option<i32>) -> Result<Option<Agent>> {
        let state = self.state();
        let versions = state.agents.get(id);
        Ok(versions.and_then(|versions| match version {
            None => versions.last().cloned(),
            Some(version) => versions.get(usize::try_from(version - 1).ok()?).cloned(),
        }))
    }

    async fn create_session(&self, new: NewSession) -> Result<Session> {
        let id = new.id.clone().unwrap_or_else(|| self.id("sesn_"));
        let message_id = self.id("sevt_");
        let running_id = self.id("sevt_");
        let (session, starts) = {
            let mut state = self.state();
            if std::mem::take(&mut state.failing_creation) {
                return Err(Error::internal("the database does not answer"));
            }
            let deployment = state
                .deployments
                .get(&new.deployment_id)
                .filter(|deployment| deployment.archived_at.is_none())
                .cloned()
                .ok_or_else(|| Error::not_found("the deployment"))?;
            let agent = state
                .agents
                .get(&deployment.spec.agent.id)
                .and_then(|versions| versions.last())
                .ok_or_else(|| Error::not_found("the agent"))?;
            let session: Session = serde_json::from_value(json!({
                "id": id,
                "space_id": deployment.space_id,
                "title": new.title,
                "status": "idle",
                "agent": { "id": agent.id, "name": agent.spec.name, "model": agent.spec.model },
                "deployment_id": deployment.id,
                "environment_id": deployment.spec.environment_id,
                "environment": { "networking": { "type": "unrestricted" } },
                "vault_ids": deployment.spec.vault_ids,
                "resources": new.extra_resources,
                "usage": switchboard_core::session::Usage::default(),
                "metadata": new.metadata,
                "created_at": Timestamp::now(),
                "updated_at": Timestamp::now(),
            }))
            .expect("a session");
            let mut first = deployment.spec.initial_message;
            first.extend(new.first_message.clone());
            let starts = !first.is_empty();
            let mut stored = Stored {
                session: session.clone(),
                events: Vec::new(),
                created_with: new,
                queue: Vec::new(),
                in_turn: starts,
                stop: None,
                interrupt: CancellationToken::new(),
                waiting: HashMap::new(),
            };
            if starts {
                stored.queue.push(first.clone());
                let message = EventBody::UserMessage { content: first };
                Self::append(&mut stored, message_id, message, false);
                Self::append(&mut stored, running_id, EventBody::StatusRunning {}, true);
            }
            let session = stored.session.clone();
            state.sessions.insert(id.clone(), stored);
            state.order.push(id.clone());
            (session, starts)
        };
        if starts {
            self.report(&id);
            self.start_turns(&id);
        }
        Ok(session)
    }

    async fn session(&self, id: &str) -> Result<Option<Session>> {
        let state = self.state();
        Ok(state.sessions.get(id).map(|stored| stored.session.clone()))
    }

    async fn send(&self, session_id: &str, events: Vec<IncomingEvent>) -> Result<Vec<String>> {
        let mut ids = Vec::new();
        let starts = {
            let mut state = self.state();
            if state.refusing.contains(session_id) {
                return Err(Error::invalid("the session takes no events"));
            }
            if state.failing_sends > 0 {
                state.failing_sends -= 1;
                return Err(Error::internal("the database does not answer"));
            }
            let stored = state
                .sessions
                .get_mut(session_id)
                .ok_or_else(|| Error::not_found("the session"))?;
            if stored.session.status == SessionStatus::Terminated {
                return Err(Error::conflict("the session has ended"));
            }
            for event in &events {
                if let IncomingEvent::CustomToolResult {
                    custom_tool_use_id: call,
                    ..
                }
                | IncomingEvent::ToolConfirmation {
                    tool_use_id: call, ..
                } = event
                    && !stored.waiting.contains_key(call)
                {
                    return Err(Error::conflict(format!("the call {call} is not open")));
                }
            }
            for event in events {
                let id = self.id("sevt_");
                let body = EventBody::from(event);
                let is_message = matches!(body, EventBody::UserMessage { .. });
                Self::append(stored, id.clone(), body.clone(), !is_message);
                ids.push(id);
                match &body {
                    EventBody::UserMessage { content } => stored.queue.push(content.clone()),
                    EventBody::UserInterrupt {} if stored.in_turn => stored.interrupt.cancel(),
                    EventBody::UserCustomToolResult {
                        custom_tool_use_id: call,
                        ..
                    }
                    | EventBody::UserToolConfirmation {
                        tool_use_id: call, ..
                    } => {
                        let answer = stored.waiting.remove(call);
                        if stored.waiting.is_empty() && stored.in_turn {
                            let running = self.id("sevt_");
                            Self::append(stored, running, EventBody::StatusRunning {}, true);
                        }
                        if let Some(answer) = answer {
                            let _ = answer.send(body.clone());
                        }
                    }
                    _ => {}
                }
            }
            let starts = !stored.in_turn && !stored.queue.is_empty();
            stored.in_turn |= starts;
            starts
        };
        self.report(session_id);
        if starts {
            self.start_turns(session_id);
        }
        Ok(ids)
    }

    async fn events(&self, session_id: &str, query: EventQuery) -> Result<Vec<SessionEvent>> {
        let state = self.state();
        let Some(stored) = state.sessions.get(session_id) else {
            return Err(Error::not_found("the session"));
        };
        let mut found: Vec<SessionEvent> = stored
            .events
            .iter()
            .filter(|event| query.after_seq.is_none_or(|after| event.seq > after))
            .filter(|event| query.before_seq.is_none_or(|before| event.seq < before))
            .filter(|event| {
                query.types.is_empty()
                    || query
                        .types
                        .iter()
                        .any(|name| name == event.body.type_name())
            })
            .cloned()
            .collect();
        if query.order == Order::NewestFirst {
            found.reverse();
        }
        found.truncate(usize::try_from(query.limit).expect("a limit"));
        Ok(found)
    }

    fn watch(&self) -> broadcast::Receiver<String> {
        self.reports.subscribe()
    }

    async fn archive_session(&self, id: &str) -> Result<()> {
        let status = match self.state().sessions.get(id) {
            None => return Err(Error::not_found("the session")),
            Some(stored) => stored.session.status,
        };
        match status {
            SessionStatus::Running => Err(Error::conflict("the session is running")),
            SessionStatus::Terminated => Ok(()),
            SessionStatus::Idle => {
                self.archive_silently(id);
                self.terminate(id);
                Ok(())
            }
        }
    }

    async fn delete_session(&self, id: &str) -> Result<()> {
        let mut state = self.state();
        if state.sessions.remove(id).is_some() {
            state.deleted_sessions.push(id.to_owned());
        }
        Ok(())
    }

    async fn put_file(&self, name: &str, _media_type: &str, content: Vec<u8>) -> Result<String> {
        let id = self.id("file_");
        let file = (name.to_owned(), content);
        self.state().files.insert(id.clone(), file);
        Ok(id)
    }

    async fn delete_file(&self, id: &str) -> Result<()> {
        match self.state().files.remove(id) {
            Some(_) => Ok(()),
            None => Err(Error::not_found("the file")),
        }
    }
}
