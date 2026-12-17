//! Things that happen once across all pods: whoever inserts the row does them.

use time::OffsetDateTime;

use super::Store;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Once {
    /// An activity Teams delivered; it may deliver one twice.
    Activity,
    AccessCheck,
    AccessWarning,
    AdminNotice,
    CredentialNotice,
    Cleanup,
}

impl Once {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Activity => "activity",
            Self::AccessCheck => "access-check",
            Self::AccessWarning => "access-warning",
            Self::AdminNotice => "admin-notice",
            Self::CredentialNotice => "credential-notice",
            Self::Cleanup => "cleanup",
        }
    }
}

impl Store {
    /// Whether the caller is the first to see this; only then it goes on.
    pub async fn first_time(
        &self,
        kind: Once,
        id: &str,
        now: OffsetDateTime,
    ) -> sqlx::Result<bool> {
        let inserted = sqlx::query(
            "insert into teams_seen (kind, id, seen_at) values ($1, $2, $3) on conflict do nothing",
        )
        .bind(kind.as_str())
        .bind(id)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(inserted.rows_affected() == 1)
    }

    /// It did not happen after all: the next one to come may try again.
    pub async fn forget_seen(&self, kind: Once, id: &str) -> sqlx::Result<()> {
        sqlx::query("delete from teams_seen where kind = $1 and id = $2")
            .bind(kind.as_str())
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn prune_seen(&self, before: OffsetDateTime) -> sqlx::Result<()> {
        sqlx::query("delete from teams_seen where seen_at < $1")
            .bind(before)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}
