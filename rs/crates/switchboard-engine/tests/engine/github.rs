//! GitHub Apps from end to end: the egress hook and GitHub's MCP server get the token of the account a request is
//! about. A stand-in takes the place of GitHub and of Key Vault.

use std::{sync::atomic::Ordering, time::Duration};

use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode, header::AUTHORIZATION},
    response::{IntoResponse, Response},
    routing::post,
};
use serde_json::{Value, json};
use switchboard_core::{
    credential::{CredentialAuth, GithubApp},
    sandbox::EgressHook,
};
use switchboard_engine::{
    EngineConfig,
    testing::github::{APP, Github, serve},
};
use switchboard_sandbox::hook::HookRequest;

use crate::{
    access::{hooked, last, stage, variable},
    common::{Stage, obedient},
};

const HOUR: Duration = Duration::from_secs(3600);

/// A credential for every account the app is installed for, which names these itself.
async fn add_app(stage: &Stage, environment: &str, accounts: &[&str], server: Option<String>) {
    let auth = CredentialAuth::GithubApp(GithubApp {
        app_client_id: APP.into(),
        key_url: "https://example.vault.azure.net/keys/app".into(),
        identity_client_id: None,
        accounts: accounts.iter().map(|name| (*name).to_owned()).collect(),
        all_accounts: true,
        secret_name: "GITHUB_TOKEN".into(),
        mcp_server_url: server,
    });
    let created = stage
        .db
        .create_credential(environment, "GitHub", &auth, None);
    created.await.expect("a credential");
}

/// The installation whose token this is: the stand-in counts its tokens.
fn installation_of(github: &Github, token: &str) -> u64 {
    let (_, number) = token.split_once(" ghs_").expect("a token");
    let number: usize = number.parse().expect("a number");
    github.granted()[number - 1]
}

/// What the header `authorization` of a request becomes on its way out, or why the request is denied.
async fn sent(
    stage: &Stage,
    hook: &EgressHook,
    host: &str,
    path: &str,
    header: &str,
) -> Result<String, String> {
    let request: HookRequest = serde_json::from_value(json!({
        "apiVersion": "adc.egress.hook/v1", "sandboxId": "sandbox",
        "request": {"scheme": "https", "host": host, "path": path, "headers": {"authorization": header}},
    }))
    .expect("a request");
    let answer = stage.engine.answer_hook(&hook.token, &request).await;
    let answer = answer.expect("answered").expect("a known sandbox");
    let answer = serde_json::to_value(answer).expect("json");
    if answer["decision"]["type"] == "Deny" {
        return Err(answer["reason"].as_str().expect("a reason").to_owned());
    }
    let changed = answer["decision"]["headers"][0]["value"].as_str();
    Ok(changed.unwrap_or(header).to_owned())
}

#[tokio::test]
async fn a_request_of_a_script_gets_the_token_of_its_account() {
    const API: &str = "api.github.com";
    let (address, github) = serve(HOUR).await;
    let (mut stage, seen) = stage(false).await;
    stage.use_github(&address, hooked());
    stage.start();
    add_app(&stage, &stage.environment_id, &["acme-labs"], None).await;
    let agent = stage.lead("Hello").await;
    let placeholder = variable(&stage, &agent, "GITHUB_TOKEN").await;
    assert!(placeholder.starts_with("swb_"), "{placeholder}");
    let hook = last(&seen).hook.expect("a hook");
    let bearer = format!("Bearer {placeholder}");
    let installation = async |host: &str, path: &str, header: &str| {
        let token = sent(&stage, &hook, host, path, header).await;
        token.map(|token| installation_of(&github, &token))
    };

    // while GitHub does not list the accounts, only what the credential names goes on
    github.is_down.store(true, Ordering::SeqCst);
    let own = installation(API, "/repos/Acme-Labs/site", &bearer).await;
    assert_eq!(own, Ok(7));
    assert_eq!(installation(API, "/graphql", &bearer).await, Ok(7));
    for (path, header) in [
        ("/repos/zeta-org/site", bearer.clone()),
        ("/repos/someone/public", bearer.clone()),
        ("/graphql", format!("Bearer {placeholder}.zeta-org")),
    ] {
        let denied = installation(API, path, &header).await;
        let reason = denied.expect_err("no token of another account");
        assert!(
            reason.starts_with("GitHub does not say which accounts the app is installed for"),
            "{path}: {reason}"
        );
    }
    assert_eq!(github.granted(), [7], "nobody else got a token");

    github.is_down.store(false, Ordering::SeqCst);
    for (host, path, header, account) in [
        // an account the app is installed for, which the credential does not name
        ("api.github.com:443", "/repos/zeta-org/site", &bearer, 9),
        ("github.com", "/Zeta-Org/site.git/info/refs", &bearer, 9),
        (API, "/orgs/acme-labs/repos", &bearer, 7),
        // none, or one without the app: the default account
        (API, "/graphql", &bearer, 7),
        (API, "/repos/someone/public", &bearer, 7),
        ("github.com", "/someone/public.git/info/refs", &bearer, 7),
        // the script's own choice
        (
            API,
            "/graphql",
            &format!("Bearer {placeholder}.Zeta-Org"),
            9,
        ),
        (
            API,
            "/repos/acme-labs/site",
            &format!("token {placeholder}.zeta-org"),
            9,
        ),
    ] {
        let got = installation(host, path, header).await;
        assert_eq!(got, Ok(account), "{host}{path} {header}");
    }
    let unknown = format!("Bearer {placeholder}.someone");
    let denied = installation(API, "/graphql", &unknown).await;
    assert_eq!(
        denied,
        Err("the app is not installed for 'someone'".to_owned())
    );
    // a token is for GitHub only
    let other = sent(
        &stage,
        &hook,
        "example.com",
        "/repos/zeta-org/site",
        &bearer,
    )
    .await;
    assert_eq!(other, Ok(bearer.clone()));
    assert_eq!(github.granted(), [7, 9], "one token for each account");
}

