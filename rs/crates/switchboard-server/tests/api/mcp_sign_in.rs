//! Signing in for an MCP client, with a stand-in for Microsoft Entra ID.

use std::{path::PathBuf, sync::Arc};

use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
    response::Response,
};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use switchboard_core::id::random_token;
use switchboard_db::testing::TestDb;
use switchboard_server::identity::Authenticator;
use url::{Url, form_urlencoded};

use crate::{
    common::{Server, read},
    entra::{APP, CLUSTER_TOKEN, Entra, TENANT},
};

const RETURN: &str = "http://localhost:4000/callback";
const VERIFIER: &str = "a-verifier-that-is-long-enough-for-the-standard";

/// The file the cluster puts into the pod.
struct TokenFile(PathBuf);

impl TokenFile {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("switchboard-test-{}", random_token(12)));
        std::fs::write(&path, format!("{CLUSTER_TOKEN}\n")).expect("written");
        Self(path)
    }
}

impl Drop for TokenFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

struct Stage {
    entra: Entra,
    token_file: TokenFile,
    server: Server,
}

impl Stage {
    async fn new() -> Self {
        let entra = Entra::start().await;
        let token_file = TokenFile::new();
        let server = pod(Arc::new(TestDb::new().await), &entra, &token_file);
        Self {
            entra,
            token_file,
            server,
        }
    }

    fn another_pod(&self) -> Server {
        pod(
            Arc::clone(&self.server.test_db),
            &self.entra,
            &self.token_file,
        )
    }

    /// Everything up to the code the client gets.
    async fn code(&self, client: &str) -> String {
        let back = self.sign_in(&self.server, client).await;
        param(&back, "code").expect("a code")
    }

    async fn sign_in(&self, server: &Server, client: &str) -> Url {
        let (cookie, attempt) = consent(server, client).await;
        let at_entra = confirm(server, Some(&cookie), &attempt).await;
        let back = self.entra.sign_in(&location(&at_entra));
        location(&visit(server, &back, Some(&cookie)).await)
    }

    async fn tokens(&self, client: &str) -> Value {
        let code = self.code(client).await;
        let (status, tokens) = redeem(&self.server, client, &code).await;
        assert_eq!(status, StatusCode::OK, "{tokens}");
        tokens
    }
}

fn pod(test_db: Arc<TestDb>, entra: &Entra, token_file: &TokenFile) -> Server {
    let variables = [
        ("ENTRA_TENANT_ID", TENANT),
        ("ENTRA_CLIENT_ID", APP),
        (
            "AZURE_FEDERATED_TOKEN_FILE",
            token_file.0.to_str().expect("text"),
        ),
    ];
    Server::on(test_db, &variables, |sign_in| {
        Authenticator::with_authority(sign_in, &entra.authority).expect("set up")
    })
}

fn param(url: &Url, name: &str) -> Option<String> {
    url.query_pairs()
        .find_map(|(key, value)| (key == name).then(|| value.into_owned()))
}

fn location(response: &Response) -> Url {
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let target = response.headers()[header::LOCATION].to_str();
    Url::parse(target.expect("text")).expect("an address")
}

async fn visit(server: &Server, path: &str, cookie: Option<&str>) -> Response {
    let mut request = Request::get(path);
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, format!("other=1; {cookie}"));
    }
    server
        .raw(request.body(Body::empty()).expect("a request"))
        .await
}

async fn submit(
    server: &Server,
    path: &str,
    fields: &[(&str, &str)],
    cookie: Option<&str>,
) -> Response {
    let body: String = form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields)
        .finish();
    let mut request =
        Request::post(path).header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, cookie);
    }
    server
        .raw(request.body(Body::from(body)).expect("a request"))
        .await
}

async fn register(server: &Server) -> String {
    let registration = json!({
        "client_name": "Claude <Code>", "redirect_uris": [RETURN], "token_endpoint_auth_method": "none",
        "application_type": "native",
    });
    let client = server.ok("POST", "/oauth/mcp/register", Some(registration));
    client.await["client_id"]
        .as_str()
        .expect("an ID")
        .to_owned()
}

fn challenge(verifier: &str) -> String {
    BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(verifier))
}

