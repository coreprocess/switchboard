//! Encryption of secrets at rest: AES-256-GCM, each value bound to the record it belongs to.

use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use switchboard_core::{Error, Result};

const KEY_BYTES: usize = 32;
const NONCE_BYTES: usize = 12;

#[derive(Clone)]
pub struct Cipher {
    key: [u8; KEY_BYTES],
    aes: Aes256Gcm,
}

impl Cipher {
    /// `key`: 32 bytes in base64 (`openssl rand -base64 32`).
    pub fn from_base64(key: &str) -> Result<Self> {
        let bytes = STANDARD
            .decode(key.trim())
            .map_err(|_| Error::invalid("MASTER_KEY is not base64"))?;
        let key = <[u8; KEY_BYTES]>::try_from(bytes)
            .map_err(|_| Error::invalid("MASTER_KEY must be 32 bytes in base64"))?;
        Ok(Self::new(key))
    }

    fn new(key: [u8; KEY_BYTES]) -> Self {
        Self {
            aes: Aes256Gcm::new(&key.into()),
            key,
        }
    }

    /// A cipher with a key of its own. What is encrypted for anyone who asks must not wear out the key of the
    /// credentials: random nonces are safe only for a limited number of values.
    #[must_use]
    pub fn derive(&self, purpose: &str) -> Self {
        let key = Sha256::new()
            .chain_update(self.key)
            .chain_update(purpose)
            .finalize();
        Self::new(key.into())
    }

    /// Encrypts a value for the record named by `owner`; only the same owner can read it back, so a value copied
    /// to another record is useless.
    pub fn seal<T: Serialize>(&self, owner: &str, value: &T) -> Result<Vec<u8>> {
        let plain = serde_json::to_vec(value).map_err(Error::internal)?;
        let mut nonce = [0_u8; NONCE_BYTES];
        getrandom::fill(&mut nonce).map_err(|error| Error::internal(error.to_string()))?;
        let sealed = self
            .aes
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &plain,
                    aad: owner.as_bytes(),
                },
            )
            .map_err(|_| Error::internal("a secret could not be encrypted"))?;
        Ok([nonce.as_slice(), &sealed].concat())
    }

    pub fn open<T: DeserializeOwned>(&self, owner: &str, sealed: &[u8]) -> Result<T> {
        let (nonce, body) = sealed
            .split_at_checked(NONCE_BYTES)
            .ok_or_else(|| Error::internal("a stored secret is damaged"))?;
        let plain = self
            .aes
            .decrypt(
                Nonce::from_slice(nonce),
                Payload {
                    msg: body,
                    aad: owner.as_bytes(),
                },
            )
            .map_err(|_| {
                Error::internal("a stored secret cannot be read: is MASTER_KEY the right one?")
            })?;
        // the cause could quote the secret
        serde_json::from_slice(&plain)
            .map_err(|_| Error::internal("a stored secret has an unknown form"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cipher(byte: u8) -> Cipher {
        Cipher::from_base64(&STANDARD.encode([byte; 32])).expect("a key")
    }

    #[test]
    fn only_the_owner_and_the_key_open_a_secret() {
        let sealed = cipher(1).seal("cred_a", &"token").expect("sealed");
        assert!(!sealed.windows(5).any(|window| window == b"token"));
        assert_eq!(
            cipher(1).open::<String>("cred_a", &sealed).expect("opened"),
            "token"
        );
        assert!(cipher(1).open::<String>("cred_b", &sealed).is_err());
        assert!(cipher(2).open::<String>("cred_a", &sealed).is_err());
        assert!(cipher(1).open::<String>("cred_a", &sealed[..5]).is_err());
    }

    #[test]
    fn a_derived_key_opens_only_its_own() {
        let letters = cipher(1).derive("letters");
        let sealed = letters.seal("a", &"text").expect("sealed");
        let same = cipher(1).derive("letters");
        assert_eq!(same.open::<String>("a", &sealed).expect("opened"), "text");
        for other in [cipher(1), cipher(1).derive("other"), cipher(2)] {
            assert!(other.open::<String>("a", &sealed).is_err());
        }
    }

    #[test]
    fn keys_have_32_bytes() {
        assert!(Cipher::from_base64("c2hvcnQ=").is_err());
        assert!(Cipher::from_base64("not base64!").is_err());
    }
}
