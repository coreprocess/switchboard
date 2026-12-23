//! People who wait for an agent learn why it cannot go on. Signals of agents trigger a look at the threads the agent was
//! told of; a regular look at everyone makes up for lost signals. Every pod looks; a note in the database lets only one
//! of them post.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
};

use switchboard_core::agent::{Agent, AgentStatus, Block};
use tokio::sync::broadcast::error::RecvError;

use crate::{
    error::{Error, Result},
    platform::{Outbound, PlatformError},
    store::{posts::PostKind, threads::followed::Followed},
    switchboard::Switchboard,
};

/// The agents this pod looks at right now, and whether something happened to them since it began.
#[derive(Default)]
pub struct Followers(Mutex<HashMap<String, bool>>);

impl Followers {
    /// `false` when someone looks at the agent already; they will look once more.
    fn begin(&self, agent_id: &str) -> bool {
        let mut looked_at = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(again) = looked_at.get_mut(agent_id) {
            *again = true;
            return false;
        }
        looked_at.insert(agent_id.to_owned(), false);
        true
    }

    /// Ends the look, unless there has to be another one.
    fn is_done(&self, agent_id: &str) -> bool {
        let mut looked_at = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(again) = looked_at.get_mut(agent_id)
            && std::mem::take(again)
        {
            return false;
        }
        looked_at.remove(agent_id);
        true
    }
}

/// What an agent is to the people who wait for it.
enum Standing {
    CannotGoOn(Block),
    /// It works, or something it waits for is still to come.
    IsBusy,
    Rests,
}

impl Switchboard {
    /// Follows the signals of agents until the pod stops.
    pub async fn watch_agents(self: Arc<Self>) {
        let mut signals = self.agents.watch();
        self.follow_everyone().await;
        loop {
            let signal = tokio::select! {
                () = self.stopping.cancelled() => return,
                signal = signals.recv() => signal,
            };
            match signal {
                Ok(signal) => self.follow(&signal.agent_id),
                Err(RecvError::Lagged(_)) => self.follow_everyone().await,
                Err(RecvError::Closed) => return,
            }
        }
    }

    /// Looks at everyone who was told of something people wait for.
    pub async fn follow_everyone(&self) {
        match self.store.followed_agents().await {
            Ok(agent_ids) => {
                for agent_id in agent_ids {
                    self.follow(&agent_id);
                }
            }
            Err(error) => tracing::warn!(%error, "followed agents not read"),
        }
    }

    /// Tells the people who wait for the agent if it cannot go on, in the background.
    pub fn follow(&self, agent_id: &str) {
        if !self.followers.begin(agent_id) {
            return;
        }
        let agent_id = agent_id.to_owned();
        self.spawn(async move |sb| {
            loop {
                if let Err(error) = sb.look_at(&agent_id).await {
                    tracing::warn!(%error, agent_id, "people who wait were not told");
                }
                if sb.followers.is_done(&agent_id) {
                    return;
                }
            }
        });
    }

    async fn look_at(&self, agent_id: &str) -> Result<()> {
        // most agents have no such thread, and most signals are about them
        let followed = self.store.followed(agent_id).await?;
        if followed.is_empty() {
            return Ok(());
        }
        let Some(agent) = self.agents.agent(agent_id).await? else {
            return Ok(());
        };
        let standing = self.standing(&agent).await?;
        for thread in followed {
            // the thread is marked before the agent is told, so what it does now may have nothing to do with the message
            // yet
            if *agent.last_active_at < thread.notified_at {
                continue;
            }
            // one thread that makes trouble does not keep the others from being told
            if let Err(error) = self.tell_thread(&agent, &standing, &thread).await {
                let channel_id = &thread.channel_id;
                tracing::warn!(%error, agent_id, channel_id, "people who wait in a thread were not told");
            }
        }
        Ok(())
    }

    async fn standing(&self, agent: &Agent) -> Result<Standing> {
        Ok(match (agent.status, &agent.blocked) {
            (AgentStatus::Blocked, Some(block)) => Standing::CannotGoOn(block.clone()),
            (AgentStatus::Working, _) => Standing::IsBusy,
            _ if agent.waiting_approvals > 0 || agent.running_calls > 0 => Standing::IsBusy,
            _ if self.store.waits_for_subagents(&agent.id).await? => Standing::IsBusy,
            _ => Standing::Rests,
        })
    }

    async fn tell_thread(
        &self,
        agent: &Agent,
        standing: &Standing,
        followed: &Followed,
    ) -> Result<()> {
        match standing {
            Standing::CannotGoOn(block) => self.tell_of_block(followed, agent, block).await,
            Standing::Rests => Ok(self
                .store
                .stop_following(&followed.key(), followed.notified_at)
                .await?),
            Standing::IsBusy => Ok(()),
        }
    }

    /// People who wait learn once per kind of block and message why nothing comes.
    async fn tell_of_block(&self, followed: &Followed, agent: &Agent, block: &Block) -> Result<()> {
        let thread = &followed.key();
        let Some(channel) = self.store.channel(&thread.channel_id).await? else {
            return Ok(());
        };
        let kind = format!("{:?}", block.kind);
        let is_to_be_told = self
            .store
            .claim_block_notice(thread, followed.notified_at, &kind)
            .await?;
        if !is_to_be_told {
            return Ok(());
        }
        let outlook = if block.kind.ends_by_itself() {
            "It goes on by itself as soon as the cause is gone."
        } else {
            "It tries again with the next message."
        };
        let text = format!("⚠️ {} cannot go on: {} {outlook}", agent.name, block.reason);
        let posted = self
            .post(
                &channel,
                thread,
                &Outbound::text(text),
                PostKind::Note,
                None,
            )
            .await;
        match posted {
            Ok(_) => Ok(()),
            Err(error) => {
                if !matches!(error, Error::Platform(PlatformError::MessageGone)) {
                    self.store.return_block_notice(thread).await?;
                }
                Err(error)
            }
        }
    }
}
