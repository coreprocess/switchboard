//! Tokens as the Bot Framework signs them, with a key made here.

use std::sync::LazyLock;

use aws_lc_rs::{
    rand::SystemRandom,
    rsa::{KeyPair, KeySize},
    signature::{KeyPair as _, RSA_PKCS1_SHA256},
};
use base64::{Engine as _, prelude::BASE64_URL_SAFE_NO_PAD};
use serde_json::{Value, json};

use crate::{moment::system_now, tests::support::APP_ID};

pub const KEY_ID: &str = "key-1";

pub struct Signer(KeyPair);

/// Microsoft's key, as far as the tests are concerned.
pub static MICROSOFT: LazyLock<Signer> = LazyLock::new(Signer::new);

fn part(value: &Value) -> String {
    BASE64_URL_SAFE_NO_PAD.encode(value.to_string())
}

/// What the Bot Framework claims about an activity from this service URL.
pub fn claims(service_url: &str) -> Value {
    let now = system_now().unix_timestamp();
    json!({
        "iss": "https://api.botframework.com",
        "aud": APP_ID,
        "nbf": now - 60,
        "exp": now + 3_600,
        "serviceurl": service_url,
    })
}

impl Signer {
    pub fn new() -> Self {
        Self(KeyPair::generate(KeySize::Rsa2048).expect("a key"))
    }

    /// The public key as it is published.
    pub fn published(&self, id: &str, endorsements: &[&str]) -> Value {
        let key = self.0.public_key();
        let encoded = |bytes: &[u8]| BASE64_URL_SAFE_NO_PAD.encode(bytes);
        json!({
            "kty": "RSA",
            "use": "sig",
            "kid": id,
            "n": encoded(key.modulus().big_endian_without_leading_zero()),
            "e": encoded(key.exponent().big_endian_without_leading_zero()),
            "endorsements": endorsements,
        })
    }

    pub fn token(&self, header: &Value, claims: &Value) -> String {
        let signed = format!("{}.{}", part(header), part(claims));
        let mut signature = vec![0; self.0.public_modulus_len()];
        self.0
            .sign(
                &RSA_PKCS1_SHA256,
                &SystemRandom::new(),
                signed.as_bytes(),
                &mut signature,
            )
            .expect("signed");
        format!("{signed}.{}", BASE64_URL_SAFE_NO_PAD.encode(signature))
    }

    /// The header of a request with a token of this key.
    pub fn bearer(&self, key_id: &str, claims: &Value) -> String {
        let header = json!({ "alg": "RS256", "typ": "JWT", "kid": key_id });
        format!("Bearer {}", self.token(&header, claims))
    }
}
