//! Threads: who is registered, who waits for an answer, and the index that lists them.

pub mod followed;
pub mod index;

use sqlx::PgConnection;
use time::OffsetDateTime;

use super::Store;

/// A thread, and the ID agents know it by: `<channel ID>/<ID of the opening post>`. Only the platform can tell whether
/// there is such a post.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ThreadKey {
    pub channel_id: String,
    pub root_id: String,
}

impl ThreadKey {
    pub fn new(channel_id: impl Into<String>, root_id: impl Into<String>) -> Self {
        Self {
            channel_id: channel_id.into(),
            root_id: root_id.into(),
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        let (channel_id, root_id) = text.trim().split_once('/')?;
        let is_word = |text: &str| {
            text.bytes()
                .all(|byte| byte.is_ascii_graphic() && byte != b'/')
        };
        (!root_id.is_empty() && is_word(root_id)).then(|| Self::new(channel_id, root_id))
    }
}

impl std::fmt::Display for ThreadKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}/{}", self.channel_id, self.root_id)
    }
}

/// Who is told what people write in a thread.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Recipient {
    pub agent_id: String,
    /// Registered for the thread; otherwise it has the channel.
    pub is_registered: bool,
}

/// What came of an attempt to register.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Taken {
    Now,
    Before,
    ByOther {
        agent_id: String,
        name: String,
    },
    /// The channel is not assigned to the agent's crew.
    NotAllowed,
}

/// How often a person's message is put down again because the recipient changed meanwhile.
const ATTEMPTS: usize = 5;

/// The registered agent, else the preferred one, else the one the channel is assigned to. The first two count only
/// while the channel belongs to their crew: the assignment can end with the assigned agent itself.
async fn recipient(
    connection: &mut PgConnection,
    thread: &ThreadKey,
    preferred: Option<&str>,
) -> sqlx::Result<Option<Recipient>> {
    sqlx::query_as(
        "select coalesce(registered.id, preferred.id, assigned.id) as agent_id, registered.id is not null as is_registered
         from channels c
         join agents assigned on assigned.id = c.agent_id
         left join teams_threads t on t.channel_id = c.id and t.root_id = $2
         left join agents registered on registered.id = t.agent_id and registered.crew_id = assigned.crew_id
         left join agents preferred on preferred.id = $3 and preferred.crew_id = assigned.crew_id
         where c.id = $1",
    )
    .bind(&thread.channel_id)
    .bind(&thread.root_id)
    .bind(preferred)
    .fetch_optional(connection)
    .await
}

impl Store {
    /// A person wrote or clicked in the thread and waits for an answer; returns who is to be told: the registered agent,
    /// else the `preferred` one, else the one that has the channel. `topic` is how the thread begins, if this message
    /// opens it.
    pub async fn person_waits(
        &self,
        thread: &ThreadKey,
        topic: Option<&str>,
        preferred: Option<&str>,
        at: OffsetDateTime,
    ) -> sqlx::Result<Option<Recipient>> {
        for _ in 0..ATTEMPTS {
            let mut tx = self.pool.begin().await?;
            let candidate = recipient(&mut tx, thread, preferred).await?;
            // locked before the thread, like everywhere
            let locked = sqlx::query("select 1 from agents where id = $1 for key share")
                .bind(candidate.as_ref().map(|candidate| &candidate.agent_id))
                .fetch_optional(&mut *tx)
                .await?;
            if locked.is_none() && candidate.is_some() {
                continue;
            }
            sqlx::query(
                "insert into teams_threads as known
                     (channel_id, root_id, topic, waiting_since, questions, notified_id, notified_at, last_activity)
                 values ($1, $2, coalesce($3, ''), $4, 1, $5, now(), $4)
                 on conflict (channel_id, root_id) do update set
                     topic = coalesce($3, known.topic),
                     waiting_since = coalesce(known.waiting_since, excluded.waiting_since),
                     questions = known.questions + 1,
                     notified_id = excluded.notified_id,
                     notified_at = excluded.notified_at,
                     told_block = null,
                     last_activity = greatest(known.last_activity, excluded.last_activity)",
            )
            .bind(&thread.channel_id)
            .bind(&thread.root_id)
            .bind(topic)
            .bind(at)
            .bind(candidate.as_ref().map(|candidate| &candidate.agent_id))
            .execute(&mut *tx)
            .await?;
            // the thread is locked now, so nobody registers meanwhile
            if recipient(&mut tx, thread, preferred).await? != candidate {
                continue;
            }
            tx.commit().await?;
            return Ok(candidate);
        }
        Err(sqlx::Error::Protocol(
            "the thread's agent changed again and again".to_owned(),
        ))
    }

