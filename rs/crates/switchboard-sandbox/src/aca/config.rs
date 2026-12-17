//! The configuration of the Azure provider.

use std::time::Duration;

use switchboard_core::sandbox::SandboxError;

/// The headers credentials usually travel in. The egress proxy forwards only headers the policy names and has no
/// documented wildcard.
pub const DEFAULT_HOOK_HEADERS: [&str; 18] = [
    "authorization",
    "api-key",
    "apikey",
    "circle-token",
    "dd-api-key",
    "dd-application-key",
    "deploy-token",
    "job-token",
    "ocp-apim-subscription-key",
    "private-token",
    "x-access-token",
    "x-api-key",
    "x-api-token",
    "x-auth-token",
    "x-functions-key",
    "x-github-token",
    "x-goog-api-key",
    "x-vault-token",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiskImage {
    /// The name of an image Azure provides, such as `ubuntu`.
    Public(String),
    /// The ID of a disk image of the sandbox group.
    Private(String),
}

/// How the egress proxy reaches the hook.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookRouting {
    /// Over the platform's own internet access, also when the sandbox is connected to a virtual network.
    Default,
    /// Through the sandbox's virtual network.
    Vnet,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vnet {
    /// The name of a virtual network connection of the sandbox group.
    pub connection: String,
    pub hook_routing: HookRouting,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcaConfig {
    /// The Azure resource ID of the sandbox group.
    pub sandbox_group: String,
    pub region: String,
    /// Marks the sandboxes of this installation. Installations that share a sandbox group need different names:
    /// each takes every sandbox with its name for its own.
    pub owner: String,
    pub image: DiskImage,
    /// A multiple of 250.
    pub cpu_millicores: u32,
    /// At most 2,048 per core.
    pub memory_mib: u32,
    /// At most 20 per core; the provider's default when absent.
    pub disk_gib: Option<u32>,
    pub vnet: Option<Vnet>,
    /// Request headers the hook sees, and so the only ones a credential can be put into.
    pub hook_headers: Vec<String>,
    /// Suspends a sandbox nobody used for this long, in case Switchboard did not.
    pub suspend_after: Duration,
    /// Deletes a sandbox that has been suspended for this long, in case Switchboard did not. Its files are lost.
    pub delete_after: Duration,
}

impl AcaConfig {
    /// The public `ubuntu` image on one core, without a virtual network.
    pub fn new(sandbox_group: impl Into<String>, region: impl Into<String>) -> Self {
        Self {
            sandbox_group: sandbox_group.into(),
            region: region.into(),
            owner: "switchboard".to_owned(),
            image: DiskImage::Public("ubuntu".to_owned()),
            cpu_millicores: 1000,
            memory_mib: 2048,
            disk_gib: None,
            vnet: None,
            hook_headers: DEFAULT_HOOK_HEADERS.map(str::to_owned).to_vec(),
            suspend_after: Duration::from_secs(15 * 60),
            delete_after: Duration::from_secs(30 * 24 * 60 * 60),
        }
    }
}

/// The names inside the resource ID of a sandbox group.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct GroupId<'a> {
    pub subscription: &'a str,
    pub resource_group: &'a str,
    pub name: &'a str,
}

impl<'a> GroupId<'a> {
    pub fn parse(id: &'a str) -> Result<Self, SandboxError> {
        let segments: Vec<&str> = id.split('/').collect();
        match segments[..] {
            [
                "",
                subscriptions,
                subscription,
                groups,
                resource_group,
                providers,
                provider,
                kind,
                name,
            ] if subscriptions.eq_ignore_ascii_case("subscriptions")
                && groups.eq_ignore_ascii_case("resourceGroups")
                && providers.eq_ignore_ascii_case("providers")
                && provider.eq_ignore_ascii_case("Microsoft.App")
                && kind.eq_ignore_ascii_case("sandboxGroups")
                && ![subscription, resource_group, name].contains(&"") =>
            {
                Ok(Self {
                    subscription,
                    resource_group,
                    name,
                })
            }
            _ => Err(SandboxError::Failed(format!(
                "'{id}' is not the resource ID of a sandbox group"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_resource_id_names_the_group() {
        let id = "/subscriptions/00000000-0000-0000-0000-000000000000/resourcegroups/ops/providers/Microsoft.App/sandboxGroups/agents";
        let group = GroupId::parse(id).expect("a resource ID");
        assert_eq!((group.resource_group, group.name), ("ops", "agents"));
        for bad in [
            "",
            "agents",
            "/subscriptions/a/resourceGroups/b",
            "/subscriptions/a/resourceGroups/b/providers/Microsoft.App/sandboxGroups/",
            "/subscriptions/a/resourceGroups/b/providers/Microsoft.App/containerApps/c",
        ] {
            assert!(GroupId::parse(bad).is_err(), "{bad}");
        }
    }
}
