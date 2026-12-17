//! The port to access tokens for Azure.

#[derive(Debug, Clone, thiserror::Error)]
#[error("no Azure access token: {0}")]
pub struct TokenError(pub String);

#[async_trait::async_trait]
pub trait TokenSource: Send + Sync {
    /// A valid token for the scope, for example `https://management.azure.com/.default`.
    async fn token(&self, scope: &str) -> Result<String, TokenError>;

    /// The same for another managed identity that trusts this process, named by its client ID. Sources that stand for
    /// one person, like a developer's Azure CLI, answer with a token of that person.
    async fn token_as(&self, _identity: &str, scope: &str) -> Result<String, TokenError> {
        self.token(scope).await
    }
}
