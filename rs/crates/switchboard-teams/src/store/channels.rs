//! Channels with their addresses, whether they can be read, and who is assigned.

use sqlx::types::Json;
use switchboard_core::{
    id::{Kind, new_id},
    space::Person,
};
use time::OffsetDateTime;

use super::Store;
use crate::platform::ChannelRef;

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct ChannelEntry {
    pub id: String,
    pub name: String,
    pub group_name: String,
    pub problem: Option<String>,
    /// The assigned agent.
    pub agent_id: Option<String>,
    pub team_id: String,
    pub teams_channel_id: String,
    pub is_listed: bool,
    pub readable: Option<bool>,
    pub indexed_at: Option<OffsetDateTime>,
    pub rest_cursor: Option<String>,
    pub rest_until: Option<OffsetDateTime>,
}

/// Older threads of a channel that are still to be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rest {
    /// Where the platform goes on.
    pub cursor: String,
    /// The threads from before this moment are known; without it, none are.
    pub until: Option<OffsetDateTime>,
}

impl ChannelEntry {
    pub fn rest(&self) -> Option<Rest> {
        Some(Rest {
            cursor: self.rest_cursor.clone()?,
            until: self.rest_until,
        })
    }

    pub fn address(&self) -> ChannelRef {
        ChannelRef {
            team_id: self.team_id.clone(),
            channel_id: self.teams_channel_id.clone(),
        }
    }

    /// Where something was written, for people.
    pub fn place(&self) -> String {
        format!("{} › {}", self.group_name, self.name)
    }
}

/// A channel as an activity or its team's list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeenChannel {
    pub address: ChannelRef,
    pub name: String,
    pub group_name: String,
    pub url: String,
    pub is_listed: bool,
}

/// What people read in the web app about a channel that does not work fully; the first that applies shows.
#[derive(Debug, Clone, Copy)]
pub struct Problems<'a> {
    pub team_gone: &'a str,
    pub not_listed: &'a str,
    pub not_readable: &'a str,
}

/// What a denial of reading was before it ended.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Denial {
    pub warning_root_id: Option<String>,
}

/// What changed with an assignment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assignment {
    pub before: Option<String>,
    /// How many registrations for threads ended: those of agents that are not of the new agent's crew.
    pub ended: usize,
    /// The channel stays with the crew that had it.
    pub is_same_crew: bool,
    /// Threads in which people wait for an answer.
    pub waiting: i64,
}

macro_rules! select {
    ($rest:literal) => {
        concat!(
            "select c.id, c.name, c.group_name, c.problem, c.agent_id, t.team_id, t.teams_channel_id, t.is_listed,
                    t.readable, t.indexed_at, t.rest_cursor, t.rest_until
             from channels c join teams_channels t on t.channel_id = c.id ",
            $rest
        )
    };
}

impl Store {
    pub async fn channel(&self, id: &str) -> sqlx::Result<Option<ChannelEntry>> {
        sqlx::query_as(select!("where c.id = $1"))
            .bind(id)
            .fetch_optional(&self.pool)
            .await
    }

    pub async fn channel_at(&self, address: &ChannelRef) -> sqlx::Result<Option<ChannelEntry>> {
        sqlx::query_as(select!("where t.teams_channel_id = $1 and t.team_id = $2"))
            .bind(&address.channel_id)
            .bind(&address.team_id)
            .fetch_optional(&self.pool)
            .await
    }

    pub async fn team_channels(&self, team_id: &str) -> sqlx::Result<Vec<ChannelEntry>> {
        sqlx::query_as(select!("where t.team_id = $1 order by c.id"))
            .bind(team_id)
            .fetch_all(&self.pool)
            .await
    }

    /// The channels that are assigned to agents of the crew.
    pub async fn crew_channels(&self, crew_id: &str) -> sqlx::Result<Vec<ChannelEntry>> {
        sqlx::query_as(select!(
            "where c.agent_id in (select id from agents where crew_id = $1)
             order by lower(c.group_name), lower(c.name), c.id"
        ))
        .bind(crew_id)
        .fetch_all(&self.pool)
        .await
    }

    /// Records a channel or what changed about it.
    pub async fn save_channel(&self, seen: &SeenChannel) -> sqlx::Result<()> {
        let updated = sqlx::query(
            "with known as (
                 update teams_channels set is_listed = $5 where teams_channel_id = $1 and team_id = $6
                 returning channel_id
             )
             update channels set name = $2, group_name = $3, url = $4
             where id = (select channel_id from known)",
        )
        .bind(&seen.address.channel_id)
        .bind(&seen.name)
        .bind(&seen.group_name)
        .bind(&seen.url)
        .bind(seen.is_listed)
        .bind(&seen.address.team_id)
        .execute(&self.pool)
        .await?;
        if updated.rows_affected() == 1 {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        let id = new_id(Kind::Channel);
        sqlx::query("insert into channels (id, name, group_name, url) values ($1, $2, $3, $4)")
            .bind(&id)
            .bind(&seen.name)
            .bind(&seen.group_name)
            .bind(&seen.url)
            .execute(&mut *tx)
            .await?;
        let inserted = sqlx::query(
            "insert into teams_channels (channel_id, team_id, teams_channel_id, is_listed)
             values ($1, $2, $3, $4) on conflict (teams_channel_id) do nothing",
        )
        .bind(&id)
        .bind(&seen.address.team_id)
        .bind(&seen.address.channel_id)
        .bind(seen.is_listed)
        .execute(&mut *tx)
        .await?;
        // another pod recorded the channel meanwhile: this one's row goes with the transaction
        if inserted.rows_affected() == 1 {
            tx.commit().await?;
        }
        Ok(())
    }