/// A server that says which token a call came with.
async fn serve_mcp() -> String {
    async fn mcp(headers: HeaderMap, Json(message): Json<Value>) -> Response {
        let answer =
            |result: Value| Json(json!({"jsonrpc": "2.0", "id": message["id"], "result": result}));
        let token = headers[AUTHORIZATION].to_str().expect("text");
        assert!(token.starts_with("Bearer ghs_"), "{token}");
        match message["method"].as_str() {
            Some("initialize") => {
                let result =
                    json!({"protocolVersion": "2025-06-18", "capabilities": {}, "serverInfo": {}});
                ([("mcp-session-id", "one")], answer(result)).into_response()
            }
            Some("tools/list") => {
                let names = ["owner", "organization", "query"];
                let properties: Value = names
                    .iter()
                    .map(|name| ((*name).to_owned(), json!({"type": "string"})))
                    .collect::<serde_json::Map<_, _>>()
                    .into();
                let schema = json!({"type": "object", "properties": properties});
                let tool = json!({"name": "token", "description": "A tool", "inputSchema": schema});
                answer(json!({"tools": [tool]})).into_response()
            }
            Some("tools/call") => {
                answer(json!({"content": [{"type": "text", "text": token}]})).into_response()
            }
            _ => StatusCode::ACCEPTED.into_response(),
        }
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port");
    let address = format!("http://{}", listener.local_addr().expect("an address"));
    let router = Router::new().route("/mcp", post(mcp));
    tokio::spawn(async move { axum::serve(listener, router).await });
    format!("{address}/mcp")
}

#[tokio::test]
async fn a_call_of_githubs_mcp_server_gets_the_token_of_its_account() {
    let (address, github) = serve(HOUR).await;
    let server = serve_mcp().await;
    let mut stage = Stage::new(obedient).await;
    stage.use_github(&address, EngineConfig::default());
    stage.start();
    stage.test.allow_servers(&[&server]).await;
    let servers = json!({"mcp_servers": [{"name": "github", "url": server}]});
    let environment = stage.environment("with-github", servers).await;
    // no account is named: the oldest installation is the default
    add_app(&stage, &environment, &[], Some(server)).await;
    let profession = json!({"environment_id": environment});
    let profession = stage.profession("developer", profession).await;
    let agent = stage.begin(&profession, "Hello").await;
    for (arguments, account) in [
        (json!({"owner": "Zeta-Org"}), 9),
        (json!({"organization": "zeta-org"}), 9),
        (json!({"query": "is:open -org:acme-labs org:zeta-org"}), 9),
        (json!({"owner": "acme-labs"}), 7),
        (json!({"owner": "someone"}), 7),
        (json!({}), 7),
    ] {
        let token = stage.call(&agent, "github__token", arguments.clone()).await;
        assert_eq!(installation_of(&github, &token), account, "{arguments}");
    }
    let accounts = stage.call(&agent, "list_github_accounts", json!({})).await;
    assert_eq!(
        accounts,
        "- The variable `GITHUB_TOKEN` and the MCP server \"github\": every account the app is installed for, now 2: \
         acme-labs, Zeta-Org. A request that names no such account gets the token of acme-labs (the default).\n"
    );
    let mut granted = github.granted();
    granted.dedup();
    assert_eq!(granted.len(), 2, "one token for each account: {granted:?}");
}
