//! Vaults: credentials sessions use without ever seeing them.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::{Error, Result, Timestamp, environment::is_host_pattern};

/// What is public about a credential; its secret is stored encrypted and never returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CredentialAuth {
    /// A fixed token for an MCP server.
    StaticBearer { mcp_server_url: String },
    /// An OAuth sign-in to an MCP server; Switchboard refreshes the tokens.
    McpOauth { mcp_server_url: String },
    /// A secret for scripts: the sandbox sees a placeholder in this variable, and the real value is put into
    /// request headers on the way to the allowed hosts.
    EnvironmentVariable {
        secret_name: String,
        allowed_hosts: Vec<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CredentialStatus {
    /// Usable.
    Active,
    /// Without a secret yet, or the service refused it: an admin has to enter it or sign in again.
    NeedsAttention,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Credential {
    pub id: String,
    pub vault_id: String,
    pub display_name: String,
    pub auth: CredentialAuth,
    pub status: CredentialStatus,
    /// Why it needs attention.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_reason: Option<String>,
    /// When the current access token ends (OAuth).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Vault {
    pub id: String,
    pub display_name: String,
    #[serde(default)]
    pub metadata: BTreeMap<String, String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<Timestamp>,
}

impl CredentialAuth {
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::StaticBearer { mcp_server_url } | Self::McpOauth { mcp_server_url } => {
                let url = url::Url::parse(mcp_server_url)
                    .map_err(|_| Error::invalid("mcp_server_url: not a URL"))?;
                if !matches!(url.scheme(), "https" | "http") {
                    return Err(Error::invalid("mcp_server_url: not a web address"));
                }
            }
            Self::EnvironmentVariable {
                secret_name,
                allowed_hosts,
            } => {
                if !is_variable_name(secret_name) {
                    return Err(Error::invalid(
                        "secret_name: letters, digits and '_', not starting with a digit",
                    ));
                }
                if allowed_hosts.is_empty() {
                    return Err(Error::invalid(
                        "allowed_hosts: name the hosts that may receive the secret",
                    ));
                }
                if let Some(bad) = allowed_hosts.iter().find(|host| !is_host_pattern(host)) {
                    return Err(Error::invalid(format!(
                        "allowed_hosts: '{bad}' is not a host name"
                    )));
                }
            }
        }
        Ok(())
    }

    pub fn mcp_server_url(&self) -> Option<&str> {
        match self {
            Self::StaticBearer { mcp_server_url } | Self::McpOauth { mcp_server_url } => {
                Some(mcp_server_url)
            }
            Self::EnvironmentVariable { .. } => None,
        }
    }
}

fn is_variable_name(name: &str) -> bool {
    (1..=100).contains(&name.len())
        && !name.starts_with(|first: char| first.is_ascii_digit())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}
