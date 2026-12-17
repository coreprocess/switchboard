//! Trying out credentials that work without a secret, to see whether everything around them is set up.

use switchboard_core::{Error, vault::CredentialAuth};

use crate::Engine;

impl Engine {
    /// Gets a token for each account of a GitHub App, or opens a session with the MCP server that takes Switchboard's
    /// identity. The error says what is missing.
    pub async fn check_credential(&self, id: &str) -> Result<(), Error> {
        let credential = self.db.credential(id).await?;
        let credential = credential.ok_or_else(|| Error::not_found("the credential"))?;
        match &credential.auth {
            CredentialAuth::GithubApp(app) => self.github.check(app).await.map_err(Error::invalid),
            CredentialAuth::AzureIdentity { mcp_server_url } => {
                let server = mcp_server_url.clone();
                let connection = self.mcp.connect_with(&server, Some(credential)).await;
                let connection = connection.map_err(|error| Error::invalid(error.to_string()))?;
                connection.close().await;
                Ok(())
            }
            CredentialAuth::StaticBearer { .. }
            | CredentialAuth::McpOauth { .. }
            | CredentialAuth::EnvironmentVariable { .. } => Err(Error::invalid(
                "only credentials without a secret can be checked",
            )),
        }
    }
}
