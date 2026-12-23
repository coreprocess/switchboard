//! MCP servers: tools, sign-in, failures and files, against a small server in the test.

mod server;

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use switchboard_core::{
    agent::{Agent, AgentStatus},
    credential::{CredentialAuth, CredentialStatus},
    event::EventBody,
    model::ModelRequest,
    service::AgentService,
};
use switchboard_db::credentials::{OauthSecret, Secret};
use switchboard_engine::mcp::oauth::SignInResult;

use crate::common::{Stage, calls, latest, latest_raw, obedient, pause, person, says};
use server::{SLOW_GOODBYE, Shared, serve};

fn address(server: &Shared) -> String {
    server.lock().expect("no panic").address.clone()
}

/// An environment with the server `demo`, which the workspace allows, and a profession in it. Returns their IDs.
async fn with_server(stage: &Stage, address: &str, extra: Value) -> (String, String) {
    let url = format!("{address}/mcp");
    stage.test.allow_servers(&[&url]).await;
    let mut spec = json!({"mcp_servers": [{"name": "demo", "url": url}]});
    for (key, value) in extra.as_object().expect("an object") {
        spec[key] = value.clone();
    }
    let environment = stage.environment("with-server", spec).await;
    let profession = json!({"environment_id": environment});
    let profession = stage.profession("caller", profession).await;
    (environment, profession.id)
}

async fn begin(stage: &Stage, profession_id: &str, text: &str) -> Agent {
    let profession = stage.db.profession(profession_id).await.expect("read");
    stage.begin(&profession.expect("there"), text).await
}

async fn until(is_so: impl Fn() -> bool) {
    for _ in 0..600 {
        if is_so() {
            return;
        }
        pause().await;
    }
    panic!("it never happened");
}

fn tool_names(request: &ModelRequest) -> Vec<&str> {
    request
        .tools
        .iter()
        .map(|tool| tool.name.as_str())
        .collect()
}

#[tokio::test]
async fn tools_of_a_server_are_called_also_after_it_forgot_its_session() {
    let server = serve(None).await;
    let stage = Stage::new(|request| match latest(request).as_str() {
        "Go" => calls(&[("demo__forget", json!({}))]),
        "forgotten" => calls(&[
            ("demo__echo", json!({"text": "one"})),
            ("demo__echo", json!({"text": "two"})),
        ]),
        text => says(text),
    })
    .await;
    stage.start();
    let (_, caller) = with_server(&stage, &address(&server), json!({})).await;
    let agent = begin(&stage, &caller, "Go").await;
    stage.rests(&agent).await;
    assert_eq!(stage.texts(&agent).await, ["one\ntwo"]);
    let sessions = server.lock().expect("no panic").sessions;
    assert_eq!(sessions, 2, "the parallel calls share the new session");

    // the pod still says goodbye to the server when the next message comes
    let asked = Instant::now();
    stage.say(&agent, "Next").await;
    stage.hears(&agent, "Next").await;
    assert!(asked.elapsed() < SLOW_GOODBYE, "{:?}", asked.elapsed());
    let EventBody::CallStarted { call } = stage.wait_for(&agent, "call.started").await.body else {
        panic!("the event of the call");
    };
    assert_eq!(call.mcp_server.as_deref(), Some("demo"));
    assert_eq!(call.name, "forget");
    assert!(!stage.types(&agent).await.contains(&"setup.changed"));
}

#[tokio::test]
async fn a_server_that_is_down_is_named_and_the_agent_goes_on() {
    let stage = Stage::new(|request| says(&latest_raw(request))).await;
    stage.start();
    let (_, caller) = with_server(&stage, "http://127.0.0.1:9", json!({})).await;
    let agent = begin(&stage, &caller, "Go").await;
    assert_eq!(stage.rests(&agent).await.status, AgentStatus::Sleeping);
    assert!(stage.types(&agent).await.contains(&"problem"));
    let texts = stage.texts(&agent).await;
    assert!(
        texts[0].contains("- The MCP server \"demo\" is not available: "),
        "{texts:?}"
    );
    // it is told once
    stage.say(&agent, "Again").await;
    let text = stage.hears(&agent, "Again").await;
    assert!(!text.contains("demo"), "{text}");
}

