//! Access tokens for MCP servers, refreshed when their time is over.

use std::time::Duration;

use switchboard_core::{
    Timestamp,
    vault::{Credential, CredentialAuth, GithubApp},
};
use switchboard_db::credentials::{OauthSecret, Secret};
use time::OffsetDateTime;

use super::{McpError, McpHttp, oauth::RefreshError};

/// A token that ends within this time is refreshed first.
const MARGIN: Duration = Duration::from_secs(90);

impl McpHttp {
    /// A token that is valid now. `account` is the one the call is about, for a GitHub App.
    pub(super) async fn bearer(
        &self,
        credential: &Credential,
        account: Option<&str>,
    ) -> Result<String, McpError> {
        if let CredentialAuth::GithubApp(app) = &credential.auth {
            return self.github_token(credential, app, account, None).await;
        }
        match self.secret(credential).await? {
            Secret::Token { token } => Ok(token),
            Secret::Oauth(oauth) if is_fresh(&oauth) => Ok(oauth.access_token),
            Secret::Oauth(oauth) => self.refreshed(credential, &oauth.access_token).await,
        }
    }

    /// Another token than the one a server has just refused.
    pub(super) async fn renewed_bearer(
        &self,
        credential: &Credential,
        account: Option<&str>,
        refused: &str,
    ) -> Result<String, McpError> {
        if let CredentialAuth::GithubApp(app) = &credential.auth {
            let refused = Some(refused);
            return self.github_token(credential, app, account, refused).await;
        }
        match self.secret(credential).await? {
            Secret::Token { .. } => {
                Err(needs_attention(credential, "the server refuses the token"))
            }
            Secret::Oauth(_) => self.refreshed(credential, refused).await,
        }
    }

    async fn github_token(
        &self,
        credential: &Credential,
        app: &GithubApp,
        account: Option<&str>,
        refused: Option<&str>,
    ) -> Result<String, McpError> {
        let account = account.unwrap_or_else(|| app.first_account());
        let token = self.github.other_token(app, account, refused).await;
        token.map_err(|error| {
            McpError::Unauthorized(format!(
                "the credential '{}' does not work: {error}",
                credential.display_name
            ))
        })
    }

    async fn secret(&self, credential: &Credential) -> Result<Secret, McpError> {
        self.db
            .secret(&credential.id)
            .await
            .map_err(failed)?
            .ok_or_else(|| needs_attention(credential, "nobody has signed in yet"))
    }

    /// Refreshes the tokens, unless someone else has done so since `old` was read. A task of its own does it: a refresh
    /// token is valid once, so its successor has to be stored also when the caller is cancelled.
    async fn refreshed(&self, credential: &Credential, old: &str) -> Result<String, McpError> {
        let (client, credential, old) = (self.clone(), credential.clone(), old.to_owned());
        tokio::spawn(async move { client.refresh_now(&credential, &old).await })
            .await
            .map_err(|error| McpError::Failed(error.to_string()))?
    }

    async fn refresh_now(&self, credential: &Credential, old: &str) -> Result<String, McpError> {
        let mut locked = self
            .db
            .lock_credential(&credential.id)
            .await
            .map_err(failed)?;
        let Some(Secret::Oauth(current)) = locked.secret.take() else {
            return Err(needs_attention(credential, "nobody has signed in yet"));
        };
        if current.access_token != old && is_fresh(&current) {
            return Ok(current.access_token);
        }
        match self.refresh(&current).await {
            Ok(renewed) => {
                let token = renewed.access_token.clone();
                locked.secret = Some(Secret::Oauth(renewed));
                locked.store().await.map_err(failed)?;
                Ok(token)
            }
            Err(RefreshError::Refused(reason)) => {
                locked.fail(&reason).await.map_err(failed)?;
                Err(needs_attention(credential, &reason))
            }
            Err(RefreshError::Failed(reason)) => Err(McpError::Failed(reason)),
        }
    }
}

fn is_fresh(oauth: &OauthSecret) -> bool {
    oauth.expires_at.is_none_or(|end| {
        OffsetDateTime::from(end) - OffsetDateTime::from(Timestamp::now()) > MARGIN
    })
}

fn needs_attention(credential: &Credential, reason: &str) -> McpError {
    McpError::Unauthorized(format!(
        "the credential '{}' has to be renewed by an admin: {reason}",
        credential.display_name
    ))
}

fn failed(error: switchboard_core::Error) -> McpError {
    McpError::Failed(error.to_string())
}
