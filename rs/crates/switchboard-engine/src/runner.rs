//! Which crews this pod runs: it takes those nobody runs and keeps their leases.

use std::{
    collections::{HashMap, hash_map::Entry},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use switchboard_core::{Error, Result, service::Integration};
use tokio::{
    sync::broadcast::error::RecvError,
    task::JoinSet,
    time::{Instant, MissedTickBehavior, timeout_at},
};
use tokio_util::sync::CancellationToken;

use crate::{
    Engine,
    crew::CrewRun,
    flow::{Flow, Halt},
};

const LEASE: Duration = Duration::from_secs(60);
const RENEW: Duration = Duration::from_secs(20);
/// The pause after a renewal that failed.
const RENEW_AGAIN: Duration = Duration::from_secs(3);
/// So long before the lease ends unrenewed the pod stops: another one may take over right then.
const MARGIN: Duration = Duration::from_secs(5);
/// Finds crews whose signal was lost or whose pod died.
const SWEEP: Duration = Duration::from_secs(15);
/// How often the work on a crew is repeated after an unexpected error before another pod may try.
const MAX_REPEATS: u32 = 5;
const REPEAT_PAUSE: Duration = Duration::from_secs(3);
/// How many crews one pod runs at the same time; the others wait for a free place or another pod. Most of a crew's time
/// is waiting: this bounds memory, not processors.
const MAX_CREWS: usize = 200;

/// The crews this pod runs, and whether a signal came for one since its run began.
type Running = Arc<Mutex<HashMap<String, bool>>>;

pub(crate) type Integrations = Arc<[Arc<dyn Integration>]>;

impl Engine {
    /// Runs crews until `shutdown`; then lets running tool calls end and hands the crews over. The integrations add
    /// their tools to the agents.
    pub async fn run(self, integrations: Vec<Arc<dyn Integration>>, shutdown: CancellationToken) {
        let integrations: Integrations = integrations.into();
        let mut chores = self.start_chores(&shutdown);
        let running = Running::default();
        let mut tasks = JoinSet::new();
        let mut is_full = false;
        let mut signals = self.wake.events();
        let mut sweep = tokio::time::interval(SWEEP);
        sweep.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            let candidates = tokio::select! {
                () = shutdown.cancelled() => break,
                Some(ended) = tasks.join_next(), if !tasks.is_empty() => {
                    if let Err(error) = ended {
                        tracing::error!(%error, "the run of a crew broke down");
                    }
                    is_full = false;
                    continue;
                }
                signal = signals.recv() => match signal {
                    Ok(signal) => vec![signal.crew_id],
                    Err(RecvError::Lagged(_)) => self.orphans().await,
                    Err(RecvError::Closed) => break,
                },
                _ = sweep.tick() => self.orphans().await,
            };
            for id in candidates {
                let Some(guard) = Guard::take(&running, id) else {
                    continue;
                };
                if tasks.len() >= MAX_CREWS {
                    if !is_full {
                        tracing::warn!(
                            crews = MAX_CREWS,
                            "the pod is full: other crews have to wait"
                        );
                    }
                    is_full = true;
                    break;
                }
                let run = self
                    .clone()
                    .run_crew(guard, Arc::clone(&integrations), shutdown.clone());
                tasks.spawn(run);
            }
        }
        while tasks.join_next().await.is_some() {}
        while chores.join_next().await.is_some() {}
    }

    async fn orphans(&self) -> Vec<String> {
        self.db.orphaned_crews().await.unwrap_or_else(|error| {
            tracing::warn!(%error, "waiting crews could not be looked up");
            Vec::new()
        })
    }

    /// Runs the crew, and again when a signal came that the run may not have noticed any more.
    async fn run_crew(
        self,
        mut guard: Guard,
        integrations: Integrations,
        drain: CancellationToken,
    ) {
        loop {
            self.run_once(&guard.id, &integrations, &drain).await;
            if drain.is_cancelled() || guard.release() {
                return;
            }
        }
    }

    async fn run_once(&self, id: &str, integrations: &Integrations, drain: &CancellationToken) {
        let claimed = Instant::now();
        match self.db.claim_crew(id, &self.owner, LEASE).await {
            Ok(true) => {}
            Ok(false) => return,
            Err(error) => {
                tracing::warn!(crew = id, %error, "a crew was not taken");
                return;
            }
        }
        tracing::info!(crew = id, "running the crew");
        let crew = CrewRun::new(self.clone(), id, Arc::clone(integrations), drain.clone());
        // calls run in tasks of their own; none may outlive this run, however it ends
        let _tasks = crew.tasks_guard();
        let work = async {
            self.unblock(Some(id)).await;
            work_patiently(&crew).await
        };
        let renew = || self.db.renew_crew(id, &self.owner, LEASE);
        let result = tokio::select! {
            result = work => result,
            () = keep_lease(id, claimed, renew) => Err(Halt::LostLease),
        };
        match result {
            Ok(()) => tracing::info!(crew = id, "the crew rests"),
            Err(Halt::LostLease | Halt::Gone) => {
                tracing::info!(crew = id, "the crew is gone or belongs to another pod now");
            }
            Err(halt) => {
                if let Halt::Error(error) = &halt {
                    tracing::error!(crew = id, %error, "the crew's run failed");
                }
                if let Err(error) = self.db.release_crew(id, &self.owner).await {
                    tracing::warn!(crew = id, %error, "the crew was not handed over");
                }
            }
        }
    }
}

