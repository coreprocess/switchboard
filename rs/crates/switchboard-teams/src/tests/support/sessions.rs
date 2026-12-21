//! Sessions in memory, with the behaviour the port promises: messages are always taken and read when the turn
//! ends, results nobody waits for are conflicts, every event is reported to followers. The agent's turns are
//! scripted.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{
        Arc, Mutex, MutexGuard, Weak,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use futures::future::BoxFuture;
use serde_json::json;
use switchboard_core::{
    Timestamp,
    agent::{Agent, Tool},
    content::ContentBlock,
    deployment::Deployment,
    event::{EventBody, SessionEvent, StopReason},
    service::NewSession,
    session::{Session, SessionStatus},
};
use tokio::sync::{broadcast, oneshot};
use tokio_util::sync::CancellationToken;

use super::agent::Turn;

type Script = Arc<dyn Fn(Turn) -> BoxFuture<'static, ()> + Send + Sync>;

/// The workspace of everything here.
const SPACE: &str = "space_00000001";

pub struct Stored {
    pub session: Session,
    pub events: Vec<SessionEvent>,
    pub created_with: NewSession,
    /// Messages that wait for the next turn.
    pub(super) queue: Vec<Vec<ContentBlock>>,
    /// Whether turns are being run; also while the session is paused.
    pub(super) in_turn: bool,
    pub(super) stop: Option<StopReason>,
    pub(super) interrupt: CancellationToken,
    pub(super) waiting: HashMap<String, oneshot::Sender<EventBody>>,
}

#[derive(Default)]
pub(super) struct State {
    pub(super) sessions: BTreeMap<String, Stored>,
    /// In the order they were created.
    pub(super) order: Vec<String>,
    pub(super) deployments: BTreeMap<String, Deployment>,
    pub(super) agents: BTreeMap<String, Vec<Agent>>,
    pub(super) files: BTreeMap<String, (String, Vec<u8>)>,
    pub(super) deleted_sessions: Vec<String>,
    /// Sessions that refuse every event.
    pub(super) refusing: HashSet<String>,
    /// How many of the next events are lost to a passing error.
    pub(super) failing_sends: usize,
    /// Whether the next session cannot be created.
    pub(super) failing_creation: bool,
}

pub struct FakeSessions {
    state: Mutex<State>,
    script: Mutex<Script>,
    pub(super) reports: broadcast::Sender<String>,
    /// Reports get lost while set.
    pub silent: AtomicBool,
    next_id: AtomicUsize,
    this: Weak<Self>,
}

impl FakeSessions {
    /// The agent of a new one answers "Echo: <last line>".
    pub fn new() -> Arc<Self> {
        let echo: Script = Arc::new(|turn: Turn| {
            Box::pin(async move { turn.say(format!("Echo: {}", turn.last_line())) })
        });
        Arc::new_cyclic(|this| Self {
            state: Mutex::default(),
            script: Mutex::new(echo),
            reports: broadcast::channel(1024).0,
            silent: AtomicBool::new(false),
            next_id: AtomicUsize::new(1),
            this: Weak::clone(this),
        })
    }

    /// What the agent does in each turn.
    pub fn script<F>(&self, script: impl Fn(Turn) -> F + Send + Sync + 'static)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        *self.script.lock().expect("no poison") =
            Arc::new(move |turn: Turn| -> BoxFuture<'static, ()> { Box::pin(script(turn)) });
    }

    pub(super) fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("no poison")
    }

    pub(super) fn id(&self, prefix: &str) -> String {
        let next = self.next_id.fetch_add(1, Ordering::Relaxed);
        format!("{prefix}{next:08}")
    }

    /// A new version of the agent.
    pub fn add_agent(&self, id: &str, name: &str, tools: &[Tool]) {
        let mut state = self.state();
        let versions = state.agents.entry(id.to_owned()).or_default();
        let agent = json!({
            "id": id,
            "space_id": SPACE,
            "version": versions.len() + 1,
            "name": name,
            "model": { "id": "test-model" },
            "system": "You watch the deployments.",
            "tools": tools,
            "created_at": Timestamp::now(),
            "updated_at": Timestamp::now(),
        });
        versions.push(serde_json::from_value(agent).expect("an agent"));
    }

