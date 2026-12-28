//! PostgreSQL access of Switchboard. Queries are checked at run time; the schema is in `db/migrations`.
//!
//! Locks are taken in one order everywhere: the row of the workspace for its definitions (`setups`), rows of agents by
//! their ID, then the row of their crew.

pub mod agents;
pub mod calls;
pub mod cards;
pub mod channels;
pub mod cipher;
pub mod credentials;
pub mod crews;
pub mod environments;
pub mod events;
pub mod files;
mod gone;
pub mod loops;
pub mod mcp_configurations;
pub mod mcp_sign_ins;
pub mod memories;
pub mod messages;
pub mod model_notes;
pub mod professions;
pub mod run;
pub mod sandboxes;
pub mod setups;
pub mod skills;
pub mod spaces;
#[cfg(feature = "testing")]
pub mod testing;
pub mod wake;

use std::{sync::Arc, time::Duration};

use sqlx::{PgPool, migrate::Migrator, postgres::PgPoolOptions};
use switchboard_core::{Error, Result};

pub use cipher::Cipher;

static MIGRATIONS: Migrator = sqlx::migrate!("../../../db/migrations");

/// The database, shared by all parts of one pod.
#[derive(Clone)]
pub struct Db {
    pool: PgPool,
    cipher: Cipher,
    /// Where the days, weeks and months of budgets begin.
    timezone: Arc<str>,
}

impl Db {
    pub async fn connect(url: &str, cipher: Cipher) -> Result<Self> {
        let pool = PgPoolOptions::new()
            .max_connections(20)
            .acquire_timeout(Duration::from_secs(10))
            .connect(url)
            .await
            .map_err(Error::internal)?;
        Ok(Self {
            pool,
            cipher,
            timezone: "UTC".into(),
        })
    }

    /// The installation's time zone, such as `Europe/Berlin`; it has to be one PostgreSQL knows.
    #[must_use]
    pub fn with_timezone(self, name: &str) -> Self {
        Self {
            timezone: name.into(),
            ..self
        }
    }

    /// Brings the schema up to date; several pods may call it at once.
    pub async fn migrate(&self) -> Result<()> {
        MIGRATIONS.run(&self.pool).await.map_err(Error::internal)
    }

    /// Fails when the database does not answer.
    pub async fn ping(&self) -> Result<()> {
        sqlx::query("select 1")
            .execute(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(())
    }

    pub const fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub const fn cipher(&self) -> &Cipher {
        &self.cipher
    }

    async fn begin(&self) -> Result<sqlx::PgTransaction<'static>> {
        self.pool.begin().await.map_err(Error::internal)
    }
}

async fn commit(tx: sqlx::PgTransaction<'_>) -> Result<()> {
    tx.commit().await.map_err(Error::internal)
}

/// Turns a database error into the domain's terms: a violated unique index is a conflict the caller can solve, a
/// violated reference an invalid request.
pub(crate) fn db_error(what: &str) -> impl Fn(sqlx::Error) -> Error + '_ {
    move |error| match error.as_database_error() {
        Some(cause) if cause.is_unique_violation() => {
            Error::conflict(format!("{what} with this name exists already"))
        }
        Some(cause) if cause.is_foreign_key_violation() => Error::invalid(format!(
            "{what} refers to something that does not exist or is still in use"
        )),
        _ => Error::internal(error),
    }
}

/// Bound as text and cast to `json`: sqlx sends other values as `jsonb`, which loses the order of keys.
pub(crate) fn json_text<T: serde::Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(Error::internal)
}