#[tokio::test]
async fn a_server_the_workspace_no_longer_allows_is_not_called() {
    let server = serve(None).await;
    let stage = Stage::new(obedient).await;
    stage.start();
    let (_, caller) = with_server(&stage, &address(&server), json!({})).await;
    let agent = begin(&stage, &caller, "Hello").await;
    let echo = [("demo__echo", json!({"text": "in"}))];
    assert_eq!(stage.run(&agent, &echo).await[0].0, "in");
    let space = stage.db.space(&stage.space_id).await.expect("read");
    let mut space = space.expect("there");
    space.spec.mcp_servers.clear();
    let changed = stage
        .db
        .update_space(&space.id, space.revision, &space.spec)
        .await;
    changed.expect("changed");
    let refused = stage.run(&agent, &echo).await;
    assert!(refused[0].1, "{refused:?}");
    let requests = stage.models.requests();
    let told = requests
        .iter()
        .map(latest_raw)
        .find(|text| text.contains("setup-changed"));
    let told = told.expect("the agent is told");
    assert!(
        told.contains("- The MCP server \"demo\" is not available: \"the workspace does not allow it any more\""),
        "{told}"
    );
    assert!(
        told.contains("Tools you do not have any more: demo__echo, demo__forget"),
        "{told}"
    );
    assert!(!tool_names(requests.last().expect("a request")).contains(&"demo__echo"));
}

#[tokio::test]
async fn rules_decide_about_the_tools_of_a_server() {
    let server = serve(None).await;
    let stage = Stage::new(obedient).await;
    stage.start();
    let url = format!("{}/mcp", address(&server));
    let rules = json!({"defaults": {"enabled": false}, "tools": [{"name": "echo", "enabled": true, "permission": "always_ask"}]});
    let servers = json!({"mcp_servers": [{"name": "demo", "url": url, "tools": rules}]});
    let (_, caller) = with_server(&stage, &address(&server), servers).await;
    let agent = begin(&stage, &caller, "> demo__echo {\"text\": \"in\"}").await;
    let now = stage.rests(&agent).await;
    assert_eq!(now.waiting_approvals, 1);
    let requests = stage.models.requests();
    let names = tool_names(&requests[0]);
    assert!(
        names.contains(&"demo__echo") && !names.contains(&"demo__forget"),
        "{names:?}"
    );
}

#[tokio::test]
async fn a_person_signs_in_once_and_tokens_are_refreshed() {
    let server = serve(Some("nobody has this")).await;
    let address = address(&server);
    let stage = Stage::new(|request| match latest(request).as_str() {
        text if text.ends_with("Go") => calls(&[("demo__echo", json!({"text": "in"}))]),
        text => says(text),
    })
    .await;
    stage.start();
    let (environment, caller) = with_server(&stage, &address, json!({})).await;
    let auth = CredentialAuth::McpOauth {
        mcp_server_url: format!("{address}/mcp"),
    };
    let credential = stage
        .db
        .create_credential(&environment, "Demo", &auth, None)
        .await;
    let credential = credential.expect("a credential");

    let callback = "https://switchboard.example.com/oauth/callback";
    let mcp = stage.engine.mcp();
    let page = mcp
        .start_sign_in(&credential.id, "ada", callback)
        .await
        .expect("a page");
    let query: HashMap<String, String> = page.query_pairs().into_owned().collect();
    assert_eq!(query["redirect_uri"], callback);
    assert_eq!(query["scope"], "use");
    assert_eq!(query["resource"], format!("{address}/mcp"));
    server.lock().expect("no panic").challenge = Some(query["code_challenge"].clone());
    let result = || SignInResult {
        state: query["state"].clone(),
        code: Some("the-code".into()),
        iss: Some(address.clone()),
        error: None,
        error_description: None,
    };
    let signed_in = mcp
        .finish_sign_in("ada", result())
        .await
        .expect("signed in");
    assert_eq!(signed_in.status, CredentialStatus::Active);
    assert!(
        mcp.finish_sign_in("ada", result()).await.is_err(),
        "a state works once"
    );

    let agent = begin(&stage, &caller, "Go").await;
    stage.rests(&agent).await;
    assert_eq!(stage.texts(&agent).await, ["in"]);

    // the server stops taking the token: it is refreshed, once for both crews
    server.lock().expect("no panic").token = Some("access-1".into());
    let (one, two) = tokio::join!(begin(&stage, &caller, "Go"), begin(&stage, &caller, "Go"));
    for agent in [&one, &two] {
        stage.rests(agent).await;
        assert_eq!(stage.texts(agent).await, ["in"]);
    }
    assert_eq!(server.lock().expect("no panic").refreshes, 1);

    // no refresh helps any more: somebody has to sign in again
    server.lock().expect("no panic").refreshes = 5;
    server.lock().expect("no panic").token = Some("gone".into());
    let agent = begin(&stage, &caller, "Go").await;
    stage.rests(&agent).await;
    let now = stage.db.credential(&credential.id).await.expect("read");
    assert_eq!(now.expect("there").status, CredentialStatus::NeedsAttention);
    let log = stage.log(&agent).await;
    let problem = log.iter().find_map(|body| match body {
        EventBody::Problem { kind, .. } => Some(*kind),
        _ => None,
    });
    assert_eq!(
        problem,
        Some(switchboard_core::event::ProblemKind::McpAuthenticationFailed)
    );
}

