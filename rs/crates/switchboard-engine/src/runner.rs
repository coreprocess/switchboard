//! Which sessions this pod runs: it takes those nobody runs, keeps their leases, and cleans up forgotten sandboxes.

use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use switchboard_core::{
    Error,
    event::{EventBody, SessionError, SessionErrorKind, StopReason},
};
use tokio::{sync::broadcast::error::RecvError, task::JoinSet, time::MissedTickBehavior};
use tokio_util::sync::CancellationToken;

use crate::{
    Engine,
    run::{Flow, Halt, Run},
};

const LEASE: Duration = Duration::from_secs(60);
const RENEW: Duration = Duration::from_secs(20);
/// Finds sessions whose signal was lost or whose pod died.
const SWEEP: Duration = Duration::from_secs(15);
const CLEANUP: Duration = Duration::from_secs(30 * 60);
/// How often a run that hit an unexpected error is repeated before its turn ends.
const MAX_REPEATS: u32 = 2;
const REPEAT_PAUSE: Duration = Duration::from_secs(3);
/// Most of a session is waiting; this bounds memory, not processors.
const MAX_SESSIONS: usize = 100;

/// The sessions this pod runs, and whether a signal came for one since its run began.
type Running = Arc<Mutex<HashMap<String, bool>>>;

impl Engine {
    /// Runs sessions until `shutdown`; then lets running tool calls end and hands the sessions over.
    pub async fn run(self, shutdown: CancellationToken) {
        let cleanup = tokio::spawn(self.clone().clean_up(shutdown.clone()));
        let running = Running::default();
        let mut tasks = JoinSet::new();
        let mut signals = self.wake.events();
        let mut sweep = tokio::time::interval(SWEEP);
        sweep.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            let candidates = tokio::select! {
                () = shutdown.cancelled() => break,
                Some(ended) = tasks.join_next(), if !tasks.is_empty() => {
                    if let Err(error) = ended {
                        tracing::error!(%error, "the run of a session broke down");
                    }
                    continue;
                }
                signal = signals.recv() => match signal {
                    Ok(id) => vec![id],
                    Err(RecvError::Lagged(_)) => self.orphans().await,
                    Err(RecvError::Closed) => break,
                },
                _ = sweep.tick() => self.orphans().await,
            };
            for id in candidates {
                if tasks.len() >= MAX_SESSIONS {
                    break;
                }
                let Some(guard) = Guard::take(&running, id) else {
                    continue;
                };
                tasks.spawn(self.clone().run_session(guard, shutdown.clone()));
            }
        }
        while tasks.join_next().await.is_some() {}
        let _ = cleanup.await;
    }

    async fn orphans(&self) -> Vec<String> {
        self.db.orphaned_sessions().await.unwrap_or_else(|error| {
            tracing::warn!(%error, "waiting sessions could not be looked up");
            Vec::new()
        })
    }

    /// Runs the session, and again when a signal came that the run may not have noticed any more.
    async fn run_session(self, mut guard: Guard, drain: CancellationToken) {
        loop {
            self.run_once(&guard.id, &drain).await;
            if drain.is_cancelled() || guard.release() {
                return;
            }
        }
    }

    async fn run_once(&self, id: &str, drain: &CancellationToken) {
        match self.db.claim_session(id, &self.owner, LEASE).await {
            Ok(true) => {}
            Ok(false) => return,
            Err(error) => {
                tracing::warn!(session = id, %error, "a session was not taken");
                return;
            }
        }
        let session = match self.db.session(id).await {
            Ok(Some(session)) => session,
            Ok(None) => return,
            Err(error) => {
                tracing::warn!(session = id, %error, "a session could not be read");
                return;
            }
        };
        tracing::info!(session = id, "running the session");
        let run = Run::new(self.clone(), session, drain.clone());
        let result = tokio::select! {
            result = work_patiently(&run) => result,
            () = self.keep_lease(id) => {
                tracing::warn!(session = id, "the session belongs to another pod now");
                return;
            }
        };
        match result {
            Ok(()) => tracing::info!(session = id, "the session is idle"),
            Err(Halt::Draining) => {
                if let Err(error) = self.db.release_session(id, &self.owner).await {
                    tracing::warn!(session = id, %error, "the session was not handed over");
                }
            }
            Err(Halt::Error(error)) => {
                tracing::error!(session = id, %error, "the session's run failed");
                self.give_up(id).await;
            }
        }
        // a message that comes now must not wait for servers to say goodbye
        tokio::spawn(async move { run.servers.close().await });
    }

    /// Returns when the lease is lost.
    async fn keep_lease(&self, id: &str) {
        let mut renewed = tokio::time::Instant::now();
        loop {
            tokio::time::sleep(RENEW).await;
            match self.db.renew_session(id, &self.owner, LEASE).await {
                Ok(true) => renewed = tokio::time::Instant::now(),
                Ok(false) => return,
                Err(error) => {
                    tracing::warn!(session = id, %error, "a lease was not renewed");
                    // another pod may take over as soon as the lease ends
                    if renewed.elapsed() + RENEW >= LEASE {
                        return;
                    }
                }
            }
        }
    }

    /// Stops a session whose run hit an unexpected error. Without this it would be tried again without end; a new
    /// message starts it again.
    async fn give_up(&self, id: &str) {
        let stop = async {
            let threads = self.db.threads(id).await?;
            let Some(main) = threads.iter().find(|thread| thread.tool_call_id.is_none()) else {
                return Ok(());
            };
            let mut step = self.db.step(id, &self.owner).await?;
            let error = SessionError {
                kind: SessionErrorKind::Unknown,
                message:
                    "The session stopped because of an internal error. A new message continues it."
                        .to_owned(),
                retrying: false,
            };
            step.event(main, &EventBody::Error { error }).await?;
            step.end_turn(main, StopReason::RetriesExhausted).await?;
            switchboard_core::Result::Ok(())
        };
        if let Err(error) = stop.await {
            tracing::warn!(session = id, %error, "the session was not stopped; it is tried again");
        }
    }

    /// Deletes sandboxes no session uses. One that is seen for the first time may have just been created and not be
    /// recorded yet, so only the second look counts.
    async fn clean_up(self, shutdown: CancellationToken) {
        let mut suspects: HashSet<String> = HashSet::new();
        loop {
            tokio::select! {
                () = tokio::time::sleep(CLEANUP) => {}
                () = shutdown.cancelled() => return,
            }
            let found = match self.sandboxes.list().await {
                Ok(found) => found,
                Err(error) => {
                    tracing::warn!(%error, "the sandboxes could not be listed");
                    continue;
                }
            };
            let used: HashSet<String> = match self.db.used_sandboxes().await {
                Ok(used) => used.into_iter().collect(),
                Err(error) => {
                    tracing::warn!(%error, "the used sandboxes could not be looked up");
                    continue;
                }
            };
            let unused: HashSet<String> = found
                .into_iter()
                .map(|sandbox| sandbox.id)
                .filter(|id| !used.contains(id))
                .collect();
            for id in unused.intersection(&suspects) {
                match self.sandboxes.delete(id).await {
                    Ok(()) => tracing::info!(sandbox = %id, "a forgotten sandbox was deleted"),
                    Err(error) => {
                        tracing::warn!(sandbox = %id, %error, "a forgotten sandbox was not deleted");
                    }
                }
            }
            suspects = unused;
        }
    }
}

