//! Environments: what a sandbox has installed, which hosts it reaches, and which tools and MCP servers the agents have.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use url::Url;
use utoipa::ToSchema;

use crate::{
    Error, Result, Timestamp,
    tool::{BUILT_IN_TOOLS, SERVER_SEPARATOR, ToolRules, is_tool_name},
};

const MAX_SERVER_NAME_CHARS: usize = 40;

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
        /// Also the hosts of the environment's MCP servers.
        #[serde(default)]
        allow_mcp_servers: bool,
    },
}

/// An MCP server and the switches of its tools. Switchboard calls it with the environment's credential for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct McpServer {
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub tools: ToolRules,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct EnvironmentSpec {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub packages: Packages,
    pub networking: Networking,
    /// The switches of the built-in tools.
    #[serde(default)]
    pub tools: ToolRules,
    #[serde(default)]
    pub mcp_servers: Vec<McpServer>,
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
        let Packages { apt, npm, pip } = &self.packages;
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
            } = &self.networking
        {
            return Err(Error::invalid(
                "the packages cannot be installed: allow the hosts of package managers",
            ));
        }
        if let Networking::Limited { allowed_hosts, .. } = &self.networking
            && let Some(bad) = allowed_hosts.iter().find(|host| !is_host_pattern(host))
        {
            return Err(Error::invalid(format!(
                "'{bad}' is not a host name (example.com, or *.example.com for every name below it)"
            )));
        }
        self.validate_tools()
    }

    fn validate_tools(&self) -> Result<()> {
        self.tools.validate()?;
        let unknown = self
            .tools
            .tools
            .iter()
            .find(|rule| !BUILT_IN_TOOLS.contains(&rule.name.as_str()));
        if let Some(unknown) = unknown {
            return Err(Error::invalid(format!(
                "there is no built-in tool '{}'",
                unknown.name
            )));
        }
        let mut names = HashSet::new();
        for server in &self.mcp_servers {
            let name = &server.name;
            let fits = is_tool_name(name)
                && name.len() <= MAX_SERVER_NAME_CHARS
                && !name.contains(SERVER_SEPARATOR);
            if !fits {
                return Err(Error::invalid(format!(
                    "MCP server '{name}': the name takes 1 to {MAX_SERVER_NAME_CHARS} letters, digits, '-' and \
                     single '_'"
                )));
            }
            if !names.insert(name.to_ascii_lowercase()) {
                return Err(Error::invalid(format!(
                    "MCP server '{name}' is listed twice"
                )));
            }
            let is_address = Url::parse(&server.url)
                .is_ok_and(|url| matches!(url.scheme(), "https" | "http") && url.has_host());
            if !is_address {
                return Err(Error::invalid(format!(
                    "MCP server '{name}': not a web address"
                )));
            }
            server.tools.validate()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn check(value: Value) -> Result<()> {
        let mut spec = json!({"name": "Ops", "networking": {"type": "limited"}});
        for (key, value) in value.as_object().expect("an object") {
            spec[key] = value.clone();
        }
        serde_json::from_value::<EnvironmentSpec>(spec)
            .expect("an environment")
            .validate()
    }

    #[test]
    fn tools_and_servers_are_checked() {
        let server = |name: &str, url: &str| json!({"mcp_servers": [{"name": name, "url": url}]});
        let url = "https://logs.example.com/mcp";
        assert!(check(server("logs", url)).is_ok());
        assert!(check(json!({"tools": {"tools": [{"name": "bash", "enabled": false}]}})).is_ok());
        for bad in [
            json!({"tools": {"tools": [{"name": "nothing"}]}}),
            server("logs", "logs.example.com"),
            server("lo__gs", url),
            server("lo gs", url),
            json!({"mcp_servers": [{"name": "logs", "url": url}, {"name": "Logs", "url": url}]}),
        ] {
            assert!(check(bad.clone()).is_err(), "{bad}");
        }
    }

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