    pub fn add_deployment(&self, id: &str, name: &str, agent_id: &str, initial: &str) {
        let content: Vec<ContentBlock> = Some(initial)
            .filter(|text| !text.is_empty())
            .map(ContentBlock::text)
            .into_iter()
            .collect();
        let deployment = json!({
            "id": id,
            "space_id": SPACE,
            "name": name,
            "agent": { "id": agent_id },
            "environment_id": "env_00000001",
            "vault_ids": ["vlt_00000001"],
            "initial_message": content,
            "created_at": Timestamp::now(),
            "updated_at": Timestamp::now(),
        });
        let deployment = serde_json::from_value(deployment).expect("a deployment");
        self.state().deployments.insert(id.to_owned(), deployment);
    }

    pub fn archive_deployment(&self, id: &str, archived: bool) {
        let mut state = self.state();
        let deployment = state.deployments.get_mut(id).expect("a known deployment");
        deployment.archived_at = archived.then(Timestamp::now);
    }

    pub fn refuse(&self, session_id: &str) {
        self.state().refusing.insert(session_id.to_owned());
    }

    pub fn fail_sends(&self, count: usize) {
        self.state().failing_sends = count;
    }

    pub fn fail_creation(&self) {
        self.state().failing_creation = true;
    }

    /// Session IDs in the order they were created.
    pub fn ids(&self) -> Vec<String> {
        self.state().order.clone()
    }

    pub fn count(&self) -> usize {
        self.state().order.len()
    }

    pub fn deleted(&self) -> Vec<String> {
        self.state().deleted_sessions.clone()
    }

    pub fn files(&self) -> BTreeMap<String, (String, Vec<u8>)> {
        self.state().files.clone()
    }

    pub fn inspect<T>(&self, session_id: &str, look: impl FnOnce(&Stored) -> T) -> T {
        look(
            self.state()
                .sessions
                .get(session_id)
                .expect("a known session"),
        )
    }

    pub fn status(&self, session_id: &str) -> SessionStatus {
        self.inspect(session_id, |stored| stored.session.status)
    }

    /// Texts of the messages the session received, in order.
    pub fn received(&self, session_id: &str) -> Vec<String> {
        self.bodies(session_id, |body| match body {
            EventBody::UserMessage { content } => Some(switchboard_core::content::text_of(content)),
            _ => None,
        })
    }

    pub fn bodies<T>(&self, session_id: &str, look: impl Fn(&EventBody) -> Option<T>) -> Vec<T> {
        self.inspect(session_id, |stored| {
            stored
                .events
                .iter()
                .filter_map(|event| look(&event.body))
                .collect()
        })
    }

    /// Texts of the results given for a call.
    pub fn results(&self, session_id: &str, call_id: &str) -> Vec<String> {
        self.bodies(session_id, |body| match body {
            EventBody::UserCustomToolResult {
                custom_tool_use_id,
                content,
                ..
            } if custom_tool_use_id == call_id => Some(switchboard_core::content::text_of(content)),
            _ => None,
        })
    }

    pub(super) fn append(
        stored: &mut Stored,
        id: String,
        body: EventBody,
        processed: bool,
    ) -> SessionEvent {
        match &body {
            EventBody::StatusRunning {} => stored.session.status = SessionStatus::Running,
            EventBody::StatusIdle { .. } => stored.session.status = SessionStatus::Idle,
            EventBody::StatusTerminated {} => stored.session.status = SessionStatus::Terminated,
            _ => {}
        }
        let event = SessionEvent {
            id,
            seq: i64::try_from(stored.events.len() + 1).expect("few events"),
            session_thread_id: None,
            created_at: Timestamp::now(),
            processed_at: processed.then(Timestamp::now),
            sent_by: None,
            body,
        };
        stored.events.push(event.clone());
        event
    }

    pub(super) fn report(&self, session_id: &str) {
        if !self.silent.load(Ordering::Relaxed) {
            let _ = self.reports.send(session_id.to_owned());
        }
    }

    /// Adds an event from the session's side.
    pub fn emit(&self, session_id: &str, body: EventBody) -> SessionEvent {
        let id = self.id("sevt_");
        let event = {
            let mut state = self.state();
            let stored = state.sessions.get_mut(session_id).expect("a known session");
            Self::append(stored, id, body, true)
        };
        self.report(session_id);
        event
    }

