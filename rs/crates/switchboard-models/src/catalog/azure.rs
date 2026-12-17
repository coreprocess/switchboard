//! Azure AI resources and their deployments, read through Azure Resource Manager.

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use serde::{Deserialize, de::DeserializeOwned};
use switchboard_core::{
    azure::TokenSource,
    model::{Processing, Provider},
};
use url::Url;

use super::{Deployment, Identity, config::ResourceId};

const SCOPE: &str = "https://management.azure.com/.default";
const API_VERSION: &str = "2025-06-01";
const TIMEOUT: Duration = Duration::from_secs(20);

pub(super) struct AzureResources {
    tokens: Arc<dyn TokenSource>,
    http: reqwest::Client,
    /// Azure Resource Manager; tests put their own in its place.
    pub(super) manager: Url,
}

#[derive(Deserialize)]
struct Account {
    location: String,
    properties: AccountProperties,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountProperties {
    custom_sub_domain_name: Option<String>,
    /// Addresses by the name of the API they serve.
    #[serde(default)]
    endpoints: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    value: Vec<Listed>,
    next_link: Option<String>,
}

#[derive(Deserialize)]
struct Listed {
    name: String,
    sku: Option<Sku>,
    properties: Properties,
}

#[derive(Deserialize)]
struct Sku {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Properties {
    provisioning_state: Option<String>,
    model: Model,
    /// Azure writes booleans as texts here.
    #[serde(default)]
    capabilities: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct Model {
    format: String,
    name: String,
    #[serde(default)]
    version: String,
}

impl AzureResources {
    pub fn new(tokens: Arc<dyn TokenSource>, http: reqwest::Client) -> Self {
        Self {
            tokens,
            http,
            manager: Url::parse("https://management.azure.com").expect("a constant address"),
        }
    }

    /// The resource's deployments that Switchboard can call.
    pub async fn deployments(&self, id: &ResourceId) -> Result<Vec<Deployment>, String> {
        let token = self
            .tokens
            .token(SCOPE)
            .await
            .map_err(|error| error.to_string())?;
        let resource = self.address(id, "")?;
        let account: Account = self.get(&token, resource).await?;
        let mut deployments = Vec::new();
        let mut next = Some(self.address(id, "/deployments")?);
        while let Some(address) = next {
            let page: Page = self.get(&token, address).await?;
            deployments.extend(
                page.value
                    .into_iter()
                    .filter_map(|listed| deployment(listed, id, &account)),
            );
            next = page
                .next_link
                .filter(|link| !link.is_empty())
                .map(|link| self.next_page(&link))
                .transpose()?;
        }
        Ok(deployments)
    }

    fn address(&self, id: &ResourceId, path: &str) -> Result<Url, String> {
        let mut address = self
            .manager
            .join(&format!("{}{path}", id.path()))
            .map_err(|error| error.to_string())?;
        address
            .query_pairs_mut()
            .append_pair("api-version", API_VERSION);
        Ok(address)
    }

    /// The token may only go to Azure Resource Manager itself.
    fn next_page(&self, link: &str) -> Result<Url, String> {
        Url::parse(link)
            .ok()
            .filter(|address| address.origin() == self.manager.origin())
            .ok_or_else(|| "the list continues at an unexpected address".into())
    }

