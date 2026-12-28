//! The contract of the egress hook (`adc.egress.hook/v1`) and the substitution of credentials.
//!
//! The sandbox's egress proxy posts a [`HookRequest`] for every request to a hooked host and applies the
//! [`HookResponse`]. The types with secrets in them have no `Debug`, so that they cannot end up in a log.

use std::collections::BTreeMap;

use base64::{Engine, engine::general_purpose::STANDARD, prelude::BASE64_STANDARD_NO_PAD};
use serde::{Deserialize, Serialize};
use switchboard_core::environment::host_matches;

pub const API_VERSION: &str = "adc.egress.hook/v1";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookRequest {
    pub api_version: String,
    /// The provider's ID of the sandbox the request comes from.
    pub sandbox_id: String,
    pub request: OutboundRequest,
}

#[derive(Deserialize)]
pub struct OutboundRequest {
    pub scheme: String,
    pub host: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub method: String,
    /// Only the headers the policy names, with names in lower case.
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HookResponse {
    pub decision: Decision,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Zero, always: a cached decision would keep a credential alive in the proxy.
    pub cache_ttl_seconds: u32,
}

#[derive(Serialize)]
#[serde(tag = "type")]
pub enum Decision {
    /// Forward the request unchanged.
    Allow,
    /// Answer with 403.
    Deny,
    /// Change headers, then forward.
    Transform { headers: Vec<HeaderChange> },
}

#[derive(Serialize)]
#[serde(tag = "operation")]
pub enum HeaderChange {
    Set { name: String, value: String },
}

/// A credential a sandbox knows only by its placeholder.
#[derive(Clone)]
pub struct Secret {
    pub placeholder: String,
    pub value: String,
    /// The hosts that may receive the value (exact names or `*.` patterns).
    pub hosts: Vec<String>,
}

/// Where a request carries a placeholder it may exchange here.
#[derive(Debug, PartialEq, Eq)]
pub struct Mention {
    /// A name that follows the placeholder after a dot: `<placeholder>.<name>`. The script chooses with it among
    /// several values a credential has.
    pub choice: Option<String>,
}

/// Looks for the placeholder in the headers, if the host may receive its value.
pub fn mention(request: &OutboundRequest, placeholder: &str, hosts: &[&str]) -> Option<Mention> {
    let host = without_port(&request.host);
    if !request.scheme.eq_ignore_ascii_case("https")
        || !hosts.iter().any(|pattern| host_matches(pattern, host))
    {
        return None;
    }
    request.headers.values().find_map(|value| {
        let decoded = basic_credentials(value).map(|(_, credentials)| credentials);
        let text = std::iter::once(value.as_str()).chain(decoded.as_deref());
        let mut after = text.filter_map(|text| Some(text.split_once(placeholder)?.1));
        let choice = after.next()?.strip_prefix('.').map(|rest| {
            let is_part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
            rest.chars().take_while(|c| is_part(*c)).collect()
        });
        Some(Mention {
            choice: choice.filter(|choice: &String| !choice.is_empty()),
        })
    })
}

/// Refuses a request, for a reason whoever made it may read.
pub fn deny(reason: String) -> HookResponse {
    response(Decision::Deny, Some(reason))
}

/// Puts the credentials the host may receive into the headers of the request, also inside `Basic` credentials.
/// Every other request passes unchanged: a placeholder is worth nothing to whoever receives it.
pub fn substitute(request: &OutboundRequest, secrets: &[Secret]) -> HookResponse {
    // Without TLS nothing proves that the server is the host the request names, and the sandbox picks the server
    if !request.scheme.eq_ignore_ascii_case("https") {
        return response(Decision::Allow, None);
    }
    let host = without_port(&request.host);
    let usable: Vec<&Secret> = secrets
        .iter()
        .filter(|secret| !secret.placeholder.is_empty())
        .filter(|secret| {
            secret
                .hosts
                .iter()
                .any(|pattern| host_matches(pattern, host))
        })
        .collect();
    let headers: Vec<HeaderChange> = request
        .headers
        .iter()
        .filter_map(|(name, value)| {
            Some(HeaderChange::Set {
                name: name.clone(),
                value: substitute_header(value, &usable)?,
            })
        })
        .collect();
    if headers.is_empty() {
        return response(Decision::Allow, None);
    }
    if headers
        .iter()
        .any(|HeaderChange::Set { value, .. }| value.contains(|c: char| c.is_ascii_control()))
    {
        let reason = "the credential has characters a header cannot carry, such as a line break";
        return response(Decision::Deny, Some(reason.to_owned()));
    }
    response(Decision::Transform { headers }, None)
}

fn response(decision: Decision, reason: Option<String>) -> HookResponse {
    HookResponse {
        decision,
        reason,
        cache_ttl_seconds: 0,
    }
}

/// The host as a request names it, without the port that may follow.
pub fn without_port(host: &str) -> &str {
    match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|byte| byte.is_ascii_digit()) => name,
        _ => host,
    }
}

/// The new value of the header, or nothing when it holds no placeholder.
fn substitute_header(value: &str, secrets: &[&Secret]) -> Option<String> {
    substitute_text(value, secrets).or_else(|| {
        let (scheme, credentials) = basic_credentials(value)?;
        let changed = substitute_text(&credentials, secrets)?;
        Some(format!("{scheme} {}", STANDARD.encode(changed)))
    })
}

