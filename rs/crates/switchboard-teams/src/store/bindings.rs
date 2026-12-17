//! Teams the bot has heard from, and the channels that are bound to deployments.

use time::OffsetDateTime;

use super::Store;
use crate::platform::ChannelRef;

/// Where a team is reached.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Team {
    pub team_id: String,
    pub tenant_id: String,
    pub service_url: String,
    /// The bot's own account in this team.
    pub bot_id: String,
    /// The Microsoft 365 group, as Graph addresses the team.
    pub group_id: Option<String>,
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Binding {
    pub team_id: String,
    pub channel_id: String,
    pub tenant_id: String,
    /// Starts the channel's conversations.
    pub deployment_id: String,
    pub team_name: Option<String>,
    pub channel_name: String,
    pub channel_note: Option<String>,
    pub created_by: String,
    pub created_at: OffsetDateTime,
    pub updated_by: String,
    pub updated_at: OffsetDateTime,
}

impl Binding {
    pub fn channel(&self) -> ChannelRef {
        ChannelRef {
            team_id: self.team_id.clone(),
            channel_id: self.channel_id.clone(),
        }
    }
}

impl Store {
    pub async fn team(&self, team_id: &str) -> sqlx::Result<Option<Team>> {
        sqlx::query_as("select * from teams_teams where team_id = $1")
            .bind(team_id)
            .fetch_optional(&self.pool)
            .await
    }

    /// Records where the team is reached; details an activity does not carry stay as they are.
    pub async fn remember_team(&self, team: &Team, now: OffsetDateTime) -> sqlx::Result<()> {
        sqlx::query(
            "insert into teams_teams as known
                 (team_id, tenant_id, service_url, bot_id, group_id, name, updated_at)
             values ($1, $2, $3, $4, $5, $6, $7)
             on conflict (team_id) do update set
                 tenant_id = excluded.tenant_id,
                 service_url = excluded.service_url,
                 bot_id = excluded.bot_id,
                 group_id = coalesce(excluded.group_id, known.group_id),
                 name = coalesce(excluded.name, known.name),
                 updated_at = excluded.updated_at
             where (known.tenant_id, known.service_url, known.bot_id) is distinct from
                       (excluded.tenant_id, excluded.service_url, excluded.bot_id)
                or coalesce(excluded.group_id, known.group_id) is distinct from known.group_id
                or coalesce(excluded.name, known.name) is distinct from known.name",
        )
        .bind(&team.team_id)
        .bind(&team.tenant_id)
        .bind(&team.service_url)
        .bind(&team.bot_id)
        .bind(&team.group_id)
        .bind(&team.name)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn binding(&self, channel: &ChannelRef) -> sqlx::Result<Option<Binding>> {
        sqlx::query_as("select * from teams_bindings where team_id = $1 and channel_id = $2")
            .bind(&channel.team_id)
            .bind(&channel.channel_id)
            .fetch_optional(&self.pool)
            .await
    }

    pub async fn bindings(&self) -> sqlx::Result<Vec<Binding>> {
        sqlx::query_as("select * from teams_bindings order by team_id, channel_id")
            .fetch_all(&self.pool)
            .await
    }

    /// Creates or changes a binding; who created it, and when, stays.
    pub async fn save_binding(&self, binding: &Binding) -> sqlx::Result<()> {
        sqlx::query(
            "insert into teams_bindings as known
                 (team_id, channel_id, tenant_id, deployment_id, team_name, channel_name, channel_note,
                  created_by, created_at, updated_by, updated_at)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
             on conflict (team_id, channel_id) do update set
                 tenant_id = excluded.tenant_id,
                 deployment_id = excluded.deployment_id,
                 team_name = coalesce(excluded.team_name, known.team_name),
                 channel_name = excluded.channel_name,
                 channel_note = excluded.channel_note,
                 updated_by = excluded.updated_by,
                 updated_at = excluded.updated_at",
        )
        .bind(&binding.team_id)
        .bind(&binding.channel_id)
        .bind(&binding.tenant_id)
        .bind(&binding.deployment_id)
        .bind(&binding.team_name)
        .bind(&binding.channel_name)
        .bind(&binding.channel_note)
        .bind(&binding.created_by)
        .bind(binding.created_at)
        .bind(&binding.updated_by)
        .bind(binding.updated_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Removes the binding, with its job and what is known about read access.
    pub async fn delete_binding(&self, channel: &ChannelRef) -> sqlx::Result<()> {
        sqlx::query("delete from teams_bindings where team_id = $1 and channel_id = $2")
            .bind(&channel.team_id)
            .bind(&channel.channel_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}
