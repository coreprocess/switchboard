//! Skills and their versions.

use sqlx::FromRow;
use switchboard_core::{
    Error, Result,
    id::{Kind, new_id},
    skill::{Skill, SkillFile, read_skill},
};
use time::OffsetDateTime;

use crate::{Db, agents::AGENTS_IN_USE, db_error};

#[derive(FromRow)]
struct Row {
    id: String,
    space_id: String,
    name: String,
    description: String,
    latest_version: i32,
    created_at: OffsetDateTime,
    updated_at: OffsetDateTime,
}

impl From<Row> for Skill {
    fn from(row: Row) -> Self {
        Self {
            id: row.id,
            space_id: row.space_id,
            name: row.name,
            description: row.description,
            latest_version: row.latest_version,
            created_at: row.created_at.into(),
            updated_at: row.updated_at.into(),
        }
    }
}

const SELECT: &str =
    "select s.id, s.space_id, v.name, v.description, s.latest_version, s.created_at, v.created_at as updated_at
    from skills s join skill_versions v on v.skill_id = s.id and v.version = s.latest_version";

impl Db {
    pub async fn skills(&self) -> Result<Vec<Skill>> {
        let query = format!("{SELECT} order by lower(s.name)");
        let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .fetch_all(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(rows.into_iter().map(Skill::from).collect())
    }

    pub async fn skill(&self, id: &str) -> Result<Option<Skill>> {
        let query = format!("{SELECT} where s.id = $1");
        let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(row.map(Skill::from))
    }

    /// Name and description of one version.
    pub async fn skill_header(&self, id: &str, version: i32) -> Result<Option<(String, String)>> {
        sqlx::query_as(
            "select name, description from skill_versions where skill_id = $1 and version = $2",
        )
        .bind(id)
        .bind(version)
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::internal)
    }

    pub async fn skill_files(&self, id: &str, version: i32) -> Result<Vec<SkillFile>> {
        let rows: Vec<(String, Vec<u8>)> = sqlx::query_as(
            "select path, content from skill_files where skill_id = $1 and version = $2 order by path collate \"C\"",
        )
        .bind(id)
        .bind(version)
        .fetch_all(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(rows
            .into_iter()
            .map(|(path, content)| SkillFile { path, content })
            .collect())
    }

    /// Creates a skill in a workspace.
    pub async fn create_skill(&self, space_id: &str, files: &[SkillFile]) -> Result<Skill> {
        let id = new_id(Kind::Skill);
        let header = read_skill(files)?;
        self.space_for(space_id).await?;
        let mut tx = self.pool.begin().await.map_err(Error::internal)?;
        sqlx::query(
            "insert into skills (id, space_id, name, latest_version) values ($1, $2, $3, 0)",
        )
        .bind(&id)
        .bind(space_id)
        .bind(&header.name)
        .execute(&mut *tx)
        .await
        .map_err(db_error("a skill"))?;
        add_version(&mut tx, &id, files).await?;
        tx.commit().await.map_err(Error::internal)?;
        self.skill(&id)
            .await?
            .ok_or_else(|| Error::not_found("the skill"))
    }

    /// Saves the files as the skill's newest version; unchanged files make no new version.
    pub async fn update_skill(&self, id: &str, files: &[SkillFile]) -> Result<Skill> {
        let skill = self
            .skill(id)
            .await?
            .ok_or_else(|| Error::not_found("the skill"))?;
        let current = self.skill_files(id, skill.latest_version).await?;
        if current.len() == files.len() && files.iter().all(|file| current.contains(file)) {
            return Ok(skill);
        }
        let mut tx = self.pool.begin().await.map_err(Error::internal)?;
        add_version(&mut tx, id, files).await?;
        tx.commit().await.map_err(Error::internal)?;
        self.skill(id)
            .await?
            .ok_or_else(|| Error::not_found("the skill"))
    }

    pub async fn delete_skill(&self, id: &str) -> Result<()> {
        let user: Option<(String,)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "{AGENTS_IN_USE} select name from in_use
             where spec -> 'skills' @> jsonb_build_array(jsonb_build_object('skill_id', $1)) limit 1"
        )))
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::internal)?;
        if let Some((name,)) = user {
            return Err(Error::conflict(format!(
                "the agent '{name}' still uses the skill"
            )));
        }
        sqlx::query("delete from skills where id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(())
    }
}

async fn add_version(
    tx: &mut sqlx::PgTransaction<'_>,
    id: &str,
    files: &[SkillFile],
) -> Result<()> {
    let header = read_skill(files)?;
    let updated: Option<(i32,)> = sqlx::query_as(
        "update skills set latest_version = latest_version + 1, name = $2 where id = $1 returning latest_version",
    )
    .bind(id)
    .bind(&header.name)
    .fetch_optional(&mut **tx)
    .await
    .map_err(db_error("a skill"))?;
    let (version,) = updated.ok_or_else(|| Error::not_found("the skill"))?;
    sqlx::query(
        "insert into skill_versions (skill_id, version, name, description) values ($1, $2, $3, $4)",
    )
    .bind(id)
    .bind(version)
    .bind(&header.name)
    .bind(&header.description)
    .execute(&mut **tx)
    .await
    .map_err(Error::internal)?;
    for file in files {
        sqlx::query(
            "insert into skill_files (skill_id, version, path, content) values ($1, $2, $3, $4)",
        )
        .bind(id)
        .bind(version)
        .bind(&file.path)
        .bind(&file.content)
        .execute(&mut **tx)
        .await
        .map_err(db_error("a file"))?;
    }
    Ok(())
}
