//! One pod's work on one session: turns, and the steps of each thread.

mod servers;

use std::time::Duration;

use switchboard_core::{
    Error,
    content::{Message, Role},
    event::{EventBody, SessionError, SessionErrorKind, StopReason},
    session::Session,
};
use switchboard_db::run::{After, Step, Thread};
use tokio::sync::broadcast::error::RecvError;
use tokio_util::sync::CancellationToken;

use crate::{Engine, files::FileReader, model_call::Asked, workspace::Workspace};
pub(crate) use servers::{ServerState, Servers};

/// Interrupts are noticed by their signal; this finds one whose signal was lost.
const INTERRUPT_SWEEP: Duration = Duration::from_secs(5);

/// Why a pod stops working on a session that still has work.
#[derive(Debug)]
pub(crate) enum Halt {
    /// The pod shuts down; another one goes on.
    Draining,
    Error(Error),
}

impl From<Error> for Halt {
    fn from(error: Error) -> Self {
        Self::Error(error)
    }
}

pub(crate) type Flow<T> = Result<T, Halt>;

/// How the work on a thread ended for now.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ThreadEnd {
    Ended(StopReason),
    /// These calls wait for an answer from outside.
    Waiting(Vec<String>),
}

pub(crate) struct Run {
    pub engine: Engine,
    pub session: Session,
    pub workspace: Workspace,
    pub servers: Servers,
    pub files: FileReader,
    pub drain: CancellationToken,
}

impl Run {
    pub fn new(engine: Engine, session: Session, drain: CancellationToken) -> Self {
        Self {
            workspace: Workspace::new(engine.clone(), &session),
            servers: Servers::new(engine.mcp.clone(), session.vault_ids.clone()),
            files: FileReader::new(engine.db.clone()),
            engine,
            session,
            drain,
        }
    }

    /// Works on the session until it is idle.
    pub async fn work(&self) -> Flow<()> {
        loop {
            let interrupt = CancellationToken::new();
            let after = tokio::select! {
                after = self.turn(&interrupt) => after?,
                () = self.watch_interrupt(&interrupt) => After::GoOn,
            };
            if after == After::Idle {
                return Ok(());
            }
        }
    }

    async fn turn(&self, interrupt: &CancellationToken) -> Flow<After> {
        let db = &self.engine.db;
        let mut main = db
            .threads(&self.session.id)
            .await?
            .into_iter()
            .find(|thread| thread.tool_call_id.is_none())
            .ok_or_else(|| Error::internal("the session has no main thread"))?;
        if db.is_interrupted(&self.session.id).await? {
            interrupt.cancel();
        }
        if db.open_calls(&main.id).await?.is_empty() {
            if interrupt.is_cancelled() {
                // messages that came with the interrupt begin the next turn
                return Ok(self
                    .step()
                    .await?
                    .end_turn(&main, StopReason::EndTurn)
                    .await?);
            }
            let mut step = self.step().await?;
            let content = step.take_messages().await?;
            if !content.is_empty() {
                step.append_message(&main, &Message::user(content)).await?;
            }
            step.commit().await?;
        }
        let stop = match self.run_thread(&mut main, interrupt).await? {
            ThreadEnd::Ended(stop) => stop,
            ThreadEnd::Waiting(event_ids) => StopReason::RequiresAction { event_ids },
        };
        Ok(self.step().await?.end_turn(&main, stop).await?)
    }

    /// Takes a thread as far as it gets without anyone else. What to do next is read from the database every time,
    /// so it makes no difference whether this pod or another one did the step before.
    pub async fn run_thread(
        &self,
        thread: &mut Thread,
        interrupt: &CancellationToken,
    ) -> Flow<ThreadEnd> {
        loop {
            if self.drain.is_cancelled() {
                return Err(Halt::Draining);
            }
            let calls = self.engine.db.open_calls(&thread.id).await?;
            if !calls.is_empty() {
                let waiting = self.settle(thread, calls, interrupt).await?;
                if !waiting.is_empty() {
                    return Ok(ThreadEnd::Waiting(waiting));
                }
                self.deliver(thread).await?;
                continue;
            }
            if interrupt.is_cancelled() {
                return Ok(ThreadEnd::Ended(StopReason::EndTurn));
            }
            let messages = self.engine.db.transcript(&thread.id).await?;
            if messages
                .last()
                .is_none_or(|message| message.role == Role::Assistant)
            {
                return Ok(ThreadEnd::Ended(StopReason::EndTurn));
            }
            if let Asked::Stop(reason) = self.ask(thread, messages, interrupt).await? {
                return Ok(ThreadEnd::Ended(reason));
            }
        }
    }

    pub async fn step(&self) -> Flow<Step> {
        Ok(self
            .engine
            .db
            .step(&self.session.id, &self.engine.owner)
            .await?)
    }

    pub async fn report_error(
        &self,
        thread: &Thread,
        kind: SessionErrorKind,
        message: String,
        retrying: bool,
    ) -> Flow<()> {
        tracing::warn!(session = %self.session.id, ?kind, retrying, "{message}");
        let error = SessionError {
            kind,
            message,
            retrying,
        };
        let mut step = self.step().await?;
        step.event(thread, &EventBody::Error { error }).await?;
        step.commit().await?;
        Ok(())
    }

    /// Cancels the token when someone interrupts the session; never returns.
    async fn watch_interrupt(&self, interrupt: &CancellationToken) {
        let mut signals = self.engine.wake.events();
        loop {
            let signal = tokio::time::timeout(INTERRUPT_SWEEP, signals.recv()).await;
            match signal {
                Ok(Ok(id)) if id != self.session.id => continue,
                Ok(Err(RecvError::Closed)) => tokio::time::sleep(INTERRUPT_SWEEP).await,
                _ => {}
            }
            match self.engine.db.is_interrupted(&self.session.id).await {
                Ok(true) => interrupt.cancel(),
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(session = %self.session.id, %error, "an interrupt was not looked up");
                }
            }
        }
    }
}
