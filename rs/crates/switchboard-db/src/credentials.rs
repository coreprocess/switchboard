//! Credentials: their public part, their encrypted secrets, and started sign-ins.

use serde::{Deserialize, Serialize};
use sqlx::{FromRow, types::Json};
use switchboard_core::{
    Error, Result, Timestamp,
    credential::{Credential, CredentialAuth, CredentialStatus, is_same_server},
    id::{Kind, new_id},
    text::clip,
};
use time::OffsetDateTime;

use crate::{Db, db_error};

/// The secret part of a credential. It has no `Debug` output on purpose.
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Secret {
    Token { token: String },
    Oauth(OauthSecret),
}

#[derive(Clone, Serialize, Deserialize)]
pub struct OauthSecret {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at: Option<Timestamp>,
    pub token_endpoint: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub resource: Option<String>,
}

#[derive(FromRow)]
struct Row {
    id: String,
    environment_id: String,
    display_name: String,
    auth: Json<CredentialAuth>,
    revision: i32,
    secret: Option<Vec<u8>>,
    status: String,
    status_reason: Option<String>,
    expires_at: Option<OffsetDateTime>,
    created_at: OffsetDateTime,
    updated_at: OffsetDateTime,
}

impl Row {
    fn into_credential(self) -> Credential {
        let has_secret = self.secret.is_some() || !self.auth.needs_secret();
        let usable = self.status == "active" && has_secret;
        Credential {
            id: self.id,
            environment_id: self.environment_id,
            display_name: self.display_name,
            auth: self.auth.0,
            revision: self.revision,
            status: if usable {
                CredentialStatus::Active
            } else {
                CredentialStatus::NeedsAttention
            },
            status_reason: self.status_reason,
            expires_at: self.expires_at.map(Into::into),
            created_at: self.created_at.into(),
            updated_at: self.updated_at.into(),
        }
    }
}

/// A credential locked for a change of its secret; other users of it wait until this is dropped or stored.
pub struct LockedCredential {
    tx: sqlx::PgTransaction<'static>,
    db: Db,
    pub credential: Credential,
    pub secret: Option<Secret>,
}

/// How long the reason of a credential's status may be, in characters: enough for a sentence and a trace ID. An
/// authorization server writes most of it, at any length.
const MAX_STATUS_REASON_CHARS: usize = 500;
const NO_SECRET: &str = "no secret has been entered yet";
const NEW_HOST: &str = "a host was added, which the secret was not entered for: enter it again";

