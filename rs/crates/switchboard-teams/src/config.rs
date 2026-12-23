//! Configuration of the Teams part. Which agent works in which channel is no configuration: admins assign it in the
//! web app.

use serde::{Deserialize, de::DeserializeOwned};
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ConfigError(String);

type Result<T> = std::result::Result<T, ConfigError>;

fn error(text: impl Into<String>) -> ConfigError {
    ConfigError(text.into())
}

/// Someone Switchboard mentions when a channel needs an admin.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Admin {
    /// The Entra tenant, in lower case.
    pub tenant: String,
    /// The person's Entra object ID, in lower case.
    pub object_id: String,
    /// The name shown when Switchboard mentions the admin.
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone)]
pub struct TeamsConfig {
    /// The bot's app registration: the audience of incoming tokens and the identity of outgoing calls.
    pub app_id: String,
    /// The tenant of the app registration (single-tenant).
    pub tenant_id: String,
    /// Tenants whose activities are handled, in lower case.
    pub tenants: Vec<String>,
    pub admins: Vec<Admin>,
    /// The largest attachment that is passed on, in both directions.
    pub attachment_max_bytes: usize,
    /// Where people reach the web app and the files agents post.
    pub public_url: Url,
}

impl TeamsConfig {
    /// Reads the process environment; `None` without `TEAMS_APP_ID`: the Teams part is off.
    pub fn from_env() -> Result<Option<Self>> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// Like `from_env`, with the variables from anywhere.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Option<Self>> {
        let get = |name: &str| {
            lookup(name)
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        };
        let Some(app_id) = get("TEAMS_APP_ID") else {
            return Ok(None);
        };
        let app_id = guid("TEAMS_APP_ID", &app_id)?;
        let tenants: Vec<String> = json("SWITCHBOARD_TENANTS", get("SWITCHBOARD_TENANTS"))?
            .ok_or_else(|| error("SWITCHBOARD_TENANTS is required with TEAMS_APP_ID"))?;
        let tenants = tenants
            .iter()
            .map(|tenant| guid("SWITCHBOARD_TENANTS", tenant))
            .collect::<Result<Vec<_>>>()?;
        let tenant_id = match (get("TEAMS_TENANT_ID"), tenants.as_slice()) {
            (Some(tenant), _) => guid("TEAMS_TENANT_ID", &tenant)?,
            (None, [only]) => only.clone(),
            (None, []) => return Err(error("SWITCHBOARD_TENANTS: name at least one tenant")),
            (None, _) => {
                return Err(error(
                    "TEAMS_TENANT_ID is required with several SWITCHBOARD_TENANTS",
                ));
            }
        };
        if tenants.is_empty() {
            return Err(error("SWITCHBOARD_TENANTS: name at least one tenant"));
        }
        Ok(Some(Self {
            app_id,
            tenant_id,
            tenants,
            admins: admins(get("SWITCHBOARD_ADMINS"))?,
            attachment_max_bytes: megabytes("ATTACHMENT_MAX_MB", get("ATTACHMENT_MAX_MB"), 20)?,
            public_url: public_url(get("PUBLIC_URL"))?,
        }))
    }
}

/// An Entra ID in lower case, so IDs can be compared as text.
fn guid(name: &str, value: &str) -> Result<String> {
    let groups: Vec<&str> = value.split('-').collect();
    let valid = groups.iter().map(|group| group.len()).eq([8, 4, 4, 4, 12])
        && groups
            .iter()
            .all(|group| group.bytes().all(|byte| byte.is_ascii_hexdigit()));
    if valid {
        Ok(value.to_ascii_lowercase())
    } else {
        Err(error(format!("{name}: '{value}' is not an ID (GUID)")))
    }
}

fn json<T: DeserializeOwned>(name: &str, value: Option<String>) -> Result<Option<T>> {
    value
        .map(|text| serde_json::from_str(&text).map_err(|cause| error(format!("{name}: {cause}"))))
        .transpose()
}

fn admins(value: Option<String>) -> Result<Vec<Admin>> {
    let admins: Vec<Admin> = json("SWITCHBOARD_ADMINS", value)?.unwrap_or_default();
    admins
        .into_iter()
        .map(|admin| {
            Ok(Admin {
                tenant: guid("SWITCHBOARD_ADMINS", &admin.tenant)?,
                object_id: guid("SWITCHBOARD_ADMINS", &admin.object_id)?,
                label: admin.label.filter(|label| !label.is_empty()),
            })
        })
        .collect()
}

