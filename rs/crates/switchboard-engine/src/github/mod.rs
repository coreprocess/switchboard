//! Tokens of GitHub Apps. The app's private key stays in Azure Key Vault, which signs for Switchboard; GitHub gives a
//! token for one hour and one account, and says which accounts an app is installed for. Nothing of it is stored.

mod account;
#[cfg(feature = "testing")]
pub mod fake;

use std::{
    collections::HashMap,
    sync::{Arc, PoisonError},
    time::{Duration, Instant},
};

use base64::{Engine as _, prelude::BASE64_URL_SAFE_NO_PAD};
use futures::{
    FutureExt as _,
    future::{BoxFuture, Shared, join_all},
};
use reqwest::{
    Method, RequestBuilder, StatusCode,
    header::{HeaderMap, LINK},
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use switchboard_core::{
    Timestamp,
    azure::{TokenError, TokenSource},
    credential::{GithubApp, is_account_name},
};
use tokio::{sync::Mutex, task::AbortHandle};

pub(crate) use account::{in_arguments, in_request};

const API: &str = "https://api.github.com";
const KEY_VAULT_SCOPE: &str = "https://vault.azure.net/.default";
const KEY_VAULT_VERSION: &str = "7.4";
/// GitHub refuses requests that don't name their sender.
const CLIENT_NAME: &str = "switchboard";
/// The egress hook waits for a token, and a sandbox for the hook.
const TIMEOUT: Duration = Duration::from_secs(10);
/// A token that ends within this time is replaced first.
const MARGIN: Duration = Duration::from_secs(5 * 60);
/// How long a pod believes what GitHub said about an app's installations. A new one counts after this time at the
/// latest, and so does one that was removed or suspended.
const INSTALLATIONS_KEPT: Duration = Duration::from_secs(5 * 60);
/// As many installations as GitHub gives at once.
const PAGE_SIZE: usize = 100;
/// More pages than these are not read.
const MAX_PAGES: usize = 20;
/// How long asking GitHub for an app's installations may take as a whole: signing and all pages.
const LISTING_DEADLINE: Duration = Duration::from_secs(30);
/// How long a check may take as a whole. It may wait for a question that was asked before it, then for its own and
/// then for tokens, and whoever stands between the admin and Switchboard often gives up after a minute.
const CHECK_DEADLINE: Duration = Duration::from_secs(45);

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
    #[error("GitHub does not say which accounts the app is installed for: {0}")]
    Unlisted(String),
    #[error("the app is not installed for any account")]
    NoAccount,
}

/// It has no `Debug`, so that it cannot end up in a log.
#[derive(Clone, Deserialize)]
struct Token {
    token: String,
    expires_at: Timestamp,
}

type Slot = Arc<Mutex<Option<Token>>>;

/// An account an app is installed for, as GitHub names it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Installation {
    id: u64,
    account: String,
}

type Listed = Result<Arc<[Installation]>, GithubError>;

/// One question to GitHub for an app's installations. A task of its own asks, so it gets its answer whoever waits
/// for it or stops waiting; everybody who waits gets that answer.
struct Asking {
    answer: Shared<BoxFuture<'static, Listed>>,
    task: AbortHandle,
    started: Instant,
}

/// What a pod knows about an app's installations.
#[derive(Default)]
struct Listing {
    /// What GitHub said last, and when. A failure is not kept: who comes after it asks again.
    kept: Option<(Arc<[Installation]>, Instant)>,
    /// The question that has no answer yet; there is one at a time.
    asking: Option<Asking>,
}

/// The lock is never held while GitHub is asked: whoever finds a list that is new enough does not wait.
type ListSlot = Arc<std::sync::Mutex<Listing>>;

/// The accounts a credential is for at the moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Covered {
    /// Those the credential names, or those the app is installed for. Sorted by name.
    pub accounts: Vec<String>,
    /// Whose token a request gets that names none of them; nothing when the app is installed for no account and the
    /// credential names none.
    pub default: Option<String>,
}

/// What a check of a credential found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Checked {
    /// How many accounts GitHub lists for the app; nothing when the credential is for the accounts it names only.
    pub installed: Option<usize>,
    /// The accounts a token was obtained for.
    pub tokens: Vec<String>,
}

