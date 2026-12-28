//! Which account a request to GitHub names. An app's token works for one account only; `GithubApps::account_for`
//! says whose token a request gets.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;
use switchboard_sandbox::hook::without_port;
use url::form_urlencoded;

/// `org:acme`, `repo:acme/site` and the like in a search.
static QUALIFIER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:org|user|owner|repo):([a-z0-9_-]+)").expect("a valid pattern")
});

/// The account an HTTP request names: in its path, or in its search.
pub(crate) fn in_request(host: &str, path: &str) -> Option<String> {
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let mut segments = path.split('/').filter(|segment| !segment.is_empty());
    if !without_port(host).eq_ignore_ascii_case("api.github.com") {
        return segments.next().map(str::to_owned);
    }
    match segments.next() {
        Some("repos" | "orgs" | "users") => segments.next().map(str::to_owned),
        Some("search") => form_urlencoded::parse(query.as_bytes())
            .find(|(name, _)| name == "q")
            .and_then(|(_, query)| in_search(&query).map(str::to_owned)),
        _ => None,
    }
}

/// The account a call of GitHub's MCP server names.
pub(crate) fn in_arguments(arguments: &Value) -> Option<&str> {
    let text = |name: &str| arguments.get(name).and_then(Value::as_str);
    ["owner", "org", "organization"]
        .into_iter()
        .find_map(text)
        .or_else(|| text("query").and_then(in_search))
}

/// The first account a search is limited to. A qualifier after `-` excludes an account, so it names none.
fn in_search(query: &str) -> Option<&str> {
    QUALIFIER.captures_iter(query).find_map(|captures| {
        let qualifier = captures.get(0)?;
        let is_negated = query[..qualifier.start()].ends_with('-');
        captures
            .get(1)
            .filter(|_| !is_negated)
            .map(|account| account.as_str())
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_request_names_its_account() {
        for (host, path, account) in [
            (
                "github.com",
                "/Acme-Labs/site.git/info/refs?service=git-upload-pack",
                Some("Acme-Labs"),
            ),
            (
                "api.github.com",
                "/repos/acme-labs/site/pulls?state=open",
                Some("acme-labs"),
            ),
            ("api.github.com", "/orgs/acme-labs/repos", Some("acme-labs")),
            (
                "api.github.com:443",
                "/repos/acme-labs/site",
                Some("acme-labs"),
            ),
            ("API.GitHub.com:443", "/graphql", None),
            ("github.com:443", "/acme-labs/site.git", Some("acme-labs")),
            ("api.github.com", "/users/someone", Some("someone")),
            (
                "api.github.com",
                "/search/code?q=token+repo%3Aacme-labs%2Fsite",
                Some("acme-labs"),
            ),
            (
                "api.github.com",
                "/search/issues?q=-org%3Abeta+org%3Aacme+is%3Aopen",
                Some("acme"),
            ),
            (
                "api.github.com",
                "/search/issues?q=-repo%3Abeta%2Fsite",
                None,
            ),
            ("api.github.com", "/search/code?q=token", None),
            ("api.github.com", "/graphql", None),
            ("api.github.com", "/", None),
            ("github.com", "/", None),
        ] {
            let named = in_request(host, path);
            assert_eq!(named.as_deref(), account, "{host}{path}");
        }
    }

    #[test]
    fn a_call_names_its_account() {
        for (arguments, account) in [
            (
                json!({"owner": "acme-labs", "repo": "site"}),
                Some("acme-labs"),
            ),
            (json!({"org": "ACME-LABS"}), Some("ACME-LABS")),
            (json!({"organization": "acme-labs"}), Some("acme-labs")),
            (json!({"query": "-org:beta org:acme is:open"}), Some("acme")),
            (json!({"query": "is:open -user:beta"}), None),
            (json!({"query": "is:open org:acme-labs"}), Some("acme-labs")),
            (json!({"query": "is:open"}), None),
            (json!(null), None),
        ] {
            assert_eq!(in_arguments(&arguments), account, "{arguments}");
        }
    }
}