/// The scheme as it is written, and the decoded text.
fn basic_credentials(value: &str) -> Option<(&str, String)> {
    let (scheme, credentials) = value.trim().split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let decoded = BASE64_STANDARD_NO_PAD
        .decode(credentials.trim().trim_end_matches('='))
        .ok()?;
    Some((scheme, String::from_utf8(decoded).ok()?))
}

fn substitute_text(text: &str, secrets: &[&Secret]) -> Option<String> {
    secrets
        .iter()
        .filter(|secret| text.contains(&secret.placeholder))
        .fold(None, |changed: Option<String>, secret| {
            let current = changed.as_deref().unwrap_or(text);
            Some(current.replace(&secret.placeholder, &secret.value))
        })
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn request(scheme: &str, host: &str, headers: Value) -> OutboundRequest {
        let body = json!({
            "apiVersion": API_VERSION,
            "sandboxId": "sandbox",
            "armSandboxGroupResourceId": "/subscriptions/…",
            "request": {
                "protocol": "http", "scheme": scheme, "host": host, "path": "/v1", "method": "POST",
                "headers": headers,
            },
        });
        serde_json::from_value::<HookRequest>(body)
            .expect("the documented payload")
            .request
    }

    fn secrets() -> Vec<Secret> {
        vec![
            Secret {
                placeholder: "placeholder-one".into(),
                value: "real-one".into(),
                hosts: vec!["api.example.com".into(), "*.git.example.com".into()],
            },
            Secret {
                placeholder: "placeholder-two".into(),
                value: "real-two".into(),
                hosts: vec!["other.example.com".into()],
            },
        ]
    }

    fn answer(scheme: &str, host: &str, headers: Value) -> Value {
        serde_json::to_value(substitute(&request(scheme, host, headers), &secrets()))
            .expect("a response is JSON")
    }

    fn allowed() -> Value {
        json!({ "decision": { "type": "Allow" }, "cacheTtlSeconds": 0 })
    }

    #[test]
    fn a_placeholder_becomes_the_credential() {
        let headers = json!({ "authorization": "Bearer placeholder-one", "x-tenant": "a" });
        assert_eq!(
            answer("https", "api.example.com", headers),
            json!({
                "decision": { "type": "Transform", "headers": [
                    { "operation": "Set", "name": "authorization", "value": "Bearer real-one" },
                ] },
                "cacheTtlSeconds": 0,
            })
        );
    }

    #[test]
    fn basic_credentials_are_decoded() {
        for encoded in [
            STANDARD.encode("x-access-token:placeholder-one"),
            BASE64_STANDARD_NO_PAD.encode("x-access-token:placeholder-one"),
        ] {
            let headers = json!({ "authorization": format!("basic {encoded}") });
            let response = answer("https", "eu.git.example.com:443", headers);
            assert_eq!(
                response["decision"]["headers"][0]["value"],
                format!("basic {}", STANDARD.encode("x-access-token:real-one"))
            );
        }
    }

    #[test]
    fn other_hosts_get_the_placeholder() {
        let headers = json!({ "authorization": "Bearer placeholder-one" });
        for host in [
            "other.example.com",
            "git.example.com",
            "api.example.com.evil.example",
        ] {
            assert_eq!(answer("https", host, headers.clone()), allowed(), "{host}");
        }
    }

    #[test]
    fn plain_http_gets_the_placeholder() {
        let headers = json!({ "authorization": "Bearer placeholder-one" });
        assert_eq!(answer("http", "api.example.com", headers), allowed());
    }

    #[test]
    fn requests_without_a_placeholder_pass() {
        for value in ["Bearer something", "Basic ???", "Basic AAAA", "Basic", ""] {
            let headers = json!({ "authorization": value });
            assert_eq!(
                answer("https", "api.example.com", headers),
                allowed(),
                "{value}"
            );
        }
    }

    #[test]
    fn a_script_chooses_among_the_values_of_a_credential() {
        let mentioned = |scheme: &str, host: &str, value: String| {
            let request = request(scheme, host, json!({ "authorization": value }));
            mention(&request, "placeholder", &["api.example.com"]).map(|mention| mention.choice)
        };
        let of = |value: &str| mentioned("https", "api.example.com", value.to_owned());
        assert_eq!(of("token placeholder"), Some(None));
        assert_eq!(
            of("token placeholder.acme-labs"),
            Some(Some("acme-labs".into()))
        );
        assert_eq!(of("token placeholder. x"), Some(None));
        assert_eq!(of("token other"), None);
        let basic = STANDARD.encode("x-access-token:placeholder.acme");
        assert_eq!(of(&format!("Basic {basic}")), Some(Some("acme".into())));
        for (scheme, host) in [("http", "api.example.com"), ("https", "example.com")] {
            assert_eq!(mentioned(scheme, host, "placeholder".into()), None);
        }
    }

    #[test]
    fn a_credential_with_a_line_break_is_refused() {
        let secret = Secret {
            placeholder: "placeholder".into(),
            value: "real\r\nx-injected: 1".into(),
            hosts: vec!["api.example.com".into()],
        };
        let request = request(
            "https",
            "api.example.com",
            json!({ "x-api-key": "placeholder" }),
        );
        let response = substitute(&request, &[secret]);
        assert!(matches!(response.decision, Decision::Deny));
        assert!(!response.reason.unwrap_or_default().contains("real"));
    }
}
