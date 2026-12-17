//! Switchboard as a client of Microsoft Entra ID. Instead of a secret it shows the token the cluster gives the pod.

use std::path::Path;

use serde::Deserialize;
use url::Url;

use super::{CALLBACK, OauthError, OauthResult};
use crate::{
    AppState,
    error::ErrorKind,
    identity::{Authenticator, Entra, Identity},
};

const ASSERTION_TYPE: &str = "urn:ietf:params:oauth:client-assertion-type:jwt-bearer";
/// `offline_access` brings the refresh token with which the role is checked again.
const SCOPES: &str = "openid profile offline_access";
/// What Entra answers when the person, not Switchboard, is the reason.
const REFUSALS: [&str; 5] = [
    "invalid_grant",
    "interaction_required",
    "login_required",
    "consent_required",
    "access_denied",
];

pub struct EntraClient<'a> {
    entra: &'a Entra,
    token_file: &'a Path,
    redirect_uri: Url,
}

/// Somebody with a role in Switchboard, as Entra just confirmed.
pub struct SignedIn {
    pub identity: Identity,
    pub refresh_token: String,
}

#[derive(Deserialize)]
struct Granted {
    id_token: String,
    refresh_token: Option<String>,
}

#[derive(Deserialize, Default)]
struct Refused {
    #[serde(default)]
    error: String,
    #[serde(default)]
    error_description: String,
}

impl<'a> EntraClient<'a> {
    pub fn of(state: &'a AppState) -> OauthResult<Self> {
        let (Authenticator::Entra(entra), Some(token_file)) =
            (&state.authenticator, &state.config.federated_token_file)
        else {
            return Err(OauthError::new("server_error", "Nobody can sign in here"));
        };
        Ok(Self {
            entra,
            token_file,
            redirect_uri: state.config.address(CALLBACK),
        })
    }

    /// Where the person signs in.
    pub fn page(&self, state: &str, verifier: &str, nonce: &str) -> Url {
        let mut page = self.endpoint("authorize");
        page.query_pairs_mut()
            .append_pair("client_id", &self.entra.client_id)
            .append_pair("response_type", "code")
            .append_pair("response_mode", "query")
            .append_pair("redirect_uri", self.redirect_uri.as_str())
            .append_pair("scope", SCOPES)
            .append_pair("state", state)
            .append_pair("nonce", nonce)
            .append_pair("code_challenge", &super::digest(verifier))
            .append_pair("code_challenge_method", "S256");
        page
    }

    pub async fn redeem(&self, code: &str, verifier: &str, nonce: &str) -> OauthResult<SignedIn> {
        let grant = [
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", self.redirect_uri.as_str()),
            ("code_verifier", verifier),
        ];
        let granted = self.request(&grant).await?;
        self.signed_in(granted, Some(nonce), None).await
    }

    /// Signs the person in again without asking them; the answer shows their role as it is now.
    pub async fn renew(&self, refresh_token: &str) -> OauthResult<SignedIn> {
        let grant = [
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
        ];
        let granted = self.request(&grant).await?;
        self.signed_in(granted, None, Some(refresh_token)).await
    }

    async fn signed_in(
        &self,
        granted: Granted,
        nonce: Option<&str>,
        current: Option<&str>,
    ) -> OauthResult<SignedIn> {
        let identity = self
            .entra
            .signed_in(&granted.id_token, nonce)
            .await
            .map_err(|error| {
                let code = match error.kind() {
                    ErrorKind::UnavailableError => "temporarily_unavailable",
                    _ => "invalid_grant",
                };
                OauthError::new(code, error.message())
            })?;
        let refresh_token = granted
            .refresh_token
            .or_else(|| current.map(str::to_owned))
            .ok_or_else(|| OauthError::new("server_error", "Entra sent no refresh token"))?;
        Ok(SignedIn {
            identity,
            refresh_token,
        })
    }

    async fn request(&self, grant: &[(&str, &str)]) -> OauthResult<Granted> {
        // read every time: the cluster replaces the file before the token in it expires
        let assertion = tokio::fs::read_to_string(self.token_file)
            .await
            .map_err(|error| {
                tracing::error!(%error, "AZURE_FEDERATED_TOKEN_FILE cannot be read");
                OauthError::new(
                    "server_error",
                    "Switchboard cannot identify itself to Entra",
                )
            })?;
        let mut form = grant.to_vec();
        form.extend([
            ("client_id", self.entra.client_id.as_str()),
            ("scope", SCOPES),
            ("client_assertion_type", ASSERTION_TYPE),
            ("client_assertion", assertion.trim()),
        ]);
        let unavailable = |error: reqwest::Error| {
            tracing::warn!(error = %error.without_url(), "Entra cannot be reached");
            OauthError::new(
                "temporarily_unavailable",
                "Microsoft Entra ID cannot be reached at the moment",
            )
        };
        let response = self
            .entra
            .http
            .post(self.endpoint("token"))
            .form(&form)
            .send()
            .await
            .map_err(unavailable)?;
        let status = response.status();
        if status.is_success() {
            return response.json().await.map_err(unavailable);
        }
        let refused: Refused = response.json().await.unwrap_or_default();
        // the description can name the person
        tracing::warn!(
            status = status.as_u16(),
            error = refused.error,
            "Entra refused"
        );
        if status.is_server_error() || status.as_u16() == 429 {
            return Err(OauthError::new(
                "temporarily_unavailable",
                "Microsoft Entra ID is not available at the moment",
            ));
        }
        let description = first_line(&refused.error_description);
        if REFUSALS.contains(&refused.error.as_str()) {
            return Err(OauthError::new("invalid_grant", description));
        }
        // Switchboard's own registration is wrong; the person's sign-in stays as it is
        Err(OauthError::new(
            "server_error",
            format!("Entra does not accept Switchboard: {description}"),
        ))
    }

    fn endpoint(&self, name: &str) -> Url {
        let Entra {
            authority,
            tenant_id,
            ..
        } = self.entra;
        Url::parse(&format!("{authority}/{tenant_id}/oauth2/v2.0/{name}"))
            .expect("the sign-in keys are fetched from an address like this")
    }
}

/// The lines after the first one are trace IDs.
pub fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default()
}
