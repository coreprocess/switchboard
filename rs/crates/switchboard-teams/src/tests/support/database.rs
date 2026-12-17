//! A database of its own for every test, dropped at its end. Needs the development server (`dev/compose.yaml`) or
//! another PostgreSQL in `TEST_DATABASE_URL` whose user may create databases.

use std::path::Path;

use sqlx::{AssertSqlSafe, Connection, PgConnection, PgPool, migrate::Migrator};
use switchboard_core::id::random_token;

const DEFAULT_URL: &str = "postgres://switchboard:switchboard@localhost:55440/switchboard";
const MIGRATIONS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../db/migrations");
pub const OWN_MIGRATION: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../db/migrations/0002_teams.sql"
);

pub struct TestDatabase {
    pub pool: PgPool,
    name: String,
}

fn server_url() -> String {
    std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| DEFAULT_URL.to_owned())
}

impl TestDatabase {
    /// With all migrations applied.
    pub async fn new() -> Self {
        let database = Self::empty().await;
        Migrator::new(Path::new(MIGRATIONS))
            .await
            .expect("the migrations can be read")
            .run(&database.pool)
            .await
            .expect("the migrations run");
        database
    }

    pub async fn empty() -> Self {
        let name = format!("test_teams_{}", random_token(16).to_lowercase());
        let server = server_url();
        let mut connection = PgConnection::connect(&server)
            .await
            .expect("the test database server runs");
        sqlx::query(AssertSqlSafe(format!("create database {name}")))
            .execute(&mut connection)
            .await
            .expect("the user may create databases");
        let base = server.rsplit_once('/').expect("a database URL").0;
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(6)
            .connect(&format!("{base}/{name}"))
            .await
            .expect("the new database takes connections");
        Self { pool, name }
    }
}

impl Drop for TestDatabase {
    fn drop(&mut self) {
        let name = std::mem::take(&mut self.name);
        // a thread of its own: the test's runtime is ending
        let dropped = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            runtime.block_on(async {
                let mut connection = PgConnection::connect(&server_url())
                    .await
                    .map_err(std::io::Error::other)?;
                sqlx::query(AssertSqlSafe(format!("drop database {name} with (force)")))
                    .execute(&mut connection)
                    .await
                    .map_err(std::io::Error::other)
            })
        })
        .join();
        if !matches!(dropped, Ok(Ok(_))) {
            eprintln!("a test database was not dropped");
        }
    }
}
