//! Workspaces, the people who signed in, and who may do what in which workspace.

use std::collections::HashMap;

use sqlx::FromRow;
use switchboard_core::{
    Error, Result,
    credential::server_key,
    id::{Kind, new_id},
    space::{Member, Person, Rights, Space, SpaceSpec},
};
use time::OffsetDateTime;

use crate::{Db, commit, db_error};

#[derive(FromRow)]
struct Row {
    id: String,
    name: String,
    retention_days: i32,
    mcp_servers: Vec<String>,
    revision: i32,
    created_at: OffsetDateTime,
    updated_at: OffsetDateTime,
}

impl From<Row> for Space {
    fn from(row: Row) -> Self {
        Self {
            id: row.id,
            spec: SpaceSpec {
                name: row.name,
                retention_days: row.retention_days,
                mcp_servers: row.mcp_servers,
            },
            revision: row.revision,
            created_at: row.created_at.into(),
            updated_at: row.updated_at.into(),
        }
    }
}

#[derive(FromRow)]
struct MemberRow {
    space_id: String,
    person_id: String,
    name: String,
    run: bool,
    read_all: bool,
    continue_all: bool,
    configure: bool,
}

impl MemberRow {
    const fn rights(&self) -> Rights {
        Rights {
            run: self.run,
            read_all: self.read_all,
            continue_all: self.continue_all,
            configure: self.configure,
        }
    }
}

impl From<MemberRow> for Member {
    fn from(row: MemberRow) -> Self {
        Self {
            rights: row.rights(),
            person: Person {
                id: row.person_id,
                name: row.name,
            },
        }
    }
}

const MEMBERS: &str =
    "select m.space_id, m.person_id, p.name, m.run, m.read_all, m.continue_all, m.configure
    from space_members m join people p on p.id = m.person_id";

fn no_space() -> Error {
    Error::not_found("the workspace")
}

