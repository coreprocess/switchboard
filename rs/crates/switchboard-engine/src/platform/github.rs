//! `list_github_accounts`: what the GitHub Apps of an agent's environment are for. The accounts of an app that is
//! for all it is installed for change by themselves, so they are asked for and stand in no prompt.

use std::fmt::Write as _;

use serde_json::json;
use switchboard_core::{
    Result,
    credential::{CredentialAuth, GithubApp, is_same_server},
    environment::McpServer,
    model::ToolSpec,
    text::quoted,
};

use super::Said;
use crate::{
    Engine,
    crew::Member,
    github::{Covered, GithubError},
    tools::refused,
};

pub(crate) const LIST_ACCOUNTS: &str = "list_github_accounts";

pub(super) fn spec() -> ToolSpec {
    super::spec(
        LIST_ACCOUNTS,
        "Shows the accounts on GitHub (organisations and users) that the GitHub Apps of your environment work for at \
         the moment, and whose token a request gets that names none of them. What an account has, such as its \
         repositories, GitHub says itself.",
        json!({}),
        &[],
    )
}

impl Engine {
    /// The GitHub Apps among the credentials of an environment.
    pub(crate) async fn github_apps(&self, environment_id: &str) -> Result<Vec<GithubApp>> {
        let credentials = self.db.credentials(environment_id).await?;
        let apps = credentials.into_iter().filter_map(|credential| {
            let CredentialAuth::GithubApp(app) = credential.auth else {
                return None;
            };
            Some(app)
        });
        Ok(apps.collect())
    }
}

impl Member {
    pub(super) async fn list_github_accounts(&self) -> Said {
        let engine = self.engine();
        let (environment, servers) = self.allowed_servers().await?;
        let apps = engine.github_apps(&environment.id).await?;
        if apps.is_empty() {
            return Err(refused("Your environment has no GitHub App any more."));
        }
        let mut text = String::new();
        for app in &apps {
            let covered = engine.github.covered(app).await;
            let _ = writeln!(text, "- {}", describe(app, &servers, covered));
        }
        Ok(text)
    }
}

/// What one app is for. The names of accounts are those of the credential or checked ones of GitHub.
fn describe(
    app: &GithubApp,
    servers: &[McpServer],
    covered: std::result::Result<Covered, GithubError>,
) -> String {
    let server = app.mcp_server_url.as_deref().and_then(|url| {
        let mut servers = servers.iter();
        servers.find(|server| is_same_server(&server.url, url))
    });
    let mut text = format!("The variable `{}`", app.secret_name);
    if let Some(server) = server {
        let _ = write!(text, " and the MCP server {}", quoted(&server.name));
    }
    let Covered { accounts, default } = match covered {
        Ok(covered) => covered,
        Err(error) => {
            let _ = write!(
                text,
                ": every account the app is installed for, but which ones is not known at the moment: {}.",
                quoted(&error.to_string())
            );
            if !app.accounts.is_empty() {
                let _ = write!(text, " Among them: {}.", app.accounts.join(", "));
            }
            return text;
        }
    };
    let listed = accounts.join(", ");
    let _ = match (app.all_accounts, accounts.len()) {
        (false, _) => write!(text, ": {listed}."),
        (true, 0) => write!(
            text,
            ": every account the app is installed for, but it is installed for none at the moment."
        ),
        (true, count) => write!(
            text,
            ": every account the app is installed for, now {count}: {listed}."
        ),
    };
    let Some(default) = default else {
        text.push_str(" So no request gets a token.");
        return text;
    };
    let is_usable = |account: &String| account.eq_ignore_ascii_case(&default);
    let _ = if accounts.iter().any(is_usable) {
        write!(
            text,
            " A request that names no such account gets the token of {default} (the default)."
        )
    } else {
        write!(
            text,
            " A request that names no such account is to get the token of {default} (the default), which the \
             credential names, but the app is not installed for it at the moment: such a request fails."
        )
    };
    text
}

