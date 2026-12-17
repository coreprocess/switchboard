//! Configuration of the Teams part: only what must not be changeable from Teams. Bindings and jobs live in the
//! database and are managed with the settings card.

use jiff::tz::TimeZone;
use serde::{Deserialize, de::DeserializeOwned};

use crate::{attachments::AttachmentType, schedule::time_zone};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ConfigError(String);

type Result<T> = std::result::Result<T, ConfigError>;

fn error(text: impl Into<String>) -> ConfigError {
    ConfigError(text.into())
}

/// Someone who may change bindings and jobs.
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
    /// Time zone of titles and notes, and the default for jobs.
    pub default_timezone: TimeZone,
    pub default_timezone_name: String,
    /// A job run longer than this got stuck (a technical limit; budgets limit cost and work).
    pub job_max_runtime_hours: u32,
    pub session_archive_after_days: u32,
    pub conversation_retention_days: u32,
    pub attachment_max_bytes: usize,
    pub attachment_types: Vec<AttachmentType>,
    /// Histories up to this size go into a continuation's first message; longer ones into a file.
    pub history_inline_limit_bytes: usize,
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
        let default_timezone_name =
            get("DEFAULT_TIMEZONE").unwrap_or_else(|| "Europe/Berlin".to_owned());
        let default_timezone = time_zone(&default_timezone_name).ok_or_else(|| {
            error(format!(
                "DEFAULT_TIMEZONE: unknown time zone '{default_timezone_name}'"
            ))
        })?;
        let number = |name: &str, fallback: u32| positive(name, get(name), fallback);
        Ok(Some(Self {
            app_id,
            tenant_id,
            tenants,
            admins: admins(get("SWITCHBOARD_ADMINS"))?,
            default_timezone,
            default_timezone_name,
            job_max_runtime_hours: number("JOB_MAX_RUNTIME_HOURS", 24)?,
            session_archive_after_days: number("SESSION_ARCHIVE_AFTER_DAYS", 30)?,
            conversation_retention_days: number("CONVERSATION_RETENTION_DAYS", 90)?,
            attachment_max_bytes: bytes(number("ATTACHMENT_MAX_MB", 20)?, 1024 * 1024),
            attachment_types: attachment_types(get("ATTACHMENT_TYPES"))?,
            history_inline_limit_bytes: bytes(number("HISTORY_INLINE_LIMIT_KB", 50)?, 1024),
        }))
    }
}

fn bytes(count: u32, unit: usize) -> usize {
    usize::try_from(count)
        .unwrap_or(usize::MAX)
        .saturating_mul(unit)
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

fn attachment_types(value: Option<String>) -> Result<Vec<AttachmentType>> {
    value
        .as_deref()
        .unwrap_or("image")
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| {
            AttachmentType::parse(name)
                .ok_or_else(|| error(format!("ATTACHMENT_TYPES: unknown type '{name}' (image)")))
        })
        .collect()
}

fn positive(name: &str, value: Option<String>, fallback: u32) -> Result<u32> {
    let Some(value) = value else {
        return Ok(fallback);
    };
    value
        .parse()
        .ok()
        .filter(|number| *number >= 1)
        .ok_or_else(|| error(format!("{name} must be an integer of at least 1")))
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: &str = "00000000-0000-0000-0000-0000000000aa";
    const TENANT: &str = "00000000-0000-0000-0000-000000000001";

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
        let mut variables = vec![("TEAMS_APP_ID", APP), ("SWITCHBOARD_TENANTS", &tenants)];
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
        assert_eq!(config.default_timezone_name, "Europe/Berlin");
        assert_eq!(config.job_max_runtime_hours, 24);
        assert_eq!(config.session_archive_after_days, 30);
        assert_eq!(config.conversation_retention_days, 90);
        assert_eq!(config.attachment_max_bytes, 20 * 1024 * 1024);
        assert_eq!(config.attachment_types, [AttachmentType::Image]);
        assert_eq!(config.history_inline_limit_bytes, 50 * 1024);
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
            ("DEFAULT_TIMEZONE", "Mars/Base"),
            ("JOB_MAX_RUNTIME_HOURS", "0"),
            ("ATTACHMENT_MAX_MB", "many"),
            ("ATTACHMENT_TYPES", "image,video"),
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
