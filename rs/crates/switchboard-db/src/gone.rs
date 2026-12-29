//! Crews that are gone, for as long as another service has to be told.

use switchboard_core::{Error, Result};

use crate::Db;

/// Notes it in the transaction that deletes the crew.
pub(crate) async fn gone(crew_id: &str, connection: &mut sqlx::PgConnection) -> Result<()> {
    sqlx::query(
        "insert into gone_crews (id) values ($1) on conflict (id) do update set gone_at = now()",
    )
    .bind(crew_id)
    .execute(connection)
    .await
    .map_err(Error::internal)?;
    Ok(())
}

/// The crew that was expected starts now. Until this transaction ends, `gone_crews` passes over it; if it came so late
/// that others may have been told it is gone, it does not start.
pub(crate) async fn arrives(crew_id: &str, connection: &mut sqlx::PgConnection) -> Result<()> {
    let in_time: Option<bool> =
        sqlx::query_scalar("delete from gone_crews where id = $1 returning gone_at > now()")
            .bind(crew_id)
            .fetch_optional(connection)
            .await
            .map_err(Error::internal)?;
    if in_time != Some(true) {
        return Err(Error::conflict(
            "Starting took too long. Start the agent again.",
        ));
    }
    Ok(())
}

impl Db {
    /// For a crew that the other service hears of before it is started. If it is not there in ten minutes, it counts as
    /// gone, whatever happened to this pod.
    pub async fn expect_crew(&self, crew_id: &str) -> Result<()> {
        sqlx::query(
            "insert into gone_crews (id, gone_at) values ($1, now() + interval '10 minutes')",
        )
        .bind(crew_id)
        .execute(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(())
    }

    /// Those nobody was told about yet, the first ones first; without a crew that is just starting. That is why it
    /// passes over rows that are locked, and it locks what it reads for as long as it reads: of two that ask at the
    /// same moment each gets only what the other did not, so this is for the pod that tells, not for looking.
    pub async fn gone_crews(&self, limit: i64) -> Result<Vec<String>> {
        sqlx::query_scalar(
            "select id from gone_crews g
             where gone_at <= now() and not exists (select 1 from crews c where c.id = g.id)
             order by gone_at, id limit $1 for update of g skip locked",
        )
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .map_err(Error::internal)
    }

    /// The other service was told.
    pub async fn crew_forgotten(&self, crew_id: &str) -> Result<()> {
        sqlx::query("delete from gone_crews where id = $1")
            .bind(crew_id)
            .execute(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(())
    }

    /// The other service did not take it; it is told again in an hour, after the others.
    pub async fn forget_crew_later(&self, crew_id: &str) -> Result<()> {
        sqlx::query("update gone_crews set gone_at = now() + interval '1 hour' where id = $1")
            .bind(crew_id)
            .execute(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(())
    }

    /// For when there is no other service: what is left to tell loses its meaning after a while.
    pub async fn drop_old_gone_crews(&self) -> Result<()> {
        sqlx::query("delete from gone_crews where gone_at < now() - interval '30 days'")
            .execute(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(())
    }
}
