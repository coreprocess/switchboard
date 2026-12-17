//! The deployed models: listed through Azure Resource Manager, named in `MODEL_CATALOG`, or both.

mod azure;
pub mod config;
mod known;
mod tariff;

use std::{
    collections::HashSet,
    sync::{Arc, PoisonError, RwLock},
    time::Duration,
};

use futures::future::join_all;
use switchboard_core::{
    azure::TokenSource,
    model::{ModelError, ModelInfo, Processing, Provider},
};
use tokio::{sync::Mutex, time::Instant};
use url::Url;

use self::{
    azure::AzureResources,
    config::{CatalogConfig, Entry},
    tariff::Tariff,
};

const MAX_AGE: Duration = Duration::from_secs(5 * 60);
/// How soon a list is asked for again after some resource did not answer.
const RETRY_AFTER_FAILURE: Duration = Duration::from_secs(30);

/// A model with what it takes to call it and to price its answers.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Deployment {
    pub info: ModelInfo,
    /// The address of the resource, without the path of an API.
    pub endpoint: Url,
    pub tariff: Option<Tariff>,
}

impl Deployment {
    /// A deployment with what Switchboard knows about its model.
    fn new(identity: Identity, processing: Processing, endpoint: Url) -> Self {
        let Identity {
            id,
            provider,
            model,
            version,
            resource,
        } = identity;
        let limits = known::limits(&model);
        let tariff = known::tariff(&model, &processing);
        Self {
            info: ModelInfo {
                id,
                provider,
                model,
                version,
                resource,
                processing,
                context_window: limits.context_window,
                max_output_tokens: limits.max_output_tokens,
                price: tariff.map(|tariff| tariff.standard),
            },
            endpoint,
            tariff,
        }
    }
}

struct Identity {
    id: String,
    provider: Provider,
    model: String,
    version: String,
    resource: String,
}

#[derive(Default)]
struct Listed {
    deployments: Arc<Vec<Deployment>>,
    /// Whether some resource has never answered, so that its models are missing.
    is_incomplete: bool,
    refresh_at: Option<Instant>,
}

pub(crate) struct Catalog {
    config: CatalogConfig,
    resources: AzureResources,
    listed: RwLock<Listed>,
    /// What each resource listed last. The lock also makes sure that only one caller asks Azure at a time.
    by_resource: Mutex<Vec<Option<Vec<Deployment>>>>,
}

impl Catalog {
    pub fn new(config: CatalogConfig, tokens: Arc<dyn TokenSource>, http: reqwest::Client) -> Self {
        let by_resource = Mutex::new(vec![None; config.resources.len()]);
        Self {
            config,
            resources: AzureResources::new(tokens, http),
            listed: RwLock::default(),
            by_resource,
        }
    }

    /// All deployments, sorted by name.
    pub async fn deployments(&self) -> Result<Arc<Vec<Deployment>>, ModelError> {
        self.refresh().await;
        let listed = self.listed.read().unwrap_or_else(PoisonError::into_inner);
        if listed.deployments.is_empty() && listed.is_incomplete {
            return Err(unlisted());
        }
        Ok(Arc::clone(&listed.deployments))
    }

    pub async fn find(&self, id: &str) -> Result<Option<Deployment>, ModelError> {
        self.refresh().await;
        let listed = self.listed.read().unwrap_or_else(PoisonError::into_inner);
        let found = listed.deployments.iter().find(|found| found.info.id == id);
        if found.is_none() && listed.is_incomplete {
            // It may well exist: this must not look like a wrong name.
            return Err(unlisted());
        }
        Ok(found.cloned())
    }