    async fn get<T: DeserializeOwned>(&self, token: &str, address: Url) -> Result<T, String> {
        let describe = |error: reqwest::Error| error.without_url().to_string();
        let response = self
            .http
            .get(address)
            .bearer_auth(token)
            .timeout(TIMEOUT)
            .send()
            .await
            .map_err(describe)?;
        if !response.status().is_success() {
            return Err(format!(
                "Azure Resource Manager answered {}",
                response.status()
            ));
        }
        response.json().await.map_err(describe)
    }
}

fn deployment(listed: Listed, id: &ResourceId, account: &Account) -> Option<Deployment> {
    let Listed {
        name,
        sku,
        properties,
    } = listed;
    let can = |capability: &str| {
        let value = properties.capabilities.get(capability);
        value.is_some_and(|value| value.eq_ignore_ascii_case("true"))
    };
    let provider = match properties.model.format.as_str() {
        "OpenAI" if can("responses") => Provider::Openai,
        "Anthropic" if can("chatCompletion") => Provider::Anthropic,
        _ => return None,
    };
    if properties.provisioning_state.as_deref() != Some("Succeeded") {
        return None;
    }
    let sku = sku?.name;
    // Batch deployments answer later instead of at once.
    if sku.contains("Batch") {
        return None;
    }
    let area = properties.capabilities.get("area").map(String::as_str);
    let Some(processing) = processing(&sku, &account.location, area) else {
        tracing::warn!(
            model = name,
            sku,
            "a deployment in an unknown data zone is left out; MODEL_CATALOG can add it"
        );
        return None;
    };
    let endpoint = endpoint(provider, id, &account.properties)?;
    let identity = Identity {
        id: name,
        provider,
        model: properties.model.name,
        version: properties.model.version,
        resource: id.name().to_owned(),
    };
    Some(Deployment::new(identity, processing, endpoint))
}

/// Where a deployment runs, or nothing if `Processing` has no word for it. `area` is what some deployments in a data
/// zone say about it themselves.
fn processing(sku: &str, location: &str, area: Option<&str>) -> Option<Processing> {
    let region = location.to_lowercase().replace(' ', "");
    if sku.starts_with("Global") {
        return Some(Processing::Global);
    }
    if !sku.starts_with("DataZone") {
        return Some(Processing::Region { name: region });
    }
    if area == Some("EUR") || EU_REGIONS.iter().any(|name| region.starts_with(name)) {
        Some(Processing::Eu)
    } else if US_REGIONS.iter().any(|name| region.starts_with(name)) {
        Some(Processing::Us)
    } else {
        None
    }
}

/// Beginnings of the names of regions in the EU.
const EU_REGIONS: [&str; 11] = [
    "austria",
    "belgium",
    "denmark",
    "france",
    "germany",
    "italy",
    "northeurope",
    "poland",
    "spain",
    "sweden",
    "westeurope",
];
const US_REGIONS: [&str; 6] = [
    "centralus",
    "eastus",
    "northcentralus",
    "southcentralus",
    "westcentralus",
    "westus",
];

fn endpoint(provider: Provider, id: &ResourceId, account: &AccountProperties) -> Option<Url> {
    let api = match provider {
        Provider::Anthropic => "AI Foundry API",
        Provider::Openai => "OpenAI Language Model Instance API",
    };
    if let Some(address) = account.endpoints.get(api) {
        return Url::parse(address).ok();
    }
    let name = account.custom_sub_domain_name.as_deref();
    default_endpoint(provider, name.unwrap_or(id.name()))
}

pub(super) fn default_endpoint(provider: Provider, resource: &str) -> Option<Url> {
    let domain = match provider {
        Provider::Anthropic => "services.ai.azure.com",
        Provider::Openai => "openai.azure.com",
    };
    Url::parse(&format!("https://{resource}.{domain}")).ok()
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn listed(
        format: &str,
        sku: &str,
        state: &str,
        capabilities: Value,
        location: &str,
    ) -> Option<Deployment> {
        let listed = json!({
            "name": "d",
            "sku": {"name": sku, "capacity": 1},
            "properties": {
                "provisioningState": state,
                "model": {"format": format, "name": "some-model", "version": "1"},
                "capabilities": capabilities,
            },
        });
        let account = json!({"location": location, "properties": {
            "customSubDomainName": "example",
            "endpoints": {"AI Foundry API": "https://example.services.ai.azure.com/"},
        }});
        let id =
            ResourceId::parse("/subscriptions/s/resourceGroups/g/providers/p/accounts/example")
                .expect("an ID");
        deployment(
            serde_json::from_value(listed).expect("a deployment"),
            &id,
            &serde_json::from_value(account).expect("an account"),
        )
    }

    #[test]
    fn only_models_that_answer_in_text() {
        let responses = json!({"responses": "true", "chatCompletion": "true"});
        let chat = json!({"chatCompletion": "true"});
        let region = "swedencentral";
        let openai = listed(
            "OpenAI",
            "GlobalStandard",
            "Succeeded",
            responses.clone(),
            region,
        );
        let openai = openai.expect("a deployment");
        assert_eq!(openai.info.provider, Provider::Openai);
        assert_eq!(
            openai.endpoint.as_str(),
            "https://example.openai.azure.com/"
        );
        let claude = listed(
            "Anthropic",
            "GlobalStandard",
            "Succeeded",
            chat.clone(),
            region,
        );
        let claude = claude.expect("a deployment");
        assert_eq!(claude.info.provider, Provider::Anthropic);
        assert_eq!(
            claude.endpoint.as_str(),
            "https://example.services.ai.azure.com/"
        );
        for (format, sku, state, capabilities) in [
            (
                "OpenAI",
                "GlobalStandard",
                "Succeeded",
                json!({"embeddings": "true"}),
            ),
            ("OpenAI", "GlobalStandard", "Succeeded", chat),
            ("OpenAI", "GlobalStandard", "Creating", responses.clone()),
            ("OpenAI", "GlobalBatch", "Succeeded", responses.clone()),
            ("Mistral AI", "GlobalStandard", "Succeeded", responses),
        ] {
            assert_eq!(listed(format, sku, state, capabilities, region), None);
        }
    }

    #[test]
    fn where_inference_runs() {
        let region = |name: &str| Some(Processing::Region { name: name.into() });
        for (sku, location, expected) in [
            ("GlobalStandard", "swedencentral", Some(Processing::Global)),
            (
                "GlobalProvisionedManaged",
                "eastus2",
                Some(Processing::Global),
            ),
            ("DataZoneStandard", "swedencentral", Some(Processing::Eu)),
            (
                "DataZoneProvisionedManaged",
                "West Europe",
                Some(Processing::Eu),
            ),
            ("DataZoneStandard", "eastus2", Some(Processing::Us)),
            ("DataZoneStandard", "australiaeast", None),
            ("DataZoneStandard", "uksouth", None),
            ("Standard", "Sweden Central", region("swedencentral")),
            ("ProvisionedManaged", "eastus", region("eastus")),
        ] {
            assert_eq!(
                processing(sku, location, None),
                expected,
                "{sku} {location}"
            );
        }
        let norway = processing("DataZoneStandard", "norwayeast", Some("EUR"));
        assert_eq!(norway, Some(Processing::Eu));
    }
}