fn public_url(value: Option<String>) -> Result<Url> {
    let value = value.ok_or_else(|| error("PUBLIC_URL is required with TEAMS_APP_ID"))?;
    Url::parse(&value)
        .ok()
        .filter(|url| matches!(url.scheme(), "https" | "http") && url.has_host())
        .ok_or_else(|| error(format!("PUBLIC_URL: '{value}' is not a web address")))
}

/// A size given in megabytes, in bytes.
fn megabytes(name: &str, value: Option<String>, fallback: usize) -> Result<usize> {
    let count = match value {
        None => fallback,
        Some(value) => value
            .parse()
            .ok()
            .filter(|number| *number >= 1)
            .ok_or_else(|| error(format!("{name} must be an integer of at least 1")))?,
    };
    Ok(count.saturating_mul(1024 * 1024))
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: &str = "00000000-0000-0000-0000-0000000000aa";
    const TENANT: &str = "00000000-0000-0000-0000-000000000001";
    const PUBLIC_URL: &str = "https://agents.example.com";

    fn load(variables: &[(&str, &str)]) -> Result<Option<TeamsConfig>> {
        TeamsConfig::from_lookup(|name| {
            variables
                .iter()
                .rev()
                .find(|(known, _)| *known == name)
                .map(|(_, value)| (*value).to_owned())
        })
    }

    fn with(extra: &[(&str, &str)]) -> Result<Option<TeamsConfig>> {
        let tenants = format!("[\"{TENANT}\"]");
        let mut variables = vec![
            ("TEAMS_APP_ID", APP),
            ("SWITCHBOARD_TENANTS", &tenants),
            ("PUBLIC_URL", PUBLIC_URL),
        ];
        variables.extend_from_slice(extra);
        load(&variables)
    }

    #[test]
    fn without_an_app_id_teams_is_off() {
        assert!(
            load(&[("SWITCHBOARD_TENANTS", "broken")])
                .expect("no error")
                .is_none()
        );
        assert!(load(&[("TEAMS_APP_ID", " ")]).expect("no error").is_none());
    }

    #[test]
    fn defaults() {
        let config = with(&[]).expect("valid").expect("on");
        assert_eq!(config.tenant_id, TENANT);
        assert_eq!(config.attachment_max_bytes, 20 * 1024 * 1024);
        assert_eq!(config.public_url.as_str(), "https://agents.example.com/");
        assert!(config.admins.is_empty());
    }

    #[test]
    fn admins_are_read_in_lower_case() {
        let admins = r#"[{"tenant": "00000000-0000-0000-0000-00000000000A",
            "object_id": "00000000-0000-0000-0000-00000000000B", "label": "Ops lead"}]"#;
        let config = with(&[("SWITCHBOARD_ADMINS", admins)])
            .expect("valid")
            .expect("on");
        assert_eq!(
            config.admins,
            [Admin {
                tenant: "00000000-0000-0000-0000-00000000000a".into(),
                object_id: "00000000-0000-0000-0000-00000000000b".into(),
                label: Some("Ops lead".into()),
            }]
        );
    }

    #[test]
    fn wrong_values_are_refused_by_name() {
        for (name, value) in [
            ("TEAMS_APP_ID", "bot"),
            ("TEAMS_TENANT_ID", "tenant"),
            ("SWITCHBOARD_TENANTS", ""),
            ("SWITCHBOARD_TENANTS", "[]"),
            ("SWITCHBOARD_TENANTS", r#"["x"]"#),
            ("SWITCHBOARD_TENANTS", "not json"),
            (
                "SWITCHBOARD_ADMINS",
                r#"[{"tenant": "x", "object_id": "y"}]"#,
            ),
            (
                "SWITCHBOARD_ADMINS",
                r#"[{"tenant": "00000000-0000-0000-0000-000000000001"}]"#,
            ),
            ("ATTACHMENT_MAX_MB", "many"),
            ("ATTACHMENT_MAX_MB", "0"),
            ("PUBLIC_URL", ""),
            ("PUBLIC_URL", "agents.example.com"),
        ] {
            let refused = with(&[(name, value)]).expect_err(name);
            assert!(refused.to_string().contains(name), "{refused}");
        }
    }

    #[test]
    fn several_tenants_need_the_bots_own() {
        let several = format!("[\"{TENANT}\", \"{APP}\"]");
        assert!(with(&[("SWITCHBOARD_TENANTS", &several)]).is_err());
        let config = with(&[("SWITCHBOARD_TENANTS", &several), ("TEAMS_TENANT_ID", APP)])
            .expect("valid")
            .expect("on");
        assert_eq!(config.tenant_id, APP);
    }
}