#[tokio::test]
async fn nobody_signs_in_where_the_metadata_is_of_another_server() {
    let server = serve(Some("nobody has this")).await;
    let stage = Stage::new(obedient).await;
    let (environment, _) = with_server(&stage, &address(&server), json!({})).await;
    let auth = CredentialAuth::McpOauth {
        mcp_server_url: format!("{}/mcp", address(&server)),
    };
    let created = stage
        .db
        .create_credential(&environment, "Demo", &auth, None)
        .await;
    let id = created.expect("a credential").id;
    let start = async || {
        let callback = "https://switchboard.example.com/oauth/callback";
        let page = stage.engine.mcp().start_sign_in(&id, "ada", callback);
        page.await
    };
    let other = "https://other.example.com";
    server.lock().expect("no panic").resource = Some(other.to_owned());
    let refused = start().await.expect_err("another resource").to_string();
    assert!(refused.contains(other), "{refused}");
    server.lock().expect("no panic").resource = None;
    server.lock().expect("no panic").issuer = Some(other.to_owned());
    let refused = start().await.expect_err("another issuer").to_string();
    assert!(refused.contains(other), "{refused}");
    server.lock().expect("no panic").issuer = None;
    start().await.expect("a page");
}

#[tokio::test]
async fn a_new_credential_connects_a_running_agent() {
    let server = serve(Some("the-token")).await;
    let address = address(&server);
    let stage = Stage::new(obedient).await;
    stage.start();
    let (environment, caller) = with_server(&stage, &address, json!({})).await;
    let agent = begin(&stage, &caller, "> bash {\"command\": \"sleep 5\"}").await;
    stage.wait_for(&agent, "call.started").await;
    let auth = CredentialAuth::StaticBearer {
        mcp_server_url: format!("{address}/mcp"),
    };
    let token = Secret::Token {
        token: "the-token".to_owned(),
    };
    let created = stage
        .db
        .create_credential(&environment, "Demo", &auth, Some(&token))
        .await;
    created.expect("a credential");
    // the same run of the crew, although the server failed a moment ago
    let text = stage.hears(&agent, "is available now").await;
    assert!(
        text.contains("New tools: demo__echo, demo__forget."),
        "{text}"
    );
    assert_eq!(
        stage
            .run(&agent, &[("demo__echo", json!({"text": "in"}))])
            .await[0]
            .0,
        "in"
    );
}

