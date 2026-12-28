//! Credentials: what the agents of an environment use without ever seeing it.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::{
    Error, Result, Timestamp,
    environment::{host_matches, is_host_pattern},
};

/// What is public about a credential; its secret is stored encrypted and never returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CredentialAuth {
    /// A fixed token for an MCP server.
    StaticBearer { mcp_server_url: String },
    /// An OAuth sign-in to an MCP server; Switchboard refreshes the tokens.
    McpOauth { mcp_server_url: String },
    /// Switchboard's own identity in Microsoft Entra ID, for an MCP server that knows it: there is no secret. The
    /// installation's configuration names the servers that may get its tokens.
    AzureIdentity { mcp_server_url: String },
    /// A secret for scripts: the sandbox sees a placeholder in this variable, and the real value is put into
    /// request headers on the way to the allowed hosts.
    EnvironmentVariable {
        secret_name: String,
        allowed_hosts: Vec<String>,
    },
    /// A GitHub App, for scripts and for GitHub's MCP server.
    GithubApp(GithubApp),
}

/// The hosts that get a GitHub App's tokens.
pub const GITHUB_HOSTS: [&str; 2] = ["github.com", "api.github.com"];

/// A GitHub App whose private key is in Azure Key Vault, which signs for Switchboard: there is no secret to enter.
/// Scripts see a placeholder in the variable, and each request to GitHub gets a token for the account it is about.
/// The credential is for the accounts it names, or, with `all_accounts`, for every account the app is installed for.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
pub struct GithubApp {
    /// The client ID of the app.
    pub app_client_id: String,
    /// The app's key: `https://<vault>.vault.azure.net/keys/<name>`, with a version or without.
    pub key_url: String,
    /// The client ID of the managed identity that may sign with the key; Switchboard's own identity when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_client_id: Option<String>,
    /// The organisations and users the app is installed for. Requests that name no account of the credential get a
    /// token for the first one. May be empty with `all_accounts` only; such requests then get a token for the account
    /// the app has been installed for the longest.
    pub accounts: Vec<String>,
    /// Whether the credential is for every account the app is installed for, also those it is installed for later:
    /// Switchboard asks GitHub for them. Without it, only `accounts` count. Whoever can install the app joins such a
    /// credential, so it is for apps whose installations the operator controls.
    #[serde(default)]
    pub all_accounts: bool,
    /// The environment variable scripts find the placeholder in.
    pub secret_name: String,
    /// The MCP server that gets the app's tokens, too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_server_url: Option<String>,
}

impl GithubApp {
    /// The account as it is written here, if the credential names it; GitHub ignores the case of names.
    pub fn account(&self, name: &str) -> Option<&str> {
        self.accounts
            .iter()
            .find(|account| account.eq_ignore_ascii_case(name))
            .map(String::as_str)
    }

    /// The account of requests that name none of the credential's, if the credential names it.
    pub fn first_account(&self) -> Option<&str> {
        self.accounts.first().map(String::as_str)
    }

