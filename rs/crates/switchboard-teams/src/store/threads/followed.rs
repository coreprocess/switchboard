//! Whose answer people wait for, so that they learn when it cannot come.

use time::OffsetDateTime;

use super::{Store, ThreadKey};

/// A thread with a message its agent was told of.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Followed {
    pub channel_id: String,
    pub root_id: String,
    pub notified_at: OffsetDateTime,
}

impl Followed {
    pub fn key(&self) -> ThreadKey {
        ThreadKey::new(&self.channel_id, &self.root_id)
    }
}

impl Store {
    /// The threads in which the agent was told of something it has not dealt with.
    pub async fn followed(&self, agent_id: &str) -> sqlx::Result<Vec<Followed>> {
        sqlx::query_as(
            "select channel_id, root_id, notified_at
             from teams_threads where notified_id = $1 order by channel_id, root_id",
        )
        .bind(agent_id)
        .fetch_all(&self.pool)
        .await
    }

    /// Everyone who has such threads.
    pub async fn followed_agents(&self) -> sqlx::Result<Vec<String>> {
        sqlx::query_scalar(
            "select distinct notified_id from teams_threads where notified_id is not null",
        )
        .fetch_all(&self.pool)
        .await
    }

    /// Whether a subagent still owes the agent an answer.
    pub async fn waits_for_subagents(&self, agent_id: &str) -> sqlx::Result<bool> {
        sqlx::query_scalar(
            "select exists (
                 select 1 from agents below join agents above on above.crew_id = below.crew_id
                 where above.id = $1 and above.id = any(below.answers_to) and below.status <> 'blocked')",
        )
        .bind(agent_id)
        .fetch_one(&self.pool)
        .await
    }

    /// The agent rests without having answered; it is not expected to come back to this message by itself. A message
    /// that came meanwhile changes nothing.
    pub async fn stop_following(
        &self,
        thread: &ThreadKey,
        notified_at: OffsetDateTime,
    ) -> sqlx::Result<()> {
        sqlx::query(
            "update teams_threads set notified_id = null, notified_at = null
             where channel_id = $1 and root_id = $2 and notified_at = $3",
        )
        .bind(&thread.channel_id)
        .bind(&thread.root_id)
        .bind(notified_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Whether the people in the thread still have to be told of this kind of block; only the caller that gets `true`
    /// tells them. A message that came meanwhile has nothing to do with it.
    pub async fn claim_block_notice(
        &self,
        thread: &ThreadKey,
        notified_at: OffsetDateTime,
        kind: &str,
    ) -> sqlx::Result<bool> {
        let claimed = sqlx::query(
            "update teams_threads set told_block = $3
             where channel_id = $1 and root_id = $2 and notified_at = $4
               and waiting_since is not null and told_block is distinct from $3",
        )
        .bind(&thread.channel_id)
        .bind(&thread.root_id)
        .bind(kind)
        .bind(notified_at)
        .execute(&self.pool)
        .await?;
        Ok(claimed.rows_affected() == 1)
    }

    /// They were not told after all.
    pub async fn return_block_notice(&self, thread: &ThreadKey) -> sqlx::Result<()> {
        sqlx::query(
            "update teams_threads set told_block = null where channel_id = $1 and root_id = $2",
        )
        .bind(&thread.channel_id)
        .bind(&thread.root_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}
