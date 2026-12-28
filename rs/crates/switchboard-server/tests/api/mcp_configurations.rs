//! Configuring MCP servers of a workspace over HTTP, against a small server with a configuration page.

use std::time::Duration;

use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
};
use futures::future::join_all;
use serde_json::{Value, json};
use switchboard_core::credential::CredentialAuth;
use switchboard_db::credentials::Secret;
use switchboard_engine::mcp::testing::{
    ConfiguredServer, GROUPS, OPTIONS_TOOL, PAGE, PAGE_ONLY_TOOL, VALIDATE_TOOL,
};
use switchboard_server::identity::Authenticator;

use crate::common::{Server, data_of};

/// A workspace that allows the server, and where its configurations are.
struct Stage {
    server: Server,
    mcp: ConfiguredServer,
    space: String,
    path: String,
}

impl Stage {
    async fn new(is_required: bool) -> Self {
        let server = Server::open().await;
        let mcp = ConfiguredServer::start(is_required).await;
        let space = server.space().await;
        let stage = Self {
            path: format!("/v1/spaces/{space}/mcp_configurations"),
            server,
            mcp,
            space,
        };
        stage.allow(&[&stage.mcp.url]).await;
        stage
    }

    /// Changes which servers the workspace allows.
    async fn allow(&self, servers: &[&str]) {
        let spaces = self.server.ok("GET", "/v1/spaces", None).await;
        let space = data_of(&spaces)
            .iter()
            .find(|space| space["id"] == self.space.as_str());
        let space = space.expect("the workspace");
        let change =
            json!({"based_on": space["revision"], "name": space["name"], "mcp_servers": servers});
        let path = format!("/v1/spaces/{}", self.space);
        self.server.ok("PUT", &path, Some(change)).await;
    }

    async fn listed(&self) -> Vec<Value> {
        data_of(&self.server.ok("GET", &self.path, None).await).clone()
    }

    /// The page's call of the tool that checks a configuration.
    async fn check(&self, based_on: Value, configuration: Value) -> (StatusCode, Value) {
        let call = json!({
            "server": self.mcp.url, "name": VALIDATE_TOOL, "based_on": based_on,
            "arguments": {"configuration": configuration},
        });
        let path = format!("{}/call", self.path);
        self.server.call("POST", &path, Some(call)).await
    }

    /// A request about a server that has to succeed.
    async fn ask(&self, rest: &str, body: Value) -> Value {
        let path = format!("{}/{rest}", self.path);
        self.server.ok("POST", &path, Some(body)).await
    }

