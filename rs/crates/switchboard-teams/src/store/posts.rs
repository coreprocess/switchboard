//! Which agent posted a message, and what kind of message it is.

use time::OffsetDateTime;

use super::{Store, text_enum, threads::ThreadKey};

text_enum! {
    /// What a message of Switchboard is.
    PostKind {
        Message = "message",
        Card = "card",
        /// Switchboard's own words.
        Note = "note",
        /// An agent's message to the admins.
        AdminNotice = "admin-notice",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Post {
    pub message_id: String,
    #[sqlx(try_from = "String")]
    pub kind: PostKind,
    /// Absent for Switchboard's own messages, and when the agent is gone.
    pub agent_id: Option<String>,
    pub agent_name: Option<String>,
}

impl Store {
    pub async fn record_post(
        &self,
        thread: &ThreadKey,
        message_id: &str,
        kind: PostKind,
        agent_id: Option<&str>,
        now: OffsetDateTime,
    ) -> sqlx::Result<()> {
        sqlx::query(
            "insert into teams_posts (channel_id, message_id, root_id, kind, agent_id, posted_at)
             values ($1, $2, $3, $4, (select id from agents where id = $5), $6)
             on conflict (channel_id, message_id) do nothing",
        )
        .bind(&thread.channel_id)
        .bind(message_id)
        .bind(&thread.root_id)
        .bind(kind.as_str())
        .bind(agent_id)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn posts(&self, thread: &ThreadKey) -> sqlx::Result<Vec<Post>> {
        sqlx::query_as(
            "select p.message_id, p.kind, p.agent_id, a.name as agent_name
             from teams_posts p left join agents a on a.id = p.agent_id
             where p.channel_id = $1 and p.root_id = $2",
        )
        .bind(&thread.channel_id)
        .bind(&thread.root_id)
        .fetch_all(&self.pool)
        .await
    }

    /// The thread in which agents of the channel wrote to the admins since a moment.
    pub async fn admin_notice(
        &self,
        channel_id: &str,
        since: OffsetDateTime,
    ) -> sqlx::Result<Option<String>> {
        sqlx::query_scalar(
            "select root_id from teams_posts
             where channel_id = $1 and kind = 'admin-notice' and posted_at >= $2
             order by posted_at desc limit 1",
        )
        .bind(channel_id)
        .bind(since)
        .fetch_optional(&self.pool)
        .await
    }
}