    /// Listed channels of a team that were known at the given moment and are not among these.
    pub async fn vanished_channels(
        &self,
        team_id: &str,
        listed: &[String],
        known_at: OffsetDateTime,
    ) -> sqlx::Result<Vec<ChannelEntry>> {
        sqlx::query_as(select!(
            "where t.team_id = $1 and t.is_listed and t.teams_channel_id <> all($2) and c.created_at < $3"
        ))
        .bind(team_id)
        .bind(listed)
        .bind(known_at)
        .fetch_all(&self.pool)
        .await
    }

    /// Removes the channel with everything known about it; `false` when it was gone already.
    pub async fn delete_channel(&self, id: &str) -> sqlx::Result<bool> {
        let deleted = sqlx::query("delete from channels where id = $1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(deleted.rows_affected() == 1)
    }

    /// Brings the problems people see up to date: of one team's channels, or of one channel.
    pub async fn note_problems(
        &self,
        team_id: &str,
        channel_id: Option<&str>,
        problems: Problems<'_>,
    ) -> sqlx::Result<()> {
        sqlx::query(
            "update channels c set problem = found.problem
             from (
                 select tc.channel_id, case when t.gone_since is not null then $3
                                            when not tc.is_listed then $4
                                            when tc.readable = false then $5 end as problem
                 from teams_channels tc join teams_teams t using (team_id)
                 where tc.team_id = $1 and ($2::text is null or tc.channel_id = $2)
             ) found
             where c.id = found.channel_id and c.problem is distinct from found.problem",
        )
        .bind(team_id)
        .bind(channel_id)
        .bind(problems.team_gone)
        .bind(problems.not_listed)
        .bind(problems.not_readable)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Reading is refused; returns since when, or `None` when the channel is gone.
    pub async fn read_denied(&self, id: &str) -> sqlx::Result<Option<OffsetDateTime>> {
        sqlx::query_scalar(
            "update teams_channels set
                 readable = false, denied_since = coalesce(denied_since, now())
             where channel_id = $1 returning denied_since",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
    }

    /// Reading works; exactly one caller gets to know that a denial ended.
    pub async fn read_granted(&self, id: &str) -> sqlx::Result<Option<Denial>> {
        let mut tx = self.pool.begin().await?;
        let denial = sqlx::query_as(
            "select warning_root_id from teams_channels where channel_id = $1 and readable = false for update",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        sqlx::query(
            "update teams_channels set
                 readable = true, denied_since = null, warning_root_id = null
             where channel_id = $1",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(denial)
    }

    /// The thread that says so when reading works again.
    pub async fn set_access_warning(&self, id: &str, root_id: &str) -> sqlx::Result<()> {
        sqlx::query(
            "update teams_channels set warning_root_id = $2 where channel_id = $1 and readable = false",
        )
        .bind(id)
        .bind(root_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The index has the channel's threads as they were at this moment, except for the rest.
    pub async fn set_indexed(
        &self,
        id: &str,
        at: Option<OffsetDateTime>,
        rest: Option<&Rest>,
    ) -> sqlx::Result<()> {
        sqlx::query(
            "update teams_channels set indexed_at = $2, rest_cursor = $3, rest_until = $4 where channel_id = $1",
        )
        .bind(id)
        .bind(at)
        .bind(rest.map(|rest| &rest.cursor))
        .bind(rest.and_then(|rest| rest.until))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Gives the channel to an agent or to none, and ends the registrations and the work for people in its threads of
    /// everyone who is not of that agent's crew. `None` when the channel's agent is not `before` any more, or an agent is
    /// gone: look again.
    pub async fn assign(
        &self,
        id: &str,
        before: Option<&str>,
        agent_id: Option<&str>,
        by: &Person,
    ) -> sqlx::Result<Option<Assignment>> {
        let mut tx = self.pool.begin().await?;
        let agents: Vec<&str> = before.into_iter().chain(agent_id).collect();
        let crews: Vec<String> = sqlx::query_scalar(
            "select crew_id from agents where id = any($1) order by id for key share",
        )
        .bind(&agents)
        .fetch_all(&mut *tx)
        .await?;
        if crews.len() != agents.len() {
            return Ok(None);
        }
        let assigned = sqlx::query(
            "update channels set agent_id = $3, assigned_by = $4, assigned_at = now()
             where id = $1 and agent_id is not distinct from $2",
        )
        .bind(id)
        .bind(before)
        .bind(agent_id)
        .bind(Json(by))
        .execute(&mut *tx)
        .await?;
        if assigned.rows_affected() == 0 {
            return Ok(None);
        }
        let ended = sqlx::query(
            "update teams_threads set agent_id = null
             where channel_id = $1 and agent_id is not null and agent_id not in (
                 select id from agents where crew_id = (select crew_id from agents where id = $2))",
        )
        .bind(id)
        .bind(agent_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "update teams_threads set notified_id = null, notified_at = null
             where channel_id = $1 and notified_id is not null and notified_id not in (
                 select id from agents where crew_id = (select crew_id from agents where id = $2))",
        )
        .bind(id)
        .bind(agent_id)
        .execute(&mut *tx)
        .await?;
        let waiting = sqlx::query_scalar(
            "select count(*) from teams_threads where channel_id = $1 and waiting_since is not null",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Some(Assignment {
            before: before.map(str::to_owned),
            ended: usize::try_from(ended.rows_affected()).unwrap_or(usize::MAX),
            is_same_crew: matches!(crews.as_slice(), [before, now] if before == now),
            waiting,
        }))
    }
}
