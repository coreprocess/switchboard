//! Which session posted a message, and what kind of message it is.

use time::OffsetDateTime;

use super::{Store, text_enum};

text_enum! {
    /// What a message of Switchboard is.
    PostKind {
        Opening = "opening",
        Answer = "answer",
        Update = "update",
        Card = "card",
        Note = "note",
        SessionMessage = "session-message",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Post {
    pub channel_id: String,
    pub message_id: String,
    pub root_id: String,
    #[sqlx(try_from = "String")]
    pub kind: PostKind,
    /// Absent for Switchboard's own messages.
    pub session_id: Option<String>,
}

impl Store {
    pub async fn record_post(&self, post: &Post, now: OffsetDateTime) -> sqlx::Result<()> {
        sqlx::query(
            "insert into teams_posts (channel_id, message_id, root_id, kind, session_id, posted_at)
             values ($1, $2, $3, $4, $5, $6)
             on conflict (channel_id, message_id) do update set
                 kind = excluded.kind, session_id = excluded.session_id, posted_at = excluded.posted_at",
        )
        .bind(&post.channel_id)
        .bind(&post.message_id)
        .bind(&post.root_id)
        .bind(post.kind.as_str())
        .bind(&post.session_id)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn posts(&self, channel_id: &str, root_id: &str) -> sqlx::Result<Vec<Post>> {
        sqlx::query_as(
            "select channel_id, message_id, root_id, kind, session_id from teams_posts
             where channel_id = $1 and root_id = $2",
        )
        .bind(channel_id)
        .bind(root_id)
        .fetch_all(&self.pool)
        .await
    }
}
