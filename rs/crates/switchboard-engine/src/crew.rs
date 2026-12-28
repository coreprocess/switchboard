//! One pod's work on one crew: every agent that has something to do gets a task of its own.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use switchboard_core::{
    agent::AgentStatus,
    event::{EventBody, ProblemKind},
    service::Signal,
};
use switchboard_db::{agents::By, calls::CallStatus, run::Step};
use tokio::{
    sync::broadcast::{Receiver, error::RecvError},
    task::JoinSet,
};
use tokio_util::sync::{CancellationToken, DropGuard};

use crate::{
    Engine,
    calls::RunningCalls,
    flow::{Flow, Halt},
    live::Servers,
    runner::Integrations,
    turn::Turn,
    workspace::Workspace,
};

/// Finds what a lost signal would have told.
const SWEEP: Duration = Duration::from_secs(5);

/// What the agents of the crew share while this pod runs them. Nothing here is needed by another pod.
pub(crate) struct CrewRun {
    pub engine: Engine,
    pub id: String,
    pub integrations: Integrations,
    /// The pod shuts down: running calls end, nothing new begins.
    pub drain: CancellationToken,
    /// Ends every task of this run at once.
    pub over: CancellationToken,
    pub calls: RunningCalls,
    /// By the agent a sandbox belongs to.
    workspaces: Mutex<HashMap<String, Arc<Workspace>>>,
    /// By environment, whose credentials the connections use.
    servers: Mutex<HashMap<String, Arc<Servers>>>,
}

/// An agent of the crew, for everything that happens in its name.
#[derive(Clone)]
pub(crate) struct Member {
    pub crew: Arc<CrewRun>,
    pub id: String,
}

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

impl CrewRun {
    pub fn new(
        engine: Engine,
        id: &str,
        integrations: Integrations,
        drain: CancellationToken,
    ) -> Arc<Self> {
        Arc::new(Self {
            engine,
            id: id.to_owned(),
            integrations,
            drain,
            over: CancellationToken::new(),
            calls: RunningCalls::default(),
            workspaces: Mutex::default(),
            servers: Mutex::default(),
        })
    }

    /// Ends the tasks of this run when it is dropped.
    pub fn tasks_guard(&self) -> DropGuard {
        self.over.clone().drop_guard()
    }

    /// Works until nobody of the crew has anything to do.
    pub async fn work(self: &Arc<Self>) -> Flow<()> {
        let db = &self.engine.db;
        let mut signals = self.engine.wake.events();
        let mut calls = self.calls.changes();
        let mut turns: JoinSet<Flow<()>> = JoinSet::new();
        let mut turning: HashMap<tokio::task::Id, String> = HashMap::new();
        loop {
            if self.drain.is_cancelled() {
                while turns.join_next().await.is_some() {}
                // nobody could tell later whether a call that was dropped had effects
                self.calls.wait_for_end(None).await;
                return Err(Halt::Draining);
            }
            let busy = db.busy_agents(&self.id).await?;
            for id in &busy {
                let is_turning = turning.values().any(|turning| turning == id);
                if !is_turning && self.needs_turn(id).await? {
                    let turn = Turn::new(self.member(id));
                    let task = turns.spawn(turn.run());
                    turning.insert(task.id(), id.clone());
                }
            }
            self.forget_deleted_agents().await?;
            if turning.is_empty() && self.calls.is_empty() {
                match db.rest_crew(&self.id, &self.engine.owner).await {
                    Ok(true) => return Ok(()),
                    Ok(false) => continue,
                    Err(error) => return Err(Halt::of_step(error)),
                }
            }
            tokio::select! {
                () = self.drain.cancelled() => {}
                Some(ended) = turns.join_next_with_id(), if !turns.is_empty() => {
                    let id = match ended {
                        Ok((_, Err(Halt::LostLease))) => return Err(Halt::LostLease),
                        Ok((id, _)) => id,
                        Err(error) => {
                            tracing::error!(crew = %self.id, %error, "the turn of an agent broke down");
                            error.id()
                        }
                    };
                    turning.remove(&id);
                }
                () = heard(&mut signals, |signal| signal.crew_id == self.id) => {}
                _ = calls.changed() => {}
                () = tokio::time::sleep(SWEEP) => {}
            }
        }
    }

