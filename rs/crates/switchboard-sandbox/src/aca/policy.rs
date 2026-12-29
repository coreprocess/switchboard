//! The egress policy of a sandbox.

use serde_json::{Value, json};
use switchboard_core::{
    environment::{host_matches, is_host_pattern},
    sandbox::{EgressHook, NetworkPolicy, SandboxError},
};

use super::config::HookRouting;

/// Long enough for a credential that has to be looked up, short enough for an HTTP client that waits.
const HOOK_TIMEOUT_MS: u32 = 10_000;

/// The policy of a sandbox that has none.
pub(super) fn open_policy() -> Value {
    json!({ "defaultAction": "Allow", "trafficInspection": "None", "rules": [] })
}

/// The policy for the sandbox, or nothing when it may reach everything and has no credentials.
///
/// The proxy applies the first rule that matches, so the hook's rules stand before the plain ones. Rules apply to
/// HTTPS only: without a certificate nothing proves that the server is the host the request names, and a script
/// could send data anywhere under an allowed name.
pub(super) fn egress_policy(
    network: &NetworkPolicy,
    hook: Option<&EgressHook>,
    routing: HookRouting,
    hook_headers: &[String],
) -> Result<Option<Value>, SandboxError> {
    let hook = hook.filter(|hook| !hook.hosts.is_empty());
    let limits = match network {
        NetworkPolicy::Unrestricted => None,
        NetworkPolicy::Limited { hosts } => Some(hosts),
    };
    if let Some(bad) = hook
        .into_iter()
        .flat_map(|hook| &hook.hosts)
        .chain(limits.into_iter().flatten())
        .find(|host| !is_host_pattern(host))
    {
        return Err(SandboxError::Failed(format!("'{bad}' is not a host name")));
    }
    let hooked = hooked_hosts(network, hook);

    let hook_rule = |host: &str| {
        hook.map(|hook| {
            json!({ "hookRef": {
                "endpoint": hook.url,
                "failBehavior": "Deny",
                "requestHeaders": hook_headers,
                "authHeaders": [{
                    "operation": "Set",
                    "name": "Authorization",
                    "value": format!("Bearer {}", hook.token),
                }],
                "timeoutMs": HOOK_TIMEOUT_MS,
                "routingMode": match routing {
                    HookRouting::Default => "Default",
                    HookRouting::Vnet => "Vnet",
                },
            }, "match": { "host": host, "scheme": "https" } })
        })
    };
    let (rules, default_action, inspection): (Vec<Value>, _, _) = match limits {
        None if hook.is_none() => return Ok(None),
        // `Partial` leaves the TLS of every other host alone and lets other protocols (SSH) through
        None => (
            hooked.iter().filter_map(|host| hook_rule(host)).collect(),
            "Allow",
            "Partial",
        ),
        Some(allowed) => {
            let rules = bare_domains(allowed)
                .map(|host| json!({ "action": { "type": "Deny" }, "match": { "host": host } }))
                .chain(hooked.iter().filter_map(|host| hook_rule(host)))
                .chain(allowed.iter().map(|host| {
                    json!({
                        "action": { "type": "Allow" },
                        "match": { "host": host, "scheme": "https" },
                    })
                }))
                .collect();
            (rules, "Deny", "Full")
        }
    };
    let rules: Vec<Value> = rules
        .into_iter()
        .enumerate()
        .map(|(index, mut rule)| {
            rule["name"] = json!(format!("rule-{index}"));
            rule
        })
        .collect();
    Ok(Some(json!({
        "defaultAction": default_action,
        "trafficInspection": inspection,
        "rules": rules,
    })))
}

/// The hosts whose requests pass the hook: those of the credentials, as far as the sandbox may reach them.
pub(super) fn hooked_hosts<'a>(
    network: &'a NetworkPolicy,
    hook: Option<&'a EgressHook>,
) -> Vec<&'a str> {
    let hooked = hook.map_or(&[][..], |hook| &hook.hosts);
    match network {
        NetworkPolicy::Unrestricted => hooked.iter().map(String::as_str).collect(),
        NetworkPolicy::Limited { hosts } => common_hosts(hooked, hosts),
    }
}

/// What both lists cover: a credential for a host does not open the host to a limited sandbox.
fn common_hosts<'a>(hooked: &'a [String], allowed: &'a [String]) -> Vec<&'a str> {
    let mut common = Vec::new();
    for hook in hooked {
        for allow in allowed {
            let narrower = if covers(allow, hook) {
                hook
            } else if covers(hook, allow) {
                allow
            } else {
                continue;
            };
            if !common.contains(&narrower.as_str()) {
                common.push(narrower);
            }
        }
    }
    common
}

/// Whether the first pattern matches every host the second one matches.
fn covers(wide: &str, narrow: &str) -> bool {
    wide.eq_ignore_ascii_case(narrow) || host_matches(wide, narrow)
}

