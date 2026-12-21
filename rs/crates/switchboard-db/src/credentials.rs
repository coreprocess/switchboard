//! Credentials: their public part, their encrypted secrets, and started sign-ins.

use serde::{Deserialize, Serialize};
use sqlx::{FromRow, types::Json};
use switchboard_core::{
    Error, Result, Timestamp,
    id::{Kind, new_id},
    vault::{Credential, CredentialAuth, CredentialStatus, is_same_server},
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
    vault_id: String,
    display_name: String,
    auth: Json<CredentialAuth>,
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
            vault_id: self.vault_id,
            display_name: self.display_name,
            auth: self.auth.0,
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

const NO_SECRET: &str = "no secret has been entered yet";

impl Db {
    pub async fn credentials(&self, vault_id: &str) -> Result<Vec<Credential>> {
        let rows: Vec<Row> = sqlx::query_as(
            "select * from credentials where vault_id = $1 order by lower(display_name)",
        )
        .bind(vault_id)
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
        vault_id: &str,
        display_name: &str,
        auth: &CredentialAuth,
        secret: Option<&Secret>,
    ) -> Result<Credential> {
        auth.validate()?;
        self.check_server(vault_id, auth).await?;
        let id = new_id(Kind::Credential);
        let sealed = secret
            .map(|secret| self.cipher.seal(&id, secret))
            .transpose()?;
        let is_usable = sealed.is_some() || !auth.needs_secret();
        let row: Row = sqlx::query_as(
            "insert into credentials (id, vault_id, display_name, auth, secret, status, status_reason)
             values ($1, $2, $3, $4, $5, $6, $7) returning *",
        )
        .bind(&id)
        .bind(vault_id)
        .bind(display_name.trim())
        .bind(Json(auth))
        .bind(&sealed)
        .bind(if is_usable { "active" } else { "needs_attention" })
        .bind((!is_usable).then_some(NO_SECRET))
        .fetch_one(&self.pool)
        .await
        .map_err(|error| match db_error("a credential")(error) {
            Error::Conflict(_) => {
                Error::conflict("the vault has a credential for this server or variable already")
            }
            other => other,
        })?;
        Ok(row.into_credential())
    }

    /// Changes name and hosts; the kind of a credential and its server stay.
    pub async fn update_credential(
        &self,
        id: &str,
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
        self.check_server(&current.vault_id, auth).await?;
        let row: Row = sqlx::query_as(
            "update credentials set display_name = $2, auth = $3, updated_at = now() where id = $1 returning *",
        )
        .bind(id)
        .bind(display_name.trim())
        .bind(Json(auth))
        .fetch_one(&self.pool)
        .await
        .map_err(db_error("a credential"))?;
        Ok(row.into_credential())
    }

    /// The vault must take credentials, and its workspace must allow the server the credential is for.
    async fn check_server(&self, vault_id: &str, auth: &CredentialAuth) -> Result<()> {
        let vault = self.vault(vault_id).await?;
        let vault = vault
            .filter(|vault| vault.archived_at.is_none())
            .ok_or_else(|| Error::not_found("the vault"))?;
        let Some(server) = auth.mcp_server_url() else {
            return Ok(());
        };
        let space = self.space_for(&vault.space_id).await?;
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

    /// The credential of these vaults for an MCP server; the first vault that has one wins.
    pub async fn credential_for_server(
        &self,
        vault_ids: &[String],
        url: &str,
    ) -> Result<Option<Credential>> {
        for vault_id in vault_ids {
            let found = self
                .credentials(vault_id)
                .await?
                .into_iter()
                .find(|credential| {
                    credential
                        .auth
                        .mcp_server_url()
                        .is_some_and(|server| is_same_server(server, url))
                });
            if found.is_some() {
                return Ok(found);
            }
        }
        Ok(None)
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
        let mut locked = self.lock_credential(id).await?;
        locked.secret = Some(secret.clone());
        locked.store().await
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

    /// Remembers a started sign-in until the browser comes back with its `state`.
    pub async fn start_flow<T: Serialize + Sync>(
        &self,
        state: &str,
        credential_id: &str,
        data: &T,
        expires_at: Timestamp,
    ) -> Result<()> {
        sqlx::query("delete from oauth_flows where expires_at < now()")
            .execute(&self.pool)
            .await
            .map_err(Error::internal)?;
        sqlx::query("insert into oauth_flows (state, credential_id, data, expires_at) values ($1, $2, $3, $4)")
            .bind(state)
            .bind(credential_id)
            .bind(self.cipher.seal(state, data)?)
            .bind(OffsetDateTime::from(expires_at))
            .execute(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(())
    }

    /// Takes a started sign-in; it works once.
    pub async fn take_flow<T: for<'de> Deserialize<'de>>(
        &self,
        state: &str,
    ) -> Result<Option<(String, T)>> {
        let row: Option<(String, Vec<u8>)> = sqlx::query_as(
            "delete from oauth_flows where state = $1 and expires_at > now() returning credential_id, data",
        )
        .bind(state)
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::internal)?;
        row.map(|(credential_id, data)| Ok((credential_id, self.cipher.open(state, &data)?)))
            .transpose()
    }
}

impl LockedCredential {
    /// Stores `secret` as it is now; the credential counts as usable again.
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
            "update credentials set secret = $2, status = 'active', status_reason = null, expires_at = $3,
             updated_at = now() where id = $1",
        )
        .bind(&self.credential.id)
        .bind(sealed)
        .bind(expires_at)
        .execute(&mut *self.tx)
        .await
        .map_err(Error::internal)?;
        self.tx.commit().await.map_err(Error::internal)
    }

    /// Marks the credential as one a person has to renew.
    pub async fn fail(mut self, reason: &str) -> Result<()> {
        sqlx::query(
            "update credentials set status = 'needs_attention', status_reason = $2, updated_at = now() where id = $1",
        )
        .bind(&self.credential.id)
        .bind(reason)
        .execute(&mut *self.tx)
        .await
        .map_err(Error::internal)?;
        self.tx.commit().await.map_err(Error::internal)
    }
}
