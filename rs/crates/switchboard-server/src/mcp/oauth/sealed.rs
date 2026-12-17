//! What Switchboard hands out and gets back: encrypted, so it can be neither read nor changed, and needs no storage.

use std::time::Duration;

use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use switchboard_core::{Result, Timestamp};
use switchboard_db::{Cipher, Db};

#[derive(Serialize, Deserialize)]
struct Letter<T> {
    value: T,
    /// Seconds since 1970.
    expires_at: Option<i64>,
}

pub struct Sealer(Cipher);

impl Sealer {
    pub fn new(db: &Db) -> Self {
        Self(db.cipher().derive("mcp sign-in"))
    }

    /// `kind` keeps letters apart: one of another kind cannot be opened.
    pub fn seal<T: Serialize>(
        &self,
        kind: &str,
        value: &T,
        lifetime: Option<Duration>,
    ) -> Result<String> {
        let expires_at = lifetime.map(|lifetime| (Timestamp::now() + lifetime).unix_timestamp());
        let sealed = self.0.seal(kind, &Letter { value, expires_at })?;
        Ok(BASE64_URL_SAFE_NO_PAD.encode(sealed))
    }

    pub fn open<T: DeserializeOwned>(&self, kind: &str, text: &str) -> Option<T> {
        let sealed = BASE64_URL_SAFE_NO_PAD.decode(text).ok()?;
        let letter: Letter<T> = self.0.open(kind, &sealed).ok()?;
        letter
            .expires_at
            .is_none_or(|end| end > Timestamp::now().unix_timestamp())
            .then_some(letter.value)
    }
}
