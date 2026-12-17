//! Tokens of the person signed in with the Azure CLI, for development.

use std::{
    process::Stdio,
    time::{Duration, SystemTime},
};

use async_trait::async_trait;
use serde::Deserialize;
use switchboard_core::azure::TokenError;
use tokio::process::Command;

use super::{AccessToken, TokenIssuer};

const TIMEOUT: Duration = Duration::from_secs(30);

pub(super) struct AzureCli {
    subscription: Option<String>,
}

impl AzureCli {
    pub(super) const fn new(subscription: Option<String>) -> Self {
        Self { subscription }
    }
}

#[derive(Deserialize)]
struct CliToken {
    #[serde(rename = "accessToken")]
    access_token: String,
    /// Seconds since 1970. `expiresOn`, the older field, is a local time without a zone.
    expires_on: u64,
}

#[async_trait]
impl TokenIssuer for AzureCli {
    /// A person has no other identities: the token is theirs.
    async fn issue(&self, _identity: Option<&str>, scope: &str) -> Result<AccessToken, TokenError> {
        let mut command = Command::new("az");
        command
            .args(["account", "get-access-token", "--output", "json"])
            .args(["--scope", scope])
            .stdin(Stdio::null())
            .kill_on_drop(true);
        if let Some(subscription) = &self.subscription {
            command.args(["--subscription", subscription]);
        }
        let output = tokio::time::timeout(TIMEOUT, command.output())
            .await
            .map_err(|_| TokenError("the Azure CLI did not answer".into()))?
            .map_err(|error| TokenError(format!("cannot run the Azure CLI: {error}")))?;
        if !output.status.success() {
            let message = String::from_utf8_lossy(&output.stderr);
            return Err(TokenError(format!("Azure CLI: {}", message.trim())));
        }
        parse(&output.stdout)
    }
}

fn parse(output: &[u8]) -> Result<AccessToken, TokenError> {
    let token: CliToken = serde_json::from_slice(output)
        // The error's text could quote the output, which holds the token.
        .map_err(|_| TokenError("the Azure CLI printed no token".into()))?;
    Ok(AccessToken {
        secret: token.access_token,
        expires_at: SystemTime::UNIX_EPOCH + Duration::from_secs(token.expires_on),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_output_of_the_cli() {
        let output = br#"{"accessToken": "invented", "expiresOn": "2026-01-01 01:00:00.000000",
            "expires_on": 1767225600, "subscription": "s", "tenant": "t", "tokenType": "Bearer"}"#;
        let token = parse(output).expect("a token");
        assert_eq!(token.secret, "invented");
        assert_eq!(
            token.expires_at,
            SystemTime::UNIX_EPOCH + Duration::from_secs(1_767_225_600)
        );
    }

    #[test]
    fn unreadable_output_is_not_quoted() {
        let error = parse(br#"{"accessToken": "invented"}"#)
            .err()
            .expect("an error");
        assert!(!error.0.contains("invented"));
    }
}
