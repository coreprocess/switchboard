//! The calls that run in this pod. A call may outlast the turn that began it.

use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

struct Known {
    agent_id: String,
    cancel: CancellationToken,
}

#[derive(Clone, Default)]
pub(crate) struct RunningCalls {
    known: Arc<Mutex<HashMap<String, Known>>>,
    changed: Arc<watch::Sender<()>>,
}

/// A call that is carried out here, or waits for the one before it. It leaves the list with this.
pub(crate) struct Held {
    calls: RunningCalls,
    id: String,
    pub cancel: CancellationToken,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.calls.lock().remove(&self.id);
        self.calls.changed.send_replace(());
    }
}

impl RunningCalls {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Known>> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn hold(&self, agent_id: &str, id: &str) -> Held {
        let cancel = CancellationToken::new();
        let known = Known {
            agent_id: agent_id.to_owned(),
            cancel: cancel.clone(),
        };
        self.lock().insert(id.to_owned(), known);
        Held {
            calls: self.clone(),
            id: id.to_owned(),
            cancel,
        }
    }

    pub fn contains(&self, id: &str) -> bool {
        self.lock().contains_key(id)
    }

    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }

    /// The agents with calls here.
    pub fn agents(&self) -> BTreeSet<String> {
        self.lock()
            .values()
            .map(|call| call.agent_id.clone())
            .collect()
    }

    /// Says whether the call runs here.
    pub fn cancel(&self, id: &str) -> bool {
        let known = self.lock();
        let call = known.get(id);
        if let Some(call) = call {
            call.cancel.cancel();
        }
        call.is_some()
    }

    pub fn cancel_all_of(&self, agent_id: &str) {
        for call in self.lock().values() {
            if call.agent_id == agent_id {
                call.cancel.cancel();
            }
        }
    }

    /// Tells whenever a call ended.
    pub fn changes(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    /// Waits until no call runs here any more; none of the agent, if one is given.
    pub async fn wait_for_end(&self, agent_id: Option<&str>) {
        let mut changes = self.changes();
        loop {
            let runs = self
                .lock()
                .values()
                .any(|call| agent_id.is_none_or(|agent_id| call.agent_id == agent_id));
            if !runs || changes.changed().await.is_err() {
                return;
            }
        }
    }
}
