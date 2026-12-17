//! Sign-ins of MCP clients and the tokens they were given. Tokens are stored as hashes; whoever reads the database
//! cannot use them.

use std::time::Duration;

use sha2::{Digest, Sha256};
use switchboard_core::{Error, Result, Timestamp, id::random_token};
use time::OffsetDateTime;

use crate::Db;

const CODE_LIFETIME: Duration = Duration::from_secs(2 * 60);
pub const ACCESS_LIFETIME: Duration = Duration::from_secs(60 * 60);
/// After this a person signs in again, however often the tokens were renewed.
const SIGN_IN_LIFETIME: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// A refresh token works again for this long: several processes of one client may renew at the same time, and an
/// answer can get lost.
const REUSE: Duration = Duration::from_secs(60);
/// 256 bits.
const TOKEN_CHARS: usize = 43;
const ID_CHARS: usize = 24;

/// The person a client speaks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    /// The Entra object ID.
    pub id: String,
    pub name: String,
}

/// What the client of a code has to present to redeem it.
#[derive(Debug, Clone, Copy)]
pub struct CodeBinding<'a> {
    pub client_id: &'a str,
    pub redirect_uri: &'a str,
    /// The PKCE challenge (S256).
    pub challenge: &'a str,
}

/// It has no `Debug`, so that it cannot end up in a log.
pub struct Tokens {
    pub access: String,
    pub refresh: String,
}

/// A sign-in whose tokens are about to be renewed.
pub struct Renewal {
    pub sign_in_id: String,
    pub entra_refresh_token: String,
}

