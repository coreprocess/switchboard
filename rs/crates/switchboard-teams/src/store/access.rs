//! Whether reading the bound channels works.

use time::OffsetDateTime;

use super::Store;
use crate::platform::ChannelRef;

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct ChannelAccess {
    pub readable: bool,
    pub checked_at: OffsetDateTime,
    pub denied_since: Option<OffsetDateTime>,
    /// The latest warning thread.
    pub warning_root_id: Option<String>,
}

impl Store {
    pub async fn access(&self, channel: &ChannelRef) -> sqlx::Result<Option<ChannelAccess>> {
        sqlx::query_as(
            "select readable, checked_at, denied_since, warning_root_id from teams_channel_access
             where team_id = $1 and channel_id = $2",
        )
        .bind(&channel.team_id)
        .bind(&channel.channel_id)
        .fetch_optional(&self.pool)
        .await
    }

    /// Reading is refused; returns since when. `None` when the channel is not bound (any more).
    pub async fn access_denied(
        &self,
        channel: &ChannelRef,
        now: OffsetDateTime,
    ) -> sqlx::Result<Option<OffsetDateTime>> {
        sqlx::query_scalar(
            "insert into teams_channel_access as known (team_id, channel_id, readable, checked_at, denied_since)
             select team_id, channel_id, false, $3, $3 from teams_bindings where team_id = $1 and channel_id = $2
             on conflict (team_id, channel_id) do update set
                 readable = false,
                 checked_at = excluded.checked_at,
                 denied_since = case when known.readable then excluded.denied_since
                                     else coalesce(known.denied_since, excluded.denied_since) end
             returning denied_since",
        )
        .bind(&channel.team_id)
        .bind(&channel.channel_id)
        .bind(now)
        .fetch_optional(&self.pool)
        .await
    }

    /// Reading works; returns what was known before, so exactly one caller sees the end of a denial.
    pub async fn access_granted(
        &self,
        channel: &ChannelRef,
        now: OffsetDateTime,
    ) -> sqlx::Result<Option<ChannelAccess>> {
        let mut transaction = self.pool.begin().await?;
        let before = sqlx::query_as(
            "select readable, checked_at, denied_since, warning_root_id from teams_channel_access
             where team_id = $1 and channel_id = $2 for update",
        )
        .bind(&channel.team_id)
        .bind(&channel.channel_id)
        .fetch_optional(&mut *transaction)
        .await?;
        sqlx::query(
            "insert into teams_channel_access (team_id, channel_id, readable, checked_at)
             select team_id, channel_id, true, $3 from teams_bindings where team_id = $1 and channel_id = $2
             on conflict (team_id, channel_id) do update set
                 readable = true, checked_at = excluded.checked_at, denied_since = null, warning_root_id = null",
        )
        .bind(&channel.team_id)
        .bind(&channel.channel_id)
        .bind(now)
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(before)
    }

    /// The thread that says so when reading works again.
    pub async fn set_access_warning(
        &self,
        channel: &ChannelRef,
        root_id: &str,
    ) -> sqlx::Result<()> {
        sqlx::query(
            "update teams_channel_access set warning_root_id = $3
             where team_id = $1 and channel_id = $2 and not readable",
        )
        .bind(&channel.team_id)
        .bind(&channel.channel_id)
        .bind(root_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}