/// The address of the sign-in page; `change` replaces parameters, an empty value removes one.
fn authorize(client: &str, change: &[(&str, &str)]) -> String {
    let challenge = challenge(VERIFIER);
    let base = [
        ("client_id", client),
        ("redirect_uri", RETURN),
        ("response_type", "code"),
        ("state", "client-state"),
        ("code_challenge", challenge.as_str()),
        ("code_challenge_method", "S256"),
        ("resource", "http://localhost:8080/mcp"),
    ];
    let pairs = base.iter().filter_map(|(name, value)| {
        let changed = change.iter().find(|(changed, _)| changed == name);
        let value = changed.map_or(*value, |(_, value)| *value);
        (!value.is_empty()).then_some((*name, value))
    });
    let query = form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish();
    format!("/oauth/mcp/authorize?{query}")
}

/// Opens the sign-in page; returns the browser's cookie and the form's content.
async fn consent(server: &Server, client: &str) -> (String, String) {
    let response = visit(server, &authorize(client, &[]), None).await;
    assert_eq!(response.status(), StatusCode::OK);
    let cookie = response.headers()[header::SET_COOKIE].to_str();
    let cookie = cookie.expect("text").to_owned();
    assert!(cookie.contains("HttpOnly; SameSite=Lax"), "{cookie}");
    let cookie = cookie.split(';').next().expect("a pair").to_owned();
    let page = to_bytes(response.into_body(), usize::MAX).await;
    let page = String::from_utf8(page.expect("a page").to_vec()).expect("text");
    assert!(page.contains("Claude &lt;Code&gt;") && page.contains("localhost:4000"));
    let (_, rest) = page
        .split_once("name=\"attempt\" value=\"")
        .expect("a form");
    (cookie, rest.split('"').next().expect("a value").to_owned())
}

async fn confirm(server: &Server, cookie: Option<&str>, attempt: &str) -> Response {
    let fields = [("attempt", attempt)];
    submit(server, "/oauth/mcp/authorize", &fields, cookie).await
}

async fn redeem(server: &Server, client: &str, code: &str) -> (StatusCode, Value) {
    redeem_with(server, client, code, VERIFIER, RETURN).await
}

async fn redeem_with(
    server: &Server,
    client: &str,
    code: &str,
    verifier: &str,
    redirect_uri: &str,
) -> (StatusCode, Value) {
    let fields = [
        ("grant_type", "authorization_code"),
        ("client_id", client),
        ("code", code),
        ("code_verifier", verifier),
        ("redirect_uri", redirect_uri),
        ("resource", "http://localhost:8080/mcp"),
    ];
    read(submit(server, "/oauth/mcp/token", &fields, None).await).await
}

async fn renew(server: &Server, client: &str, tokens: &Value) -> (StatusCode, Value) {
    let fields = [
        ("grant_type", "refresh_token"),
        ("client_id", client),
        (
            "refresh_token",
            tokens["refresh_token"].as_str().expect("a token"),
        ),
    ];
    read(submit(server, "/oauth/mcp/token", &fields, None).await).await
}

fn access(tokens: &Value) -> Option<String> {
    Some(tokens["access_token"].as_str().expect("a token").to_owned())
}

async fn status(server: &mut Server, token: Option<String>) -> StatusCode {
    server.token = token;
    server.mcp("tools/list", json!({})).await.0
}

