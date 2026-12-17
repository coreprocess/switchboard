//! Who gets in.

use std::time::{SystemTime, UNIX_EPOCH};

use aws_lc_rs::signature::KeyPair;
use axum::{Json, Router, http::StatusCode, routing::get};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use serde_json::{Value, json};
use switchboard_server::identity::Authenticator;

use crate::common::Server;

const TENANT: &str = "00000000-0000-0000-0000-000000000001";
const APP: &str = "00000000-0000-0000-0000-0000000000aa";

type Change = fn(&mut Value);

/// Stands in for Microsoft Entra ID.
struct Entra {
    key: aws_lc_rs::rsa::KeyPair,
    authority: String,
}

impl Entra {
    async fn start() -> Self {
        let key =
            aws_lc_rs::rsa::KeyPair::generate(aws_lc_rs::rsa::KeySize::Rsa2048).expect("a key");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port");
        let authority = format!("http://{}", listener.local_addr().expect("an address"));
        let encode = |bytes: &[u8]| BASE64_URL_SAFE_NO_PAD.encode(bytes);
        let public = key.public_key();
        let keys = json!({"keys": [{
            "kid": "k1", "kty": "RSA",
            "n": encode(public.modulus().big_endian_without_leading_zero()),
            "e": encode(public.exponent().big_endian_without_leading_zero()),
        }]});
        let metadata = json!({"jwks_uri": format!("{authority}/keys")});
        let app = Router::new()
            .route(
                &format!("/{TENANT}/v2.0/.well-known/openid-configuration"),
                get(move || async { Json(metadata) }),
            )
            .route("/keys", get(move || async { Json(keys) }));
        tokio::spawn(axum::serve(listener, app).into_future());
        Self { key, authority }
    }

    fn token(&self, change: impl FnOnce(&mut Value)) -> String {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("after 1970")
            .as_secs();
        let mut claims = json!({
            "aud": APP, "iss": format!("https://login.microsoftonline.com/{TENANT}/v2.0"), "tid": TENANT,
            "oid": "person", "name": "Ada", "nbf": now - 10, "exp": now + 600, "roles": ["Switchboard.User"],
        });
        change(&mut claims);
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some("k1".to_owned());
        let key =
            aws_lc_rs::encoding::AsDer::<aws_lc_rs::encoding::Pkcs8V1Der<'_>>::as_der(&self.key)
                .expect("the key as DER");
        let pem = format!(
            "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
            base64::prelude::BASE64_STANDARD.encode(key.as_ref())
        );
        let key = EncodingKey::from_rsa_pem(pem.as_bytes()).expect("a signing key");
        encode(&header, &claims, &key).expect("a token")
    }
}

async fn server(entra: &Entra) -> Server {
    let variables = [("ENTRA_TENANT_ID", TENANT), ("ENTRA_CLIENT_ID", APP)];
    Server::with(&variables, |sign_in| {
        Authenticator::with_authority(sign_in, &entra.authority).expect("set up")
    })
    .await
}

#[tokio::test]
async fn nothing_is_readable_without_a_sign_in() {
    let entra = Entra::start().await;
    let server = server(&entra).await;
    let document: Value =
        serde_json::from_str(&switchboard_server::openapi_json()).expect("the description");
    let mut checked = 0;
    for (path, item) in document["paths"].as_object().expect("paths") {
        for method in ["get", "post", "put", "delete"] {
            if item.get(method).is_none() || path == "/v1/sign_in_config" {
                continue;
            }
            let path = path.replace("{version}", "1").replace("{id}", "x_12345678");
            let (status, body) = server.call(&method.to_uppercase(), &path, None).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path}");
            assert_eq!(body["error"]["type"], "authentication_error");
            checked += 1;
        }
    }
    assert!(checked > 50, "{checked} routes");
    let config = server.ok("GET", "/v1/sign_in_config", None).await;
    assert_eq!(config["scope"], format!("{APP}/.default"));
}

#[tokio::test]
async fn wrong_tokens_are_refused() {
    let entra = Entra::start().await;
    let mut server = server(&entra).await;
    let wrong: [(&str, Change); 5] = [
        ("another app", |claims| claims["aud"] = json!("other")),
        ("another issuer", |claims| {
            claims["iss"] = json!("https://login.example.com");
        }),
        ("another tenant", |claims| claims["tid"] = json!("other")),
        ("an old token", |claims| claims["exp"] = json!(1_000_000)),
        ("no person", |claims| {
            claims.as_object_mut().expect("claims").remove("oid");
        }),
    ];
    for (what, change) in wrong {
        server.token = Some(entra.token(change));
        let (status, _) = server.call("GET", "/v1/me", None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{what}");
    }
    let other_key = Entra::start().await;
    server.token = Some(other_key.token(|_| {}));
    let (status, _) = server.call("GET", "/v1/me", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "another key");

    server.token = Some(entra.token(|claims| claims["roles"] = json!(["Reader"])));
    let (status, _) = server.call("GET", "/v1/me", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "no role");
}

#[tokio::test]
async fn users_work_with_sessions_and_admins_change_definitions() {
    let entra = Entra::start().await;
    let mut server = server(&entra).await;
    server.token = Some(entra.token(|claims| claims["roles"] = json!(["Switchboard.Admin"])));
    let deployment = server.deploy().await;

    server.token = Some(entra.token(|_| {}));
    let me = server.ok("GET", "/v1/me", None).await;
    assert_eq!((&me["name"], &me["role"]), (&json!("Ada"), &json!("user")));
    let agent = json!({"name": "mine", "model": {"id": "echo"}});
    let (status, body) = server.call("POST", "/v1/agents", Some(agent)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"]["type"], "permission_error");

    let start = json!({"deployment_id": deployment, "content": []});
    let session = server.ok("POST", "/v1/sessions", Some(start)).await;
    assert_eq!(session["metadata"]["created_by"], "Ada");
    let path = format!("/v1/sessions/{}", session["id"].as_str().expect("an ID"));
    let result =
        json!({"events": [{"type": "user.custom_tool_result", "custom_tool_use_id": "x"}]});
    let (status, _) = server
        .call("POST", &format!("{path}/events"), Some(result))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = server.call("DELETE", &path, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}