/// SHA-256 in hexadecimal digits.
fn hash(secret: &str) -> String {
    Sha256::digest(secret.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn after(lifetime: Duration) -> OffsetDateTime {
    (Timestamp::now() + lifetime).into()
}

fn before(age: Duration) -> OffsetDateTime {
    (Timestamp::now() - age).into()
}

impl Db {
    /// Records that a person signed in for a client and returns the code the client redeems. Without that, the
    /// sign-in ends with the code.
    pub async fn start_mcp_sign_in(
        &self,
        person: &Person,
        entra_refresh_token: &str,
        binding: CodeBinding<'_>,
    ) -> Result<String> {
        let id = random_token(ID_CHARS);
        let code = random_token(TOKEN_CHARS);
        let expires_at = after(CODE_LIFETIME);
        let mut tx = self.pool.begin().await.map_err(Error::internal)?;
        sqlx::query("delete from mcp_sign_ins where expires_at < now()")
            .execute(&mut *tx)
            .await
            .map_err(Error::internal)?;
        sqlx::query(
            "insert into mcp_sign_ins (id, client_hash, person_id, person_name, entra_refresh_token, expires_at)
             values ($1, $2, $3, $4, $5, $6)",
        )
        .bind(&id)
        .bind(hash(binding.client_id))
        .bind(&person.id)
        .bind(&person.name)
        .bind(self.cipher.seal(&id, &entra_refresh_token)?)
        .bind(expires_at)
        .execute(&mut *tx)
        .await
        .map_err(Error::internal)?;
        sqlx::query(
            "insert into mcp_tokens (hash, sign_in_id, kind, redirect_uri, code_challenge, expires_at)
             values ($1, $2, 'code', $3, $4, $5)",
        )
        .bind(hash(&code))
        .bind(&id)
        .bind(binding.redirect_uri)
        .bind(binding.challenge)
        .bind(expires_at)
        .execute(&mut *tx)
        .await
        .map_err(Error::internal)?;
        tx.commit().await.map_err(Error::internal)?;
        Ok(code)
    }

    /// Exchanges a code for tokens, once, and only for the client it was made for. A code that comes a second time
    /// was stolen: the sign-in ends.
    pub async fn redeem_mcp_code(
        &self,
        code: &str,
        binding: CodeBinding<'_>,
    ) -> Result<Option<Tokens>> {
        let code_hash = hash(code);
        let mut tx = self.pool.begin().await.map_err(Error::internal)?;
        let redeemed: Option<(String,)> = sqlx::query_as(
            "update mcp_tokens t set used_at = now() from mcp_sign_ins s
             where t.hash = $1 and t.kind = 'code' and t.used_at is null and t.expires_at > now()
               and t.redirect_uri = $2 and t.code_challenge = $3 and s.id = t.sign_in_id and s.client_hash = $4
             returning s.id",
        )
        .bind(&code_hash)
        .bind(binding.redirect_uri)
        .bind(binding.challenge)
        .bind(hash(binding.client_id))
        .fetch_optional(&mut *tx)
        .await
        .map_err(Error::internal)?;
        let Some((id,)) = redeemed else {
            let ended = sqlx::query(
                "delete from mcp_sign_ins where id =
                 (select sign_in_id from mcp_tokens where hash = $1 and kind = 'code' and used_at is not null)",
            )
            .bind(&code_hash)
            .execute(&mut *tx)
            .await
            .map_err(Error::internal)?;
            tx.commit().await.map_err(Error::internal)?;
            if ended.rows_affected() > 0 {
                tracing::warn!("a code was redeemed twice; its sign-in was ended");
            }
            return Ok(None);
        };
        let sign_in_ends = after(SIGN_IN_LIFETIME);
        sqlx::query("update mcp_sign_ins set expires_at = $2 where id = $1")
            .bind(&id)
            .bind(sign_in_ends)
            .execute(&mut *tx)
            .await
            .map_err(Error::internal)?;
        let tokens = issue(&mut tx, &id, sign_in_ends).await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok(Some(tokens))
    }

    /// The sign-in a refresh token of this client belongs to. A token that was replaced a while ago was stolen: the
    /// sign-in ends.
    pub async fn mcp_renewal(
        &self,
        refresh_token: &str,
        client_id: &str,
    ) -> Result<Option<Renewal>> {
        let row: Option<(String, Vec<u8>, Option<OffsetDateTime>)> = sqlx::query_as(
            "select s.id, s.entra_refresh_token, t.used_at from mcp_tokens t join mcp_sign_ins s on s.id = t.sign_in_id
             where t.hash = $1 and t.kind = 'refresh' and t.expires_at > now() and s.expires_at > now()
               and s.client_hash = $2",
        )
        .bind(hash(refresh_token))
        .bind(hash(client_id))
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::internal)?;
        let Some((id, sealed, used_at)) = row else {
            return Ok(None);
        };
        if used_at.is_some_and(|used_at| used_at < before(REUSE)) {
            tracing::warn!(
                sign_in = id,
                "an old refresh token came back; its sign-in was ended"
            );
            self.end_mcp_sign_in(&id).await?;
            return Ok(None);
        }
        Ok(Some(Renewal {
            entra_refresh_token: self.cipher.open(&id, &sealed)?,
            sign_in_id: id,
        }))
    }

    /// Replaces the tokens of a sign-in after Entra confirmed the person. Nothing when the sign-in ended meanwhile.
    pub async fn renew_mcp_tokens(
        &self,
        sign_in_id: &str,
        refresh_token: &str,
        person: &Person,
        entra_refresh_token: &str,
    ) -> Result<Option<Tokens>> {
        let mut tx = self.pool.begin().await.map_err(Error::internal)?;
        let sign_in: Option<(OffsetDateTime,)> = sqlx::query_as(
            "update mcp_sign_ins set person_name = $3, entra_refresh_token = $4
             where id = $1 and person_id = $2 and expires_at > now() returning expires_at",
        )
        .bind(sign_in_id)
        .bind(&person.id)
        .bind(&person.name)
        .bind(self.cipher.seal(sign_in_id, &entra_refresh_token)?)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Error::internal)?;
        let Some((sign_in_ends,)) = sign_in else {
            return Ok(None);
        };
        sqlx::query("update mcp_tokens set used_at = coalesce(used_at, now()) where hash = $1")
            .bind(hash(refresh_token))
            .execute(&mut *tx)
            .await
            .map_err(Error::internal)?;
        sqlx::query("delete from mcp_tokens where sign_in_id = $1 and expires_at < now()")
            .bind(sign_in_id)
            .execute(&mut *tx)
            .await
            .map_err(Error::internal)?;
        let tokens = issue(&mut tx, sign_in_id, sign_in_ends).await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok(Some(tokens))
    }

    /// Makes all tokens of the sign-in worthless.
    pub async fn end_mcp_sign_in(&self, id: &str) -> Result<()> {
        sqlx::query("delete from mcp_sign_ins where id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(())
    }

    /// Whom an access token speaks for.
    pub async fn mcp_person(&self, access_token: &str) -> Result<Option<Person>> {
        let row: Option<(String, String)> = sqlx::query_as(
            "select s.person_id, s.person_name from mcp_tokens t join mcp_sign_ins s on s.id = t.sign_in_id
             where t.hash = $1 and t.kind = 'access' and t.expires_at > now() and s.expires_at > now()",
        )
        .bind(hash(access_token))
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(row.map(|(id, name)| Person { id, name }))
    }
}

async fn issue(
    tx: &mut sqlx::PgTransaction<'_>,
    sign_in_id: &str,
    sign_in_ends: OffsetDateTime,
) -> Result<Tokens> {
    let tokens = Tokens {
        access: random_token(TOKEN_CHARS),
        refresh: random_token(TOKEN_CHARS),
    };
    for (kind, token, expires_at) in [
        ("access", &tokens.access, after(ACCESS_LIFETIME)),
        ("refresh", &tokens.refresh, sign_in_ends),
    ] {
        sqlx::query(
            "insert into mcp_tokens (hash, sign_in_id, kind, expires_at) values ($1, $2, $3, $4)",
        )
        .bind(hash(token))
        .bind(sign_in_id)
        .bind(kind)
        .bind(expires_at)
        .execute(&mut **tx)
        .await
        .map_err(Error::internal)?;
    }
    Ok(tokens)
}