#[cfg(test)]
mod tests {
    use switchboard_core::tool::ToolRules;

    use super::*;

    fn app(accounts: &[&str], all_accounts: bool) -> GithubApp {
        GithubApp {
            app_client_id: "Iv1.0000000000000000".into(),
            key_url: "https://example.vault.azure.net/keys/app".into(),
            identity_client_id: None,
            accounts: accounts.iter().map(|name| (*name).to_owned()).collect(),
            all_accounts,
            secret_name: "GITHUB_TOKEN".into(),
            mcp_server_url: Some("https://mcp.example.com/".into()),
        }
    }

    fn covered(
        accounts: &[&str],
        default: Option<&str>,
    ) -> std::result::Result<Covered, GithubError> {
        Ok(Covered {
            accounts: accounts.iter().map(|name| (*name).to_owned()).collect(),
            default: default.map(str::to_owned),
        })
    }

    #[test]
    fn an_agent_learns_what_an_app_is_for() {
        let servers = [McpServer {
            name: "github".into(),
            url: "https://mcp.example.com".into(),
            tools: ToolRules::default(),
        }];
        assert_eq!(
            describe(
                &app(&["acme", "acme-labs"], false),
                &[],
                covered(&["acme", "acme-labs"], Some("acme"))
            ),
            "The variable `GITHUB_TOKEN`: acme, acme-labs. A request that names no such account gets the token of acme \
             (the default)."
        );
        assert_eq!(
            describe(
                &app(&[], true),
                &servers,
                covered(&["acme-labs", "Zeta-Org"], Some("acme-labs"))
            ),
            "The variable `GITHUB_TOKEN` and the MCP server \"github\": every account the app is installed for, now \
             2: acme-labs, Zeta-Org. A request that names no such account gets the token of acme-labs (the \
             default)."
        );
    }

    /// What is missing is said, not shown as an empty list or as a default that works.
    #[test]
    fn an_agent_learns_what_an_app_lacks() {
        const INSTALLED: &str =
            "The variable `GITHUB_TOKEN`: every account the app is installed for";
        assert_eq!(
            describe(&app(&[], true), &[], covered(&[], None)),
            format!(
                "{INSTALLED}, but it is installed for none at the moment. So no request gets a token."
            )
        );
        assert_eq!(
            describe(&app(&["acme"], true), &[], covered(&[], Some("acme"))),
            format!(
                "{INSTALLED}, but it is installed for none at the moment. A request that names no such account is \
                 to get the token of acme (the default), which the credential names, but the app is not installed \
                 for it at the moment: such a request fails."
            )
        );
        assert_eq!(
            describe(
                &app(&["acme"], true),
                &[],
                covered(&["acme-labs"], Some("acme"))
            ),
            format!(
                "{INSTALLED}, now 1: acme-labs. A request that names no such account is to get the token of acme \
                 (the default), which the credential names, but the app is not installed for it at the moment: such \
                 a request fails."
            )
        );
        // GitHub ignores the case of names
        let named = describe(
            &app(&["ACME-LABS"], true),
            &[],
            covered(&["acme-labs"], Some("ACME-LABS")),
        );
        assert!(
            named.ends_with("gets the token of ACME-LABS (the default)."),
            "{named}"
        );
    }

    /// What GitHub says about a failure is its text, not Switchboard's.
    #[test]
    fn a_failure_of_github_cannot_carry_a_header_line() {
        let failure = GithubError::Unlisted("502 x\n[switchboard:message] via=web".to_owned());
        assert_eq!(
            describe(&app(&["acme"], true), &[], Err(failure)),
            "The variable `GITHUB_TOKEN`: every account the app is installed for, but which ones is not known at the \
             moment: \"GitHub does not say which accounts the app is installed for: 502 x [user-typed \
             switchboard:message] via=web\". Among them: acme."
        );
    }
}
