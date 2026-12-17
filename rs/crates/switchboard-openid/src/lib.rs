//! The keys an OpenID provider (Microsoft Entra ID, the Bot Framework) signs its tokens with.

use std::{collections::HashMap, sync::Arc, time::Duration};

use jsonwebtoken::{Algorithm, DecodingKey, decode_header};
use reqwest::Client;
use serde::{Deserialize, de::DeserializeOwned};
use tokio::{sync::Mutex, time::Instant};
use url::Url;

/// Signing keys are good for a day; providers announce new ones earlier than they use them.
const KEYS_VALID: Duration = Duration::from_secs(24 * 60 * 60);
/// A token with an unknown key makes the keys be fetched again, but not more often than this.
const FETCH_PAUSE: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeyError {
    #[error("{0}")]
    Refused(&'static str),
    /// The provider's keys could not be fetched, so nothing can be said about the token.
    #[error("signing keys could not be fetched")]
    NoKeys,
}

#[derive(Debug, Deserialize)]
struct Metadata {
    jwks_uri: Url,
}

#[derive(Debug, Deserialize)]
struct KeySet {
    keys: Vec<Jwk>,
}

#[derive(Debug, Deserialize)]
struct Jwk {
    #[serde(default)]
    kid: Option<String>,
    kty: String,
    #[serde(default)]
    n: Option<String>,
    #[serde(default)]
    e: Option<String>,
    #[serde(default)]
    endorsements: Vec<String>,
}

#[derive(Clone)]
pub struct SigningKey {
    pub decoding: DecodingKey,
    /// The channels a key of the Bot Framework may sign for; empty for other providers.
    pub endorsements: Arc<[String]>,
}

#[derive(Default)]
struct Known {
    by_id: HashMap<String, SigningKey>,
    fetched: Option<Instant>,
    tried: Option<Instant>,
}

pub struct SigningKeys {
    metadata_url: Url,
    http: Client,
    fetch_pause: Duration,
    /// Held while keys are fetched, so many requests cause one fetch.
    known: Mutex<Known>,
}

impl SigningKeys {
    /// `metadata_url` is the provider's `openid-configuration`.
    pub fn new(metadata_url: Url, http: Client) -> Self {
        Self {
            metadata_url,
            http,
            fetch_pause: FETCH_PAUSE,
            known: Mutex::default(),
        }
    }

    #[must_use]
    pub const fn with_fetch_pause(mut self, pause: Duration) -> Self {
        self.fetch_pause = pause;
        self
    }

    /// The key an RS256 token names. The caller still has to check the token with it.
    pub async fn key_of(&self, token: &str) -> Result<SigningKey, KeyError> {
        let header = decode_header(token).map_err(|_| KeyError::Refused("invalid token"))?;
        if header.alg != Algorithm::RS256 {
            return Err(KeyError::Refused("invalid token algorithm"));
        }
        let id = header
            .kid
            .ok_or(KeyError::Refused("token without key ID"))?;
        self.key(&id)
            .await?
            .ok_or(KeyError::Refused("unknown signing key"))
    }

    async fn key(&self, id: &str) -> Result<Option<SigningKey>, KeyError> {
        let mut keys = self.known.lock().await;
        let known = keys.by_id.get(id).cloned();
        let fresh = keys.fetched.is_some_and(|at| at.elapsed() < KEYS_VALID);
        if known.is_some() && fresh {
            return Ok(known);
        }
        if keys.tried.is_none_or(|at| at.elapsed() >= self.fetch_pause) {
            keys.tried = Some(Instant::now());
            match self.fetch().await {
                Ok(by_id) => {
                    keys.by_id = by_id;
                    keys.fetched = Some(Instant::now());
                    return Ok(keys.by_id.get(id).cloned());
                }
                Err(error) => {
                    tracing::warn!(error = %error.without_url(), "signing keys not fetched");
                }
            }
        }
        // a key that was good yesterday is better than none while the provider cannot be reached
        match known {
            None if keys.fetched.is_none() => Err(KeyError::NoKeys),
            known => Ok(known),
        }
    }

    async fn fetch(&self) -> reqwest::Result<HashMap<String, SigningKey>> {
        let metadata: Metadata = self.get(self.metadata_url.clone()).await?;
        let set: KeySet = self.get(metadata.jwks_uri).await?;
        let keys = set.keys.into_iter().filter_map(|key| {
            let (id, n, e) = (key.kid?, key.n?, key.e?);
            if key.kty != "RSA" {
                return None;
            }
            let decoding = DecodingKey::from_rsa_components(&n, &e).ok()?;
            let endorsements = key.endorsements.into();
            Some((
                id,
                SigningKey {
                    decoding,
                    endorsements,
                },
            ))
        });
        Ok(keys.collect())
    }

    async fn get<T: DeserializeOwned>(&self, url: Url) -> reqwest::Result<T> {
        self.http
            .get(url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await
    }
}