    /// The answer to a request about a server as it is written, not read.
    async fn written(&self, rest: &str, body: Value) -> String {
        let path = format!("{}/{rest}", self.path);
        let response = self.server.send("POST", &path, Some(body)).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), usize::MAX).await;
        String::from_utf8(body.expect("a body").to_vec()).expect("text")
    }

    async fn refused(&self, rest: &str, body: Value) -> String {
        let path = format!("{}/{rest}", self.path);
        let (status, answer) = self.server.call("POST", &path, Some(body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        assert_eq!(answer["error"]["type"], "invalid_request_error");
        answer["error"]["message"]
            .as_str()
            .expect("a message")
            .to_owned()
    }
}

#[tokio::test]
async fn a_server_is_configured_through_its_own_page() {
    let stage = Stage::new(true).await;
    let server = json!({"server": stage.mcp.url});
    assert_eq!(stage.listed().await, Vec::<Value>::new());
    let offer = stage.ask("probe", server.clone()).await;
    assert_eq!(offer, json!({"has_page": true, "is_required": true}));

    let page = stage.ask("page", server.clone()).await;
    assert_eq!(page["html"], PAGE);
    assert_eq!(page["arguments"], json!({"configuration": null}));
    assert_eq!(page["result"]["structuredContent"]["groups"], json!(GROUPS));
    assert_eq!(
        (&page["is_required"], &page["revision"]),
        (&json!(true), &Value::Null)
    );

    // what the server does not accept goes to the page as it is, and nothing is kept
    let (status, refused) = stage.check(Value::Null, json!({"groups": ["delta"]})).await;
    assert_eq!(status, StatusCode::OK, "{refused}");
    assert_eq!(refused["result"]["isError"], true);
    assert_eq!(refused["saved"], Value::Null);
    assert_eq!(stage.listed().await, Vec::<Value>::new());

    // what it accepts is kept as the server returned it, before the page is answered
    let (status, first) = stage
        .check(Value::Null, json!({"groups": ["beta", "alpha", "beta"]}))
        .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let kept = json!({"groups": ["alpha", "beta"]});
    assert_eq!(first["result"]["structuredContent"]["configuration"], kept);
    let saved = &first["saved"];
    assert_eq!(saved["summary"], "2 of 3 groups");
    assert_eq!(saved["server"], stage.mcp.url.as_str());
    assert_eq!(saved["saved_by"]["id"], "developer");
    assert_eq!(stage.listed().await, std::slice::from_ref(saved));
    // the list tells nothing of the configuration itself
    assert!(
        saved.get("value").is_none() && saved.get("configuration").is_none(),
        "{saved}"
    );
    let page = stage.ask("page", server.clone()).await;
    assert_eq!(page["arguments"], json!({"configuration": kept}));
    assert_eq!(page["revision"], saved["revision"]);

    // a page that was opened before somebody else saved does not overwrite
    for stale in [Value::Null, json!(0)] {
        let (status, late) = stage.check(stale, json!({"groups": ["gamma"]})).await;
        assert_eq!(status, StatusCode::CONFLICT, "{late}");
        let reason = late["error"]["message"].as_str().expect("a message");
        assert!(reason.contains("somebody else changed"), "{reason}");
    }
    assert_eq!(stage.listed().await, std::slice::from_ref(saved));
    let (status, second) = stage
        .check(saved["revision"].clone(), json!({"groups": ["gamma"]}))
        .await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert!(second["saved"]["revision"].as_i64() > saved["revision"].as_i64());
    assert_eq!(second["saved"]["summary"], "1 of 3 groups");

    // other tools of the page are passed on, and store nothing
    let other = json!({"server": stage.mcp.url, "name": OPTIONS_TOOL, "arguments": {"configuration": null}});
    let other = stage.ask("call", other).await;
    assert_eq!(other["saved"], Value::Null);
    assert_eq!(
        other["result"]["structuredContent"]["groups"],
        json!(GROUPS)
    );
    for tool in ["gamma", PAGE_ONLY_TOOL] {
        let refused = stage
            .refused("call", json!({"server": stage.mcp.url, "name": tool}))
            .await;
        assert!(refused.contains("offers no such tool"), "{refused}");
    }
    assert_eq!(stage.listed().await, [second["saved"].clone()]);

    // removing is the web app's own doing; a second time changes nothing
    let removal = format!("{}?server={}/", stage.path, stage.mcp.url);
    for _ in 0..2 {
        let (status, _) = stage.server.call("DELETE", &removal, None).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }
    assert_eq!(stage.listed().await, Vec::<Value>::new());
}

#[tokio::test]
async fn what_a_server_returns_is_kept_only_within_the_limits() {
    let stage = Stage::new(false).await;
    let filled = |bytes: usize| json!({"groups": [], "filling": "x".repeat(bytes)});
    let (status, large) = stage.check(Value::Null, filled(256_000)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{large}");
    let reason = large["error"]["message"].as_str().expect("a message");
    assert!(reason.contains("larger than 256,000 bytes"), "{reason}");

    let summarised = |summary: Value| json!({"groups": [], "summary": summary});
    for summary in [json!("x".repeat(201)), json!("two\nlines"), json!(7)] {
        let (status, refused) = stage.check(Value::Null, summarised(summary)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        let reason = refused["error"]["message"].as_str().expect("a message");
        assert!(reason.contains("summary"), "{reason}");
    }
    assert_eq!(stage.listed().await, Vec::<Value>::new());

    // as much as fits: the brackets and names around the filling count, too
    let fits = 256_000 - r#"{"groups":[],"filling":""}"#.len();
    let (status, kept) = stage.check(Value::Null, filled(fits)).await;
    assert_eq!(status, StatusCode::OK, "{kept}");
    let (status, longest) = stage
        .check(
            kept["saved"]["revision"].clone(),
            summarised(json!("ü".repeat(200))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{longest}");
    assert_eq!(longest["saved"]["summary"], "ü".repeat(200));
}

#[tokio::test]
async fn a_result_that_does_not_say_readably_whether_it_is_an_error_is_not_kept() {
    let stage = Stage::new(false).await;
    let kept =
        r#""structuredContent": {"configuration": {"groups": ["alpha"]}, "summary": "1 group"}"#;
    for is_error in [
        // twice: a reader that takes the first and one that takes the last would not agree
        r#""isError": true, "isError": false"#,
        r#""isError": false, "isError": true"#,
        r#""isError": true, "isError": true"#,
        r#""isError": false, "isError": false"#,
        r#""isError": true, "isError": "no""#,
        // no boolean
        r#""isError": "true""#,
        r#""isError": null"#,
        r#""isError": 1"#,
    ] {
        let (first, rest) = is_error
            .split_once(", ")
            .unwrap_or((is_error, r#""content": []"#));
        stage
            .mcp
            .answer_checks_with(&format!("{{{first}, {kept}, {rest}}}"));
        let (status, refused) = stage.check(Value::Null, json!({"groups": ["alpha"]})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{is_error}: {refused}");
        let reason = refused["error"]["message"].as_str().expect("a message");
        assert!(reason.contains("whether it is an error"), "{reason}");
        assert_eq!(stage.listed().await, Vec::<Value>::new(), "{is_error}");
    }
    // what says it once is taken at its word: an error goes to the page and is not kept, anything else is kept
    stage
        .mcp
        .answer_checks_with(&format!(r#"{{"isError": true, {kept}}}"#));
    let (status, error) = stage.check(Value::Null, json!({"groups": ["alpha"]})).await;
    assert_eq!(status, StatusCode::OK, "{error}");
    assert_eq!(
        (&error["result"]["isError"], &error["saved"]),
        (&json!(true), &Value::Null)
    );
    assert_eq!(stage.listed().await, Vec::<Value>::new());
    for fine in [
        format!(r#"{{"isError": false, {kept}}}"#),
        format!("{{{kept}}}"),
    ] {
        stage.mcp.answer_checks_with(&fine);
        let based_on = stage
            .listed()
            .await
            .first()
            .map(|stored| stored["revision"].clone());
        let (status, saved) = stage
            .check(based_on.unwrap_or_default(), json!({"groups": ["alpha"]}))
            .await;
        assert_eq!(status, StatusCode::OK, "{saved}");
        assert_eq!(saved["saved"]["summary"], "1 group");
        assert_eq!(stage.listed().await, [saved["saved"].clone()]);
    }
}

#[tokio::test]
async fn only_servers_the_workspace_allows_are_asked_and_configured() {
    let stage = Stage::new(false).await;
    let server = json!({"server": stage.mcp.url});
    let (status, first) = stage.check(Value::Null, json!({"groups": ["alpha"]})).await;
    assert_eq!(status, StatusCode::OK, "{first}");

    // an environment lends its credential only when it is of the workspace and uses the server
    let unused = stage.server.environment(&stage.space, "unused").await;
    let other_space = json!({"name": "Other", "mcp_servers": [stage.mcp.url]});
    let other_space = stage
        .server
        .ok("POST", "/v1/spaces", Some(other_space))
        .await;
    let other_space = other_space["id"].as_str().expect("an ID");
    let foreign = stage.server.environment(other_space, "foreign").await;
    for (environment, why) in [
        (unused.as_str(), "does not use this MCP server"),
        (foreign.as_str(), "no environment of this workspace"),
        ("env_unknown1", "no environment of this workspace"),
    ] {
        let choice = json!({"server": stage.mcp.url, "environment_id": environment});
        let refused = stage.refused("probe", choice).await;
        assert!(refused.contains(why), "{refused}");
    }
    let using = json!({
        "space_id": stage.space, "name": "using", "networking": {"type": "limited"},
        "mcp_servers": [{"name": "demo", "url": format!("{}/", stage.mcp.url)}],
    });
    let using = stage
        .server
        .ok("POST", "/v1/environments", Some(using))
        .await;
    let choice = json!({"server": stage.mcp.url, "environment_id": using["id"]});
    let offer = stage.ask("probe", choice).await;
    assert_eq!(offer, json!({"has_page": true, "is_required": false}));
    // the other workspace has a configuration of its own, which is none
    let elsewhere = format!("/v1/spaces/{other_space}/mcp_configurations");
    assert_eq!(
        stage.server.ok("GET", &elsewhere, None).await["data"],
        json!([])
    );

    // a server that is taken away loses its configuration, and nobody is asked any more
    let asked = stage.mcp.seen().len();
    stage.allow(&[]).await;
    assert_eq!(stage.listed().await, Vec::<Value>::new());
    for rest in ["probe", "page"] {
        let refused = stage.refused(rest, server.clone()).await;
        assert!(
            refused.contains("does not allow the MCP server"),
            "{refused}"
        );
    }
    let (status, refused) = stage.check(Value::Null, json!({"groups": ["alpha"]})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(stage.mcp.seen().len(), asked);
    // allowed again, it starts without one
    stage.allow(&[&stage.mcp.url]).await;
    assert_eq!(stage.listed().await, Vec::<Value>::new());

    let unknown = "/v1/spaces/space_unknown1/mcp_configurations";
    let (status, _) = stage.server.call("GET", unknown, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = stage
        .server
        .call("POST", &format!("{unknown}/probe"), Some(server))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_configuration_is_kept_and_passed_on_as_its_server_wrote_it() {
    // doubles a quick reader changes in their last digit, an integer no machine number holds, the server's spacing
    let exact = r#"{"double": 0.9073038322028689, "more": [0.30000000000000004, 1.0, 1e2], "integer" : 12345678901234567890123}"#;
    let stage = Stage::new(false).await;
    stage.mcp.keep_exactly(exact);
    let written = format!(r#"{{"groups":["alpha"],"exact":{exact}}}"#);
    let check = json!({
        "server": stage.mcp.url, "name": VALIDATE_TOOL, "arguments": {"configuration": {"groups": ["alpha"]}},
    });
    // the page gets the server's answer as it is
    let checked = stage.written("call", check).await;
    assert!(
        checked.contains(&format!(r#""configuration":{written}"#)),
        "{checked}"
    );
    let stored = stage
        .server
        .db()
        .mcp_configuration_value(&stage.space, &stage.mcp.url);
    assert_eq!(stored.await.expect("read").expect("stored").value, written);
    // and so do the page that is opened again and the server it asks
    let page = stage
        .written("page", json!({"server": stage.mcp.url}))
        .await;
    let input = format!(r#"{{"configuration":{written}}}"#);
    assert!(page.contains(&format!(r#""arguments":{input}"#)), "{page}");
    let asked = stage.mcp.seen_of("tools/call");
    let asked = asked.last().expect("a call");
    assert_eq!(asked.tool.as_deref(), Some(OPTIONS_TOOL));
    assert_eq!(asked.arguments_text.as_deref(), Some(input.as_str()));
}

#[tokio::test]
async fn the_environment_that_is_chosen_lends_its_credential() {
    let stage = Stage::new(false).await;
    let using = json!({
        "space_id": stage.space, "name": "using", "networking": {"type": "limited"},
        "mcp_servers": [{"name": "demo", "url": stage.mcp.url}],
    });
    let using = stage
        .server
        .ok("POST", "/v1/environments", Some(using))
        .await;
    let using = using["id"].as_str().expect("an ID");
    let auth = CredentialAuth::StaticBearer {
        mcp_server_url: stage.mcp.url.clone(),
    };
    let token = Secret::Token {
        token: "made-up-token".to_owned(),
    };
    let created = stage
        .server
        .db()
        .create_credential(using, "Demo", &auth, Some(&token));
    created.await.expect("a credential");

    let check = |choice: &Value| {
        let mut call = choice.clone();
        call["name"] = json!(VALIDATE_TOOL);
        call["arguments"] = json!({"configuration": {"groups": ["alpha"]}});
        call
    };
    // every step of configuring signs in with the credential of the environment the admin chose
    let chosen = json!({"server": stage.mcp.url, "environment_id": using});
    stage.ask("probe", chosen.clone()).await;
    stage.ask("page", chosen.clone()).await;
    let saved = stage.ask("call", check(&chosen)).await;
    assert_eq!(saved["saved"]["summary"], "1 of 3 groups");
    let with = stage.mcp.seen();
    assert!(with.len() > 8, "{with:?}");
    for request in &with {
        assert_eq!(
            request.authorization.as_deref(),
            Some("Bearer made-up-token"),
            "{request:?}"
        );
    }
    // and with none when no environment is named, although one of the workspace has a credential
    let plain = json!({"server": stage.mcp.url});
    stage.ask("probe", plain.clone()).await;
    stage.ask("page", plain).await;
    let without = stage.mcp.seen().split_off(with.len());
    assert!(without.len() > 4, "{without:?}");
    for request in &without {
        assert_eq!(request.authorization, None, "{request:?}");
    }
}

#[tokio::test]
async fn of_many_saves_at_once_one_is_kept() {
    let stage = Stage::new(false).await;
    let saves = (0..12).map(|_| stage.check(Value::Null, json!({"groups": ["alpha"]})));
    let saves = join_all(saves).await;
    let kept: Vec<&Value> = saves
        .iter()
        .filter(|(status, _)| *status == StatusCode::OK)
        .map(|(_, answer)| &answer["saved"])
        .collect();
    assert_eq!(kept.len(), 1, "{saves:?}");
    for (status, answer) in &saves {
        if *status != StatusCode::OK {
            assert_eq!(*status, StatusCode::CONFLICT, "{answer}");
        }
    }
    assert_eq!(stage.listed().await, [kept[0].clone()]);
    // each step had a session of its own, and the server checked every one of them
    assert_eq!(stage.mcp.seen_of("initialize").len(), 12);
    assert_eq!(stage.mcp.seen_of("tools/call").len(), 12);
}

#[tokio::test]
async fn a_call_nobody_waits_for_any_more_is_given_up() {
    let stage = Stage::new(false).await;
    stage.mcp.take(Duration::from_secs(30));
    let reached = async {
        while stage.mcp.seen_of("tools/call").is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    // the browser ends its request while the server of the page still works on the call
    tokio::select! {
        answer = stage.check(Value::Null, json!({"groups": ["alpha"]})) => panic!("{answer:?}"),
        () = reached => {}
    }
    // the server is told that nobody waits, and that the session is over
    let told = async {
        while stage.mcp.seen_of("notifications/cancelled").is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let told = tokio::time::timeout(Duration::from_secs(10), told).await;
    assert!(told.is_ok(), "{:?}", stage.mcp.seen());
    assert_eq!(stage.listed().await, Vec::<Value>::new());
}

/// The content policy and the text of a page of the web app.
async fn page_of(server: &Server, path: &str) -> (String, String) {
    let request = Request::get(path).body(Body::empty()).expect("a request");
    let response = server.raw(request).await;
    let headers = response.headers();
    assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    let policy = headers[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .expect("text")
        .to_owned();
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("a body");
    (policy, String::from_utf8(body.to_vec()).expect("text"))
}

#[tokio::test]
async fn a_page_gets_a_frame_that_reaches_nothing() {
    let web = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/api/web");
    let variables = [("SIGN_IN", "open"), ("WEB_DIR", web)];
    let server = Server::with(&variables, |sign_in| {
        Authenticator::new(sign_in).expect("set up")
    })
    .await;
    // the loader: an origin of its own without a name, its own scripts and styles, and no way to load or send
    let (policy, loader) = page_of(&server, "/mcp-view-loader.html").await;
    assert_eq!(
        policy,
        "sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; \
         img-src data:; font-src data:"
    );
    assert!(
        loader.contains("ui/notifications/sandbox-proxy-ready"),
        "{loader}"
    );
    // the app frames the loader by its full address and nothing else, of its own or of anybody
    for path in ["/", "/workspaces/space_1"] {
        let (policy, page) = page_of(&server, path).await;
        assert!(page.contains("A stand-in for the built web app"), "{page}");
        let frames = policy
            .split("; ")
            .find(|part| part.starts_with("frame-src"));
        // no other host either: a browser does not look at the path any more once an address redirects
        assert_eq!(
            frames,
            Some("frame-src http://localhost:8080/mcp-view-loader.html")
        );
        assert!(policy.contains("script-src 'self';"), "{policy}");
    }
    // a browser takes another spelling of the loader's address for the address its policy names: none of them is
    // answered, neither with the loader nor with the page the app has for every address it does not know
    for spelled in [
        "/mcp-view-loader%2Ehtml",
        "/mcp-view-loader%2ehtml?x",
        "/mcp%2Dview-loader.html",
        "/%6Dcp-view-loader.html",
        "/%6d%63%70%2d%76%69%65%77%2d%6c%6f%61%64%65%72%2e%68%74%6d%6c?x=1",
    ] {
        let request = Request::get(spelled)
            .body(Body::empty())
            .expect("a request");
        let response = server.raw(request).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{spelled}");
        let body = to_bytes(response.into_body(), usize::MAX).await;
        let body = String::from_utf8(body.expect("a body").to_vec()).expect("text");
        assert!(
            !body.contains("stand-in") && !body.contains("sandbox-proxy-ready"),
            "{body}"
        );
    }
    // the address itself takes any query, and what only resembles it is an address of the app like any other
    let (policy, loader) = page_of(&server, "/mcp-view-loader.html?x=%2E").await;
    assert!(policy.starts_with("sandbox allow-scripts;"), "{policy}");
    assert!(loader.contains("ui/notifications/sandbox-proxy-ready"));
    for other in [
        "/mcp-view-loader%2Fhtml",
        "/mcp-view-loader.htm",
        "/x/mcp-view-loader%2Ehtml",
    ] {
        let (_, page) = page_of(&server, other).await;
        assert!(
            page.contains("A stand-in for the built web app"),
            "{other}: {page}"
        );
    }
}
