//! PostgreSQL access of Switchboard. Queries are checked at run time; the schema is in `db/migrations`.

pub mod agents;
pub mod cipher;
pub mod credentials;
pub mod deployments;
pub mod environments;
pub mod events;
pub mod files;
pub mod mcp_sign_ins;
pub mod memories;
pub mod run;
pub mod sandboxes;
pub mod sessions;
pub mod skills;
pub mod spaces;
#[cfg(feature = "testing")]
pub mod testing;
pub mod vaults;
pub mod wake;

use std::time::Duration;

use sqlx::{PgPool, migrate::Migrator, postgres::PgPoolOptions};
use switchboard_core::{Error, Result};

pub use cipher::Cipher;

static MIGRATIONS: Migrator = sqlx::migrate!("../../../db/migrations");

/// The database, shared by all parts of one pod.
#[derive(Clone)]
pub struct Db {
    pool: PgPool,
    cipher: Cipher,
}

impl Db {
    pub async fn connect(url: &str, cipher: Cipher) -> Result<Self> {
        let pool = PgPoolOptions::new()
            .max_connections(20)
            .acquire_timeout(Duration::from_secs(10))
            .connect(url)
            .await
            .map_err(Error::internal)?;
        Ok(Self { pool, cipher })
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