/// The tokens of this pod. Cheap to clone.
#[derive(Clone)]
pub(crate) struct GithubApps {
    http: reqwest::Client,
    azure: Arc<dyn TokenSource>,
    api: Arc<str>,
    /// A stand-in for Key Vault in tests, over plain HTTP.
    vault: Option<Arc<str>>,
    listing_deadline: Duration,
    check_deadline: Duration,
    /// By app and account. Whoever needs a new token holds the slot's lock, and the others wait for it.
    slots: Arc<std::sync::Mutex<HashMap<(GithubApp, String), Slot>>>,
    /// The installations of the apps whose credentials are for all accounts, kept for a short time. Another pod asks
    /// GitHub itself.
    listed: Arc<std::sync::Mutex<HashMap<GithubApp, ListSlot>>>,
}

impl GithubApps {
    pub fn new(azure: Arc<dyn TokenSource>) -> Self {
        Self::with_api(azure, API)
    }

    /// The same for tests, with one stand-in at this address for GitHub and for every Key Vault.
    #[cfg(feature = "testing")]
    pub fn with_stand_in(&self, address: &str) -> Self {
        Self {
            vault: Some(address.into()),
            ..Self::with_api(Arc::clone(&self.azure), address)
        }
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
            vault: None,
            listing_deadline: LISTING_DEADLINE,
            check_deadline: CHECK_DEADLINE,
            slots: Arc::default(),
            listed: Arc::default(),
        }
    }

    /// Whether the app gets a token for each account the credential names; the error names those without one. A
    /// credential for all accounts asks GitHub anew which ones there are, and gets a token for the one that requests
    /// get which name none, when it names no account: one token per account would be hundreds of requests for an app
    /// with many. A check that takes too long ends with an error that says so.
    pub async fn check(&self, app: &GithubApp) -> Result<Checked, String> {
        let checked = tokio::time::timeout(self.check_deadline, self.checked(app)).await;
        checked.unwrap_or_else(|_| {
            Err(format!(
                "the check did not finish within {} seconds: GitHub or Azure Key Vault answers slowly, or an \
                 earlier question for the app's accounts was still open; try again",
                self.check_deadline.as_secs_f32()
            ))
        })
    }

    async fn checked(&self, app: &GithubApp) -> Result<Checked, String> {
        let mut accounts = app.accounts.clone();
        let mut installed = None;
        if app.all_accounts {
            let installations = self.installations_now(app).await;
            let installations = installations.map_err(|error| error.to_string())?;
            if accounts.is_empty() {
                let oldest = oldest(&installations).ok_or(GithubError::NoAccount);
                accounts.push(oldest.map_err(|error| error.to_string())?);
            }
            installed = Some(installations.len());
        }
        let checks = accounts.iter().map(|account| async move {
            let failure = self.token(app, account).await.err()?;
            Some(format!("{account}: {failure}"))
        });
        let failures: Vec<String> = join_all(checks).await.into_iter().flatten().collect();
        if failures.is_empty() {
            let tokens = accounts;
            return Ok(Checked { installed, tokens });
        }
        Err(failures.join("; "))
    }

    /// Whose token a request gets that names this account, or none. A credential for all accounts needs GitHub's
    /// list for every name it does not hold itself: without the list nobody knows whether the app is installed for
    /// the account, so the request fails instead of getting the token of another account.
    pub async fn account_for(
        &self,
        app: &GithubApp,
        named: Option<&str>,
    ) -> Result<String, GithubError> {
        let known = match named {
            Some(named) => self.known_account(app, named).await?,
            None => None,
        };
        match known {
            Some(account) => Ok(account),
            None => self.default_account(app).await,
        }
    }

    /// The account as the credential or GitHub writes it, if the credential is for it.
    pub async fn known_account(
        &self,
        app: &GithubApp,
        name: &str,
    ) -> Result<Option<String>, GithubError> {
        if let Some(account) = app.account(name) {
            return Ok(Some(account.to_owned()));
        }
        if !app.all_accounts {
            return Ok(None);
        }
        let installations = self.installations(app).await?;
        let found = installations
            .iter()
            .find(|installation| installation.account.eq_ignore_ascii_case(name));
        Ok(found.map(|installation| installation.account.clone()))
    }

    /// The accounts the credential is for now.
    pub async fn covered(&self, app: &GithubApp) -> Result<Covered, GithubError> {
        let default = match self.default_account(app).await {
            Ok(account) => Some(account),
            Err(GithubError::NoAccount) => None,
            Err(failure) => return Err(failure),
        };
        let mut accounts = app.accounts.clone();
        if app.all_accounts {
            let installations = self.installations(app).await?;
            let listed = installations.iter();
            accounts = listed.map(|listed| listed.account.clone()).collect();
        }
        accounts.sort_by_key(|account| account.to_lowercase());
        Ok(Covered { accounts, default })
    }

    /// The account of requests that name none of the credential's, such as those for public repositories of others:
    /// the first one the credential names, else the one the app has been installed for the longest. That one stays
    /// the same when the app is installed for more, but not when its own installation goes.
    async fn default_account(&self, app: &GithubApp) -> Result<String, GithubError> {
        if let Some(first) = app.first_account() {
            return Ok(first.to_owned());
        }
        if !app.all_accounts {
            return Err(GithubError::NoAccount);
        }
        oldest(&self.installations(app).await?).ok_or(GithubError::NoAccount)
    }

    fn list_slot(&self, app: &GithubApp) -> ListSlot {
        let mut listed = self.listed.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(listed.entry(app.clone()).or_default())
    }

    /// The app's installations, as GitHub listed them a short time ago at most. Those who need a new list while
    /// GitHub is asked wait for that one answer, also when it is a failure.
    async fn installations(&self, app: &GithubApp) -> Listed {
        let slot = self.list_slot(app);
        let answer = {
            let mut listing = slot.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((installations, at)) = &listing.kept
                && at.elapsed() < INSTALLATIONS_KEPT
            {
                return Ok(Arc::clone(installations));
            }
            self.asking(app, &slot, &mut listing).answer.clone()
        };
        answer.await
    }

    /// The app's installations as GitHub lists them from now on, which everybody on this pod gets afterwards. A
    /// question that was asked earlier may have its answer from before, so this waits for its end and asks again.
    async fn installations_now(&self, app: &GithubApp) -> Listed {
        let since = Instant::now();
        let slot = self.list_slot(app);
        loop {
            let (answer, is_new) = {
                let mut listing = slot.lock().unwrap_or_else(PoisonError::into_inner);
                let asking = self.asking(app, &slot, &mut listing);
                (asking.answer.clone(), asking.started >= since)
            };
            let listed = answer.await;
            if is_new {
                return listed;
            }
        }
    }

    /// The question for the app's installations that has no answer yet; a new one when there is none. Its task
    /// belongs to nobody who waits: it ends with its answer or at its deadline, keeps a list for everybody, and
    /// makes room for the next question.
    fn asking<'a>(&self, app: &GithubApp, slot: &ListSlot, listing: &'a mut Listing) -> &'a Asking {
        // a task that ended without making room has failed
        let is_over = |asking: &Asking| asking.task.is_finished();
        if listing.asking.as_ref().is_some_and(is_over) {
            listing.asking = None;
        }
        listing.asking.get_or_insert_with(|| {
            let (apps, app, slot) = (self.clone(), app.clone(), Arc::clone(slot));
            let task = tokio::spawn(async move {
                let listed = apps.list_installations(&app);
                let listed = tokio::time::timeout(apps.listing_deadline, listed).await;
                let listed: Listed = match listed {
                    Ok(listed) => listed.map(Arc::from),
                    Err(_) => Err(GithubError::Unlisted(format!(
                        "no answer within {} seconds",
                        apps.listing_deadline.as_secs_f32()
                    ))),
                };
                // those who asked may all have left, so nobody else would write the reason down
                if let Err(failure) = &listed {
                    tracing::warn!(
                        app = app.app_client_id,
                        %failure,
                        "the app's installations were not listed"
                    );
                }
                let mut listing = slot.lock().unwrap_or_else(PoisonError::into_inner);
                listing.asking = None;
                if let Ok(installations) = &listed {
                    listing.kept = Some((Arc::clone(installations), Instant::now()));
                }
                listed
            });
            let handle = task.abort_handle();
            let answer = task.map(|ended| {
                let gone = |_| GithubError::Unlisted("the question was given up".to_owned());
                ended.map_err(gone).flatten()
            });
            Asking {
                answer: answer.boxed().shared(),
                task: handle,
                started: Instant::now(),
            }
        })
    }

    /// Asks GitHub for the accounts the app is installed for and may act in. GitHub's answer is not trusted: an
    /// installation counts only when its account has a name an account can have.
    async fn list_installations(&self, app: &GithubApp) -> Result<Vec<Installation>, GithubError> {
        #[derive(Deserialize)]
        struct Account {
            /// An enterprise has none.
            login: Option<String>,
        }
        #[derive(Deserialize)]
        struct Entry {
            id: u64,
            account: Option<Account>,
            suspended_at: Option<String>,
        }
        let unlisted = |reason: String| GithubError::Unlisted(reason);
        let jwt = self.sign(app).await?;
        let mut installations = Vec::new();
        let mut unusable = 0_usize;
        for page in 1..=MAX_PAGES {
            let path = format!("/app/installations?per_page={PAGE_SIZE}&page={page}");
            let answer = self.answer(Method::GET, &path, &jwt).await;
            let (headers, body) = answer
                .map_err(unlisted)?
                .ok_or_else(|| unlisted("GitHub does not know the app".to_owned()))?;
            let entries: Vec<Entry> = read(&body).map_err(unlisted)?;
            for entry in entries {
                let name = entry.account.and_then(|account| account.login);
                let Some(account) = name.filter(|name| is_account_name(name)) else {
                    unusable += 1;
                    continue;
                };
                // a suspended installation gets no token
                if entry.suspended_at.is_none() {
                    let id = entry.id;
                    installations.push(Installation { id, account });
                }
            }
            if !has_next_page(&headers) {
                if unusable > 0 {
                    tracing::warn!(
                        app = app.app_client_id,
                        unusable,
                        "installations without the name of an account are left out"
                    );
                }
                return Ok(installations);
            }
        }
        Err(unlisted(format!(
            "the app has more than {} installations",
            MAX_PAGES * PAGE_SIZE
        )))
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
        let answer = self.answer(method, path, jwt).await;
        let Some((_, body)) = answer.map_err(GithubError::Refused)? else {
            return Ok(None);
        };
        read(&body).map(Some).map_err(GithubError::Refused)
    }

    /// GitHub's answer to the app; nothing when it does not know the resource. The error says why there is none.
    async fn answer(
        &self,
        method: Method,
        path: &str,
        jwt: &str,
    ) -> Result<Option<(HeaderMap, Vec<u8>)>, String> {
        let request = self
            .http
            .request(method, format!("{}{path}", self.api))
            .bearer_auth(jwt)
            .header("Accept", "application/vnd.github+json");
        let (status, headers, body) = send(request).await?;
        if status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(format!("{status} {}", reason(&body, "/message")));
        }
        Ok(Some((headers, body)))
    }

    /// Where the key signs; at the stand-in for its vault, if there is one.
    fn sign_url(&self, key_url: &str) -> String {
        let Some(stand_in) = &self.vault else {
            return sign_url(key_url);
        };
        let key = key_url.split_once("/keys/").map_or("", |(_, key)| key);
        sign_url(&format!("{stand_in}/keys/{key}"))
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
            .post(self.sign_url(&app.key_url))
            .query(&[("api-version", KEY_VAULT_VERSION)])
            .bearer_auth(token)
            .json(&json!({"alg": "RS256", "value": digest}));
        let (status, _, body) = send(request).await.map_err(GithubError::Signing)?;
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

async fn send(request: RequestBuilder) -> Result<(StatusCode, HeaderMap, Vec<u8>), String> {
    let failed = |error: reqwest::Error| format!("no answer: {}", error.without_url());
    let response = request.send().await.map_err(failed)?;
    let status = response.status();
    let headers = response.headers().clone();
    let body = response.bytes().await.map_err(failed)?;
    Ok((status, headers, body.into()))
}

/// What GitHub answered. The error does not quote the body, which may hold a token.
fn read<T: DeserializeOwned>(body: &[u8]) -> Result<T, String> {
    serde_json::from_slice(body).map_err(|_| "an unexpected answer".to_owned())
}

/// Whether GitHub has more of a list than it gave. The address of the next page is not followed: it is GitHub's
/// word, and the request carries the app's assertion.
fn has_next_page(headers: &HeaderMap) -> bool {
    headers
        .get_all(LINK)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .any(|links| links.contains("rel=\"next\""))
}

/// The account the app has been installed for the longest: GitHub counts installations upwards.
fn oldest(installations: &[Installation]) -> Option<String> {
    let oldest = installations
        .iter()
        .min_by_key(|installation| installation.id);
    oldest.map(|installation| installation.account.clone())
}

fn reason(body: &[u8], pointer: &str) -> String {
    serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|body| body.pointer(pointer)?.as_str().map(str::to_owned))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
