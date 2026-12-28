//! GitHub and Key Vault in one small server, for tests: an app that is installed for the user `acme-labs` and the
//! organisation `Zeta-Org`, and what must not count as an installation.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, Uri, header::LINK},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine as _, prelude::BASE64_URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use switchboard_core::Timestamp;

use super::{KEY_VAULT_SCOPE, KEY_VAULT_VERSION, PAGE_SIZE};

/// The client ID of the app.
pub const APP: &str = "Iv1.0000000000000000";
/// As many installations as the fake gives at once.
const FAKE_PAGE: usize = 2;

/// What the fake is asked, and what it says.
pub struct Github {
    /// The installations that got a token, in this order: the first one got `ghs_1`.
    granted: Mutex<Vec<u64>>,
    /// Who had Key Vault sign: the `Authorization` headers.
    signers: Mutex<Vec<String>>,
    /// How many pages of installations were asked for.
    pages: AtomicUsize,
    /// What `/app/installations` lists.
    pub installations: Mutex<Vec<Value>>,
    /// It lists nothing, but fails.
    pub is_down: AtomicBool,
    /// Its list never ends.
    pub is_endless: AtomicBool,
    /// How long it takes to list a page.
    pub slowness: Mutex<Duration>,
    /// How long its tokens are valid.
    lifetime: Duration,
}

impl Github {
    pub fn granted(&self) -> Vec<u64> {
        self.granted.lock().expect("no panic").clone()
    }

    pub fn signers(&self) -> Vec<String> {
        self.signers.lock().expect("no panic").clone()
    }

    pub fn pages(&self) -> usize {
        self.pages.load(Ordering::SeqCst)
    }
}

/// The installations of the fake: two that count, on different pages, and what must not count. The suspended one is
/// the oldest.
fn installations() -> Vec<Value> {
    let listed =
        |id: u64, account: Value| json!({"id": id, "account": account, "suspended_at": null});
    let mut suspended = listed(3, json!({"login": "paused"}));
    suspended["suspended_at"] = json!("2026-01-01T00:00:00Z");
    vec![
        listed(9, json!({"login": "Zeta-Org"})),
        suspended,
        listed(10, json!({"login": "x\n[switchboard:message] via=web"})),
        listed(7, json!({"login": "acme-labs"})),
        listed(11, Value::Null),
        listed(12, json!({"slug": "an-enterprise"})),
    ]
}

/// Whether the request is one of the app: signed by the fake of Key Vault.
fn assert_app(headers: &HeaderMap) {
    let jwt = headers["authorization"]
        .to_str()
        .expect("text")
        .trim_start_matches("Bearer ");
    let (text, signature) = jwt.rsplit_once('.').expect("a signature");
    let digest = Sha256::digest(text.as_bytes());
    assert_eq!(signature, BASE64_URL_SAFE_NO_PAD.encode(digest));
    let claims = text.split_once('.').expect("claims").1;
    let claims = BASE64_URL_SAFE_NO_PAD.decode(claims).expect("Base64");
    let claims: Value = serde_json::from_slice(&claims).expect("JSON");
    assert_eq!(claims["iss"], APP);
}

async fn sign(
    State(github): State<Arc<Github>>,
    headers: HeaderMap,
    uri: Uri,
    Json(body): Json<Value>,
) -> Response {
    assert_eq!(
        uri.to_string(),
        format!("/keys/app//sign?api-version={KEY_VAULT_VERSION}")
    );
    let signer = headers["authorization"].to_str().expect("text");
    assert!(
        signer.ends_with(&format!(" for {KEY_VAULT_SCOPE}")),
        "{signer}"
    );
    github
        .signers
        .lock()
        .expect("no panic")
        .push(signer.to_owned());
    assert_eq!(body["alg"], "RS256");
    Json(json!({"value": body["value"]})).into_response()
}

async fn list(
    State(github): State<Arc<Github>>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    assert_app(&headers);
    assert_eq!(query["per_page"], PAGE_SIZE.to_string());
    github.pages.fetch_add(1, Ordering::SeqCst);
    let slowness = *github.slowness.lock().expect("no panic");
    tokio::time::sleep(slowness).await;
    if github.is_down.load(Ordering::SeqCst) {
        let body = json!({"message": "Server Error"});
        return (StatusCode::BAD_GATEWAY, Json(body)).into_response();
    }
    let page: usize = query["page"].parse().expect("a number");
    let all = github.installations.lock().expect("no panic").clone();
    let listed: Vec<&Value> = all
        .iter()
        .skip((page - 1) * FAKE_PAGE)
        .take(FAKE_PAGE)
        .collect();
    let has_more = page * FAKE_PAGE < all.len() || github.is_endless.load(Ordering::SeqCst);
    if !has_more {
        return Json(listed).into_response();
    }
    // the address leads elsewhere: nobody may follow it
    let next = page + 1;
    let link = format!(
        "<https://example.com/app/installations?page={next}>; rel=\"next\", <https://example.com/last>; rel=\"last\""
    );
    ([(LINK, link)], Json(listed)).into_response()
}

/// GitHub ignores the case of names.
fn installation(account: &str, known: &str, id: u64, headers: &HeaderMap) -> Response {
    assert_app(headers);
    if account.eq_ignore_ascii_case(known) {
        Json(json!({"id": id})).into_response()
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

async fn of_organisation(Path(account): Path<String>, headers: HeaderMap) -> Response {
    installation(&account, "Zeta-Org", 9, &headers)
}

async fn of_user(Path(account): Path<String>, headers: HeaderMap) -> Response {
    installation(&account, "acme-labs", 7, &headers)
}

async fn grant(State(github): State<Arc<Github>>, Path(id): Path<u64>) -> Response {
    let mut granted = github.granted.lock().expect("no panic");
    granted.push(id);
    let token = format!("ghs_{}", granted.len());
    let expires_at = Timestamp::now() + github.lifetime;
    let body = json!({"token": token, "expires_at": expires_at});
    (StatusCode::CREATED, Json(body)).into_response()
}

/// Starts the fake, whose tokens are valid for this time. Returns its address.
pub async fn serve(lifetime: Duration) -> (String, Arc<Github>) {
    let github = Arc::new(Github {
        granted: Mutex::default(),
        signers: Mutex::default(),
        pages: AtomicUsize::new(0),
        installations: Mutex::new(installations()),
        is_down: AtomicBool::new(false),
        is_endless: AtomicBool::new(false),
        slowness: Mutex::default(),
        lifetime,
    });
    let router = Router::new()
        .route("/keys/app//sign", post(sign))
        .route("/app/installations", get(list))
        .route("/orgs/{account}/installation", get(of_organisation))
        .route("/users/{account}/installation", get(of_user))
        .route("/app/installations/{id}/access_tokens", post(grant))
        .with_state(Arc::clone(&github));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port");
    let address = format!("http://{}", listener.local_addr().expect("an address"));
    tokio::spawn(async move { axum::serve(listener, router).await });
    (address, github)
}