/// Works on the session and, after an unexpected error such as a database that is out of reach for a moment, goes on
/// from what is stored.
async fn work_patiently(run: &Run) -> Flow<()> {
    let mut failures = 0;
    loop {
        let error = match run.work().await {
            Err(Halt::Error(error @ Error::Internal(_))) if failures < MAX_REPEATS => error,
            result => return result,
        };
        failures += 1;
        tracing::warn!(session = %run.session.id, %error, "the session's run is repeated");
        tokio::select! {
            () = tokio::time::sleep(REPEAT_PAUSE * failures) => {}
            () = run.drain.cancelled() => return Err(Halt::Draining),
        }
    }
}

/// Keeps the session on the list of running ones; takes it off however its run ends.
struct Guard {
    running: Running,
    id: String,
    /// The entry may belong to a newer run already.
    released: bool,
}

impl Guard {
    /// `None` while the session runs already; its run then learns of the signal.
    fn take(running: &Running, id: String) -> Option<Self> {
        match lock(running).entry(id.clone()) {
            Entry::Occupied(mut signalled) => {
                signalled.insert(true);
                return None;
            }
            Entry::Vacant(free) => free.insert(false),
        };
        Some(Self {
            running: Arc::clone(running),
            id,
            released: false,
        })
    }

    /// Takes the session off the list unless a signal came meanwhile; says whether it did.
    fn release(&mut self) -> bool {
        let mut running = lock(&self.running);
        if let Some(signalled) = running.get_mut(&self.id)
            && std::mem::take(signalled)
        {
            return false;
        }
        running.remove(&self.id);
        self.released = true;
        true
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        if !self.released {
            lock(&self.running).remove(&self.id);
        }
    }
}

fn lock(running: &Running) -> std::sync::MutexGuard<'_, HashMap<String, bool>> {
    running.lock().unwrap_or_else(PoisonError::into_inner)
}
