//! Teams the bot has heard from.

use super::Store;

/// Where a team is reached.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Team {
    pub team_id: String,
    pub tenant_id: String,
    pub service_url: String,
    pub bot_id: String,
    /// The Microsoft 365 group, as Graph addresses the team; card clicks do not name it.
    pub group_id: Option<String>,
    pub name: Option<String>,
}

/// What hearing from a team changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heard {
    /// The team is new, or the app came back to it.
    Arrived,
    Known,
}

impl Store {
    pub async fn team(&self, team_id: &str) -> sqlx::Result<Option<Team>> {
        sqlx::query_as(
            "select team_id, tenant_id, service_url, bot_id, group_id, name from teams_teams where team_id = $1",
        )
        .bind(team_id)
        .fetch_optional(&self.pool)
        .await
    }

    /// The teams the app is installed in.
    pub async fn teams(&self) -> sqlx::Result<Vec<String>> {
        sqlx::query_scalar(
            "select team_id from teams_teams where gone_since is null order by team_id",
        )
        .fetch_all(&self.pool)
        .await
    }

    /// Keeps where the team is reached; what the caller does not know stays. Hearing from a team means that the app is
    /// installed there.
    pub async fn remember_team(&self, team: &Team) -> sqlx::Result<Heard> {
        let was_there: Option<bool> = sqlx::query_scalar(
            "with before as (select gone_since from teams_teams where team_id = $1)
             insert into teams_teams as known (team_id, tenant_id, service_url, bot_id, group_id, name)
             values ($1, $2, $3, $4, $5, $6)
             on conflict (team_id) do update set
                 tenant_id = excluded.tenant_id,
                 service_url = excluded.service_url,
                 bot_id = excluded.bot_id,
                 group_id = coalesce(excluded.group_id, known.group_id),
                 name = coalesce(excluded.name, known.name),
                 gone_since = null,
                 updated_at = now()
             where (known.tenant_id, known.service_url, known.bot_id) is distinct from
                       (excluded.tenant_id, excluded.service_url, excluded.bot_id)
                or coalesce(excluded.group_id, known.group_id) is distinct from known.group_id
                or coalesce(excluded.name, known.name) is distinct from known.name
                or known.gone_since is not null
             returning exists (select 1 from before where gone_since is null)",
        )
        .bind(&team.team_id)
        .bind(&team.tenant_id)
        .bind(&team.service_url)
        .bind(&team.bot_id)
        .bind(&team.group_id)
        .bind(&team.name)
        .fetch_optional(&self.pool)
        .await?;
        // nothing is returned when nothing changed
        Ok(match was_there {
            Some(false) => Heard::Arrived,
            Some(true) | None => Heard::Known,
        })
    }

    /// Adds what was looked up about a team.
    pub async fn set_team_details(
        &self,
        team_id: &str,
        group_id: &str,
        name: Option<&str>,
    ) -> sqlx::Result<()> {
        sqlx::query(
            "update teams_teams set group_id = $2, name = coalesce($3, name), updated_at = now() where team_id = $1",
        )
        .bind(team_id)
        .bind(group_id)
        .bind(name)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The app was removed from the team.
    pub async fn set_team_gone(&self, team_id: &str) -> sqlx::Result<()> {
        sqlx::query(
            "update teams_teams set gone_since = now() where team_id = $1 and gone_since is null",
        )
        .bind(team_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Teams that have been gone for so many days.
    pub async fn teams_gone_for(&self, days: i32) -> sqlx::Result<Vec<String>> {
        sqlx::query_scalar(
            "select team_id from teams_teams where gone_since < now() - make_interval(days => $1)",
        )
        .bind(days)
        .fetch_all(&self.pool)
        .await
    }

    /// Removes a team that has no channels any more.
    pub async fn delete_team(&self, team_id: &str) -> sqlx::Result<()> {
        sqlx::query("delete from teams_teams where team_id = $1")
            .bind(team_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}
