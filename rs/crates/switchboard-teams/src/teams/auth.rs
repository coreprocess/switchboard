//! Verifies that an activity comes from the Bot Framework: the token Microsoft signs for every request to the bot.

use jsonwebtoken::{Algorithm, Validation, decode};
use reqwest::Client;
use serde::Deserialize;
use switchboard_openid::{KeyError, SigningKeys};
use url::Url;

use super::activity::Activity;

pub const OPENID_METADATA: &str =
    "https://login.botframework.com/v1/.well-known/openidconfiguration";
const TEAMS: &str = "msteams";
const ISSUER: &str = "https://api.botframework.com";
/// What the clocks of Microsoft and this pod may differ by, in seconds.
const CLOCK_SKEW: u64 = 5 * 60;
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AuthError {
    #[error("authorization header not found")]
    Missing,
    #[error("invalid authorization header")]
    NotBearer,
    #[error("{0}")]
    Refused(String),
    /// Microsoft's keys could not be fetched, so nothing can be said about the token.
    #[error("signing keys could not be fetched")]
    NoKeys,
}

impl AuthError {
    fn refused(why: impl Into<String>) -> Self {
        Self::Refused(why.into())
    }
}

impl From<KeyError> for AuthError {
    fn from(error: KeyError) -> Self {
        match error {
            KeyError::Refused(why) => Self::refused(why),
            KeyError::NoKeys => Self::NoKeys,
        }
    }
}

#[derive(Debug, Deserialize)]
struct Claims {
    #[serde(default, alias = "serviceUrl")]
    serviceurl: Option<String>,
}

pub struct Authenticator {
    app_id: String,
    keys: SigningKeys,
}

impl Authenticator {
    pub fn new(app_id: String, metadata_url: Url, http: Client) -> Self {
        Self {
            app_id,
            keys: SigningKeys::new(metadata_url, http),
        }
    }

    #[cfg(test)]
    pub fn with_fetch_pause(mut self, pause: std::time::Duration) -> Self {
        self.keys = self.keys.with_fetch_pause(pause);
        self
    }

    /// Checks the `Authorization` header of a request that brought this activity.
    pub async fn verify(&self, header: Option<&str>, activity: &Activity) -> Result<(), AuthError> {
        let header = header.ok_or(AuthError::Missing)?;
        let token = header
            .split_once(' ')
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
            .map(|(_, token)| token.trim())
            .ok_or(AuthError::NotBearer)?;
        let key = self.keys.key_of(token).await?;
        let mut validation = Validation::new(Algorithm::RS256);
        validation.leeway = CLOCK_SKEW;
        validation.validate_nbf = true;
        validation.set_audience(&[&self.app_id]);
        validation.set_issuer(&[ISSUER]);
        validation.set_required_spec_claims(&["exp", "aud", "iss"]);
        let claims = decode::<Claims>(token, &key.decoding, &validation)
            .map_err(|error| AuthError::refused(error.to_string()))?
            .claims;
        // other channels of the Bot Framework do not vouch for the tenant and the people an activity names
        let channel = activity.channel_id.as_deref().unwrap_or_default();
        if channel != TEAMS {
            return Err(AuthError::refused("only activities from Teams are taken"));
        }
        if !key.endorsements.iter().any(|endorsed| endorsed == channel) {
            return Err(AuthError::refused(
                "the signing key is not endorsed for this channel",
            ));
        }
        // the bot's answers go to this address, so it must be the one Microsoft vouches for
        if claims.serviceurl.is_none() || claims.serviceurl != activity.service_url {
            return Err(AuthError::refused(
                "the service URL does not match the token",
            ));
        }
        Ok(())
    }
}