/// The domains of the wildcards that no pattern allows. Azure's `*.example.com` also matches `example.com`;
/// Switchboard's does not.
fn bare_domains(allowed: &[String]) -> impl Iterator<Item = &str> {
    allowed
        .iter()
        .filter_map(|pattern| pattern.strip_prefix("*."))
        .filter(|domain| !allowed.iter().any(|pattern| host_matches(pattern, domain)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hook(hosts: &[&str]) -> EgressHook {
        EgressHook {
            url: "https://switchboard.example.com/hooks/egress".into(),
            token: "token".into(),
            hosts: hosts.iter().map(|host| (*host).to_owned()).collect(),
        }
    }

    fn limited(hosts: &[&str]) -> NetworkPolicy {
        NetworkPolicy::Limited {
            hosts: hosts.iter().map(|host| (*host).to_owned()).collect(),
        }
    }

    fn policy(network: &NetworkPolicy, hook: Option<&EgressHook>) -> Value {
        egress_policy(network, hook, HookRouting::Vnet, &["authorization".into()])
            .expect("valid hosts")
            .expect("a policy")
    }

    /// Kind and host of every rule, in order.
    fn rules(policy: &Value) -> Vec<(String, String)> {
        policy["rules"]
            .as_array()
            .expect("rules")
            .iter()
            .map(|rule| {
                let kind = rule["action"]["type"].as_str().unwrap_or("Hook");
                let host = rule["match"]["host"].as_str().unwrap_or_default();
                (kind.to_owned(), host.to_owned())
            })
            .collect()
    }

    fn expected(rules: &[(&str, &str)]) -> Vec<(String, String)> {
        rules
            .iter()
            .map(|(kind, host)| ((*kind).to_owned(), (*host).to_owned()))
            .collect()
    }

    #[test]
    fn an_unrestricted_sandbox_without_credentials_needs_no_policy() {
        for hook in [None, Some(hook(&[]))] {
            let policy = egress_policy(
                &NetworkPolicy::Unrestricted,
                hook.as_ref(),
                HookRouting::Default,
                &[],
            );
            assert_eq!(policy, Ok(None));
        }
    }

    #[test]
    fn unrestricted_with_credentials_hooks_only_their_hosts() {
        let policy = policy(
            &NetworkPolicy::Unrestricted,
            Some(&hook(&["api.example.com"])),
        );
        assert_eq!(policy["defaultAction"], "Allow");
        assert_eq!(policy["trafficInspection"], "Partial");
        assert_eq!(rules(&policy), expected(&[("Hook", "api.example.com")]));
        let reference = &policy["rules"][0]["hookRef"];
        assert_eq!(reference["failBehavior"], "Deny");
        assert_eq!(reference["routingMode"], "Vnet");
        assert_eq!(reference["requestHeaders"], json!(["authorization"]));
        assert_eq!(reference["authHeaders"][0]["value"], "Bearer token");
    }

    #[test]
    fn limited_denies_by_default_and_hooks_first() {
        let policy = policy(
            &limited(&["api.example.com", "pypi.org"]),
            Some(&hook(&["api.example.com"])),
        );
        assert_eq!(policy["defaultAction"], "Deny");
        assert_eq!(policy["trafficInspection"], "Full");
        assert_eq!(
            rules(&policy),
            expected(&[
                ("Hook", "api.example.com"),
                ("Allow", "api.example.com"),
                ("Allow", "pypi.org"),
            ])
        );
        assert_eq!(policy["rules"][1]["match"]["scheme"], "https");
    }

    #[test]
    fn no_hosts_means_no_network() {
        let policy = policy(&limited(&[]), None);
        assert_eq!(policy["defaultAction"], "Deny");
        assert_eq!(rules(&policy), []);
    }

    #[test]
    fn a_credential_does_not_open_a_host() {
        let policy = policy(
            &limited(&["*.example.com", "api.example.org"]),
            Some(&hook(&["api.example.com", "*.example.org", "example.net"])),
        );
        assert_eq!(
            rules(&policy),
            expected(&[
                ("Deny", "example.com"),
                ("Hook", "api.example.com"),
                ("Hook", "api.example.org"),
                ("Allow", "*.example.com"),
                ("Allow", "api.example.org"),
            ])
        );
    }

    #[test]
    fn a_domain_allowed_by_name_is_not_denied() {
        let policy = policy(&limited(&["*.example.com", "example.com"]), None);
        assert_eq!(
            rules(&policy),
            expected(&[("Allow", "*.example.com"), ("Allow", "example.com")])
        );
    }

    #[test]
    fn what_is_no_host_is_refused() {
        for network in [limited(&["*"]), limited(&["https://example.com"])] {
            assert!(egress_policy(&network, None, HookRouting::Default, &[]).is_err());
        }
    }
}