#[tokio::test]
async fn a_client_finds_its_way_to_an_agent() {
    let mut stage = Stage::new().await;
    let refused = visit(&stage.server, "/mcp", None).await;
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    let challenge = refused.headers()[header::WWW_AUTHENTICATE].to_str();
    let challenge = challenge.expect("text");
    assert_eq!(
        challenge,
        "Bearer scope=\"switchboard\", \
         resource_metadata=\"http://localhost:8080/.well-known/oauth-protected-resource/mcp\""
    );
    let resource = "/.well-known/oauth-protected-resource/mcp";
    let resource = stage.server.ok("GET", resource, None).await;
    assert_eq!(resource["resource"], "http://localhost:8080/mcp");
    let issuer = "http://localhost:8080";
    assert_eq!(resource["authorization_servers"], json!([issuer]));
    let metadata = "/.well-known/oauth-authorization-server";
    let metadata = stage.server.ok("GET", metadata, None).await;
    assert_eq!(metadata["issuer"], issuer);
    assert_eq!(
        metadata["code_challenge_methods_supported"],
        json!(["S256"])
    );

    // a profession and an agent of somebody else, over the API
    let admin = stage.entra.token(|claims| {
        claims["roles"] = json!(["Switchboard.Admin"]);
        claims["oid"] = json!("someone else");
    });
    stage.server.token = Some(admin.clone());
    let reachable = json!({"reachable_over_mcp": true});
    let profession = stage.server.profession("ops", reachable).await;
    let theirs = stage.server.start(&profession, "Theirs").await;
    stage.server.token = None;

    let client = register(&stage.server).await;
    let back = stage.sign_in(&stage.server, &client).await;
    assert!(back.as_str().starts_with(RETURN));
    assert_eq!(param(&back, "state").as_deref(), Some("client-state"));
    assert_eq!(param(&back, "iss").as_deref(), Some(issuer));
    let code = param(&back, "code").expect("a code");
    let (_, tokens) = redeem(&stage.server, &client, &code).await;
    assert_eq!(tokens["token_type"], "Bearer");
    assert_eq!(tokens["expires_in"], 3600);

    // signing in opens no workspace
    stage.server.token = access(&tokens);
    let start = json!({"profession": "ops", "message": "Hello"});
    let known = stage.server.tool("list_professions", json!({})).await;
    assert_eq!(known.facts["professions"], json!([]));
    let refused = stage.server.refused_tool("start_agent", start.clone());
    let refused = refused.await;
    assert!(refused.contains("was not found"), "{refused}");
    let refused = stage.server.refused_tool("create_upload", json!({})).await;
    assert!(refused.contains("no workspace"), "{refused}");
    let space = stage.server.space().await;
    let member = format!("/v1/spaces/{space}/members/person");
    let run = Some(json!({"run": true}));
    stage.server.token = Some(admin.clone());
    stage.server.ok("PUT", &member, run).await;
    stage.server.token = access(&tokens);
    let known = stage.server.tool("list_professions", json!({})).await;
    let listed = &known.facts["professions"][0];
    let known = (&listed["name"], &listed["workspace"]);
    assert_eq!(known, (&json!("ops"), &json!("Default")));

    let started = stage.server.tool("start_agent", start).await.facts;
    let id = started["agent_id"].as_str().expect("an ID");
    for list in [json!({}), json!({"all": true})] {
        let mine = stage.server.tool("list_agents", list).await.facts;
        let mine = mine["agents"].as_array().expect("a list").clone();
        assert_eq!(mine.len(), 1, "only the person's own");
        assert_eq!(mine[0]["agent_id"], id);
    }
    // like the API: who may run agents reads their own, and those of others with a right of its own
    let read = json!({"agent_id": theirs});
    for tool in ["read_messages", "get_status", "stop_agent"] {
        let refused = stage.server.refused_tool(tool, read.clone()).await;
        assert!(refused.contains("do not cover"), "{tool}: {refused}");
    }
    let read_all = Some(json!({"based_on": {"run": true}, "run": true, "read_all": true}));
    stage.server.token = Some(admin);
    stage.server.ok("PUT", &member, read_all).await;
    stage.server.token = access(&tokens);
    let said = stage.server.tool("read_messages", read).await.said;
    assert_eq!(said[0]["text"], "Theirs");
    let all = json!({"all": true});
    let all = stage.server.tool("list_agents", all).await.facts;
    assert_eq!(all["agents"].as_array().expect("a list").len(), 2);
    let write = json!({"agent_id": theirs, "message": "Mine"});
    let refused = stage.server.refused_tool("send_message", write).await;
    assert!(refused.contains("do not cover"), "{refused}");

    stage.server.token = Some(stage.entra.token(|_| {}));
    let agent = format!("/v1/agents/{id}");
    let agent = stage.server.ok("GET", &agent, None).await;
    assert_eq!(agent["started_by"], json!({"id": "person", "name": "Ada"}));
}

