//! Activities of the platform that are not handled yet. Each is kept from its arrival until it is handled, so that
//! another pod goes on with it when the first one dies. A handled one leaves only its key, which tells for some days that
//! it was there.

use std::time::Duration;

use time::OffsetDateTime;

use super::Store;

/// An activity this pod goes on with.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Left {
    pub key: String,
    /// As it arrived.
    pub body: String,
    /// How often a pod began with it, this time included.
    pub attempts: i32,
}

impl Store {
    /// Keeps an activity that arrived, with this pod for so long. `false` when it was there before: someone has handled
    /// it, or will.
    pub async fn keep_activity(
        &self,
        key: &str,
        body: &str,
        lease: Duration,
        now: OffsetDateTime,
    ) -> sqlx::Result<bool> {
        let kept = sqlx::query(
            "insert into teams_activities (key, body, until, arrived_at)
             values ($1, $2::json, now() + $3 * interval '1 second', $4) on conflict do nothing",
        )
        .bind(key)
        .bind(body)
        .bind(lease.as_secs_f64())
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(kept.rows_affected() == 1)
    }

    /// Takes the oldest activity that no pod has any more, for so long.
    pub async fn take_left_activity(&self, lease: Duration) -> sqlx::Result<Option<Left>> {
        sqlx::query_as(
            "update teams_activities set attempts = attempts + 1, until = now() + $1 * interval '1 second'
             where key = (select key from teams_activities where body is not null and until < now()
                          order by arrived_at limit 1 for update skip locked)
             returning key, body::text as body, attempts",
        )
        .bind(lease.as_secs_f64())
        .fetch_optional(&self.pool)
        .await
    }

    /// Lets the activity rest for so long before any pod tries it again. Changes nothing when another attempt began
    /// meanwhile.
    pub async fn put_back_activity(
        &self,
        key: &str,
        attempts: i32,
        pause: Duration,
    ) -> sqlx::Result<()> {
        sqlx::query(
            "update teams_activities set until = now() + $3 * interval '1 second'
             where key = $1 and attempts = $2 and body is not null",
        )
        .bind(key)
        .bind(attempts)
        .bind(pause.as_secs_f64())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The activity is handled; what it said is not kept any longer.
    pub async fn finish_activity(&self, key: &str) -> sqlx::Result<()> {
        sqlx::query("update teams_activities set body = null where key = $1")
            .bind(key)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Whether an agent got what the activity brought.
    pub async fn is_delivered(&self, key: &str) -> sqlx::Result<bool> {
        sqlx::query_scalar("select exists (select 1 from events where delivery_key = $1)")
            .bind(key)
            .fetch_one(&self.pool)
            .await
    }

    /// Whether an agent is still to get what the activity brings.
    pub async fn is_on_its_way(&self, key: &str) -> sqlx::Result<bool> {
        sqlx::query_scalar(
            "select exists (select 1 from teams_activities where key = $1 and body is not null)
                and not exists (select 1 from events where delivery_key = $1)",
        )
        .bind(key)
        .fetch_one(&self.pool)
        .await
    }

    pub async fn prune_activities(&self, before: OffsetDateTime) -> sqlx::Result<()> {
        sqlx::query("delete from teams_activities where arrived_at < $1")
            .bind(before)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}
