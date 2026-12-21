//! Environments: what a sandbox has installed and which hosts it reaches.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::{Error, Result, Timestamp};

/// The hosts package managers load from; `allow_package_managers` opens them.
pub const PACKAGE_HOSTS: [&str; 10] = [
    "pypi.org",
    "files.pythonhosted.org",
    "registry.npmjs.org",
    "crates.io",
    "static.crates.io",
    "index.crates.io",
    "ports.ubuntu.com",
    "archive.ubuntu.com",
    "security.ubuntu.com",
    "deb.debian.org",
];

/// Packages installed when a sandbox is created.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
pub struct Packages {
    #[serde(default)]
    pub apt: Vec<String>,
    #[serde(default)]
    pub npm: Vec<String>,
    #[serde(default)]
    pub pip: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Networking {
    Unrestricted,
    /// Only these hosts (exact names, or `*.example.com` for every name below a domain).
    Limited {
        #[serde(default)]
        allowed_hosts: Vec<String>,
        /// Also the hosts package managers load from.
        #[serde(default)]
        allow_package_managers: bool,
        /// Also the hosts of the agent's MCP servers.
        #[serde(default)]
        allow_mcp_servers: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct EnvironmentConfig {
    #[serde(default)]
    pub packages: Packages,
    pub networking: Networking,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct EnvironmentSpec {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub config: EnvironmentConfig,
    #[serde(default)]
    pub metadata: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Environment {
    pub id: String,
    /// The workspace it belongs to.
    pub space_id: String,
    #[serde(flatten)]
    pub spec: EnvironmentSpec,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<Timestamp>,
}

/// Whether the text names a host or, with `*.` in front, every host below a domain.
pub fn is_host_pattern(pattern: &str) -> bool {
    let host = pattern.strip_prefix("*.").unwrap_or(pattern);
    host.len() <= 253
        && host.contains('.')
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

/// Whether the host is covered by the pattern (`*.example.com` covers `a.b.example.com`, not `example.com`).
pub fn host_matches(pattern: &str, host: &str) -> bool {
    let (pattern, host) = (pattern.to_ascii_lowercase(), host.to_ascii_lowercase());
    match pattern.strip_prefix('*') {
        Some(suffix) => host.len() > suffix.len() && host.ends_with(suffix),
        None => pattern == host,
    }
}

/// Package names reach a command line: nothing but what package names and versions are made of.
fn is_package(name: &str) -> bool {
    !name.starts_with('-')
        && (1..=200).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.@/=<>~+:[],".contains(&byte))
}

impl EnvironmentSpec {
    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err(Error::invalid("name: it is empty"));
        }
        let Packages { apt, npm, pip } = &self.config.packages;
        if let Some(bad) = apt
            .iter()
            .chain(npm)
            .chain(pip)
            .find(|name| !is_package(name))
        {
            return Err(Error::invalid(format!(
                "'{bad}' is not the name of a package"
            )));
        }
        let has_packages = [apt, npm, pip].iter().any(|names| !names.is_empty());
        if has_packages
            && let Networking::Limited {
                allow_package_managers: false,
                ..
            } = &self.config.networking
        {
            return Err(Error::invalid(
                "the packages cannot be installed: allow the hosts of package managers",
            ));
        }
        if let Networking::Limited { allowed_hosts, .. } = &self.config.networking
            && let Some(bad) = allowed_hosts.iter().find(|host| !is_host_pattern(host))
        {
            return Err(Error::invalid(format!(
                "'{bad}' is not a host name (example.com, or *.example.com for every name below it)"
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_patterns() {
        assert!(is_host_pattern("api.example.com"));
        assert!(is_host_pattern("*.example.com"));
        for bad in [
            "*",
            "https://example.com",
            "example.com/path",
            "*.*.com",
            "localhost",
            "a..b",
        ] {
            assert!(!is_host_pattern(bad), "{bad}");
        }
        assert!(host_matches("*.example.com", "a.b.Example.com"));
        assert!(!host_matches("*.example.com", "example.com"));
        assert!(!host_matches("*.example.com", "badexample.com"));
        assert!(!host_matches("example.com", "api.example.com"));
    }

    #[test]
    fn package_names_cannot_carry_commands() {
        assert!(is_package("duckdb==1.4.0"));
        assert!(is_package("@scope/name"));
        for bad in [
            "a; rm -rf /",
            "$(id)",
            "--index-url=https://example.com",
            "a b",
            "",
        ] {
            assert!(!is_package(bad), "{bad}");
        }
    }
}
