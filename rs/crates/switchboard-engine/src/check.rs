//! Trying out credentials that work without a secret, to see whether everything around them is set up.

use serde::Serialize;
use switchboard_core::{Error, credential::CredentialAuth};
use utoipa::ToSchema;

use crate::{Engine, github::Checked};

/// What a check of a credential did; only a GitHub App has something to tell.
#[derive(Debug, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct CredentialCheck {
    /// How many accounts GitHub lists for the app now, when the credential is for all of them. No token was asked
    /// for each of them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed_accounts: Option<usize>,
    /// The accounts a token was obtained for: those the credential names, or else the one whose token requests get
    /// that name no account.
    pub token_accounts: Vec<String>,
}

impl Engine {
    /// Gets tokens of a GitHub App, or opens a session with the MCP server that takes Switchboard's identity. The
    /// error says what is missing.
    pub async fn check_credential(&self, id: &str) -> Result<CredentialCheck, Error> {
        let credential = self.db.credential(id).await?;
        let credential = credential.ok_or_else(|| Error::not_found("the credential"))?;
        match &credential.auth {
            CredentialAuth::GithubApp(app) => {
                let checked = self.github.check(app).await;
                let Checked { installed, tokens } = checked.map_err(Error::invalid)?;
                Ok(CredentialCheck {
                    installed_accounts: installed,
                    token_accounts: tokens,
                })
            }
            CredentialAuth::AzureIdentity { mcp_server_url } => {
                let server = mcp_server_url.clone();
                let connection = self.mcp.connect(&server, Some(credential)).await;
                connection
                    .map(|_| CredentialCheck::default())
                    .map_err(|error| Error::invalid(error.to_string()))
            }
            CredentialAuth::StaticBearer { .. }
            | CredentialAuth::McpOauth { .. }
            | CredentialAuth::EnvironmentVariable { .. } => Err(Error::invalid(
                "only credentials without a secret can be checked",
            )),
        }
    }
}
