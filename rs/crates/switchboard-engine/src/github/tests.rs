use std::sync::Mutex as SyncMutex;

use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{get, post},
};

use super::*;

pub(super) fn app(key_url: &str) -> GithubApp {
    GithubApp {
        app_client_id: "Iv1.0000000000000000".into(),
        key_url: key_url.into(),
        identity_client_id: Some("signer".into()),
        accounts: vec!["acme".into(), "acme-labs".into()],
        secret_name: "GITHUB_TOKEN".into(),
        mcp_server_url: None,
    }
}

struct Identities;

#[async_trait::async_trait]
impl TokenSource for Identities {
    async fn token(&self, scope: &str) -> Result<String, TokenError> {
        Ok(format!("pod for {scope}"))
    }

    async fn token_as(&self, identity: &str, scope: &str) -> Result<String, TokenError> {
        Ok(format!("{identity} for {scope}"))
    }
}

type Seen = Arc<SyncMutex<Vec<String>>>;

/// GitHub and Key Vault in one: an app that is installed for the user `acme-labs` only.
async fn serve(lifetime: Duration) -> (String, Seen) {
    async fn sign(headers: HeaderMap, uri: Uri, Json(body): Json<Value>) -> Response {
        assert_eq!(
            uri.to_string(),
            format!("/keys/app//sign?api-version={KEY_VAULT_VERSION}")
        );
        assert_eq!(
            headers["authorization"],
            format!("Bearer signer for {KEY_VAULT_SCOPE}")
        );
        assert_eq!(body["alg"], "RS256");
        Json(json!({"value": body["value"]})).into_response()
    }
    let seen = Seen::default();
    let installation = |Path(account): Path<String>, headers: HeaderMap| async move {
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
        assert_eq!(claims["iss"], "Iv1.0000000000000000");
        if account == "acme-labs" {
            Json(json!({"id": 7})).into_response()
        } else {
            StatusCode::NOT_FOUND.into_response()
        }
    };
    let grant = move |State(seen): State<Seen>, Path(id): Path<u64>| async move {
        let mut seen = seen.lock().expect("no panic");
        seen.push(format!("{id}"));
        let token = format!("ghs_{}", seen.len());
        let expires_at = Timestamp::now() + lifetime;
        let body = json!({"token": token, "expires_at": expires_at});
        (StatusCode::CREATED, Json(body)).into_response()
    };
    let router = Router::new()
        .route("/keys/app//sign", post(sign))
        .route("/orgs/{account}/installation", get(StatusCode::NOT_FOUND))
        .route("/users/{account}/installation", get(installation))
        .route("/app/installations/{id}/access_tokens", post(grant))
        .with_state(Arc::clone(&seen));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port");
    let address = format!("http://{}", listener.local_addr().expect("an address"));
    tokio::spawn(async move { axum::serve(listener, router).await });
    (address, seen)
}

#[tokio::test]
async fn a_token_is_shared_until_it_ends_or_is_refused() {
    let (address, seen) = serve(Duration::from_secs(3600)).await;
    let apps = GithubApps::with_api(Arc::new(Identities), &address);
    let app = app(&format!("{address}/keys/app"));
    let (first, second) =
        tokio::join!(apps.token(&app, "acme-labs"), apps.token(&app, "acme-labs"));
    assert_eq!(first.expect("a token"), "ghs_1");
    assert_eq!(second.expect("a token"), "ghs_1");
    let other = apps.other_token(&app, "acme-labs", Some("ghs_1")).await;
    assert_eq!(other.expect("a token"), "ghs_2");
    let late = apps.other_token(&app, "acme-labs", Some("ghs_1")).await;
    assert_eq!(late.expect("a token"), "ghs_2", "somebody was faster");
    assert_eq!(seen.lock().expect("no panic").len(), 2);
}

#[tokio::test]
async fn a_token_that_is_about_to_end_is_replaced() {
    let (address, _) = serve(Duration::from_secs(60)).await;
    let apps = GithubApps::with_api(Arc::new(Identities), &address);
    let app = app(&format!("{address}/keys/app"));
    for expected in ["ghs_1", "ghs_2"] {
        let token = apps.token(&app, "acme-labs").await;
        assert_eq!(token.expect("a token"), expected);
    }
}

#[tokio::test]
async fn an_account_without_the_app_is_named() {
    let (address, _) = serve(Duration::from_secs(3600)).await;
    let apps = GithubApps::with_api(Arc::new(Identities), &address);
    let app = app(&format!("{address}/keys/app"));
    let error = apps.token(&app, "acme").await.expect_err("not installed");
    assert!(error.to_string().contains("'acme'"), "{error}");
}

#[test]
fn a_key_signs_with_its_current_or_a_given_version() {
    for (key, url) in [
        ("https://v/keys/a", "https://v/keys/a//sign"),
        ("https://v/keys/a/", "https://v/keys/a//sign"),
        ("https://v/keys/a/1", "https://v/keys/a/1/sign"),
    ] {
        assert_eq!(sign_url(key), url);
    }
}
