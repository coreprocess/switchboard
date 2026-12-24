//! What every pod does from time to time, whoever runs the crews: ticks of loops, blocks whose cause is gone, agents
//! nobody needs any more, artifacts of crews that are gone, and forgotten sandboxes and files. Several pods may do the
//! same at once; the database decides whose work counts.

use std::{collections::HashSet, time::Duration};

use switchboard_core::artifact::ArtifactError;
use switchboard_db::loops::Tick;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::Engine;

const LOOPS: Duration = Duration::from_secs(10);
const UNBLOCK: Duration = Duration::from_secs(60);
const ARTIFACTS: Duration = Duration::from_secs(60);
const CLEANUP: Duration = Duration::from_secs(30 * 60);
const TICKS_AT_ONCE: i64 = 200;
const EXPIRED_AT_ONCE: i64 = 100;
const GONE_AT_ONCE: i64 = 100;

impl Engine {
    pub(crate) fn start_chores(&self, shutdown: &CancellationToken) -> JoinSet<()> {
        let mut chores = JoinSet::new();
        let engine = self.clone();
        chores.spawn(repeat(LOOPS, shutdown.clone(), async move || {
            engine.tick_loops().await;
        }));
        let engine = self.clone();
        chores.spawn(repeat(UNBLOCK, shutdown.clone(), async move || {
            engine.unblock(None).await;
        }));
        let engine = self.clone();
        chores.spawn(repeat(ARTIFACTS, shutdown.clone(), async move || {
            engine.forget_crews().await;
        }));
        let engine = self.clone();
        chores.spawn(repeat(CLEANUP, shutdown.clone(), async move || {
            engine.delete_expired_agents().await;
            engine.remove_unused_files().await;
        }));
        let (engine, mut suspects) = (self.clone(), HashSet::new());
        chores.spawn(repeat(CLEANUP, shutdown.clone(), async move || {
            if let Some(unused) = engine.delete_forgotten_sandboxes(&suspects).await {
                suspects = unused;
            }
        }));
        chores
    }

    async fn tick_loops(&self) {
        let due = match self.db.due_loops(TICKS_AT_ONCE).await {
            Ok(due) => due,
            Err(error) => {
                tracing::warn!(%error, "the loops could not be looked up");
                return;
            }
        };
        for (agent, id) in due {
            let min_minutes = self.config.min_loop_minutes;
            match self.db.tick_loop(&agent, &id, min_minutes).await {
                Ok(Tick::Delivered) => tracing::info!(agent, r#loop = id, "a loop came back"),
                Ok(Tick::Skipped) => {
                    tracing::info!(agent, r#loop = id, "a loop was left out this time");
                }
                Ok(Tick::Gone) => {}
                Err(error) => {
                    tracing::warn!(agent, r#loop = id, %error, "a loop did not come back");
                }
            }
        }
    }

    /// Lets agents go on whose block ended by itself; those of one crew, or all.
    pub(crate) async fn unblock(&self, crew_id: Option<&str>) {
        let blocked = match self.db.blocked_for_now(crew_id).await {
            Ok(blocked) => blocked,
            Err(error) => {
                tracing::warn!(%error, "the blocked agents could not be looked up");
                return;
            }
        };
        for id in blocked {
            let outcome = async {
                let Some(worker) = self.db.worker(&id).await? else {
                    return Ok(());
                };
                if self.basis(&worker).await?.is_ok() {
                    self.db.unblock(&id).await?;
                    tracing::info!(agent = id, "the agent can go on");
                }
                switchboard_core::Result::Ok(())
            };
            if let Err(error) = outcome.await {
                tracing::warn!(agent = id, %error, "a blocked agent was not looked at");
            }
        }
    }

    /// Tells the artifact service which crews are gone. Being told twice changes nothing there.
    async fn forget_crews(&self) {
        // another pod may have the service already, so nothing is checked off here
        let Some(artifacts) = &self.artifacts else {
            if let Err(error) = self.db.drop_old_gone_crews().await {
                tracing::warn!(%error, "old notes of crews that are gone were not deleted");
            }
            return;
        };
        let gone = match self.db.gone_crews(GONE_AT_ONCE).await {
            Ok(gone) => gone,
            Err(error) => {
                tracing::warn!(%error, "the crews that are gone could not be looked up");
                return;
            }
        };
        for id in gone {
            let noted = match artifacts.forget_crew(&id).await {
                Ok(()) => self.db.crew_forgotten(&id).await,
                Err(error) => {
                    tracing::warn!(crew = id, %error, "the artifacts of a crew were not deleted yet");
                    if matches!(error, ArtifactError::Unavailable(_)) {
                        return;
                    }
                    self.db.forget_crew_later(&id).await
                }
            };
            if let Err(error) = noted {
                tracing::warn!(crew = id, %error, "what became of a crew that is gone was not noted");
                return;
            }
        }
    }

    async fn remove_unused_files(&self) {
        match self.db.remove_unused_files().await {
            Ok(0) => {}
            Ok(count) => tracing::info!(count, "unused files were deleted"),
            Err(error) => tracing::warn!(%error, "unused files were not deleted"),
        }
    }

    /// Deleting an agent may make its caller the next one: it goes on until nobody is left.
    async fn delete_expired_agents(&self) {
        loop {
            let expired = match self.db.expired_agents(EXPIRED_AT_ONCE).await {
                Ok(expired) => expired,
                Err(error) => {
                    tracing::warn!(%error, "the expired agents could not be looked up");
                    return;
                }
            };
            if expired.is_empty() {
                return;
            }
            for id in expired {
                match self.db.delete_expired_agent(&id).await {
                    Ok(deleted) => {
                        tracing::info!(agent = id, agents = ?deleted.agent_ids, "an expired agent was looked at");
                        self.delete_sandboxes(deleted).await;
                    }
                    Err(error) => {
                        tracing::warn!(agent = id, %error, "an expired agent was not deleted");
                        return;
                    }
                }
            }
        }
    }

    /// Deletes sandboxes nobody uses and returns those that were found unused. One that is seen for the first time may
    /// have just been created and not be recorded yet, so only the second look counts.
    async fn delete_forgotten_sandboxes(
        &self,
        suspects: &HashSet<String>,
    ) -> Option<HashSet<String>> {
        let found = match self.sandboxes.list().await {
            Ok(found) => found,
            Err(error) => {
                tracing::warn!(%error, "the sandboxes could not be listed");
                return None;
            }
        };
        let used: HashSet<String> = match self.db.used_sandboxes().await {
            Ok(used) => used.into_iter().collect(),
            Err(error) => {
                tracing::warn!(%error, "the used sandboxes could not be looked up");
                return None;
            }
        };
        let unused: HashSet<String> = found
            .into_iter()
            .map(|sandbox| sandbox.id)
            .filter(|id| !used.contains(id))
            .collect();
        for id in unused.intersection(suspects) {
            match self.sandboxes.delete(id).await {
                Ok(()) => tracing::info!(sandbox = %id, "a forgotten sandbox was deleted"),
                Err(error) => {
                    tracing::warn!(sandbox = %id, %error, "a forgotten sandbox was not deleted");
                }
            }
        }
        Some(unused)
    }
}

/// Does something at once and then again and again until the pod shuts down.
async fn repeat(pause: Duration, shutdown: CancellationToken, mut chore: impl AsyncFnMut()) {
    loop {
        tokio::select! {
            () = chore() => {}
            () = shutdown.cancelled() => return,
        }
        tokio::select! {
            () = tokio::time::sleep(pause) => {}
            () = shutdown.cancelled() => return,
        }
    }
}
