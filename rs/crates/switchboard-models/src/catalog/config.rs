//! The settings `MODEL_RESOURCES` and `MODEL_CATALOG`.

use serde::Deserialize;
use switchboard_core::{
    model::{ModelInfo, Price, Processing, Provider},
    money::Usd,
};
use url::Url;

use super::{Deployment, Identity, azure::default_endpoint, tariff::Tariff};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    #[error("MODEL_RESOURCES: '{0}' is not the ID of an Azure AI resource")]
    ResourceId(String),
    #[error("MODEL_CATALOG: {0}")]
    Catalog(String),
}

/// Which models there are.
#[derive(Debug, Default)]
pub struct CatalogConfig {
    pub(super) resources: Vec<ResourceId>,
    pub(super) entries: Vec<Entry>,
}

impl CatalogConfig {
    /// `MODEL_RESOURCES`: the Azure resource IDs of AI resources, separated by commas.
    ///
    /// `MODEL_CATALOG`: a JSON array. An entry with the `id` of a listed deployment overrides what is known of it
    /// (`model`, `version`, `processing`, `context_window`, `max_output_tokens`, `price`). An entry that also has
    /// a `resource` (a name or an Azure resource ID) or an `endpoint` adds a deployment that is not listed. A
    /// `price` is in dollars per million tokens: `input` and `output`, and optionally `cached_input` and
    /// `cache_write`, which are otherwise the input price.
    pub fn from_env() -> Result<Self, ConfigError> {
        let variable = |name: &str| std::env::var(name).unwrap_or_default();
        Self::parse(&variable("MODEL_RESOURCES"), &variable("MODEL_CATALOG"))
    }

    pub fn parse(resources: &str, catalog: &str) -> Result<Self, ConfigError> {
        let resources = resources
            .split(',')
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(ResourceId::parse)
            .collect::<Result<_, _>>()?;
        let entries: Vec<Entry> = if catalog.trim().is_empty() {
            Vec::new()
        } else {
            serde_json::from_str(catalog)
                .map_err(|error| ConfigError::Catalog(error.to_string()))?
        };
        for entry in &entries {
            entry.validate()?;
        }
        Ok(Self { resources, entries })
    }
}

/// Requests carry a token, which may cross a network only encrypted.
fn is_safe_for_tokens(endpoint: &Url) -> bool {
    endpoint.scheme() == "https"
        || endpoint.scheme() == "http" && endpoint.host_str() == Some("127.0.0.1")
}

/// The ID of an Azure resource: `/subscriptions/…/accounts/<name>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceId(String);

impl ResourceId {
    pub(super) fn parse(id: &str) -> Result<Self, ConfigError> {
        let id = id.trim_end_matches('/');
        let is_valid = id.to_lowercase().starts_with("/subscriptions/")
            && id.to_lowercase().contains("/accounts/")
            && !id.contains(['?', '#', '\\'])
            && !id
                .split('/')
                .skip(1)
                .any(|segment| matches!(segment, "" | "." | ".."));
        if is_valid {
            Ok(Self(id.to_owned()))
        } else {
            Err(ConfigError::ResourceId(id.to_owned()))
        }
    }

    pub(super) fn path(&self) -> &str {
        &self.0
    }

    pub(super) fn name(&self) -> &str {
        last_segment(&self.0)
    }
}