    /// A call that takes a result, without a turn that waits for it. `before` learns its ID before anyone else
    /// can see it.
    pub async fn emit_call(
        &self,
        session_id: &str,
        name: &str,
        input: serde_json::Value,
        before: impl AsyncFnOnce(&str),
    ) -> String {
        let id = self.id("sevt_");
        before(&id).await;
        let mut state = self.state();
        let stored = state.sessions.get_mut(session_id).expect("a known session");
        stored.waiting.insert(id.clone(), oneshot::channel().0);
        let name = name.to_owned();
        Self::append(
            stored,
            id.clone(),
            EventBody::AgentCustomToolUse { name, input },
            true,
        );
        id
    }

    /// The session ends from outside, as in the web interface.
    pub fn terminate(&self, session_id: &str) {
        self.emit(session_id, EventBody::StatusTerminated {});
    }

    /// Ends without an event.
    pub fn archive_silently(&self, session_id: &str) {
        let mut state = self.state();
        let stored = state.sessions.get_mut(session_id).expect("a known session");
        stored.session.archived_at = Some(Timestamp::now());
        stored.session.status = SessionStatus::Terminated;
    }

    pub(super) fn stop_turn(&self, session_id: &str, reason: StopReason) {
        let mut state = self.state();
        let stored = state.sessions.get_mut(session_id).expect("a known session");
        stored.stop = Some(reason);
    }

    /// Emits a call and waits for what answers it.
    pub(super) async fn paused_for(&self, session_id: &str, call: EventBody) -> EventBody {
        let id = self.id("sevt_");
        let idle_id = self.id("sevt_");
        let (answer, answered) = oneshot::channel();
        {
            let mut state = self.state();
            let stored = state.sessions.get_mut(session_id).expect("a known session");
            stored.waiting.insert(id.clone(), answer);
            Self::append(stored, id.clone(), call, true);
            let stop_reason = StopReason::RequiresAction {
                event_ids: vec![id],
            };
            Self::append(stored, idle_id, EventBody::StatusIdle { stop_reason }, true);
        }
        self.report(session_id);
        answered.await.expect("the session lives")
    }

    pub(super) fn start_turns(&self, session_id: &str) {
        let this = self.this.upgrade().expect("in use");
        let session_id = session_id.to_owned();
        tokio::spawn(async move { while this.run_turn(&session_id).await {} });
    }

    /// One turn with everything that is queued; `false` when nothing is.
    async fn run_turn(self: &Arc<Self>, session_id: &str) -> bool {
        let running_id = self.id("sevt_");
        let (turn, interrupt) = {
            let mut state = self.state();
            let Some(stored) = state.sessions.get_mut(session_id) else {
                return false;
            };
            if stored.queue.is_empty() || stored.session.archived_at.is_some() {
                stored.in_turn = false;
                return false;
            }
            let content = std::mem::take(&mut stored.queue).concat();
            for event in &mut stored.events {
                event.processed_at.get_or_insert_with(Timestamp::now);
            }
            stored.stop = None;
            if stored.session.status != SessionStatus::Running {
                Self::append(stored, running_id, EventBody::StatusRunning {}, true);
            }
            let turn = Turn {
                sessions: Arc::clone(self),
                session_id: session_id.to_owned(),
                content,
            };
            (turn, stored.interrupt.clone())
        };
        self.report(session_id);
        let script = Arc::clone(&*self.script.lock().expect("no poison"));
        tokio::select! {
            () = script(turn) => {}
            () = interrupt.cancelled() => {}
        }
        let idle_id = self.id("sevt_");
        {
            let mut state = self.state();
            let Some(stored) = state.sessions.get_mut(session_id) else {
                return false;
            };
            stored.waiting.clear();
            stored.interrupt = CancellationToken::new();
            if stored.session.status == SessionStatus::Terminated {
                return false;
            }
            let stop_reason = stored.stop.take().unwrap_or(StopReason::EndTurn);
            Self::append(stored, idle_id, EventBody::StatusIdle { stop_reason }, true);
        }
        self.report(session_id);
        true
    }
}
