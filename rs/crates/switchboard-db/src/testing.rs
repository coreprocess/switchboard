//! A fresh database for every test, dropped at its end. Needs the development server (`dev/compose.yaml`) or
//! another PostgreSQL in `TEST_DATABASE_URL` whose user may create databases.

use sqlx::{Connection, PgConnection};
use switchboard_core::id::random_token;

use crate::{Cipher, Db};

const DEFAULT_URL: &str = "postgres://switchboard:switchboard@localhost:55440/switchboard";
/// A key of zeros: good enough for tests, never for anything else.
const TEST_KEY: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

pub struct TestDb {
    pub db: Db,
    pub url: String,
    name: String,
}

fn server_url() -> String {
    std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| DEFAULT_URL.to_owned())
}

impl TestDb {
    pub async fn new() -> Self {
        let name = format!("test_{}", random_token(16).to_lowercase());
        let server = server_url();
        let mut connection = PgConnection::connect(&server)
            .await
            .expect("the test database server runs");
        sqlx::query(sqlx::AssertSqlSafe(format!("create database {name}")))
            .execute(&mut connection)
            .await
            .expect("the user may create databases");
        let base = server.rsplit_once('/').expect("a database URL").0;
        let url = format!("{base}/{name}");
        let db = Db::connect(&url, Self::cipher())
            .await
            .expect("the new database takes connections");
        db.migrate().await.expect("the migrations run");
        Self { db, url, name }
    }

    /// The workspace every database starts with.
    pub async fn space(&self) -> String {
        let spaces = self.db.spaces().await.expect("the workspaces");
        spaces.first().expect("the first workspace").id.clone()
    }

    /// Lets the first workspace's environments and credentials name these MCP servers, too.
    pub async fn allow_servers(&self, servers: &[&str]) {
        let spaces = self.db.spaces().await.expect("the workspaces");
        let space = spaces.first().expect("the first workspace");
        let mut spec = space.spec.clone();
        spec.mcp_servers
            .extend(servers.iter().map(|&server| server.to_owned()));
        self.db
            .update_space(&space.id, space.revision, &spec)
            .await
            .expect("the workspace is saved");
    }

    pub fn cipher() -> Cipher {
        Cipher::from_base64(TEST_KEY).expect("a valid key")
    }
}

impl Drop for TestDb {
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
                sqlx::query(sqlx::AssertSqlSafe(format!(
                    "drop database {name} with (force)"
                )))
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