#[tokio::test]
async fn tokens_work_only_where_they_belong() {
    let mut stage = Stage::new().await;
    let client = register(&stage.server).await;
    let code = stage.code(&client).await;
    let (_, tokens) = redeem(&stage.server, &client, &code).await;
    let refresh = tokens["refresh_token"].as_str().map(str::to_owned);
    let for_the_api = stage.entra.token(|_| {});
    let wrong = [
        ("nothing", None),
        ("an invented token", Some("invented".to_owned())),
        ("a refresh token", refresh),
        ("a code", Some(code)),
        ("a token for the API", Some(for_the_api)),
    ];
    for (what, token) in wrong {
        let refused = status(&mut stage.server, token).await;
        assert_eq!(refused, StatusCode::UNAUTHORIZED, "{what}");
    }
    let refused = visit(&stage.server, "/mcp", None).await;
    assert!(refused.headers().contains_key(header::WWW_AUTHENTICATE));

    assert_eq!(
        status(&mut stage.server, access(&tokens)).await,
        StatusCode::OK
    );
    let (refused, _) = stage.server.call("GET", "/v1/me", None).await;
    assert_eq!(refused, StatusCode::UNAUTHORIZED, "not for the API");
}

#[tokio::test]
async fn codes_belong_to_one_client_and_work_once() {
    let mut stage = Stage::new().await;
    let client = register(&stage.server).await;
    let other = register(&stage.server).await;
    let code = stage.code(&client).await;
    let wrong_verifier = "another-verifier-that-is-long-enough-for-the-standard";
    let attempts = [
        (other.as_str(), code.as_str(), VERIFIER, RETURN),
        (&client, &code, wrong_verifier, RETURN),
        (&client, &code, VERIFIER, "http://localhost:4001/callback"),
        (&client, "invented", VERIFIER, RETURN),
    ];
    for (client, code, verifier, redirect_uri) in attempts {
        let (status, body) = redeem_with(&stage.server, client, code, verifier, redirect_uri).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"], "invalid_grant");
    }
    let (status_code, body) = redeem(&stage.server, "invented", &code).await;
    assert_eq!(status_code, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], "invalid_client");

    let (_, tokens) = redeem(&stage.server, &client, &code).await;
    let token = access(&tokens);
    assert_eq!(
        status(&mut stage.server, token.clone()).await,
        StatusCode::OK
    );
    let (_, body) = redeem(&stage.another_pod(), &client, &code).await;
    assert_eq!(body["error"], "invalid_grant", "also on another pod");
    let refused = status(&mut stage.server, token).await;
    assert_eq!(refused, StatusCode::UNAUTHORIZED, "the code was stolen");

    let tokens = stage.tokens(&client).await;
    let (_, body) = renew(&stage.server, &other, &tokens).await;
    assert_eq!(body["error"], "invalid_grant", "another client's token");
}