    /// Brings the list up to date. While one caller does so, the others go on with the old list, if there is one.
    async fn refresh(&self) {
        let Some(has_list) = self.needs_refresh() else {
            return;
        };
        let mut by_resource = if has_list {
            match self.by_resource.try_lock() {
                Ok(guard) => guard,
                Err(_) => return,
            }
        } else {
            self.by_resource.lock().await
        };
        // Another caller may have done it while this one waited.
        if self.needs_refresh().is_none() {
            return;
        }
        let answers = join_all(
            self.config
                .resources
                .iter()
                .map(|id| self.resources.deployments(id)),
        )
        .await;
        let mut has_failed = false;
        for ((id, answer), known) in self
            .config
            .resources
            .iter()
            .zip(answers)
            .zip(by_resource.iter_mut())
        {
            match answer {
                Ok(deployments) => *known = Some(deployments),
                Err(error) => {
                    has_failed = true;
                    tracing::warn!(
                        resource = id.name(),
                        error,
                        "could not list the models of a resource"
                    );
                }
            }
        }
        let wait = if has_failed {
            RETRY_AFTER_FAILURE
        } else {
            MAX_AGE
        };
        let is_incomplete = by_resource.iter().any(Option::is_none);
        let found = by_resource.iter().flatten().flatten().cloned();
        let deployments = merge(found, &self.config.entries, is_incomplete);
        *self.listed.write().unwrap_or_else(PoisonError::into_inner) = Listed {
            deployments: Arc::new(deployments),
            is_incomplete,
            refresh_at: Some(Instant::now() + wait),
        };
    }

    /// Nothing while the list is fresh, otherwise whether there is an old one.
    fn needs_refresh(&self) -> Option<bool> {
        let listed = self.listed.read().unwrap_or_else(PoisonError::into_inner);
        match listed.refresh_at {
            Some(time) if time > Instant::now() => None,
            refreshed => Some(refreshed.is_some()),
        }
    }
}

fn unlisted() -> ModelError {
    ModelError::Failed("the deployed models could not be listed".into())
}