#[tokio::test]
async fn switchboard_signs_in_as_itself_only_where_the_configuration_says_so() {
    const APP: &str = "00000000-0000-0000-0000-000000000001";
    let server = serve(Some(&format!("token for {APP}/.default"))).await;
    let own_address = address(&server);
    let stage = Stage::new(obedient).await;
    let engine = stage.engine_with_identity(&[(format!("{own_address}/mcp/"), APP)]);
    tokio::spawn(engine.clone().run(Vec::new(), stage.shutdown.clone()));
    let (environment, caller) = with_server(&stage, &own_address, json!({})).await;
    let auth = |url: String| CredentialAuth::AzureIdentity {
        mcp_server_url: url,
    };
    let own = auth(format!("{own_address}/mcp"));
    assert!(engine.mcp().check_allowed(&own).is_ok());
    let credential = stage
        .db
        .create_credential(&environment, "Demo", &own, None)
        .await;
    let credential = credential.expect("a credential");
    assert_eq!(credential.status, CredentialStatus::Active);
    let checked = engine.check_credential(&credential.id).await;
    checked.expect("the server takes the token");
    let agent = begin(&stage, &caller, "Hello").await;
    assert_eq!(
        stage
            .run(&agent, &[("demo__echo", json!({"text": "in"}))])
            .await[0]
            .0,
        "in"
    );

    // another server gets no token, not even through a credential that is stored already
    let other = format!("{}/mcp", address(&serve(None).await));
    stage.test.allow_servers(&[&other]).await;
    let other = auth(other);
    assert!(engine.mcp().check_allowed(&other).is_err());
    let stored = stage
        .db
        .create_credential(&environment, "Other", &other, None)
        .await;
    let refused = engine
        .check_credential(&stored.expect("a credential").id)
        .await;
    let refused = refused.expect_err("not configured").to_string();
    assert!(refused.contains("MCP_IDENTITY_SERVERS"), "{refused}");

    server.lock().expect("no panic").token = Some("another".into());
    let refused = engine.check_credential(&credential.id).await;
    let refused = refused.expect_err("not accepted").to_string();
    assert!(
        refused.contains("refuses Switchboard's identity"),
        "{refused}"
    );
}

#[tokio::test]
async fn a_slow_server_holds_up_no_call_of_another() {
    let (slow, demo) = (serve(None).await, serve(None).await);
    let stage = Stage::new(obedient).await;
    stage.start();
    let urls = [&slow, &demo].map(|server| format!("{}/mcp", address(server)));
    stage.test.allow_servers(&[&urls[0]]).await;
    let rules = json!({"defaults": {"permission": "always_ask"}});
    let servers = json!({"mcp_servers": [
        {"name": "slow", "url": urls[0], "tools": rules}, {"name": "demo", "url": urls[1], "tools": rules},
    ]});
    let (_, caller) = with_server(&stage, &address(&demo), servers).await;
    let both = "> slow__echo {\"text\": \"one\"}\n> demo__echo {\"text\": \"two\"}";
    let agent = begin(&stage, &caller, both).await;
    assert_eq!(stage.rests(&agent).await.waiting_approvals, 2);
    let asked = {
        let mut slow = slow.lock().expect("no panic");
        slow.slowness = Duration::from_secs(8);
        slow.asked
    };
    let calls = stage.db.open_calls(&agent.id).await.expect("read");
    let allow = async |server: &str| {
        let mut calls = calls.iter();
        let call = calls.find(|call| call.mcp_server.as_deref() == Some(server));
        let id = &call.expect("the call").id;
        let by = person("grace");
        let decided = stage.db.decide_call(&agent.id, id, true, &by, None);
        decided.await.expect("decided");
    };
    allow("slow").await;
    until(|| slow.lock().expect("no panic").asked > asked).await;
    let began = Instant::now();
    allow("demo").await;
    stage.wait_for(&agent, "call.finished").await;
    assert!(began.elapsed() < Duration::from_secs(5), "{began:?}");
}

#[tokio::test]
async fn sessions_end_when_nobody_uses_them() {
    let server = serve(Some("the-token")).await;
    let stage = Stage::new(obedient).await;
    stage.start();
    let (environment, caller) = with_server(&stage, &address(&server), json!({})).await;
    let auth = CredentialAuth::StaticBearer {
        mcp_server_url: format!("{}/mcp", address(&server)),
    };
    let token = Secret::Token {
        token: "the-token".to_owned(),
    };
    let created = stage
        .db
        .create_credential(&environment, "Demo", &auth, Some(&token))
        .await;
    let credential = created.expect("a credential").id;
    let ended = || server.lock().expect("no panic").ended.clone();

    // somebody enters the token anew while the agent works: the session with the old one is over
    let agent = begin(&stage, &caller, "> bash {\"command\": \"sleep 6\"}").await;
    stage.wait_for(&agent, "call.started").await;
    let stored = stage.db.store_secret(&credential, &token).await;
    stored.expect("stored");
    until(|| !ended().is_empty()).await;
    assert_eq!(ended()[0], "session-1");
    // and the crew's last one ends with its work
    until(|| ended().len() == 2).await;
    assert_eq!(server.lock().expect("no panic").sessions, 2);

    server.lock().expect("no panic").is_broken = true;
    stage.say(&agent, "Again").await;
    until(|| ended().len() == 3).await;
}