impl Db {
    /// All workspaces, sorted by name.
    pub async fn spaces(&self) -> Result<Vec<Space>> {
        let rows: Vec<Row> = sqlx::query_as("select * from spaces order by lower(name)")
            .fetch_all(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(rows.into_iter().map(Space::from).collect())
    }

    pub async fn space(&self, id: &str) -> Result<Option<Space>> {
        let row: Option<Row> = sqlx::query_as("select * from spaces where id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(row.map(Space::from))
    }

    /// The workspace something is created in or checked against.
    pub(crate) async fn space_for(&self, id: &str) -> Result<Space> {
        let space = self.space(id).await?;
        space.ok_or_else(|| Error::invalid("space_id: there is no such workspace"))
    }

    pub async fn create_space(&self, spec: &SpaceSpec) -> Result<Space> {
        spec.validate()?;
        let row: Row = sqlx::query_as(
            "insert into spaces (id, name, retention_days, mcp_servers) values ($1, $2, $3, $4) returning *",
        )
        .bind(new_id(Kind::Space))
        .bind(spec.name.trim())
        .bind(spec.retention_days)
        .bind(&spec.mcp_servers)
        .fetch_one(&self.pool)
        .await
        .map_err(db_error("a workspace"))?;
        Ok(row.into())
    }

    /// Changes the workspace, if `based_on` is still its revision. Agents lose a server the workspace allows no longer,
    /// and so does its configuration.
    pub async fn update_space(&self, id: &str, based_on: i32, spec: &SpaceSpec) -> Result<Space> {
        spec.validate()?;
        let mut tx = self.begin().await?;
        let row: Option<Row> = sqlx::query_as(
            "update spaces set name = $2, retention_days = $3, mcp_servers = $4, revision = revision + 1,
                 updated_at = now()
             where id = $1 and revision = $5 returning *",
        )
        .bind(id)
        .bind(spec.name.trim())
        .bind(spec.retention_days)
        .bind(&spec.mcp_servers)
        .bind(based_on)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_error("a workspace"))?;
        let Some(row) = row else {
            self.space(id).await?.ok_or_else(no_space)?;
            return Err(Error::conflict("the workspace was changed meanwhile"));
        };
        // the changed row is locked: nobody stores a configuration for a server that has just been taken away
        let allowed: Vec<&str> = spec.mcp_servers.iter().map(|url| server_key(url)).collect();
        sqlx::query("delete from mcp_configurations where space_id = $1 and server <> all($2)")
            .bind(id)
            .bind(&allowed)
            .execute(&mut *tx)
            .await
            .map_err(Error::internal)?;
        commit(tx).await?;
        Ok(row.into())
    }

    /// Deletes an empty workspace.
    pub async fn delete_space(&self, id: &str) -> Result<()> {
        let mut tx = self.begin().await?;
        let found: Option<String> =
            sqlx::query_scalar("select id from spaces where id = $1 for update")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(Error::internal)?;
        if found.is_none() {
            return Err(no_space());
        }
        let is_in_use: bool = sqlx::query_scalar(
            "select exists (select 1 from crews where space_id = $1)
                 or exists (select 1 from professions where space_id = $1)
                 or exists (select 1 from environments where space_id = $1)
                 or exists (select 1 from skills where space_id = $1)
                 or exists (select 1 from memory_stores where space_id = $1)",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(Error::internal)?;
        if is_in_use {
            return Err(Error::conflict(
                "the workspace still holds agents, professions, environments, skills or memory stores; delete them \
                 first",
            ));
        }
        sqlx::query("delete from spaces where id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(Error::internal)?;
        commit(tx).await
    }

    /// Notes that the person signed in, under the name they have now.
    pub async fn see_person(&self, person: &Person) -> Result<()> {
        sqlx::query(
            "insert into people (id, name) values ($1, $2)
             on conflict (id) do update set name = excluded.name, last_seen_at = now()",
        )
        .bind(&person.id)
        .bind(&person.name)
        .execute(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(())
    }

    /// Everyone who signed in at least once, sorted by name.
    pub async fn people(&self) -> Result<Vec<Person>> {
        let rows: Vec<(String, String)> =
            sqlx::query_as("select id, name from people order by lower(name), id")
                .fetch_all(&self.pool)
                .await
                .map_err(Error::internal)?;
        Ok(rows
            .into_iter()
            .map(|(id, name)| Person { id, name })
            .collect())
    }

    /// The members of a workspace, sorted by name.
    pub async fn members(&self, space_id: &str) -> Result<Vec<Member>> {
        let query = format!("{MEMBERS} where m.space_id = $1 order by lower(p.name), p.id");
        let rows: Vec<MemberRow> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(space_id)
            .fetch_all(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(rows.into_iter().map(Member::from).collect())
    }

    /// Makes a person who signed in before a member, or changes what the member may do. `before` are the rights the
    /// change is based on, none for someone who was no member: when they are others by now, nothing is saved.
    pub async fn set_member(
        &self,
        space_id: &str,
        person_id: &str,
        before: Option<Rights>,
        rights: Rights,
        changed_by: &str,
    ) -> Result<()> {
        rights.validate()?;
        let query = match before {
            None => {
                "insert into space_members (space_id, person_id, run, read_all, continue_all, configure, updated_by)
                 values ($1, $2, $3, $4, $5, $6, $7) on conflict do nothing"
            }
            Some(_) => {
                "update space_members set run = $3, read_all = $4, continue_all = $5, configure = $6, updated_by = $7,
                     updated_at = now()
                 where space_id = $1 and person_id = $2 and (run, read_all, continue_all, configure) = ($8, $9, $10, $11)"
            }
        };
        let mut query = sqlx::query(query)
            .bind(space_id)
            .bind(person_id)
            .bind(rights.run)
            .bind(rights.read_all)
            .bind(rights.continue_all)
            .bind(rights.configure)
            .bind(changed_by);
        if let Some(before) = before {
            query = query
                .bind(before.run)
                .bind(before.read_all)
                .bind(before.continue_all)
                .bind(before.configure);
        }
        let saved =
            query
                .execute(&self.pool)
                .await
                .map_err(|error| match error.as_database_error() {
                    Some(cause) if cause.is_foreign_key_violation() => Error::not_found(
                        "the workspace or the person (people appear once they signed in)",
                    ),
                    _ => Error::internal(error),
                })?;
        if saved.rows_affected() == 0 {
            return Err(Error::conflict(
                "somebody else changed what this person may do; load it again",
            ));
        }
        Ok(())
    }

    /// Takes all rights in the workspace from the person; one who is no member counts as removed.
    pub async fn remove_member(&self, space_id: &str, person_id: &str) -> Result<()> {
        sqlx::query("delete from space_members where space_id = $1 and person_id = $2")
            .bind(space_id)
            .bind(person_id)
            .execute(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(())
    }

    /// What the person may do, by workspace.
    pub async fn rights_of(&self, person_id: &str) -> Result<HashMap<String, Rights>> {
        let query = format!("{MEMBERS} where m.person_id = $1");
        let rows: Vec<MemberRow> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(person_id)
            .fetch_all(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(rows
            .into_iter()
            .map(|row| (row.space_id.clone(), row.rights()))
            .collect())
    }
}
