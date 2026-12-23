//! The index of threads: what agents see when they list them.

use time::OffsetDateTime;

use super::{Store, ThreadKey};

/// What an agent writes about a thread; what is absent stays.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Description {
    pub title: Option<String>,
    pub summary: Option<String>,
    pub tags: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct ThreadRow {
    pub channel_id: String,
    pub root_id: String,
    pub channel_name: String,
    pub agent_id: Option<String>,
    pub agent_name: Option<String>,
    pub topic: String,
    pub title: Option<String>,
    pub summary: Option<String>,
    pub tags: Vec<String>,
    pub waiting_since: Option<OffsetDateTime>,
    /// Grows with whatever people write or click here.
    pub questions: i64,
    pub last_activity: OffsetDateTime,
}

impl ThreadRow {
    pub fn key(&self) -> ThreadKey {
        ThreadKey::new(&self.channel_id, &self.root_id)
    }

    /// The agents' title, else how the thread begins.
    pub fn shown_title(&self) -> &str {
        self.title.as_deref().unwrap_or(&self.topic)
    }
}

/// Which threads are listed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ThreadFilter {
    pub channel_ids: Vec<String>,
    /// Only threads in which a person waits for an answer.
    pub is_waiting: bool,
    pub is_registered: Option<bool>,
    /// Only threads this agent is registered for.
    pub agent_id: Option<String>,
    /// Only threads with all of these.
    pub tags: Vec<String>,
    /// Only threads whose topic, title, summary or tags contain this.
    pub text: Option<String>,
}

const SELECT: &str = "select t.channel_id, t.root_id, c.name as channel_name, t.agent_id, a.name as agent_name,
        t.topic, t.title, t.summary, t.tags, t.waiting_since, t.questions, t.last_activity
     from teams_threads t join channels c on c.id = t.channel_id left join agents a on a.id = t.agent_id";

const MATCHES: &str = "t.channel_id = any($1)
     and (not $2 or t.waiting_since is not null)
     and ($3::boolean is null or (t.agent_id is not null) = $3)
     and ($4::text is null or t.agent_id = $4)
     and t.tags @> $5
     and ($6::text is null or position(lower($6) in
             lower(concat_ws(' ', t.topic, t.title, t.summary, array_to_string(t.tags, ' ')))) > 0)";

impl Store {
    pub async fn thread(&self, thread: &ThreadKey) -> sqlx::Result<Option<ThreadRow>> {
        let query = format!("{SELECT} where t.channel_id = $1 and t.root_id = $2");
        sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(&thread.channel_id)
            .bind(&thread.root_id)
            .fetch_optional(&self.pool)
            .await
    }

    /// Latest activity first; also returns how many there are.
    pub async fn threads(
        &self,
        filter: &ThreadFilter,
        limit: i64,
        offset: i64,
    ) -> sqlx::Result<(Vec<ThreadRow>, i64)> {
        let page = format!(
            "{SELECT} where {MATCHES} order by t.last_activity desc, t.root_id desc limit $7 offset $8"
        );
        let rows = sqlx::query_as(sqlx::AssertSqlSafe(page))
            .bind(&filter.channel_ids)
            .bind(filter.is_waiting)
            .bind(filter.is_registered)
            .bind(&filter.agent_id)
            .bind(&filter.tags)
            .bind(&filter.text)
            .bind(limit)
            .bind(offset)
            .fetch_all(&self.pool)
            .await?;
        let count = format!("select count(*) from teams_threads t where {MATCHES}");
        let total = sqlx::query_scalar(sqlx::AssertSqlSafe(count))
            .bind(&filter.channel_ids)
            .bind(filter.is_waiting)
            .bind(filter.is_registered)
            .bind(&filter.agent_id)
            .bind(&filter.tags)
            .bind(&filter.text)
            .fetch_one(&self.pool)
            .await?;
        Ok((rows, total))
    }

    /// The threads these agents are registered for.
    pub async fn registered_threads(&self, agent_ids: &[String]) -> sqlx::Result<Vec<ThreadRow>> {
        let query = format!(
            "{SELECT} where t.agent_id = any($1) order by t.last_activity desc, t.root_id desc"
        );
        sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(agent_ids)
            .fetch_all(&self.pool)
            .await
    }

    /// Records a thread as the platform shows it.
    pub async fn index_thread(
        &self,
        thread: &ThreadKey,
        topic: &str,
        last_activity: OffsetDateTime,
    ) -> sqlx::Result<()> {
        sqlx::query(
            "insert into teams_threads as known (channel_id, root_id, topic, last_activity) values ($1, $2, $3, $4)
             on conflict (channel_id, root_id) do update set
                 topic = excluded.topic, last_activity = greatest(known.last_activity, excluded.last_activity)
             where known.topic <> excluded.topic or known.last_activity < excluded.last_activity",
        )
        .bind(&thread.channel_id)
        .bind(&thread.root_id)
        .bind(topic)
        .bind(last_activity)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Someone deleted the threads.
    pub async fn forget_threads(&self, channel_id: &str, root_ids: &[String]) -> sqlx::Result<()> {
        sqlx::query("delete from teams_threads where channel_id = $1 and root_id = any($2)")
            .bind(channel_id)
            .bind(root_ids)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Notes what the agent wrote about the thread, unless another one is registered for it: then `false`. With
    /// `settles`, so many questions of people need no answer.
    pub async fn describe(
        &self,
        thread: &ThreadKey,
        agent_id: &str,
        description: &Description,
        settles: Option<i64>,
    ) -> sqlx::Result<bool> {
        let described = sqlx::query(
            "update teams_threads set
                 title = nullif(coalesce($3, title), ''),
                 summary = nullif(coalesce($4, summary), ''),
                 tags = coalesce($5, tags),
                 waiting_since = case when questions > $7 or $7 is null then waiting_since end,
                 notified_id = case when questions > $7 or $7 is null then notified_id end,
                 notified_at = case when questions > $7 or $7 is null then notified_at end
             where channel_id = $1 and root_id = $2 and (agent_id is null or agent_id = $6)",
        )
        .bind(&thread.channel_id)
        .bind(&thread.root_id)
        .bind(&description.title)
        .bind(&description.summary)
        .bind(&description.tags)
        .bind(agent_id)
        .bind(settles)
        .execute(&self.pool)
        .await?;
        Ok(described.rows_affected() == 1)
    }
}