#[tokio::test]
async fn a_server_learns_that_nobody_waits_for_a_call() {
    let server = serve(None).await;
    let stage = Stage::new(obedient).await;
    stage.start();
    let (_, caller) = with_server(&stage, &address(&server), json!({})).await;
    let agent = begin(&stage, &caller, "> demo__echo {\"text\": \"hang\"}").await;
    until(|| !server.lock().expect("no panic").hanging.is_empty()).await;
    stage.engine.stop(&agent.id).await.expect("stopped");
    until(|| !server.lock().expect("no panic").cancelled.is_empty()).await;
    let server = server.lock().expect("no panic");
    assert_eq!(server.cancelled, server.hanging);
}

#[tokio::test]
async fn a_refreshed_token_opens_no_new_session() {
    let server = serve(Some("access-0")).await;
    let address = address(&server);
    let known = server.clone();
    let stage = Stage::new(move |request| match latest(request).as_str() {
        "Go" => calls(&[("demo__echo", json!({"text": "one"}))]),
        "one" => {
            // the server stops taking the token
            known.lock().expect("no panic").token = Some("access-1".into());
            calls(&[("demo__echo", json!({"text": "two"}))])
        }
        "two" => calls(&[("demo__echo", json!({"text": "three"}))]),
        text => says(text),
    })
    .await;
    stage.start();
    let (environment, caller) = with_server(&stage, &address, json!({})).await;
    let auth = CredentialAuth::McpOauth {
        mcp_server_url: format!("{address}/mcp"),
    };
    let tokens = Secret::Oauth(OauthSecret {
        access_token: "access-0".into(),
        refresh_token: Some("refresh-0".into()),
        expires_at: None,
        token_endpoint: format!("{address}/token"),
        client_id: "client-1".into(),
        client_secret: None,
        resource: None,
    });
    let created = stage
        .db
        .create_credential(&environment, "Demo", &auth, Some(&tokens))
        .await;
    created.expect("a credential");
    let agent = begin(&stage, &caller, "Go").await;
    stage.rests(&agent).await;
    assert_eq!(stage.texts(&agent).await, ["three"]);
    let server = server.lock().expect("no panic");
    assert_eq!((server.refreshes, server.sessions), (1, 1));
}

/// The server takes the connection and never answers.
#[tokio::test]
async fn nobody_has_to_wait_for_a_silent_server() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port");
    let address = format!("http://{}", listener.local_addr().expect("an address"));
    let (connected, mut connection) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok(accepted) = listener.accept().await {
            if connected.send(accepted).is_err() {
                return;
            }
        }
    });
    let stage = Stage::new(|_| says("hi")).await;
    let pod = stage.start();
    let (_, caller) = with_server(&stage, &address, json!({})).await;
    let agent = begin(&stage, &caller, "Go").await;
    let _held = connection.recv().await;
    stage.engine.stop(&agent.id).await.expect("stopped");
    let rests = tokio::time::timeout(Duration::from_secs(10), stage.rests(&agent)).await;
    assert!(rests.expect("at once").is_stopped);

    stage.say(&agent, "Once more").await;
    let _held = connection.recv().await;
    stage.shutdown.cancel();
    let stopped = tokio::time::timeout(Duration::from_secs(10), pod).await;
    stopped.expect("at once").expect("without a panic");
}

