//! The egress hook: puts credentials into requests that leave a sandbox.

use sha2::{Digest, Sha256};
use switchboard_core::{Result, vault::CredentialAuth};
use switchboard_db::credentials::Secret;
use switchboard_sandbox::hook::{self, HookRequest, HookResponse};

use crate::Engine;

/// What the database keeps of a hook's token.
pub(crate) fn token_hash(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

impl Engine {
    /// Answers the hook of the sandbox the token belongs to; nothing when there is no such sandbox.
    pub async fn answer_hook(
        &self,
        token: &str,
        request: &HookRequest,
    ) -> Result<Option<HookResponse>> {
        let Some(session) = self.db.session_by_hook_token(&token_hash(token)).await? else {
            return Ok(None);
        };
        let mut secrets = Vec::with_capacity(session.placeholders.len());
        for (placeholder, credential_id) in session.placeholders {
            let Some(credential) = self.db.credential(&credential_id).await? else {
                continue;
            };
            let CredentialAuth::EnvironmentVariable { allowed_hosts, .. } = credential.auth else {
                continue;
            };
            if let Some(Secret::Token { token }) = self.db.secret(&credential_id).await? {
                secrets.push(hook::Secret {
                    placeholder,
                    value: token,
                    hosts: allowed_hosts,
                });
            }
        }
        Ok(Some(hook::substitute(&request.request, &secrets)))
    }
}