fn last_segment(id: &str) -> &str {
    id.rsplit('/').next().unwrap_or(id)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Entry {
    pub id: String,
    provider: Option<Provider>,
    model: Option<String>,
    version: Option<String>,
    resource: Option<String>,
    endpoint: Option<Url>,
    processing: Option<Processing>,
    context_window: Option<i64>,
    max_output_tokens: Option<i64>,
    price: Option<EntryPrice>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct EntryPrice {
    input: Usd,
    cached_input: Option<Usd>,
    cache_write: Option<Usd>,
    output: Usd,
}

impl Entry {
    fn validate(&self) -> Result<(), ConfigError> {
        let invalid = |reason: &str| {
            Err(ConfigError::Catalog(format!(
                "model '{}': {reason}",
                self.id
            )))
        };
        if self.id.trim().is_empty() {
            return invalid("the id is empty");
        }
        let limits = [self.context_window, self.max_output_tokens];
        if limits.into_iter().flatten().any(|limit| limit <= 0) {
            return invalid("limits must be positive");
        }
        if let Some(endpoint) = &self.endpoint
            && !is_safe_for_tokens(endpoint)
        {
            return invalid("the endpoint must start with https://");
        }
        if self.is_complete() && self.endpoint().is_none() {
            return invalid("the resource is not a name or an Azure resource ID");
        }
        Ok(())
    }

    /// Whether the entry says enough to call the deployment.
    const fn is_complete(&self) -> bool {
        self.endpoint.is_some() || self.resource.is_some()
    }

    fn resource_name(&self) -> Option<&str> {
        self.resource.as_deref().map(last_segment)
    }

    fn model(&self) -> &str {
        self.model.as_deref().unwrap_or(&self.id)
    }

    fn provider(&self) -> Provider {
        self.provider.unwrap_or_else(|| {
            if self.model().starts_with("claude") {
                Provider::Anthropic
            } else {
                Provider::Openai
            }
        })
    }

    fn endpoint(&self) -> Option<Url> {
        match &self.endpoint {
            Some(endpoint) => Some(endpoint.clone()),
            None => default_endpoint(self.provider(), self.resource_name()?),
        }
    }

    /// Whether the entry is about this listed deployment.
    pub fn describes(&self, info: &ModelInfo) -> bool {
        self.id == info.id
            && self.endpoint.is_none()
            && self
                .resource_name()
                .is_none_or(|name| name == info.resource)
    }

    /// The deployment the entry adds to the listed ones.
    pub fn deployment(&self) -> Option<Deployment> {
        let endpoint = self.endpoint()?;
        let resource = self.resource_name().or(endpoint.host_str());
        let identity = Identity {
            id: self.id.clone(),
            provider: self.provider(),
            model: self.model().to_owned(),
            version: String::new(),
            resource: resource.unwrap_or_default().to_owned(),
        };
        // Without better knowledge nobody may rely on the data staying in some region.
        let processing = self.processing.clone().unwrap_or(Processing::Global);
        let mut deployment = Deployment::new(identity, processing, endpoint);
        self.apply(&mut deployment);
        Some(deployment)
    }

    pub fn apply(&self, deployment: &mut Deployment) {
        let changes_model = self.model.is_some() || self.processing.is_some();
        let info = &deployment.info;
        if changes_model {
            let identity = Identity {
                id: info.id.clone(),
                provider: self.provider.unwrap_or(info.provider),
                model: self.model.clone().unwrap_or_else(|| info.model.clone()),
                version: info.version.clone(),
                resource: info.resource.clone(),
            };
            let processing = self.processing.clone();
            let processing = processing.unwrap_or_else(|| info.processing.clone());
            *deployment = Deployment::new(identity, processing, deployment.endpoint.clone());
        }
        let info = &mut deployment.info;
        if let Some(version) = &self.version {
            info.version.clone_from(version);
        }
        if let Some(tokens) = self.context_window {
            info.context_window = tokens;
        }
        if let Some(tokens) = self.max_output_tokens {
            info.max_output_tokens = tokens;
        }
        if let Some(price) = self.price {
            let price = Price {
                input: price.input,
                cached_input: price.cached_input.unwrap_or(price.input),
                cache_write: price.cache_write.unwrap_or(price.input),
                output: price.output,
            };
            info.price = Some(price);
            deployment.tariff = Some(Tariff::flat(price));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str =
        "/subscriptions/s/resourceGroups/g/providers/Microsoft.CognitiveServices/accounts/example";

    #[test]
    fn resources() {
        let config = CatalogConfig::parse(&format!(" {ID}, {ID}/ ,"), "").expect("valid");
        assert_eq!(config.resources.len(), 2);
        assert_eq!(config.resources[1].name(), "example");
        for id in [
            "example",
            "/subscriptions/s",
            "/subscriptions/s/../accounts/a",
            "/subscriptions/s/accounts/a?x=1",
        ] {
            assert!(CatalogConfig::parse(id, "").is_err(), "{id}");
        }
    }

    fn added(entry: &str) -> Deployment {
        let config = CatalogConfig::parse("", &format!("[{entry}]")).expect("valid");
        config.entries[0].deployment().expect("a deployment")
    }

    #[test]
    fn an_entry_needs_only_what_identifies_the_deployment() {
        let sol = added(r#"{"id": "gpt-6-sol", "resource": "example"}"#);
        assert_eq!(sol.info.provider, Provider::Openai);
        assert_eq!(sol.info.processing, Processing::Global);
        assert_eq!(sol.info.max_output_tokens, 128_000);
        assert_eq!(sol.endpoint.as_str(), "https://example.openai.azure.com/");
        assert!(sol.tariff.is_some_and(|tariff| tariff.long.is_some()));

        let claude = format!(r#"{{"id": "big", "model": "claude-opus-5-5", "resource": "{ID}"}}"#);
        let claude = added(&claude);
        assert_eq!(claude.info.provider, Provider::Anthropic);
        assert_eq!(claude.info.resource, "example");
        assert_eq!(
            claude.endpoint.as_str(),
            "https://example.services.ai.azure.com/"
        );
    }

    #[test]
    fn a_complete_entry() {
        let own = added(
            r#"{"id": "own", "provider": "openai", "model": "gpt-9", "version": "2", "endpoint": "https://models.example.com/x",
                "processing": {"type": "region", "name": "swedencentral"}, "context_window": 1000,
                "max_output_tokens": 100, "price": {"input": 1, "cached_input": 0.1, "cache_write": 1.25, "output": 4}}"#,
        );
        assert_eq!(own.info.version, "2");
        assert_eq!(own.info.resource, "models.example.com");
        assert_eq!(
            (own.info.context_window, own.info.max_output_tokens),
            (1000, 100)
        );
        let price = own.info.price.expect("a price");
        assert_eq!(price.cached_input, Usd::from_micros(100_000));
        assert_eq!(own.tariff, Some(Tariff::flat(price)));
    }

    #[test]
    fn mistakes_are_reported() {
        for entry in [
            r#"{"resource": "example"}"#,
            r#"{"id": "a", "contextwindow": 5}"#,
            r#"{"id": "a", "context_window": 0}"#,
            r#"{"id": "a", "endpoint": "http://models.example.com"}"#,
        ] {
            assert!(
                CatalogConfig::parse("", &format!("[{entry}]")).is_err(),
                "{entry}"
            );
        }
    }
}
