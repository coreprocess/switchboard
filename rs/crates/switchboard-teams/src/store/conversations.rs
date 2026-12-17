//! The augmentation of threads: the owning session, the description, the briefing.

use time::OffsetDateTime;

use super::{Store, text_enum};

text_enum! {
    /// How a thread came to matter.
    Origin {
        Thread = "thread",
        StartNewConversation = "start_new_conversation",
        ConvertToConversation = "convert_to_conversation",
        JobFailure = "job_failure",
        Notice = "notice",
        AdminNotice = "admin_notice",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Conversation {
    pub channel_id: String,
    /// The thread's opening post, which is also the conversation's ID.
    pub root_id: String,
    pub team_id: String,
    #[sqlx(try_from = "String")]
    pub origin: Origin,
    pub owning_session: Option<String>,
    pub session_count: i32,
    pub previous_session: Option<String>,
    pub previous_reason: Option<String>,
    pub title: Option<String>,
    pub summary: Option<String>,
    pub tags: Vec<String>,
    /// For the session that takes the thread over; never shown in Teams.
    pub briefing: Option<String>,
    /// The session that opened the thread.
    pub origin_session: Option<String>,
    pub created_at: OffsetDateTime,
    pub last_activity: OffsetDateTime,
}

/// Fields that are absent stay as they are.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Description {
    pub title: Option<String>,
    pub summary: Option<String>,
    pub tags: Option<Vec<String>>,
}

impl Store {
    pub async fn conversation(
        &self,
        channel_id: &str,
        root_id: &str,
    ) -> sqlx::Result<Option<Conversation>> {
        sqlx::query_as("select * from teams_conversations where channel_id = $1 and root_id = $2")
            .bind(channel_id)
            .bind(root_id)
            .fetch_optional(&self.pool)
            .await
    }

    pub async fn conversations(
        &self,
        channel_id: &str,
        root_ids: &[String],
    ) -> sqlx::Result<Vec<Conversation>> {
        sqlx::query_as(
            "select * from teams_conversations where channel_id = $1 and root_id = any($2)",
        )
        .bind(channel_id)
        .bind(root_ids)
        .fetch_all(&self.pool)
        .await
    }

    /// Records a thread that matters for the first time (a no-op for one that is known), and its activity.
    pub async fn ensure_conversation(
        &self,
        team_id: &str,
        channel_id: &str,
        root_id: &str,
        now: OffsetDateTime,
    ) -> sqlx::Result<()> {
        sqlx::query(
            "insert into teams_conversations as known
                 (channel_id, root_id, team_id, origin, created_at, last_activity)
             values ($1, $2, $3, $4, $5, $5)
             on conflict (channel_id, root_id) do update set
                 last_activity = greatest(known.last_activity, excluded.last_activity)",
        )
        .bind(channel_id)
        .bind(root_id)
        .bind(team_id)
        .bind(Origin::Thread.as_str())
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Records a thread Switchboard opened. Someone may have answered in it before this row is written; what that
    /// answer set in motion stays.
    pub async fn open_conversation(&self, conversation: &Conversation) -> sqlx::Result<()> {
        sqlx::query(
            "insert into teams_conversations as known
                 (channel_id, root_id, team_id, origin, owning_session, session_count, previous_session,
                  previous_reason, title, summary, tags, briefing, origin_session, created_at, last_activity)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)
             on conflict (channel_id, root_id) do update set
                 origin = excluded.origin,
                 owning_session = coalesce(known.owning_session, excluded.owning_session),
                 session_count = greatest(known.session_count, excluded.session_count),
                 previous_session = coalesce(known.previous_session, excluded.previous_session),
                 previous_reason = coalesce(known.previous_reason, excluded.previous_reason),
                 title = coalesce(known.title, excluded.title),
                 summary = coalesce(known.summary, excluded.summary),
                 tags = case when known.tags = '{}' then excluded.tags else known.tags end,
                 briefing = excluded.briefing,
                 origin_session = excluded.origin_session",
        )
        .bind(&conversation.channel_id)
        .bind(&conversation.root_id)
        .bind(&conversation.team_id)
        .bind(conversation.origin.as_str())
        .bind(&conversation.owning_session)
        .bind(conversation.session_count)
        .bind(&conversation.previous_session)
        .bind(&conversation.previous_reason)
        .bind(&conversation.title)
        .bind(&conversation.summary)
        .bind(&conversation.tags)
        .bind(&conversation.briefing)
        .bind(&conversation.origin_session)
        .bind(conversation.created_at)
        .bind(conversation.last_activity)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn touch_conversation(
        &self,
        channel_id: &str,
        root_id: &str,
        now: OffsetDateTime,
    ) -> sqlx::Result<()> {
        sqlx::query(
            "update teams_conversations set last_activity = $3
             where channel_id = $1 and root_id = $2 and last_activity < $3",
        )
        .bind(channel_id)
        .bind(root_id)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn describe_conversation(
        &self,
        channel_id: &str,
        root_id: &str,
        description: &Description,
    ) -> sqlx::Result<Option<Conversation>> {
        sqlx::query_as(
            "update teams_conversations set
                 title = coalesce($3, title), summary = coalesce($4, summary), tags = coalesce($5, tags)
             where channel_id = $1 and root_id = $2
             returning *",
        )
        .bind(channel_id)
        .bind(root_id)
        .bind(&description.title)
        .bind(&description.summary)
        .bind(&description.tags)
        .fetch_optional(&self.pool)
        .await
    }

    /// Takes the right to create the thread's session, unless it has one or another claim holds.
    pub async fn claim_conversation(
        &self,
        channel_id: &str,
        root_id: &str,
        claim: &str,
        now: OffsetDateTime,
        until: OffsetDateTime,
    ) -> sqlx::Result<Option<Conversation>> {
        sqlx::query_as(
            "update teams_conversations set claimed_by = $3, claimed_until = $5
             where channel_id = $1 and root_id = $2 and owning_session is null
               and (claimed_by is null or claimed_until <= $4)
             returning *",
        )
        .bind(channel_id)
        .bind(root_id)
        .bind(claim)
        .bind(now)
        .bind(until)
        .fetch_optional(&self.pool)
        .await
    }

    /// The claimed thread gets its session; `false` when the claim expired and someone else took over.
    pub async fn attach_session(
        &self,
        channel_id: &str,
        root_id: &str,
        claim: &str,
        session_id: &str,
    ) -> sqlx::Result<bool> {
        let attached = sqlx::query(
            "update teams_conversations set
                 owning_session = $4, session_count = session_count + 1, claimed_by = null, claimed_until = null
             where channel_id = $1 and root_id = $2 and claimed_by = $3 and owning_session is null",
        )
        .bind(channel_id)
        .bind(root_id)
        .bind(claim)
        .bind(session_id)
        .execute(&self.pool)
        .await?;
        Ok(attached.rows_affected() == 1)
    }

    pub async fn release_claim(
        &self,
        channel_id: &str,
        root_id: &str,
        claim: &str,
    ) -> sqlx::Result<()> {
        sqlx::query(
            "update teams_conversations set claimed_by = null, claimed_until = null
             where channel_id = $1 and root_id = $2 and claimed_by = $3",
        )
        .bind(channel_id)
        .bind(root_id)
        .bind(claim)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The session leaves the thread, if it still owns it.
    pub async fn detach_session(
        &self,
        channel_id: &str,
        root_id: &str,
        session_id: &str,
        reason: &str,
    ) -> sqlx::Result<()> {
        sqlx::query(
            "update teams_conversations set
                 owning_session = null, previous_session = $3, previous_reason = $4
             where channel_id = $1 and root_id = $2 and owning_session = $3",
        )
        .bind(channel_id)
        .bind(root_id)
        .bind(session_id)
        .bind(reason)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The channel's thread for its admins since a moment, if there is one.
    pub async fn admin_notice_since(
        &self,
        channel_id: &str,
        since: OffsetDateTime,
    ) -> sqlx::Result<Option<String>> {
        sqlx::query_scalar(
            "select root_id from teams_conversations
             where channel_id = $1 and origin = $2 and created_at >= $3
             order by created_at limit 1",
        )
        .bind(channel_id)
        .bind(Origin::AdminNotice.as_str())
        .bind(since)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn active_conversations(&self, channel_id: &str) -> sqlx::Result<i64> {
        sqlx::query_scalar(
            "select count(*) from teams_conversations
             where channel_id = $1 and owning_session is not null",
        )
        .bind(channel_id)
        .fetch_one(&self.pool)
        .await
    }

    pub async fn inactive_conversations(
        &self,
        before: OffsetDateTime,
    ) -> sqlx::Result<Vec<Conversation>> {
        sqlx::query_as("select * from teams_conversations where last_activity < $1")
            .bind(before)
            .fetch_all(&self.pool)
            .await
    }

    /// Deletes everything about a thread that stayed inactive; `false` when something happened in it meanwhile.
    pub async fn delete_conversation(
        &self,
        channel_id: &str,
        root_id: &str,
        inactive_before: OffsetDateTime,
    ) -> sqlx::Result<bool> {
        let mut transaction = self.pool.begin().await?;
        let deleted = sqlx::query(
            "delete from teams_conversations
             where channel_id = $1 and root_id = $2 and last_activity < $3
               and owning_session is null and claimed_by is null",
        )
        .bind(channel_id)
        .bind(root_id)
        .bind(inactive_before)
        .execute(&mut *transaction)
        .await?;
        if deleted.rows_affected() == 0 {
            return Ok(false);
        }
        for table in ["teams_posts", "teams_cards"] {
            let statement = format!("delete from {table} where channel_id = $1 and root_id = $2");
            sqlx::query(sqlx::AssertSqlSafe(statement))
                .bind(channel_id)
                .bind(root_id)
                .execute(&mut *transaction)
                .await?;
        }
        transaction.commit().await?;
        Ok(true)
    }
}
