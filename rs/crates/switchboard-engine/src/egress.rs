//! The egress hook: puts credentials into requests that leave a sandbox.

use sha2::{Digest, Sha256};
use switchboard_core::{
    Result,
    credential::{CredentialAuth, GITHUB_HOSTS, GithubApp},
};
use switchboard_db::credentials::Secret;
use switchboard_sandbox::hook::{self, HookRequest, HookResponse, OutboundRequest};

use crate::{
    Engine,
    github::{self, GithubError},
};

/// What the database keeps of a hook's token.
pub(crate) fn token_hash(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Why a script cannot choose this account.
fn not_for(app: &GithubApp, name: &str) -> String {
    if app.all_accounts {
        return format!("the app is not installed for '{name}'");
    }
    format!(
        "the credential is for {}, not for '{name}'",
        app.accounts.join(", ")
    )
}

impl Engine {
    /// Answers the hook of the sandbox the token belongs to; nothing when there is no such sandbox.
    pub async fn answer_hook(
        &self,
        token: &str,
        request: &HookRequest,
    ) -> Result<Option<HookResponse>> {
        let Some(sandbox) = self.db.sandbox_by_hook_token(&token_hash(token)).await? else {
            return Ok(None);
        };
        let mut secrets = Vec::with_capacity(sandbox.placeholders.len());
        for (placeholder, credential_id) in sandbox.placeholders {
            let Some(credential) = self.db.credential(&credential_id).await? else {
                continue;
            };
            match &credential.auth {
                CredentialAuth::EnvironmentVariable { allowed_hosts, .. } => {
                    if let Some(Secret::Token { token }) = self.db.secret(&credential_id).await? {
                        secrets.push(hook::Secret {
                            placeholder,
                            value: token,
                            hosts: allowed_hosts.clone(),
                        });
                    }
                }
                CredentialAuth::GithubApp(app) => {
                    match self.github_secret(app, &request.request, placeholder).await {
                        Ok(secret) => secrets.extend(secret),
                        Err(reason) => {
                            tracing::warn!(
                                agent = sandbox.agent_id,
                                credential = credential_id,
                                reason,
                                "a request to GitHub got no token"
                            );
                            return Ok(Some(hook::deny(reason)));
                        }
                    }
                }
                CredentialAuth::StaticBearer { .. }
                | CredentialAuth::McpOauth { .. }
                | CredentialAuth::AzureIdentity { .. } => {}
            }
        }
        Ok(Some(hook::substitute(&request.request, &secrets)))
    }

    /// The token of a GitHub App for this request, when the request asks for one.
    async fn github_secret(
        &self,
        app: &GithubApp,
        request: &OutboundRequest,
        placeholder: String,
    ) -> std::result::Result<Option<hook::Secret>, String> {
        let Some(mention) = hook::mention(request, &placeholder, &GITHUB_HOSTS) else {
            return Ok(None);
        };
        let failed = |error: GithubError| error.to_string();
        let (placeholder, account) = match mention.choice {
            Some(name) => {
                let known = self.github.known_account(app, &name).await;
                let account = known.map_err(failed)?.ok_or_else(|| not_for(app, &name))?;
                (format!("{placeholder}.{name}"), account)
            }
            None => {
                let named = github::in_request(&request.host, &request.path);
                let account = self.github.account_for(app, named.as_deref()).await;
                (placeholder, account.map_err(failed)?)
            }
        };
        let token = self.github.token(app, &account).await;
        Ok(Some(hook::Secret {
            placeholder,
            value: token.map_err(failed)?,
            hosts: GITHUB_HOSTS.map(str::to_owned).into(),
        }))
    }
}
