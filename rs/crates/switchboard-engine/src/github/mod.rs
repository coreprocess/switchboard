//! Tokens of GitHub Apps. The app's private key stays in Azure Key Vault, which signs for Switchboard; GitHub gives a
//! token for one hour and one account. Nothing of it is stored.

mod account;

use std::{
    collections::HashMap,
    sync::{Arc, PoisonError},
    time::Duration,
};

use base64::{Engine as _, prelude::BASE64_URL_SAFE_NO_PAD};
use futures::future::join_all;
use reqwest::{Method, RequestBuilder, StatusCode};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use switchboard_core::{
    Error, Timestamp,
    azure::{TokenError, TokenSource},
    vault::{CredentialAuth, GithubApp},
};
use tokio::sync::Mutex;

pub(crate) use account::{of_arguments, of_request};

use crate::Engine;

const API: &str = "https://api.github.com";
const KEY_VAULT_SCOPE: &str = "https://vault.azure.net/.default";
const KEY_VAULT_VERSION: &str = "7.4";
/// GitHub refuses requests that don't name their sender.
const CLIENT_NAME: &str = "switchboard";
/// The egress hook waits for a token, and a sandbox for the hook.
const TIMEOUT: Duration = Duration::from_secs(10);
/// A token that ends within this time is replaced first.
const MARGIN: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Clone, thiserror::Error)]
pub(crate) enum GithubError {
    #[error(transparent)]
    Azure(#[from] TokenError),
    #[error("Azure Key Vault does not sign for the app: {0}")]
    Signing(String),
    #[error("the app is not installed for the account '{0}'")]
    NotInstalled(String),
    #[error("GitHub gives no token: {0}")]
    Refused(String),
}

/// It has no `Debug`, so that it cannot end up in a log.
#[derive(Clone, Deserialize)]
struct Token {
    token: String,
    expires_at: Timestamp,
}

type Slot = Arc<Mutex<Option<Token>>>;

/// The tokens of this pod. Cheap to clone.
#[derive(Clone)]
pub(crate) struct GithubApps {
    http: reqwest::Client,
    azure: Arc<dyn TokenSource>,
    api: Arc<str>,
    /// By app and account. Whoever needs a new token holds the slot's lock, and the others wait for it.
    slots: Arc<std::sync::Mutex<HashMap<(GithubApp, String), Slot>>>,
}

impl Engine {
    /// Whether the credential's app gets a token for each of its accounts; the error names those without one.
    pub async fn check_credential(&self, id: &str) -> Result<(), Error> {
        let credential = self.db.credential(id).await?;
        let credential = credential.ok_or_else(|| Error::not_found("the credential"))?;
        let CredentialAuth::GithubApp(app) = &credential.auth else {
            return Err(Error::invalid(
                "only the credential of a GitHub App can be checked",
            ));
        };
        let checks = app.accounts.iter().map(|account| async move {
            let failure = self.github.token(app, account).await.err()?;
            Some(format!("{account}: {failure}"))
        });
        let failures: Vec<String> = join_all(checks).await.into_iter().flatten().collect();
        if failures.is_empty() {
            return Ok(());
        }
        Err(Error::invalid(failures.join("; ")))
    }
}

impl GithubApps {
    pub fn new(azure: Arc<dyn TokenSource>) -> Self {
        Self::with_api(azure, API)
    }

    fn with_api(azure: Arc<dyn TokenSource>, api: &str) -> Self {
        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            // a credential must not follow a redirect to another server
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(CLIENT_NAME)
            .build()
            .expect("the TLS library starts");
        Self {
            http,
            azure,
            api: api.into(),
            slots: Arc::default(),
        }
    }

    /// A token for the account that is valid for some minutes at least.
    pub async fn token(&self, app: &GithubApp, account: &str) -> Result<String, GithubError> {
        self.other_token(app, account, None).await
    }

    /// The same, but not the one GitHub has just refused.
    pub async fn other_token(
        &self,
        app: &GithubApp,
        account: &str,
        refused: Option<&str>,
    ) -> Result<String, GithubError> {
        let slot = {
            let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
            Arc::clone(slots.entry((app.clone(), account.to_owned())).or_default())
        };
        let mut kept = slot.lock().await;
        if let Some(Token { token, expires_at }) = &*kept
            && *expires_at > Timestamp::now() + MARGIN
            && refused != Some(token)
        {
            return Ok(token.clone());
        }
        let new = self.new_token(app, account).await?;
        Ok(kept.insert(new).token.clone())
    }