impl Db {
    pub async fn credentials(&self, environment_id: &str) -> Result<Vec<Credential>> {
        let rows: Vec<Row> = sqlx::query_as(
            "select * from credentials where environment_id = $1 order by lower(display_name)",
        )
        .bind(environment_id)
        .fetch_all(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(rows.into_iter().map(Row::into_credential).collect())
    }

    pub async fn credential(&self, id: &str) -> Result<Option<Credential>> {
        let row: Option<Row> = sqlx::query_as("select * from credentials where id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(row.map(Row::into_credential))
    }

    pub async fn create_credential(
        &self,
        environment_id: &str,
        display_name: &str,
        auth: &CredentialAuth,
        secret: Option<&Secret>,
    ) -> Result<Credential> {
        auth.validate()?;
        self.check_server(environment_id, auth).await?;
        let id = new_id(Kind::Credential);
        let sealed = secret
            .map(|secret| self.cipher.seal(&id, secret))
            .transpose()?;
        let is_usable = sealed.is_some() || !auth.needs_secret();
        let row: Row = sqlx::query_as(
            "insert into credentials (id, environment_id, display_name, auth, secret, status, status_reason)
             values ($1, $2, $3, $4, $5, $6, $7) returning *",
        )
        .bind(&id)
        .bind(environment_id)
        .bind(display_name.trim())
        .bind(Json(auth))
        .bind(&sealed)
        .bind(if is_usable { "active" } else { "needs_attention" })
        .bind((!is_usable).then_some(NO_SECRET))
        .fetch_one(&self.pool)
        .await
        .map_err(|error| match db_error("a credential")(error) {
            Error::Conflict(_) => {
                Error::conflict(
                    "the environment has a credential for this server or variable already",
                )
            }
            other => other,
        })?;
        Ok(row.into_credential())
    }

    /// Changes name and hosts if the credential still is at the revision the change is based on; its kind and its
    /// server stay. A new host does not get the secret that is stored: it was not entered for it.
    pub async fn update_credential(
        &self,
        id: &str,
        based_on: i32,
        display_name: &str,
        auth: &CredentialAuth,
    ) -> Result<Credential> {
        auth.validate()?;
        let current = self
            .credential(id)
            .await?
            .ok_or_else(|| Error::not_found("the credential"))?;
        let same_kind = std::mem::discriminant(&current.auth) == std::mem::discriminant(auth);
        let same_server = current.auth.mcp_server_url() == auth.mcp_server_url();
        if !same_kind || (auth.needs_secret() && !same_server) {
            // a secret must not reach another server than the one it was entered for
            return Err(Error::invalid(
                "a credential keeps its kind and its server; create a new one",
            ));
        }
        self.check_server(&current.environment_id, auth).await?;
        let mut locked = self.lock_revision(id, based_on).await?;
        let loses_secret = locked.secret.is_some() && auth.adds_hosts_to(&locked.credential.auth);
        let row: Row = sqlx::query_as(
            "update credentials set display_name = $2, auth = $3, revision = revision + 1, updated_at = now(),
                    secret = case when $4 then null else secret end,
                    status = case when $4 then 'needs_attention' else status end,
                    status_reason = case when $4 then $5 else status_reason end
             where id = $1 returning *",
        )
        .bind(id)
        .bind(display_name.trim())
        .bind(Json(auth))
        .bind(loses_secret)
        .bind(NEW_HOST)
        .fetch_one(&mut *locked.tx)
        .await
        .map_err(db_error("a credential"))?;
        locked.tx.commit().await.map_err(Error::internal)?;
        Ok(row.into_credential())
    }

    /// The workspace of the environment must allow the server the credential is for.
    async fn check_server(&self, environment_id: &str, auth: &CredentialAuth) -> Result<()> {
        let environment = self.environment(environment_id).await?;
        let environment = environment.ok_or_else(|| Error::not_found("the environment"))?;
        let Some(server) = auth.mcp_server_url() else {
            return Ok(());
        };
        let space = self.space_for(&environment.space_id).await?;
        space.spec.check_server(server)
    }

    pub async fn delete_credential(&self, id: &str) -> Result<()> {
        sqlx::query("delete from credentials where id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(())
    }

    /// The environment's credential for an MCP server.
    pub async fn credential_for_server(
        &self,
        environment_id: &str,
        url: &str,
    ) -> Result<Option<Credential>> {
        let credentials = self.credentials(environment_id).await?;
        Ok(credentials.into_iter().find(|credential| {
            credential
                .auth
                .mcp_server_url()
                .is_some_and(|server| is_same_server(server, url))
        }))
    }

    pub async fn secret(&self, id: &str) -> Result<Option<Secret>> {
        let row: Option<(Option<Vec<u8>>,)> =
            sqlx::query_as("select secret from credentials where id = $1")
                .bind(id)
                .fetch_optional(&self.pool)
                .await
                .map_err(Error::internal)?;
        row.and_then(|(sealed,)| sealed)
            .map(|sealed| self.cipher.open(id, &sealed))
            .transpose()
    }

    pub async fn store_secret(&self, id: &str, secret: &Secret) -> Result<()> {
        self.lock_credential(id).await?.replace(secret).await
    }

    /// Stores what a person entered for the credential as they saw it: for these hosts and no others.
    pub async fn enter_secret(&self, id: &str, based_on: i32, secret: &Secret) -> Result<()> {
        let locked = self.lock_revision(id, based_on).await?;
        locked.replace(secret).await
    }

    async fn lock_revision(&self, id: &str, revision: i32) -> Result<LockedCredential> {
        let locked = self.lock_credential(id).await?;
        if locked.credential.revision == revision {
            return Ok(locked);
        }
        Err(Error::conflict(
            "the credential was changed meanwhile; load it again",
        ))
    }

    /// Reads the credential and keeps others from changing its secret meanwhile: refresh tokens are valid once, so
    /// two pods must not use the same one.
    pub async fn lock_credential(&self, id: &str) -> Result<LockedCredential> {
        let mut tx = self.pool.begin().await.map_err(Error::internal)?;
        let row: Option<Row> = sqlx::query_as("select * from credentials where id = $1 for update")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(Error::internal)?;
        let row = row.ok_or_else(|| Error::not_found("the credential"))?;
        let secret = row
            .secret
            .as_ref()
            .map(|sealed| self.cipher.open(id, sealed))
            .transpose()?;
        Ok(LockedCredential {
            tx,
            db: self.clone(),
            credential: row.into_credential(),
            secret,
        })
    }

    /// Remembers a sign-in a person started until their browser comes back with its `state`.
    pub async fn start_flow<T: Serialize + Sync>(
        &self,
        state: &str,
        credential_id: &str,
        person_id: &str,
        data: &T,
        expires_at: Timestamp,
    ) -> Result<()> {
        sqlx::query("delete from oauth_flows where expires_at < now()")
            .execute(&self.pool)
            .await
            .map_err(Error::internal)?;
        sqlx::query(
            "insert into oauth_flows (state, credential_id, person_id, data, expires_at)
             values ($1, $2, $3, $4, $5)",
        )
        .bind(state)
        .bind(credential_id)
        .bind(person_id)
        .bind(self.cipher.seal(state, data)?)
        .bind(OffsetDateTime::from(expires_at))
        .execute(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(())
    }

    /// The credential of a sign-in this person started; for everybody else there is none.
    pub async fn flow_credential(&self, state: &str, person_id: &str) -> Result<Option<String>> {
        sqlx::query_scalar(
            "select credential_id from oauth_flows where state = $1 and person_id = $2 and expires_at > now()",
        )
        .bind(state)
        .bind(person_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::internal)
    }

    /// Takes a sign-in this person started; it works once.
    pub async fn take_flow<T: for<'de> Deserialize<'de>>(
        &self,
        state: &str,
        person_id: &str,
    ) -> Result<Option<(String, T)>> {
        let row: Option<(String, Vec<u8>)> = sqlx::query_as(
            "delete from oauth_flows where state = $1 and person_id = $2 and expires_at > now()
             returning credential_id, data",
        )
        .bind(state)
        .bind(person_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::internal)?;
        row.map(|(credential_id, data)| Ok((credential_id, self.cipher.open(state, &data)?)))
            .transpose()
    }
}

impl LockedCredential {
    /// Puts another secret in its place. Those who use the credential take that as a change and connect anew.
    async fn replace(mut self, secret: &Secret) -> Result<()> {
        self.secret = Some(secret.clone());
        sqlx::query("update credentials set updated_at = now() where id = $1")
            .bind(&self.credential.id)
            .execute(&mut *self.tx)
            .await
            .map_err(Error::internal)?;
        self.store().await
    }

    /// Stores `secret` as it is now; the credential counts as usable again. For those who use it this is no change:
    /// tokens are refreshed all the time.
    pub async fn store(mut self) -> Result<()> {
        let Some(secret) = &self.secret else {
            return Err(Error::internal("there is no secret to store"));
        };
        let expires_at = match secret {
            Secret::Oauth(oauth) => oauth.expires_at.map(OffsetDateTime::from),
            Secret::Token { .. } => None,
        };
        let sealed = self.db.cipher.seal(&self.credential.id, secret)?;
        sqlx::query(
            "update credentials set secret = $2, status = 'active', status_reason = null, expires_at = $3
             where id = $1",
        )
        .bind(&self.credential.id)
        .bind(sealed)
        .bind(expires_at)
        .execute(&mut *self.tx)
        .await
        .map_err(Error::internal)?;
        self.tx.commit().await.map_err(Error::internal)
    }

    /// Marks the credential as one a person has to renew. Of the reason, which may be somebody else's text, a
    /// bounded length is kept.
    pub async fn fail(mut self, reason: &str) -> Result<()> {
        sqlx::query(
            "update credentials set status = 'needs_attention', status_reason = $2, updated_at = now() where id = $1",
        )
        .bind(&self.credential.id)
        .bind(clip(reason, MAX_STATUS_REASON_CHARS))
        .execute(&mut *self.tx)
        .await
        .map_err(Error::internal)?;
        self.tx.commit().await.map_err(Error::internal)
    }
}