    fn validate(&self) -> Result<()> {
        if !is_id(&self.app_client_id) {
            return Err(Error::invalid(
                "app_client_id: the client ID GitHub shows for the app",
            ));
        }
        if !is_key_url(&self.key_url) {
            return Err(Error::invalid(
                "key_url: https://<vault>.vault.azure.net/keys/<name>",
            ));
        }
        if self
            .identity_client_id
            .as_deref()
            .is_some_and(|id| !is_id(id))
        {
            return Err(Error::invalid(
                "identity_client_id: the client ID of a managed identity",
            ));
        }
        if self.accounts.is_empty() && !self.all_accounts {
            return Err(Error::invalid(
                "accounts: name the organisations or users the app is installed for, or switch on all_accounts",
            ));
        }
        if let Some(bad) = self
            .accounts
            .iter()
            .find(|account| !is_account_name(account))
        {
            return Err(Error::invalid(format!(
                "accounts: '{bad}' is not the name of an account"
            )));
        }
        check_variable(&self.secret_name)?;
        self.mcp_server_url.as_deref().map_or(Ok(()), check_server)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CredentialStatus {
    /// Usable.
    Active,
    /// Without a secret yet, or the service refused it: whoever configures the workspace has to enter it or sign in
    /// again.
    NeedsAttention,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Credential {
    pub id: String,
    /// The environment whose agents use it.
    pub environment_id: String,
    pub display_name: String,
    pub auth: CredentialAuth,
    /// Counts the changes of name and hosts; a change names the one it is based on.
    pub revision: i32,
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

impl CredentialAuth {
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::StaticBearer { mcp_server_url }
            | Self::McpOauth { mcp_server_url }
            | Self::AzureIdentity { mcp_server_url } => check_server(mcp_server_url)?,
            Self::GithubApp(app) => app.validate()?,
            Self::EnvironmentVariable {
                secret_name,
                allowed_hosts,
            } => {
                check_variable(secret_name)?;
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
            Self::StaticBearer { mcp_server_url }
            | Self::McpOauth { mcp_server_url }
            | Self::AzureIdentity { mcp_server_url } => Some(mcp_server_url),
            Self::EnvironmentVariable { .. } => None,
            Self::GithubApp(app) => app.mcp_server_url.as_deref(),
        }
    }

    /// Whether a secret would reach hosts that it was not entered for: some that `before` did not name.
    pub fn adds_hosts_to(&self, before: &Self) -> bool {
        let (
            Self::EnvironmentVariable { allowed_hosts, .. },
            Self::EnvironmentVariable {
                allowed_hosts: known,
                ..
            },
        ) = (self, before)
        else {
            return false;
        };
        let is_known = |host: &String| known.iter().any(|pattern| host_matches(pattern, host));
        !allowed_hosts.iter().all(is_known)
    }

    /// Whether somebody has to enter a secret or sign in before the credential works.
    pub const fn needs_secret(&self) -> bool {
        !matches!(self, Self::GithubApp(_) | Self::AzureIdentity { .. })
    }
}

/// Whether two addresses name the same MCP server: a trailing slash makes no difference.
pub fn is_same_server(left: &str, right: &str) -> bool {
    server_key(left) == server_key(right)
}

/// The address under which something is kept for an MCP server: the same for all addresses that name the same server.
pub fn server_key(url: &str) -> &str {
    url.trim_end_matches('/')
}

fn check_server(url: &str) -> Result<()> {
    let url = url::Url::parse(url).map_err(|_| Error::invalid("mcp_server_url: not a URL"))?;
    if !matches!(url.scheme(), "https" | "http") {
        return Err(Error::invalid("mcp_server_url: not a web address"));
    }
    Ok(())
}

fn check_variable(name: &str) -> Result<()> {
    if is_variable_name(name) {
        return Ok(());
    }
    Err(Error::invalid(
        "secret_name: letters, digits and '_', not starting with a digit",
    ))
}

fn is_id(text: &str) -> bool {
    let is_part = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.');
    (1..=100).contains(&text.len()) && text.bytes().all(is_part)
}

/// Whether the text can be the name of an organisation or a user on GitHub. What GitHub says is checked with it,
/// too, before it is used or shown.
pub fn is_account_name(text: &str) -> bool {
    let is_part = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
    (1..=100).contains(&text.len()) && text.bytes().all(is_part)
}

/// Whether the address is that of a key in Azure Key Vault. No other host may get a token for Key Vault.
fn is_key_url(text: &str) -> bool {
    let Some((host, path)) = text
        .strip_prefix("https://")
        .and_then(|rest| rest.split_once('/'))
    else {
        return false;
    };
    let is_name = |name: &str| {
        !name.is_empty()
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    };
    let is_vault = host.strip_suffix(".vault.azure.net").is_some_and(is_name);
    let mut parts = path.trim_end_matches('/').split('/');
    is_vault
        && parts.next() == Some("keys")
        && parts.next().is_some_and(is_name)
        && parts.next().is_none_or(is_name)
        && parts.next().is_none()
}

fn is_variable_name(name: &str) -> bool {
    (1..=100).contains(&name.len())
        && !name.starts_with(|first: char| first.is_ascii_digit())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn app(change: impl FnOnce(&mut Value)) -> Result<()> {
        let mut auth = json!({
            "type": "github_app", "app_client_id": "Iv1.0000000000000000",
            "key_url": "https://example.vault.azure.net/keys/app",
            "identity_client_id": "00000000-0000-0000-0000-000000000000",
            "accounts": ["acme", "acme-labs"], "secret_name": "GITHUB_TOKEN",
        });
        change(&mut auth);
        serde_json::from_value::<CredentialAuth>(auth)
            .expect("the right shape")
            .validate()
    }

    #[test]
    fn a_github_app_signs_in_key_vault_only() {
        assert!(app(|_| ()).is_ok());
        let versioned = "https://example.vault.azure.net/keys/app/0123abc";
        assert!(app(|auth| auth["key_url"] = json!(versioned)).is_ok());
        for bad in [
            "http://example.vault.azure.net/keys/app",
            "https://example.com/keys/app",
            "https://example.com/.vault.azure.net/keys/app",
            "https://example.com#.vault.azure.net/keys/app",
            "https://user@example.vault.azure.net/keys/app",
            "https://example.vault.azure.net/secrets/app",
            "https://example.vault.azure.net/keys/app/1/sign",
            "https://example.vault.azure.net/keys/app?x=1",
        ] {
            assert!(app(|auth| auth["key_url"] = json!(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_secret_is_known_to_the_hosts_it_was_entered_for() {
        let hosts = |hosts: &[&str]| CredentialAuth::EnvironmentVariable {
            secret_name: "TOKEN".to_owned(),
            allowed_hosts: hosts.iter().map(|&host| host.to_owned()).collect(),
        };
        let before = hosts(&["api.example.com", "*.example.org"]);
        for known in [
            &["API.example.com"][..],
            &["*.example.org", "api.example.com"],
            &["a.example.org", "*.b.example.org"],
        ] {
            assert!(!hosts(known).adds_hosts_to(&before), "{known:?}");
        }
        for new in ["example.org", "*.example.com", "other.example.com"] {
            let added = hosts(&["api.example.com", new]);
            assert!(added.adds_hosts_to(&before), "{new}");
        }
    }

    #[test]
    fn a_github_app_has_accounts() {
        for bad in [json!([]), json!(["a/b"]), json!([""])] {
            assert!(app(|auth| auth["accounts"] = bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_github_app_for_all_accounts_needs_no_list() {
        let all = |accounts: Value| {
            app(|auth| {
                auth["accounts"] = accounts;
                auth["all_accounts"] = json!(true);
            })
        };
        assert!(all(json!([])).is_ok());
        assert!(all(json!(["acme"])).is_ok());
        assert!(all(json!(["a/b"])).is_err());
        // an empty list alone never means all accounts
        assert!(
            app(|auth| {
                auth["accounts"] = json!([]);
                auth["all_accounts"] = json!(false);
            })
            .is_err()
        );
        let stored = json!({
            "type": "github_app", "app_client_id": "Iv1.0000000000000000",
            "key_url": "https://example.vault.azure.net/keys/app",
            "accounts": ["acme"], "secret_name": "GITHUB_TOKEN",
        });
        let CredentialAuth::GithubApp(app) =
            serde_json::from_value(stored).expect("the right shape")
        else {
            panic!("another kind");
        };
        assert!(!app.all_accounts, "what was stored before stays as it was");
    }
}