    async fn new_token(&self, app: &GithubApp, account: &str) -> Result<Token, GithubError> {
        #[derive(Deserialize)]
        struct Installation {
            id: u64,
        }
        let jwt = self.sign(app).await?;
        let mut installation: Option<Installation> = None;
        for kind in ["orgs", "users"] {
            let path = format!("/{kind}/{account}/installation");
            installation = self.ask(Method::GET, &path, &jwt).await?;
            if installation.is_some() {
                break;
            }
        }
        let missing = || GithubError::NotInstalled(account.to_owned());
        let id = installation.ok_or_else(missing)?.id;
        let path = format!("/app/installations/{id}/access_tokens");
        self.ask(Method::POST, &path, &jwt)
            .await?
            .ok_or_else(missing)
    }

    /// Asks GitHub as the app; nothing when it does not know the resource.
    async fn ask<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        jwt: &str,
    ) -> Result<Option<T>, GithubError> {
        let request = self
            .http
            .request(method, format!("{}{path}", self.api))
            .bearer_auth(jwt)
            .header("Accept", "application/vnd.github+json");
        let (status, body) = send(request).await.map_err(GithubError::Refused)?;
        if status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            let reason = reason(&body, "/message");
            return Err(GithubError::Refused(format!("{status} {reason}")));
        }
        // the error's text could quote the body, which holds the token
        serde_json::from_slice(&body)
            .map(Some)
            .map_err(|_| GithubError::Refused("an unexpected answer".to_owned()))
    }

    /// The assertion that makes a request one of the app.
    async fn sign(&self, app: &GithubApp) -> Result<String, GithubError> {
        #[derive(Deserialize)]
        struct Signed {
            value: String,
        }
        let encode = |value: &Value| BASE64_URL_SAFE_NO_PAD.encode(value.to_string());
        let now = Timestamp::now().unix_timestamp();
        let header = json!({"alg": "RS256", "typ": "JWT"});
        // clocks may differ by a minute, and GitHub takes at most ten minutes
        let claims = json!({"iss": app.app_client_id, "iat": now - 60, "exp": now + 8 * 60});
        let text = format!("{}.{}", encode(&header), encode(&claims));

        let token = match &app.identity_client_id {
            Some(identity) => self.azure.token_as(identity, KEY_VAULT_SCOPE).await?,
            None => self.azure.token(KEY_VAULT_SCOPE).await?,
        };
        let digest = BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(text.as_bytes()));
        let request = self
            .http
            .post(sign_url(&app.key_url))
            .query(&[("api-version", KEY_VAULT_VERSION)])
            .bearer_auth(token)
            .json(&json!({"alg": "RS256", "value": digest}));
        let (status, body) = send(request).await.map_err(GithubError::Signing)?;
        if !status.is_success() {
            let reason = reason(&body, "/error/message");
            return Err(GithubError::Signing(format!("{status} {reason}")));
        }
        let signed: Signed = serde_json::from_slice(&body)
            .map_err(|_| GithubError::Signing("an unexpected answer".to_owned()))?;
        Ok(format!("{text}.{}", signed.value))
    }
}

/// `https://<vault>/keys/<name>[/<version>]`. Without a version its place stays empty, and the current one signs.
fn sign_url(key_url: &str) -> String {
    let key_url = key_url.trim_end_matches('/');
    let has_version = key_url
        .split_once("/keys/")
        .is_some_and(|(_, key)| key.contains('/'));
    format!("{key_url}{}/sign", if has_version { "" } else { "/" })
}

async fn send(request: RequestBuilder) -> Result<(StatusCode, Vec<u8>), String> {
    let failed = |error: reqwest::Error| format!("no answer: {}", error.without_url());
    let response = request.send().await.map_err(failed)?;
    let status = response.status();
    let body = response.bytes().await.map_err(failed)?;
    Ok((status, body.into()))
}

fn reason(body: &[u8], pointer: &str) -> String {
    serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|body| body.pointer(pointer)?.as_str().map(str::to_owned))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
