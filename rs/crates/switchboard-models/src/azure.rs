//! Access tokens for Azure: the pod's workload identity, or the developer's Azure CLI.

mod cache;
mod cli;
mod workload;

use std::{sync::Arc, time::SystemTime};

use async_trait::async_trait;
use switchboard_core::azure::{TokenError, TokenSource};

use self::{cache::CachedTokens, cli::AzureCli, workload::WorkloadIdentity};

/// A token and the moment it stops working. It has no `Debug`, so that it cannot end up in a log.
#[derive(Clone)]
struct AccessToken {
    secret: String,
    expires_at: SystemTime,
}

/// Where new tokens come from; [`CachedTokens`] decides when one is needed.
#[async_trait]
trait TokenIssuer: Send + Sync + 'static {
    /// `identity` is the client ID of another identity than the issuer's own.
    async fn issue(&self, identity: Option<&str>, scope: &str) -> Result<AccessToken, TokenError>;
}

/// The token source this process can use: workload identity inside a cluster, otherwise the Azure CLI.
///
/// The CLI takes tokens from the tenant of `AZURE_SUBSCRIPTION_ID`, or of the first resource in `MODEL_RESOURCES`:
/// the developer's default subscription may belong to another tenant, whose tokens the resources refuse.
pub fn from_env() -> Result<Arc<dyn TokenSource>, TokenError> {
    from_variables(|name| std::env::var(name).ok())
}

fn from_variables(
    variable: impl Fn(&str) -> Option<String>,
) -> Result<Arc<dyn TokenSource>, TokenError> {
    let variable = |name: &str| variable(name).filter(|value| !value.trim().is_empty());
    if let Some(token_file) = variable("AZURE_FEDERATED_TOKEN_FILE") {
        let required = |name: &str| {
            variable(name).ok_or_else(|| {
                TokenError(format!(
                    "AZURE_FEDERATED_TOKEN_FILE is set, but {name} is not"
                ))
            })
        };
        let identity = WorkloadIdentity::new(
            &required("AZURE_TENANT_ID")?,
            required("AZURE_CLIENT_ID")?,
            token_file.into(),
            variable("AZURE_AUTHORITY_HOST").as_deref(),
        )?;
        return Ok(Arc::new(CachedTokens::new(identity)));
    }
    let subscription = variable("AZURE_SUBSCRIPTION_ID")
        .or_else(|| variable("MODEL_RESOURCES").and_then(|ids| subscription_of(&ids)));
    Ok(Arc::new(CachedTokens::new(AzureCli::new(subscription))))
}

/// The subscription of the first ARM ID in the text.
fn subscription_of(resource_ids: &str) -> Option<String> {
    let mut segments = resource_ids.trim().split(['/', ',']).skip(1);
    let is_subscription = segments
        .next()
        .is_some_and(|segment| segment.eq_ignore_ascii_case("subscriptions"));
    is_subscription
        .then(|| segments.next())
        .flatten()
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_subscription_comes_from_the_first_resource() {
        let ids = "/subscriptions/00000000-0000-0000-0000-000000000000/resourceGroups/rg, /subscriptions/other";
        assert_eq!(
            subscription_of(ids).as_deref(),
            Some("00000000-0000-0000-0000-000000000000")
        );
        assert_eq!(subscription_of("my-resource"), None);
    }

    #[test]
    fn an_incomplete_workload_identity_is_an_error() {
        let source = from_variables(|name| {
            (name == "AZURE_FEDERATED_TOKEN_FILE").then(|| "/var/run/token".to_owned())
        });
        let error = source.err().expect("an error");
        assert!(error.0.contains("AZURE_TENANT_ID"), "{error}");
    }
}