    /// Whether there is more to do for the agent than to wait for calls that run here.
    async fn needs_turn(&self, id: &str) -> Flow<bool> {
        let db = &self.engine.db;
        let Some(worker) = db.worker(id).await? else {
            return Ok(false);
        };
        if worker.status == AgentStatus::Working || worker.stop_requested {
            return Ok(true);
        }
        let calls = db.open_calls(id).await?;
        Ok(calls.iter().any(|call| {
            matches!(call.status, CallStatus::Pending | CallStatus::Running)
                && !self.calls.contains(&call.id)
        }))
    }

    /// Ends what still runs for agents that are gone, and forgets their sandboxes.
    async fn forget_deleted_agents(&self) -> Flow<()> {
        // before the look at the database: an agent that is new is not taken for one that is gone
        let mut gone = self.calls.agents();
        gone.extend(lock(&self.workspaces).keys().cloned());
        if gone.is_empty() {
            return Ok(());
        }
        for id in self.engine.db.agent_ids(&self.id).await? {
            gone.remove(&id);
        }
        for id in gone {
            self.calls.cancel_all_of(&id);
            lock(&self.workspaces).remove(&id);
        }
        Ok(())
    }

    pub fn member(self: &Arc<Self>, id: &str) -> Member {
        Member {
            crew: Arc::clone(self),
            id: id.to_owned(),
        }
    }

    /// The sandbox of an agent, which others may share.
    pub fn workspace(&self, owner_id: &str) -> Arc<Workspace> {
        let mut workspaces = lock(&self.workspaces);
        let workspace = workspaces
            .entry(owner_id.to_owned())
            .or_insert_with(|| Arc::new(Workspace::new(self.engine.clone(), &self.id, owner_id)));
        Arc::clone(workspace)
    }

    /// The connections with the MCP servers of an environment. They end when nobody uses them any more.
    pub fn servers(&self, environment_id: &str) -> Arc<Servers> {
        let mut servers = lock(&self.servers);
        let servers = servers.entry(environment_id.to_owned()).or_insert_with(|| {
            let (db, client) = (self.engine.db.clone(), self.engine.mcp.clone());
            let retry_after = self.engine.config.mcp_retry;
            Arc::new(Servers::new(
                db,
                client,
                environment_id.to_owned(),
                retry_after,
            ))
        });
        Arc::clone(servers)
    }
}

impl Member {
    pub fn engine(&self) -> &Engine {
        &self.crew.engine
    }

    pub async fn step(&self) -> Flow<Step> {
        let engine = self.engine();
        engine
            .db
            .step(&self.id, &engine.owner)
            .await
            .map_err(Halt::of_step)
    }

    /// This agent as the one that does something to others or to itself.
    pub fn by(&self) -> By<'_> {
        By::Agent {
            id: &self.id,
            pod: &self.engine().owner,
        }
    }

    /// Shows a problem in the agent's log.
    pub async fn report(&self, kind: ProblemKind, message: String, retrying: bool) -> Flow<()> {
        tracing::warn!(agent = %self.id, ?kind, retrying, "a problem was reported to the agent's readers");
        tracing::debug!(agent = %self.id, message, "the problem");
        let mut step = self.step().await?;
        step.event(&EventBody::Problem {
            kind,
            message,
            retrying,
        })
        .await?;
        step.commit().await?;
        Ok(())
    }
}

/// Returns when a signal comes that is meant, or when some were lost.
pub(crate) async fn heard(signals: &mut Receiver<Signal>, is_meant: impl Fn(&Signal) -> bool) {
    loop {
        match signals.recv().await {
            Ok(signal) if !is_meant(&signal) => {}
            Ok(_) | Err(RecvError::Lagged(_)) => return,
            // the process is ending; whoever waits here has a sweep of its own
            Err(RecvError::Closed) => std::future::pending().await,
        }
    }
}
