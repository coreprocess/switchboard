//! Which account a request to GitHub is about. An app's token works for one account only.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;
use switchboard_core::credential::GithubApp;
use url::form_urlencoded;

/// `org:acme`, `repo:acme/site` and the like in a search.
static QUALIFIER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:org|user|owner|repo):([a-z0-9_-]+)").expect("a valid pattern")
});

/// The account of an HTTP request; the app's first one when the request names none the app has, as with public
/// repositories of others.
pub(crate) fn of_request<'a>(app: &'a GithubApp, host: &str, path: &str) -> &'a str {
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let mut segments = path.split('/').filter(|segment| !segment.is_empty());
    let named = if host.eq_ignore_ascii_case("api.github.com") {
        match segments.next() {
            Some("repos" | "orgs" | "users") => segments.next().map(str::to_owned),
            Some("search") => form_urlencoded::parse(query.as_bytes())
                .find(|(name, _)| name == "q")
                .and_then(|(_, query)| in_search(&query)),
            _ => None,
        }
    } else {
        segments.next().map(str::to_owned)
    };
    known(app, named.as_deref())
}

/// The account of a call of GitHub's MCP server.
pub(crate) fn of_arguments<'a>(app: &'a GithubApp, arguments: &Value) -> &'a str {
    let text = |name: &str| arguments.get(name).and_then(Value::as_str);
    let named = text("owner")
        .or_else(|| text("org"))
        .map(str::to_owned)
        .or_else(|| text("query").and_then(in_search));
    known(app, named.as_deref())
}

fn in_search(query: &str) -> Option<String> {
    QUALIFIER
        .captures(query)
        .map(|captures| captures[1].to_owned())
}

fn known<'a>(app: &'a GithubApp, named: Option<&str>) -> &'a str {
    named
        .and_then(|named| app.account(named))
        .unwrap_or_else(|| app.first_account())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::github::tests::app;

    #[test]
    fn a_request_names_its_account() {
        let app = app("https://example.vault.azure.net/keys/app");
        for (host, path, account) in [
            (
                "github.com",
                "/Acme-Labs/site.git/info/refs?service=git-upload-pack",
                "acme-labs",
            ),
            ("github.com", "/someone/public.git/info/refs", "acme"),
            (
                "api.github.com",
                "/repos/acme-labs/site/pulls?state=open",
                "acme-labs",
            ),
            ("api.github.com", "/orgs/acme-labs/repos", "acme-labs"),
            (
                "api.github.com",
                "/search/code?q=token+repo%3Aacme-labs%2Fsite",
                "acme-labs",
            ),
            ("api.github.com", "/search/code?q=token", "acme"),
            ("api.github.com", "/graphql", "acme"),
            ("api.github.com", "/", "acme"),
        ] {
            assert_eq!(of_request(&app, host, path), account, "{host}{path}");
        }
    }

    #[test]
    fn a_call_names_its_account() {
        let app = app("https://example.vault.azure.net/keys/app");
        for (arguments, account) in [
            (json!({"owner": "acme-labs", "repo": "site"}), "acme-labs"),
            (json!({"org": "ACME-LABS"}), "acme-labs"),
            (json!({"query": "is:open org:acme-labs"}), "acme-labs"),
            (json!({"query": "is:open"}), "acme"),
            (json!(null), "acme"),
        ] {
            assert_eq!(of_arguments(&app, &arguments), account, "{arguments}");
        }
    }
}
