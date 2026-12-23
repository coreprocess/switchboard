//! The work of one agent from what woke it until it rests. What to do next is read from the database every time, so it
//! makes no difference whether this pod or another one did the step before.

use std::time::Duration;

use switchboard_core::{
    agent::{AgentStatus, Block, BlockKind},
    content::{Message, Role},
};
use switchboard_db::{
    calls::{CallStatus, ToolCall},
    run::{After, TurnEnd, Worker},
};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::{
    crew::{Member, heard},
    flow::{Flow, Halt},
    model_call::Asked,
};

/// Requests to stop are noticed by their signal; this finds one whose signal was lost.
const SWEEP: Duration = Duration::from_secs(5);
/// How often a turn is repeated after unexpected errors before the agent is blocked.
const MAX_REPEATS: u32 = 5;
const REPEAT_PAUSE: Duration = Duration::from_secs(3);
/// After this time without another error, earlier ones no longer count.
const FORGIVEN_AFTER: Duration = Duration::from_secs(10 * 60);
/// What an agent that failed and is needed again waits before it tries anew.
const LONG_PAUSE: Duration = Duration::from_secs(30);
/// How long calls that were stopped may take to end.
const STOPPING: Duration = Duration::from_secs(30);
/// Calls that end this fast are waited for although there is news: most do, and their results belong to the answer.
const SHORT_GRACE: Duration = Duration::from_secs(3);

const FAILED: &str =
    "Switchboard failed several times while the agent worked. A new message lets it try again.";

pub(crate) struct Turn {
    member: Member,
}

/// How a stretch of work ended.
#[derive(Debug, PartialEq, Eq)]
enum Stretch {
    Rests,
    /// Somebody stopped the agent; what came since is looked at anew.
    Stopped,
}

impl Turn {
    pub fn new(member: Member) -> Self {
        Self { member }
    }

    pub async fn run(self) -> Flow<()> {
        tokio::select! {
            result = self.work_patiently() => result,
            () = self.member.crew.over.cancelled() => Err(Halt::LostLease),
        }
    }

    /// Goes on from what is stored after unexpected errors, such as a database that is out of reach for a moment.
    async fn work_patiently(&self) -> Flow<()> {
        let member = &self.member;
        let mut failures = 0;
        let mut failed_at = Instant::now();
        let mut seen_seq = 0;
        loop {
            if let Ok(Some(worker)) = member.engine().db.worker(&member.id).await {
                seen_seq = worker.last_seq;
            }
            let error = match self.work().await {
                Err(Halt::Error(error)) => error,
                result => return result,
            };
            if failed_at.elapsed() > FORGIVEN_AFTER {
                failures = 0;
            }
            failures += 1;
            failed_at = Instant::now();
            if failures > MAX_REPEATS {
                tracing::error!(agent = %member.id, %error, "the agent's turn failed");
                break;
            }
            tracing::warn!(agent = %member.id, %error, "the agent's turn is repeated");
            self.pause(REPEAT_PAUSE * failures).await?;
        }
        let block = Block {
            kind: BlockKind::Internal,
            reason: FAILED.to_owned(),
        };
        let end = TurnEnd::Blocked { block, seen_seq };
        if !matches!(self.end(end).await, Ok(After::Rest)) {
            self.pause(LONG_PAUSE).await?;
        }
        Ok(())
    }

    async fn pause(&self, pause: Duration) -> Flow<()> {
        tokio::select! {
            () = tokio::time::sleep(pause) => Ok(()),
            () = self.member.crew.drain.cancelled() => Err(Halt::Draining),
        }
    }

    async fn work(&self) -> Flow<()> {
        loop {
            let stop = CancellationToken::new();
            let stretch = tokio::select! {
                stretch = self.go_on(&stop) => stretch?,
                never = self.watch_stop(&stop) => match never {},
            };
            if stretch == Stretch::Rests {
                return Ok(());
            }
        }
    }

    async fn go_on(&self, stop: &CancellationToken) -> Flow<Stretch> {
        let member = &self.member;
        let db = &member.engine().db;
        loop {
            if member.crew.drain.is_cancelled() {
                return Err(Halt::Draining);
            }
            let worker = db.worker(&member.id).await?.ok_or(Halt::Gone)?;
            if worker.stop_requested {
                self.halt().await?;
                return Ok(Stretch::Stopped);
            }
            if stop.is_cancelled() {
                return Ok(Stretch::Stopped);
            }
            let calls = db.open_calls(&member.id).await?;
            member.begin_calls(&calls).await?;
            if worker.status != AgentStatus::Working {
                // an approved call runs on; its result wakes the agent
                return Ok(Stretch::Rests);
            }
            if !self.wait_for_calls(stop).await? {
                continue;
            }
            let messages = db.transcript(&member.id).await?;
            let has_answers = db
                .open_calls(&member.id)
                .await?
                .iter()
                .any(|call| !call.answered);
            if !has_answers && is_answered(&messages) && !db.has_news(&member.id).await? {
                if self.end(TurnEnd::Done).await? == After::Rest {
                    return Ok(Stretch::Rests);
                }
                continue;
            }
            if self.ask(&worker, messages, stop).await? == After::Rest {
                return Ok(Stretch::Rests);
            }
        }
    }