#[tokio::test]
async fn every_renewal_asks_for_the_role_again() {
    let mut stage = Stage::new().await;
    let client = register(&stage.server).await;
    let first = stage.tokens(&client).await;
    let (renewed, second) = renew(&stage.another_pod(), &client, &first).await;
    assert_eq!(renewed, StatusCode::OK);
    assert_ne!(first["refresh_token"], second["refresh_token"]);
    assert_eq!(
        status(&mut stage.server, access(&second)).await,
        StatusCode::OK
    );

    let person = Arc::clone(&stage.entra.person);
    person.lock().expect("no panic").is_down = true;
    let (failed, body) = renew(&stage.server, &client, &second).await;
    assert_eq!(failed, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"], "temporarily_unavailable");
    person.lock().expect("no panic").is_down = false;
    let (renewed, third) = renew(&stage.server, &client, &second).await;
    assert_eq!(renewed, StatusCode::OK, "an outage ends no sign-in");

    person.lock().expect("no panic").roles.clear();
    let (_, body) = renew(&stage.server, &client, &third).await;
    assert_eq!(body["error"], "invalid_grant");
    let refused = status(&mut stage.server, access(&third)).await;
    assert_eq!(refused, StatusCode::UNAUTHORIZED, "at once");

    person.lock().expect("no panic").roles = vec!["Switchboard.Admin"];
    let again = stage.tokens(&client).await;
    person.lock().expect("no panic").is_blocked = true;
    let (_, body) = renew(&stage.server, &client, &again).await;
    assert_eq!(body["error"], "invalid_grant", "a blocked account");
}

#[tokio::test]
async fn people_without_a_role_stay_out() {
    let stage = Stage::new().await;
    stage.entra.person.lock().expect("no panic").roles = vec!["Reader"];
    let client = register(&stage.server).await;
    let back = stage.sign_in(&stage.server, &client).await;
    assert_eq!(param(&back, "error").as_deref(), Some("access_denied"));
    assert!(param(&back, "code").is_none());
    let description = param(&back, "error_description").expect("text");
    assert!(description.contains("no role"), "{description}");
}

#[tokio::test]
async fn a_sign_in_stays_in_its_browser() {
    let stage = Stage::new().await;
    let server = &stage.server;
    let client = register(server).await;
    let (cookie, attempt) = consent(server, &client).await;
    let (other_cookie, other_attempt) = consent(server, &client).await;
    for (cookie, attempt) in [
        (None, attempt.as_str()),
        (Some(other_cookie.as_str()), &attempt),
        (Some(&cookie), &other_attempt),
        (Some(&cookie), &client),
        (Some(&cookie), "invented"),
    ] {
        let response = confirm(server, cookie, attempt).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
    let at_entra = location(&confirm(server, Some(&cookie), &attempt).await);
    let back = stage.entra.sign_in(&at_entra);
    let unconfirmed = format!("/oauth/mcp/callback?code=entra-code&state={attempt}");
    for (path, cookie) in [
        (back.as_str(), None),
        (&back, Some(other_cookie.as_str())),
        (&unconfirmed, Some(&cookie)),
    ] {
        let response = visit(server, path, cookie).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{path}");
    }
    let refused = format!("{}&error=access_denied&error_description=No", back);
    let refused = location(&visit(server, &refused, Some(&cookie)).await);
    assert_eq!(param(&refused, "error").as_deref(), Some("access_denied"));
    let done = visit(server, &back, Some(&cookie)).await;
    let cleared = done.headers()[header::SET_COOKIE].to_str();
    assert!(cleared.expect("text").contains("Max-Age=0"));
    assert!(param(&location(&done), "code").is_some());
}

#[tokio::test]
async fn bad_requests_are_sent_back_only_to_registered_addresses() {
    let stage = Stage::new().await;
    let server = &stage.server;
    let client = register(server).await;
    for foreign in [
        ("client_id", "invented"),
        ("redirect_uri", "https://example.com/callback"),
        ("redirect_uri", "http://localhost:4000/other"),
        ("redirect_uri", ""),
    ] {
        let response = visit(server, &authorize(&client, &[foreign]), None).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{foreign:?}");
    }
    for (change, error) in [
        (("response_type", "token"), "unsupported_response_type"),
        (("code_challenge", ""), "invalid_request"),
        (("code_challenge_method", "plain"), "invalid_request"),
        (("resource", "https://example.com/mcp"), "invalid_target"),
    ] {
        let response = visit(server, &authorize(&client, &[change]), None).await;
        let back = location(&response);
        assert!(back.as_str().starts_with(RETURN));
        assert_eq!(param(&back, "error").as_deref(), Some(error), "{change:?}");
        assert_eq!(param(&back, "state").as_deref(), Some("client-state"));
    }
    let foreign = json!({"redirect_uris": ["https://example.com/callback"]});
    let (status, body) = server
        .call("POST", "/oauth/mcp/register", Some(foreign))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "invalid_redirect_uri");
}

#[tokio::test]
async fn without_the_clusters_token_there_is_no_mcp() {
    let entra = Entra::start().await;
    let variables = [("ENTRA_TENANT_ID", TENANT), ("ENTRA_CLIENT_ID", APP)];
    let server = Server::with(&variables, |sign_in| {
        Authenticator::with_authority(sign_in, &entra.authority).expect("set up")
    })
    .await;
    for path in ["/mcp", "/.well-known/oauth-authorization-server"] {
        let response = visit(&server, path, None).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
    }
}