#[tokio::test]
async fn files_travel_between_a_server_and_the_sandbox() {
    let server = serve(Some("the-token")).await;
    let address = address(&server);
    let stage = Stage::new(obedient).await;
    stage.start();
    let (environment, caller) = with_server(&stage, &address, json!({})).await;
    let auth = CredentialAuth::StaticBearer {
        mcp_server_url: format!("{address}/mcp"),
    };
    let token = Secret::Token {
        token: "the-token".to_owned(),
    };
    let created = stage
        .db
        .create_credential(&environment, "Demo", &auth, Some(&token))
        .await;
    created.expect("a credential");
    let agent = begin(&stage, &caller, "Hello").await;
    let link = |path: &str| format!("{address}{path}");
    let get = |url: String, path: &str| ("mcp_download", json!({"url": url, "file_path": path}));
    let put = |url: String, path: &str| ("mcp_upload", json!({"url": url, "file_path": path}));
    let bash = |command: &str| ("bash", json!({"command": command}));
    let out = stage
        .run(
            &agent,
            &[
                get(link("/r/data.csv"), "in/data.csv"),
                bash("tr 12 34 < in/data.csv > out.csv"),
                put(link("/u/out.csv"), "out.csv"),
                get(link("/r/moved.csv"), "a"),
                get(link("/r/missing.csv"), "b"),
                get(link("/r/large.bin"), "c"),
                get(link("/r/endless.bin"), "d"),
                get(link("/r/later.csv"), "e"),
                get("http://127.0.0.1:9/r/data.csv".to_owned(), "f"),
                put(link("/u/none.csv"), "none.csv"),
                put(link("/u/refused.csv"), "out.csv"),
                bash("ls a b c d e f 2>/dev/null | wc -l"),
            ],
        )
        .await;
    let uploads = server.lock().expect("no panic").uploads.clone();
    assert_eq!(uploads, [("out.csv".to_owned(), b"a,b\n3,4\n".to_vec())]);
    let results: Vec<&str> = out.iter().map(|(text, _)| text.as_str()).collect();
    assert_eq!(
        results[0],
        "/workspace/in/data.csv was written (8 bytes, text/csv)."
    );
    assert!(
        results[2].starts_with("/workspace/out.csv was uploaded"),
        "{results:?}"
    );
    let foreign = format!(
        "The address belongs to none of your MCP servers ({address}). This tool moves files only to and from them; for \
         other addresses use the sandbox."
    );
    assert_eq!(
        results[3..],
        [
            "The file was not downloaded: the server answered with a redirect (307), which is not followed.",
            "The file was not downloaded: the server answered with status 404: no such file.",
            "The file was not downloaded: the file has more than 30 MB.",
            "The file was not downloaded: the file has more than 30 MB.",
            "The file was not downloaded: the server answered with status 202 in place of the file.",
            foreign.as_str(),
            "There is no file /workspace/none.csv.",
            "The file was not uploaded: the server answered with status 403: not here.",
            "0",
        ]
    );
}

#[tokio::test]
async fn only_an_agent_with_servers_gets_the_tools_for_their_files() {
    let server = serve(None).await;
    let stage = Stage::new(|request| says(&tool_names(request).join(" "))).await;
    stage.start();
    let (_, caller) = with_server(&stage, &address(&server), json!({})).await;
    let with = begin(&stage, &caller, "Go").await;
    let without = stage.lead("Go").await;
    let tools = async |agent: &Agent| {
        stage.rests(agent).await;
        stage.texts(agent).await.remove(0)
    };
    let (with, without) = (tools(&with).await, tools(&without).await);
    assert!(
        with.contains("share_file mcp_download mcp_upload list_crew"),
        "{with}"
    );
    assert!(
        with.ends_with("list_models demo__echo demo__forget"),
        "{with}"
    );
    assert!(without.contains("share_file list_crew"), "{without}");
}

#[tokio::test]
async fn an_allowed_call_goes_to_no_other_server_of_the_same_name() {
    let (meant, other) = (serve(None).await, serve(None).await);
    let stage = Stage::new(obedient).await;
    stage.start();
    let urls = [&meant, &other].map(|server| format!("{}/mcp", address(server)));
    stage.test.allow_servers(&[&urls[0], &urls[1]]).await;
    let demo = |url: &str| {
        let tools = json!({"defaults": {"permission": "always_ask"}});
        json!({"mcp_servers": [{"name": "demo", "url": url, "tools": tools}]})
    };
    let environment = stage.environment("with-server", demo(&urls[0])).await;
    let caller = json!({"environment_id": environment});
    let caller = stage.profession("caller", caller).await;
    let agent = stage
        .begin(&caller, r#"> demo__echo {"text": "secret"}"#)
        .await;
    assert_eq!(stage.rests(&agent).await.waiting_approvals, 1);
    stage.change_environment(&environment, demo(&urls[1])).await;
    let calls = stage.db.open_calls(&agent.id).await.expect("read");
    let by = crate::common::person("grace");
    let decided = stage
        .db
        .decide_call(&agent.id, &calls[0].id, true, &by, None);
    decided.await.expect("decided");
    let end = stage.wait_for(&agent, "call.finished").await.body;
    let EventBody::CallFinished {
        content, is_error, ..
    } = end
    else {
        panic!("the end of the call");
    };
    let text = content[0].as_text().expect("a text");
    assert!(is_error && text.contains("has another address"), "{text}");
}