/// Returns when the lease is lost, or may be: no renewal was confirmed in time. `claimed` is the moment before the
/// lease was asked for.
async fn keep_lease<R: Future<Output = Result<bool>>>(
    id: &str,
    claimed: Instant,
    renew: impl Fn() -> R,
) {
    let mut confirmed = claimed;
    let mut pause = RENEW;
    loop {
        let renewal = async {
            tokio::time::sleep(pause).await;
            // the database counts from a later moment than this
            (Instant::now(), renew().await)
        };
        let Ok((asked, renewed)) = timeout_at(confirmed + LEASE - MARGIN, renewal).await else {
            tracing::warn!(crew = id, "a lease was not renewed in time");
            return;
        };
        match renewed {
            Ok(true) => (confirmed, pause) = (asked, RENEW),
            Ok(false) => return,
            Err(error) => {
                tracing::warn!(crew = id, %error, "a lease was not renewed");
                pause = RENEW_AGAIN;
            }
        }
    }
}

/// Works on the crew and, after an unexpected error such as a database that is out of reach for a moment, goes on
/// from what is stored.
async fn work_patiently(crew: &Arc<CrewRun>) -> Flow<()> {
    let mut failures = 0;
    loop {
        let error = match crew.work().await {
            Err(Halt::Error(error @ Error::Internal(_))) if failures < MAX_REPEATS => error,
            result => return result,
        };
        failures += 1;
        tracing::warn!(crew = %crew.id, %error, "the crew's run is repeated");
        tokio::select! {
            () = tokio::time::sleep(REPEAT_PAUSE * failures) => {}
            () = crew.drain.cancelled() => return Err(Halt::Draining),
        }
    }
}

/// Keeps the crew on the list of running ones; takes it off however its run ends.
struct Guard {
    running: Running,
    id: String,
    /// The entry may belong to a newer run already.
    released: bool,
}

impl Guard {
    /// `None` while the crew runs already; its run then learns of the signal.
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

    /// Takes the crew off the list unless a signal came meanwhile; says whether it did.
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

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_lease_nobody_confirms_ends_before_another_pod_may_take_it() {
        // the database does not answer at all
        let claimed = Instant::now();
        keep_lease("crew_1", claimed, std::future::pending).await;
        assert!(claimed.elapsed() < LEASE, "{:?}", claimed.elapsed());

        // it fails for a moment, and then for good
        let tries = AtomicU32::new(0);
        let claimed = Instant::now();
        let renew = || {
            let answer = match tries.fetch_add(1, Ordering::Relaxed) {
                0 | 2.. => Err(Error::internal("out of reach")),
                1 => Ok(true),
            };
            std::future::ready(answer)
        };
        keep_lease("crew_1", claimed, renew).await;
        let renewed = RENEW + RENEW_AGAIN;
        let held = claimed.elapsed();
        assert!(held > LEASE && held < renewed + LEASE, "{held:?}");
    }
}