/// Applies the entries of `MODEL_CATALOG` to the deployments found in Azure. Of several deployments with one name
/// only the first can be called.
fn merge(
    found: impl Iterator<Item = Deployment>,
    entries: &[Entry],
    is_incomplete: bool,
) -> Vec<Deployment> {
    let mut names = HashSet::new();
    let mut deployments: Vec<Deployment> = Vec::new();
    let mut add = |deployments: &mut Vec<Deployment>, deployment: Deployment| {
        let ModelInfo { id, resource, .. } = &deployment.info;
        if names.insert(id.clone()) {
            deployments.push(deployment);
        } else {
            tracing::warn!(
                model = id,
                resource,
                "a deployment is left out: its name is taken"
            );
        }
    };
    for deployment in found {
        add(&mut deployments, deployment);
    }
    for entry in entries {
        if let Some(listed) = deployments
            .iter_mut()
            .find(|deployment| entry.describes(&deployment.info))
        {
            entry.apply(listed);
        } else if let Some(deployment) = entry.deployment() {
            add(&mut deployments, deployment);
        } else if !is_incomplete {
            tracing::warn!(model = entry.id, "MODEL_CATALOG describes an unknown model");
        }
    }
    deployments.sort_by(|a, b| a.info.id.cmp(&b.info.id));
    deployments
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use axum::{Json, Router, extract::Path, http::StatusCode, routing::get};
    use serde_json::{Value, json};
    use switchboard_core::money::Usd;

    use super::*;
    use crate::testing::{self, FixedToken};

    const GROUP: &str = "/subscriptions/00000000-0000-0000-0000-000000000000/resourceGroups/rg/providers/Microsoft.CognitiveServices/accounts";

    fn config(resources: &[&str], entries: Value) -> CatalogConfig {
        let resources: Vec<String> = resources
            .iter()
            .map(|name| format!("{GROUP}/{name}"))
            .collect();
        CatalogConfig::parse(&resources.join(","), &entries.to_string()).expect("a configuration")
    }

    /// Resource `one` always answers, `two` never, `flaky` only the first time.
    async fn catalog(config: CatalogConfig) -> (Catalog, Arc<AtomicUsize>) {
        let asked = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&asked);
        let account = |Path(name): Path<String>| async move {
            Json(
                json!({"location": "swedencentral", "properties": {"customSubDomainName": name, "endpoints": {}}}),
            )
        };
        let deployments = move |Path(name): Path<String>| {
            let count = counter.fetch_add(1, Ordering::SeqCst);
            async move {
                if name == "two" || (name == "flaky" && count > 0) {
                    return Err(StatusCode::INTERNAL_SERVER_ERROR);
                }
                Ok(Json(json!({"value": [{
                    "name": "sol",
                    "sku": {"name": "DataZoneStandard"},
                    "properties": {
                        "provisioningState": "Succeeded",
                        "model": {"format": "OpenAI", "name": "gpt-6-sol", "version": "1"},
                        "capabilities": {"responses": "true"},
                    },
                }]})))
            }
        };
        let router = Router::new()
            .route(&format!("{GROUP}/{{name}}"), get(account))
            .route(&format!("{GROUP}/{{name}}/deployments"), get(deployments));
        let http = reqwest::Client::new();
        let mut catalog = Catalog::new(config, Arc::new(FixedToken), http);
        catalog.resources.manager = testing::serve(router).await;
        (catalog, asked)
    }

    async fn ids(catalog: &Catalog) -> Vec<String> {
        let deployments = catalog.deployments().await.expect("a list");
        deployments
            .iter()
            .map(|deployment| format!("{}@{}", deployment.info.id, deployment.info.resource))
            .collect()
    }

    fn expire(catalog: &Catalog) {
        catalog.listed.write().expect("no panic").refresh_at = Some(Instant::now());
    }

    #[tokio::test]
    async fn the_list_is_kept_for_a_while() {
        let (catalog, asked) = catalog(config(&["one"], json!([]))).await;
        let (first, second) = tokio::join!(ids(&catalog), ids(&catalog));
        assert_eq!(first, ["sol@one"]);
        assert_eq!(second, first);
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        expire(&catalog);
        ids(&catalog).await;
        assert_eq!(asked.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_failing_resource_hides_nothing_else() {
        let (catalog, _) = catalog(config(&["two", "one"], json!([]))).await;
        assert_eq!(ids(&catalog).await, ["sol@one"]);
        assert!(catalog.find("sol").await.expect("a list").is_some());
        assert!(matches!(
            catalog.find("other").await,
            Err(ModelError::Failed(_))
        ));
    }

    #[tokio::test]
    async fn a_failing_refresh_keeps_the_old_list() {
        let (catalog, asked) = catalog(config(&["flaky"], json!([]))).await;
        assert_eq!(ids(&catalog).await, ["sol@flaky"]);
        expire(&catalog);
        assert_eq!(ids(&catalog).await, ["sol@flaky"]);
        assert_eq!(asked.load(Ordering::SeqCst), 2);
        assert_eq!(catalog.find("other").await, Ok(None));
    }

    #[tokio::test]
    async fn nothing_listed_is_a_failure() {
        let (catalog, _) = catalog(config(&["two"], json!([]))).await;
        assert!(catalog.deployments().await.is_err());
    }

    #[tokio::test]
    async fn of_two_deployments_with_one_name_the_first_wins() {
        let entries = json!([
            {"id": "sol", "price": {"input": 1, "output": 2}, "context_window": 5000},
            {"id": "sol", "resource": "third"},
            {"id": "opus", "model": "claude-opus-5-5", "resource": "third", "processing": {"type": "eu"}},
        ]);
        let (catalog, _) = catalog(config(&["one", "flaky"], entries)).await;
        assert_eq!(ids(&catalog).await, ["opus@third", "sol@one"]);
        let sol = catalog.find("sol").await.expect("a list").expect("sol");
        assert_eq!(sol.info.context_window, 5000);
        assert_eq!(sol.info.max_output_tokens, 128_000);
        let price = sol.info.price.expect("a price");
        assert_eq!(price.input, Usd::from_micros(1_000_000));
        assert_eq!(price.cached_input, price.input);
    }
}