    /// Registers an agent for a thread, unless another one of its crew is. Whoever registers takes over the people who
    /// wait there.
    pub async fn register(&self, thread: &ThreadKey, agent_id: &str) -> sqlx::Result<Taken> {
        let mut tx = self.pool.begin().await?;
        let crew_id: Option<String> =
            sqlx::query_scalar("select crew_id from agents where id = $1 for key share")
                .bind(agent_id)
                .fetch_optional(&mut *tx)
                .await?;
        // locked, so that the channel is not given to someone else meanwhile
        let assigned_to: Option<Option<String>> =
            sqlx::query_scalar("select agent_id from channels where id = $1 for share")
                .bind(&thread.channel_id)
                .fetch_optional(&mut *tx)
                .await?;
        let is_of_crew: bool = sqlx::query_scalar(
            "select exists (select 1 from agents where id = $1 and crew_id = $2)",
        )
        .bind(assigned_to.flatten())
        .bind(&crew_id)
        .fetch_one(&mut *tx)
        .await?;
        if !is_of_crew {
            return Ok(Taken::NotAllowed);
        }
        sqlx::query(
            "insert into teams_threads (channel_id, root_id, last_activity) values ($1, $2, now())
             on conflict do nothing",
        )
        .bind(&thread.channel_id)
        .bind(&thread.root_id)
        .execute(&mut *tx)
        .await?;
        let holder: Option<String> = sqlx::query_scalar(
            "select agent_id from teams_threads where channel_id = $1 and root_id = $2 for update",
        )
        .bind(&thread.channel_id)
        .bind(&thread.root_id)
        .fetch_one(&mut *tx)
        .await?;
        if holder.as_deref() == Some(agent_id) {
            tx.commit().await?;
            return Ok(Taken::Before);
        }
        // a registration of another crew is a leftover: the channel is not theirs any more
        let other: Option<(String, String)> =
            sqlx::query_as("select id, name from agents where id = $1 and crew_id = $2")
                .bind(&holder)
                .bind(&crew_id)
                .fetch_optional(&mut *tx)
                .await?;
        if let Some((agent_id, name)) = other {
            return Ok(Taken::ByOther { agent_id, name });
        }
        sqlx::query(
            "update teams_threads set
                 agent_id = $3,
                 notified_id = case when waiting_since is not null then $3 end,
                 notified_at = case when waiting_since is not null then now() end
             where channel_id = $1 and root_id = $2",
        )
        .bind(&thread.channel_id)
        .bind(&thread.root_id)
        .bind(agent_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Taken::Now)
    }

    /// Ends the agent's registration; `false` when it had none.
    pub async fn release(&self, thread: &ThreadKey, agent_id: &str) -> sqlx::Result<bool> {
        let released = sqlx::query(
            "update teams_threads set
                 agent_id = null, notified_id = null, notified_at = null
             where channel_id = $1 and root_id = $2 and agent_id = $3",
        )
        .bind(&thread.channel_id)
        .bind(&thread.root_id)
        .bind(agent_id)
        .execute(&self.pool)
        .await?;
        Ok(released.rows_affected() == 1)
    }

    /// Ends registrations in channels that do not belong to the agent's crew any more.
    pub async fn end_stray_registrations(&self) -> sqlx::Result<u64> {
        let ended = sqlx::query(
            "update teams_threads t set agent_id = null, notified_id = null, notified_at = null
             where t.agent_id is not null and not exists (
                 select 1 from channels c
                 join agents assigned on assigned.id = c.agent_id
                 join agents registered on registered.crew_id = assigned.crew_id
                 where c.id = t.channel_id and registered.id = t.agent_id)",
        )
        .execute(&self.pool)
        .await?;
        Ok(ended.rows_affected())
    }

    /// An agent wrote in the thread, when people had asked so many questions there. `goes_on`: more is to come,
    /// so people still wait; they also do when they wrote something else meanwhile.
    pub async fn answered(
        &self,
        thread: &ThreadKey,
        questions: i64,
        at: OffsetDateTime,
        goes_on: bool,
    ) -> sqlx::Result<()> {
        sqlx::query(
            "update teams_threads set
                 waiting_since = case when $5 then waiting_since
                                      when questions > $3 and waiting_since is not null then last_activity end,
                 notified_id = case when $5 or questions > $3 then notified_id end,
                 notified_at = case when $5 or questions > $3 then notified_at end,
                 told_block = case when questions > $3 then told_block end,
                 last_activity = greatest(last_activity, $4)
             where channel_id = $1 and root_id = $2",
        )
        .bind(&thread.channel_id)
        .bind(&thread.root_id)
        .bind(questions)
        .bind(at)
        .bind(goes_on)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thread_ids_name_channel_and_opening_post() {
        let key = ThreadKey::new("chan_1", "1793400000000");
        assert_eq!(ThreadKey::parse(&key.to_string()), Some(key));
        for wrong in ["", "chan_1", "chan_1/", "chan_1/1 2", "chan_1/1/2"] {
            assert_eq!(ThreadKey::parse(wrong), None, "{wrong}");
        }
    }
}
