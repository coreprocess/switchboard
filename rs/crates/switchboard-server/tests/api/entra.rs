//! A stand-in for Microsoft Entra ID: its keys, its tokens, and the sign-in of the MCP server.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use aws_lc_rs::signature::KeyPair;
use axum::{
    Form, Json, Router,
    http::StatusCode,
    routing::{get, post},
};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub const TENANT: &str = "00000000-0000-0000-0000-000000000001";
pub const APP: &str = "00000000-0000-0000-0000-0000000000aa";
/// What the cluster gives the pod.
pub const CLUSTER_TOKEN: &str = "signed-by-the-cluster";

type Fields = HashMap<String, String>;

pub struct Entra {
    pub authority: String,
    pub person: Arc<Mutex<PersonAtEntra>>,
    key: Arc<aws_lc_rs::rsa::KeyPair>,
}

/// Who signs in, and how Entra answers for them.
#[derive(Default)]
pub struct PersonAtEntra {
    pub roles: Vec<&'static str>,
    pub is_blocked: bool,
    pub is_down: bool,
    /// The sign-in page's parameters, once the person went through it.
    asked: Fields,
    renewals: usize,
}

impl Entra {
    pub async fn start() -> Self {
        let key =
            aws_lc_rs::rsa::KeyPair::generate(aws_lc_rs::rsa::KeySize::Rsa2048).expect("a key");
        let key = Arc::new(key);
        let person = Arc::new(Mutex::new(PersonAtEntra {
            roles: vec!["Switchboard.User"],
            ..PersonAtEntra::default()
        }));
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
        let (signer, asked) = (Arc::clone(&key), Arc::clone(&person));
        let app = Router::new()
            .route(
                &format!("/{TENANT}/v2.0/.well-known/openid-configuration"),
                get(move || async { Json(metadata) }),
            )
            .route("/keys", get(move || async { Json(keys) }))
            .route(
                &format!("/{TENANT}/oauth2/v2.0/token"),
                post(async move |Form(form): Form<Fields>| {
                    asked.lock().expect("no panic").grant(&form, &signer)
                }),
            );
        tokio::spawn(axum::serve(listener, app).into_future());
        Self {
            authority,
            person,
            key,
        }
    }

    /// An access token for the API.
    pub fn token(&self, change: impl FnOnce(&mut Value)) -> String {
        let mut claims = claims(&["Switchboard.User"]);
        change(&mut claims);
        sign(&claims, &self.key)
    }

    /// The person signs in on the page the browser was sent to; returns the way back.
    pub fn sign_in(&self, page: &url::Url) -> String {
        let expected = format!("{}/{TENANT}/oauth2/v2.0/authorize", self.authority);
        assert_eq!(page.as_str().split('?').next(), Some(expected.as_str()));
        let asked: Fields = page.query_pairs().into_owned().collect();
        assert_eq!(asked["client_id"], APP);
        assert_eq!(asked["code_challenge_method"], "S256");
        let mut back = url::Url::parse(&asked["redirect_uri"]).expect("an address");
        back.query_pairs_mut()
            .append_pair("code", "entra-code")
            .append_pair("state", &asked["state"]);
        self.person.lock().expect("no panic").asked = asked;
        format!("{}?{}", back.path(), back.query().expect("a query"))
    }
}

impl PersonAtEntra {
    fn grant(&mut self, form: &Fields, key: &aws_lc_rs::rsa::KeyPair) -> (StatusCode, Json<Value>) {
        let refusal = |error: &str| {
            let body = json!({"error": error, "error_description": "AADSTS1: no\r\nTrace ID: 1"});
            (StatusCode::BAD_REQUEST, Json(body))
        };
        if self.is_down {
            return (StatusCode::SERVICE_UNAVAILABLE, Json(Value::Null));
        }
        let field = |name: &str| form.get(name).map(String::as_str).unwrap_or_default();
        let knows_client = field("client_id") == APP
            && field("client_assertion") == CLUSTER_TOKEN
            && field("client_assertion_type").ends_with("jwt-bearer")
            && form.get("client_secret").is_none();
        if !knows_client {
            return refusal("invalid_client");
        }
        let mut claims = claims(&self.roles);
        let is_granted = match field("grant_type") {
            "authorization_code" => {
                claims["nonce"] = json!(self.asked["nonce"]);
                let challenge = Sha256::digest(field("code_verifier"));
                field("code") == "entra-code"
                    && field("redirect_uri") == self.asked["redirect_uri"]
                    && BASE64_URL_SAFE_NO_PAD.encode(challenge) == self.asked["code_challenge"]
            }
            "refresh_token" => field("refresh_token") == format!("entra-{}", self.renewals),
            _ => false,
        };
        if !is_granted || self.is_blocked {
            return refusal("invalid_grant");
        }
        self.renewals += 1;
        let refresh_token = format!("entra-{}", self.renewals);
        let granted = json!({"id_token": sign(&claims, key), "refresh_token": refresh_token});
        (StatusCode::OK, Json(granted))
    }
}

fn claims(roles: &[&str]) -> Value {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("after 1970")
        .as_secs();
    json!({
        "aud": APP, "iss": format!("https://login.microsoftonline.com/{TENANT}/v2.0"), "tid": TENANT,
        "oid": "person", "name": "Ada", "nbf": now - 10, "exp": now + 600, "roles": roles,
    })
}

fn sign(claims: &Value, key: &aws_lc_rs::rsa::KeyPair) -> String {
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("k1".to_owned());
    let key = aws_lc_rs::encoding::AsDer::<aws_lc_rs::encoding::Pkcs8V1Der<'_>>::as_der(key)
        .expect("the key as DER");
    let pem = format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
        base64::prelude::BASE64_STANDARD.encode(key.as_ref())
    );
    let key = EncodingKey::from_rsa_pem(pem.as_bytes()).expect("a signing key");
    encode(&header, claims, &key).expect("a token")
}
