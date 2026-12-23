//! Professions and their versions.

use sqlx::{FromRow, types::Json};
use switchboard_core::{
    Error, Result,
    crew::BudgetOverride,
    id::{Kind, new_id},
    profession::{Profession, ProfessionSpec},
    setup::{Deviations, Reference},
    space::Person,
};
use time::OffsetDateTime;

use crate::{
    Db, commit, db_error,
    setups::{
        change_definitions, check_setup, forget, hold_definitions, save_deviations, save_version,
        setup_of,
    },
};

#[derive(FromRow)]
struct Row {
    id: String,
    space_id: String,
    version: i32,
    spec: Json<ProfessionSpec>,
    created_at: OffsetDateTime,
    updated_at: OffsetDateTime,
    saved_by: Option<Json<Person>>,
}

impl From<Row> for Profession {
    fn from(row: Row) -> Self {
        Self {
            id: row.id,
            space_id: row.space_id,
            version: row.version,
            spec: row.spec.0,
            created_at: row.created_at.into(),
            updated_at: row.updated_at.into(),
            updated_by: row.saved_by.map(|person| person.0),
        }
    }
}

const SELECT: &str = "select p.id, p.space_id, v.version, v.spec, p.created_at, v.created_at as updated_at, v.saved_by
    from professions p join profession_versions v on v.profession_id = p.id";

fn no_profession() -> Error {
    Error::not_found("the profession")
}

impl Db {
    /// Every profession as it is now, sorted by name.
    pub async fn professions(&self) -> Result<Vec<Profession>> {
        let query = format!("{SELECT} where v.version = p.latest_version order by lower(p.name)");
        let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .fetch_all(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(rows.into_iter().map(Profession::from).collect())
    }

    pub async fn profession(&self, id: &str) -> Result<Option<Profession>> {
        let query = format!("{SELECT} where p.id = $1 and v.version = p.latest_version");
        let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(row.map(Profession::from))
    }

    /// Every version, newest first.
    pub async fn profession_versions(&self, id: &str) -> Result<Vec<Profession>> {
        let query = format!("{SELECT} where p.id = $1 order by v.version desc");
        let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(id)
            .fetch_all(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(rows.into_iter().map(Profession::from).collect())
    }

    pub async fn create_profession(
        &self,
        space_id: &str,
        spec: &ProfessionSpec,
        by: &Person,
    ) -> Result<Profession> {
        spec.validate()?;
        self.space_for(space_id).await?;
        let id = new_id(Kind::Profession);
        let mut tx = self.begin().await?;
        hold_definitions(&mut tx, space_id).await?;
        check_setup(&mut tx, space_id, &spec.setup).await?;
        sqlx::query(
            "insert into professions (id, space_id, name, latest_version) values ($1, $2, $3, 0)",
        )
        .bind(&id)
        .bind(space_id)
        .bind(spec.name.trim())
        .execute(&mut *tx)
        .await
        .map_err(db_error("a profession"))?;
        save_version(&mut tx, &id, 1, spec, Some(by)).await?;
        commit(tx).await?;
        self.profession(&id).await?.ok_or_else(no_profession)
    }

    /// Saves a new version, if `based_on` is still the newest one. An unchanged definition saves nothing. Every agent
    /// that inherits from the profession follows with its next step.
    pub async fn update_profession(
        &self,
        id: &str,
        based_on: i32,
        spec: &ProfessionSpec,
        by: &Person,
    ) -> Result<Profession> {
        spec.validate()?;
        let mut tx = self.begin().await?;
        let space_id = space_of(&mut tx, id).await?;
        change_definitions(&mut tx, &space_id).await?;
        let latest: Option<(i32, Json<ProfessionSpec>)> = sqlx::query_as(
            "select p.latest_version, v.spec from professions p
             join profession_versions v on v.profession_id = p.id and v.version = p.latest_version
             where p.id = $1",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Error::internal)?;
        let (version, current) = latest.ok_or_else(no_profession)?;
        if version != based_on {
            return Err(Error::conflict(format!(
                "the profession was changed meanwhile: its newest version is {version}, not {based_on}"
            )));
        }
        if current.0 != *spec {
            check_setup(&mut tx, &space_id, &spec.setup).await?;
            save_version(&mut tx, id, version + 1, spec, Some(by)).await?;
        }
        commit(tx).await?;
        self.profession(id).await?.ok_or_else(no_profession)
    }

    /// Deletes a profession. Its agents keep what they have from it as their own, and their crews the budget.
    pub async fn delete_profession(&self, id: &str) -> Result<()> {
        let mut tx = self.begin().await?;
        let space_id = space_of(&mut tx, id).await?;
        change_definitions(&mut tx, &space_id).await?;
        // before the agents become independent: what they inherit must not name what is about to go
        forget(&mut tx, &space_id, Reference::Profession(id)).await?;
        let budget: Option<Json<ProfessionSpec>> = sqlx::query_scalar(
            "select v.spec from professions p
             join profession_versions v on v.profession_id = p.id and v.version = p.latest_version
             where p.id = $1",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Error::internal)?;
        // `forget` locked them
        let agents: Vec<(String, String, bool)> = sqlx::query_as(
            "select id, crew_id, caller_id is null from agents where profession_id = $1",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await
        .map_err(Error::internal)?;
        for (agent_id, crew_id, is_lead) in agents {
            let setup = setup_of(&mut tx, &agent_id).await?;
            save_deviations(&mut tx, &agent_id, &Deviations::complete(setup)).await?;
            sqlx::query("update agents set source = 'own', profession_id = null where id = $1")
                .bind(&agent_id)
                .execute(&mut *tx)
                .await
                .map_err(Error::internal)?;
            let budget = budget.as_ref().and_then(|spec| spec.0.budget.clone());
            if let Some(budget) = budget.filter(|_| is_lead) {
                sqlx::query(
                    "update crews set budget_override = $2 where id = $1 and budget_override is null",
                )
                .bind(&crew_id)
                .bind(Json(BudgetOverride::Limited { budget }))
                .execute(&mut *tx)
                .await
                .map_err(Error::internal)?;
            }
        }
        sqlx::query("delete from professions where id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(Error::internal)?;
        commit(tx).await
    }
}

async fn space_of(connection: &mut sqlx::PgConnection, id: &str) -> Result<String> {
    let space_id: Option<String> =
        sqlx::query_scalar("select space_id from professions where id = $1")
            .bind(id)
            .fetch_optional(connection)
            .await
            .map_err(Error::internal)?;
    space_id.ok_or_else(no_profession)
}