    /// Takes in what is new and asks the model. Nothing that is new counts as read while the agent cannot work.
    async fn ask(
        &self,
        worker: &Worker,
        messages: Vec<Message>,
        stop: &CancellationToken,
    ) -> Flow<After> {
        let member = &self.member;
        let blocked = |block| TurnEnd::Blocked {
            block,
            seen_seq: worker.last_seq,
        };
        let basis = match member.engine().basis(worker).await? {
            Ok(basis) => basis,
            Err(block) => return self.end(blocked(block)).await,
        };
        // it may wait for MCP servers
        let live = tokio::select! {
            live = member.live(worker, &basis) => live?,
            () = stop.cancelled() => return Ok(After::GoOn),
            () = member.crew.drain.cancelled() => return Err(Halt::Draining),
        };
        let messages = member.take_in(&live, messages).await?;
        let end = match member
            .ask(worker, &basis, live.prefix, messages, stop)
            .await?
        {
            Asked::GoOn => return Ok(After::GoOn),
            Asked::Silent => TurnEnd::Done,
            Asked::Blocked(block) => blocked(block),
        };
        self.end(end).await
    }

    async fn end(&self, end: TurnEnd) -> Flow<After> {
        let engine = self.member.engine();
        if let TurnEnd::Blocked { block, .. } = &end {
            tracing::info!(agent = %self.member.id, kind = ?block.kind, "the agent is blocked");
        }
        engine
            .db
            .end_turn(&self.member.id, &engine.owner, &end)
            .await
            .map_err(Halt::of_step)
    }

    /// Waits for the calls the model has no answer for: until they are done, for as long as an agent waits, or until
    /// something else arrives for it. `false` when somebody stopped the agent meanwhile.
    async fn wait_for_calls(&self, stop: &CancellationToken) -> Flow<bool> {
        let member = &self.member;
        let engine = member.engine();
        let mut signals = engine.wake.events();
        let mut ends = member.crew.calls.changes();
        let started = Instant::now();
        loop {
            let calls = engine.db.open_calls(&member.id).await?;
            // a person may have allowed one meanwhile
            member.begin_calls(&calls).await?;
            if !calls.iter().any(is_awaited) {
                return Ok(true);
            }
            let grace = engine.config.call_grace;
            let grace = if engine.db.has_news(&member.id).await? {
                grace.min(SHORT_GRACE)
            } else {
                grace
            };
            let left = grace.saturating_sub(started.elapsed());
            if left.is_zero() {
                return Ok(true);
            }
            tokio::select! {
                () = tokio::time::sleep(left.min(SWEEP)) => {}
                _ = ends.changed() => {}
                () = heard(&mut signals, |signal| signal.agent_id == member.id) => {}
                () = stop.cancelled() => return Ok(false),
                () = member.crew.drain.cancelled() => return Err(Halt::Draining),
            }
        }
    }

    /// Ends the agent's calls and lets it rest, as someone asked for.
    async fn halt(&self) -> Flow<()> {
        let member = &self.member;
        let calls = &member.crew.calls;
        calls.cancel_all_of(&member.id);
        let ended = tokio::time::timeout(STOPPING, calls.wait_for_end(Some(&member.id))).await;
        if ended.is_err() {
            tracing::warn!(agent = %member.id, "a call did not end when it was stopped");
        }
        let mut step = member.step().await?;
        step.halt().await?;
        step.commit().await?;
        tracing::info!(agent = %member.id, "the agent was stopped");
        Ok(())
    }

    /// Cancels the token when someone wants the agent to stop.
    async fn watch_stop(&self, stop: &CancellationToken) -> std::convert::Infallible {
        let member = &self.member;
        let mut signals = member.engine().wake.events();
        loop {
            tokio::select! {
                () = heard(&mut signals, |signal| signal.agent_id == member.id) => {}
                () = tokio::time::sleep(SWEEP) => {}
            }
            match member.engine().db.worker(&member.id).await {
                Ok(Some(worker)) if !worker.stop_requested => {}
                Ok(_) => stop.cancel(),
                Err(error) => {
                    tracing::warn!(agent = %member.id, %error, "whether to stop was not looked up");
                }
            }
        }
    }
}

/// Whether the model has nothing to answer to.
fn is_answered(messages: &[Message]) -> bool {
    messages
        .last()
        .is_none_or(|message| message.role == Role::Assistant)
}

/// A person's decision takes as long as it takes: nobody waits for it.
fn is_awaited(call: &ToolCall) -> bool {
    !call.answered && matches!(call.status, CallStatus::Pending | CallStatus::Running)
}
