//! Follows sessions that are working. One pod follows a session at a time and holds its lease, which it renews;
//! another pod takes over when a lease expires. The holder relays the session's events after the stored watermark:
//! it answers calls of Switchboard's tools, posts final answers and handles pauses and ends. A session that waits
//! only for a person or for the end of a `wait` has no follower.
//!
//! Relaying is idempotent: the watermark only advances at stable points (a turn's end, a pause, an end), so a pod
//! that takes over repeats the open turn's events, and tool calls are carried out at most once.

mod events;
mod sweep;
mod turn;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
};

use futures::{FutureExt, future::BoxFuture};
use tokio::sync::{Notify, broadcast::error::RecvError};
use tokio_util::sync::CancellationToken;

use crate::{error::Result, store::sessions::Renewal, switchboard::Switchboard};
pub use events::GIVE_UP_AFTER;
use events::Relayed;

/// The sessions this pod follows.
#[derive(Default)]
pub struct Followers {
    /// Each with the signal that something happened.
    sessions: Mutex<HashMap<String, Arc<Notify>>>,
    /// Drops work that did not finish in time when the pod stops.
    abandon: CancellationToken,
}

impl Followers {
    /// `None` when the session is followed already; its follower looks again.
    fn add(&self, session_id: &str) -> Option<Arc<Notify>> {
        let mut sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(signal) = sessions.get(session_id) {
            signal.notify_one();
            return None;
        }
        let signal = Arc::new(Notify::new());
        sessions.insert(session_id.to_owned(), Arc::clone(&signal));
        Some(signal)
    }

    fn remove(&self, session_id: &str) {
        self.sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(session_id);
    }

    fn ids(&self) -> Vec<String> {
        let sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        sessions.keys().cloned().collect()
    }
}

impl Switchboard {
    /// Something happened to the session: this pod looks at it, unless another pod follows it.
    pub fn wake(&self, session_id: &str) {
        if self.stopping.is_cancelled() {
            return;
        }
        let Some(signal) = self.followers.add(session_id) else {
            return;
        };
        let session_id = session_id.to_owned();
        self.spawn(|this| -> BoxFuture<'static, ()> {
            Box::pin(async move { this.follow(&session_id, &signal).await })
        });
    }

    /// Follows the sessions that are reported to have new events, on whatever pod they happened.
    pub async fn watch_sessions(self: Arc<Self>) {
        let mut reports = self.sessions.watch();
        loop {
            let report = tokio::select! {
                () = self.stopping.cancelled() => return,
                report = reports.recv() => report,
            };
            match report {
                Ok(session_id) => self.wake(&session_id),
                // the sweep finds what was missed
                Err(RecvError::Lagged(missed)) => {
                    tracing::warn!(missed, "session reports missed");
                }
                Err(RecvError::Closed) => {
                    tracing::warn!("session reports ended; only the sweep follows sessions now");
                    return;
                }
            }
        }
    }

    async fn follow(&self, session_id: &str, signal: &Notify) {
        let followed = self.follow_with_lease(session_id, signal).await;
        let seen = match followed {
            Ok(Followed::NotOurs) => None,
            Ok(Followed::Until(seq)) => {
                if let Err(error) = self.store.release_lease(session_id, &self.pod_id).await {
                    tracing::warn!(%error, session_id, "session lease not released");
                }
                Some(seq)
            }
            // the lease expires, and the sweep of any pod tries again
            Err(error) => {
                tracing::warn!(%error, session_id, "session not followed");
                None
            }
        };
        // only now may this pod follow the session again: the release would take the next follower's lease
        self.followers.remove(session_id);
        if let Some(seen) = seen
            && let Err(error) = self.look_once_more(session_id, seen, signal).await
        {
            tracing::warn!(%error, session_id, "session not looked at again");
        }
    }

    /// Something may have happened between a follower's last look and its end, when no pod could follow the
    /// session.
    async fn look_once_more(&self, session_id: &str, seen: i64, signal: &Notify) -> Result<()> {
        if self.stopping.is_cancelled() {
            return Ok(());
        }
        let signalled = signal.notified().now_or_never().is_some();
        if signalled || self.latest_event(session_id).await? > seen {
            self.wake(session_id);
        }
        Ok(())
    }

    async fn follow_with_lease(&self, session_id: &str, signal: &Notify) -> Result<Followed> {
        let now = self.now();
        let acquired = self
            .store
            .acquire_lease(session_id, &self.pod_id, now, now + self.timing.lease)
            .await?;
        let Some(entry) = acquired else {
            return Ok(Followed::NotOurs);
        };
        let relayed = tokio::select! {
            biased;
            () = self.followers.abandon.cancelled() => Relayed::Quiet(i64::MAX),
            () = self.hold_lease(session_id) => {
                tracing::info!(session_id, "session lease lost");
                return Ok(Followed::NotOurs);
            }
            relayed = self.relay_events(entry, signal) => relayed,
        };
        Ok(match relayed {
            Relayed::Quiet(seq) => Followed::Until(seq),
            Relayed::Ended => Followed::NotOurs,
        })
    }

    /// Renews the lease; returns only when the session must not be followed any more, because another pod may
    /// follow it. What is being relayed then stops at once.
    async fn hold_lease(&self, session_id: &str) {
        let mut valid_until = self.now() + self.timing.lease;
        loop {
            tokio::time::sleep(self.timing.renew).await;
            let until = self.now() + self.timing.lease;
            match self
                .store
                .renew_lease(session_id, &self.pod_id, until)
                .await
            {
                Ok(Renewal::Renewed) => valid_until = until,
                // nobody takes over a session that ended; its last steps are finished
                Ok(Renewal::Ended) => std::future::pending().await,
                Ok(Renewal::Lost) => return,
                Err(error) => {
                    tracing::warn!(%error, session_id, "session lease not renewed");
                    if self.now() >= valid_until {
                        return;
                    }
                }
            }
        }
    }

    /// The pod stops: what still runs is dropped, and every lease is given back.
    pub async fn release_followed(&self) {
        self.followers.abandon.cancel();
        for session_id in self.followers.ids() {
            if let Err(error) = self.store.release_lease(&session_id, &self.pod_id).await {
                tracing::warn!(%error, session_id, "session lease not released");
            }
        }
    }
}

enum Followed {
    /// Another pod follows the session, or it ended.
    NotOurs,
    /// Nothing more to do after this event.
    Until(i64),
}
