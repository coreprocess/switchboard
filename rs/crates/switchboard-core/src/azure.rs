//! The port to access tokens for Azure.

#[derive(Debug, Clone, thiserror::Error)]
#[error("no Azure access token: {0}")]
pub struct TokenError(pub String);

#[async_trait::async_trait]
pub trait TokenSource: Send + Sync {
    /// A valid token for the scope, for example `https://management.azure.com/.default`.
    async fn token(&self, scope: &str) -> Result<String, TokenError>;
}
