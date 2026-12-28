//! Failures of MCP servers that last: the readers of an agent's log are shown each of them once, whatever the
//! server or an authorization server write about it from one try to the next, and whichever pod asks.

use std::{sync::Arc, time::Duration};

use serde_json::{Value, json};
use switchboard_core::{agent::Agent, credential::CredentialAuth, event::ProblemKind};
use switchboard_db::credentials::{OauthSecret, Secret};
use switchboard_engine::EngineConfig;

use super::{
    address, begin, problems,
    server::{Listing, Shared, serve},
    told_of_demo, with_server,
};
use crate::{
    common::{ScriptedModels, Stage, obedient},
    pods::end_leases,
};

/// A server that failed is asked again after this time.
const RETRY: Duration = Duration::from_millis(300);
const WITHOUT: &str = "The agent goes on without the MCP server 'demo'";
/// The most characters that are said and kept of why a server is not available.
const MAX_REASON_CHARS: usize = 500;

async fn stage() -> Stage {
    let config = EngineConfig {
        mcp_retry: RETRY,
        ..EngineConfig::default()
    };
    Stage::with_config(config, obedient).await
}

/// Wakes the agent three times, each time when the server is asked again.
async fn wake_again(stage: &Stage, agent: &Agent) {
    for _ in 0..3 {
        tokio::time::sleep(RETRY).await;
        stage.say(agent, "Again").await;
        stage.rests(agent).await;
    }
}

fn listed(server: &Shared) -> usize {
    server.lock().expect("no panic").listed
}

fn list(server: &Shared, listing: Listing) {
    server.lock().expect("no panic").listing = listing;
}

/// An agent whose server fails in this way, after it was woken again and again while the server went on failing.
/// Returns the one problem its log shows.
async fn lasting(stage: &Stage, server: &Shared, listing: Listing) -> (Agent, String) {
    list(server, listing);
    let (_, caller) = with_server(stage, &address(server), json!({})).await;
    let agent = begin(stage, &caller, "Hello").await;
    stage.rests(&agent).await;
    let shown = problems(stage, &agent).await;
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!(shown[0].0, ProblemKind::McpConnectionFailed);

    let before = listed(server);
    wake_again(stage, &agent).await;
    assert!(listed(server) >= before + 3, "the server was asked again");
    assert_eq!(problems(stage, &agent).await, shown);
    let (_, message) = shown.into_iter().next().expect("one");
    (agent, message)
}

/// Gives the environment a sign-in for the server whose tokens are over. Returns the credential's ID.
async fn sign_in(stage: &Stage, environment: &str, address: &str) -> String {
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
        .create_credential(environment, "Demo", &auth, Some(&tokens))
        .await;
    created.expect("a credential").id
}

/// What the agent's record keeps of why the server `demo` is not available.
async fn kept_reason(stage: &Stage, agent: &Agent) -> String {
    let prefix: Option<Value> = stage.db.prefix(&agent.id).await.expect("read");
    let reason = &prefix.expect("a prefix")["facts"]["unavailable"]["demo"];
    reason.as_str().expect("a reason").to_owned()
}

#[tokio::test]
async fn a_server_that_refuses_in_other_words_each_time_is_shown_once() {
    let server = serve(None).await;
    let stage = stage().await;
    stage.start();
    let (agent, shown) = lasting(&stage, &server, Listing::Refuses).await;
    // the words are those of the first time
    assert_eq!(shown, format!("{WITHOUT}: It does not work (trace 1)."));

    // another kind of failure is news: a status, then a denial, then a server that is gone
    list(&server, Listing::Status(503));
    wake_again(&stage, &agent).await;
    let shown = problems(&stage, &agent).await;
    assert_eq!(shown.len(), 2, "{shown:?}");
    let down = format!("{WITHOUT}: the server answered with status 503");
    assert_eq!(shown[1], (ProblemKind::McpConnectionFailed, down));

    list(&server, Listing::Status(403));
    wake_again(&stage, &agent).await;
    let shown = problems(&stage, &agent).await;
    assert_eq!(shown.len(), 3, "{shown:?}");
    let denied = format!("{WITHOUT}: the server denies access (403)");
    assert_eq!(shown[2], (ProblemKind::McpAuthenticationFailed, denied));

    server.lock().expect("no panic").stop.cancel();
    wake_again(&stage, &agent).await;
    let shown = problems(&stage, &agent).await;
    assert_eq!(shown.len(), 4, "{shown:?}");
    let gone = format!("{WITHOUT}: the server cannot be reached");
    assert_eq!(shown[3], (ProblemKind::McpConnectionFailed, gone));
}

#[tokio::test]
async fn a_list_of_tools_that_is_unreadable_in_another_way_each_time_is_shown_once() {
    let server = serve(None).await;
    let stage = stage().await;
    stage.start();
    let (agent, shown) = lasting(&stage, &server, Listing::Unreadable).await;
    // what the server sent is quoted for the readers, and is no part of what tells one failure from another
    let unreadable = format!("{WITHOUT}: the list of tools is not readable: ");
    assert!(shown.starts_with(&unreadable), "{shown}");
    assert!(shown.contains("\"trace 1\""), "{shown}");

    // a failure of another kind is shown, and the first one again when it is back
    list(&server, Listing::Refuses);
    wake_again(&stage, &agent).await;
    list(&server, Listing::Unreadable);
    wake_again(&stage, &agent).await;
    let shown = problems(&stage, &agent).await;
    assert_eq!(shown.len(), 3, "{shown:?}");
    assert!(shown[1].1.contains("It does not work"), "{shown:?}");
    assert!(shown[2].1.starts_with(&unreadable), "{shown:?}");
}

#[tokio::test]
async fn a_sign_in_that_is_refused_with_a_new_trace_each_time_is_shown_once() {
    // the server takes no token Switchboard has, and its authorization server renews none
    let server = serve(Some("nobody has this")).await;
    let address = address(&server);
    server.lock().expect("no panic").refreshes = 5;
    let refreshes = || server.lock().expect("no panic").refreshes;
    let stage = stage().await;
    stage.start();
    let (environment, caller) = with_server(&stage, &address, json!({})).await;
    sign_in(&stage, &environment, &address).await;

    let agent = begin(&stage, &caller, "Hello").await;
    stage.rests(&agent).await;
    let shown = problems(&stage, &agent).await;
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!(shown[0].0, ProblemKind::McpAuthenticationFailed);
    let refused = "status 400: invalid_grant The sign-in is over. Trace ID: 6";
    assert!(shown[0].1.ends_with(refused), "{shown:?}");

    // it is asked again at every try, and writes of another trace each time
    wake_again(&stage, &agent).await;
    assert!(refreshes() >= 9, "{}", refreshes());
    assert_eq!(problems(&stage, &agent).await, shown);

    // an authorization server that is out of order is another failure: no sign-in is over by it
    server.lock().expect("no panic").gives_no_tokens = true;
    wake_again(&stage, &agent).await;
    let shown = problems(&stage, &agent).await;
    assert_eq!(shown.len(), 2, "{shown:?}");
    let out_of_order = format!("{WITHOUT}: status 503:");
    assert_eq!(shown[1], (ProblemKind::McpConnectionFailed, out_of_order));
}

#[tokio::test]
async fn another_pod_shows_a_failure_that_lasts_no_second_time() {
    let server = serve(None).await;
    list(&server, Listing::Refuses);
    let stage = stage().await;
    let first = stage.start();
    let (_, caller) = with_server(&stage, &address(&server), json!({})).await;
    let agent = begin(&stage, &caller, "Hello").await;
    stage.rests(&agent).await;
    let shown = problems(&stage, &agent).await;
    assert_eq!(shown.len(), 1, "{shown:?}");

    // the pod is gone, and another one takes the crew: it knows of the failure only what is kept with the agent
    first.abort();
    end_leases(&stage).await;
    let models = Arc::new(ScriptedModels::new(obedient));
    let other = stage.other_engine_with(&models).await;
    tokio::spawn(other.run(Vec::new(), stage.shutdown.clone()));
    let before = listed(&server);
    stage.say(&agent, "Again").await;
    stage.rests(&agent).await;
    assert_eq!(models.requests().len(), 1, "the other pod has the crew");
    // it asked the server itself and was refused in other words
    assert!(listed(&server) > before);
    assert_eq!(problems(&stage, &agent).await, shown);

    // what is news it shows
    list(&server, Listing::Status(503));
    stage.say(&agent, "Again").await;
    stage.rests(&agent).await;
    let shown = problems(&stage, &agent).await;
    assert_eq!(shown.len(), 2, "{shown:?}");
    assert!(shown[1].1.ends_with("status 503"), "{shown:?}");
}

#[tokio::test]
async fn what_a_server_writes_at_great_length_is_told_kept_and_shown_in_short() {
    let server = serve(None).await;
    server.lock().expect("no panic").wordiness = 300_000;
    let stage = stage().await;
    stage.start();
    // one entry in the log, however often the server is asked
    let (agent, shown) = lasting(&stage, &server, Listing::Refuses).await;
    let reason = shown.strip_prefix(WITHOUT).expect("the server");
    let reason = reason.strip_prefix(": ").expect("the reason");
    assert_eq!(reason.chars().count(), MAX_REASON_CHARS);
    assert!(reason.starts_with("It does not work (trace 1).xxx"));
    assert!(reason.ends_with("xxx…"));

    let told = told_of_demo(&stage);
    assert_eq!(told.len(), 1, "{}", told.len());
    assert!(told[0].chars().count() <= MAX_REASON_CHARS);
    assert_eq!(kept_reason(&stage, &agent).await, reason);

    // a record that was kept before there was a limit gets it with the agent's next step
    let long = "y".repeat(100_000);
    sqlx::query(
        "update agents set prefix = jsonb_set(prefix::jsonb, '{facts,unavailable,demo}', to_jsonb($2::text))::json
         where id = $1",
    )
    .bind(&agent.id)
    .bind(&long)
    .execute(stage.db.pool())
    .await
    .expect("an old record");
    assert_eq!(kept_reason(&stage, &agent).await, long);
    wake_again(&stage, &agent).await;
    let kept = kept_reason(&stage, &agent).await;
    assert_eq!(kept.chars().count(), MAX_REASON_CHARS);
    assert!(kept.starts_with("yyy") && kept.ends_with("yyy…"), "{kept}");
    assert_eq!(problems(&stage, &agent).await.len(), 1);
    assert_eq!(told_of_demo(&stage).len(), 1);
}

#[tokio::test]
async fn what_an_authorization_server_writes_at_great_length_is_kept_in_short() {
    let server = serve(Some("nobody has this")).await;
    let address = address(&server);
    {
        let mut server = server.lock().expect("no panic");
        server.refreshes = 5;
        server.wordiness = 300_000;
    }
    let stage = stage().await;
    stage.start();
    let (environment, caller) = with_server(&stage, &address, json!({})).await;
    let credential = sign_in(&stage, &environment, &address).await;
    let agent = begin(&stage, &caller, "Hello").await;
    stage.rests(&agent).await;

    // the credential says why somebody has to sign in again, at a length of its own
    let now = stage.db.credential(&credential).await.expect("read");
    let status = now.expect("there").status_reason.expect("a reason");
    assert_eq!(status.chars().count(), MAX_REASON_CHARS);
    let refused = "status 400: invalid_grant The sign-in is over. Trace ID: 6xxx";
    assert!(status.starts_with(refused) && status.ends_with("xxx…"));

    // and the agent's log and record say it at theirs
    let shown = problems(&stage, &agent).await;
    assert_eq!(shown.len(), 1, "{}", shown.len());
    let reason = shown[0].1.strip_prefix(WITHOUT).expect("the server");
    assert_eq!(reason.chars().count(), ": ".len() + MAX_REASON_CHARS);
    assert!(reason.contains(refused) && reason.ends_with("xxx…"));
    assert_eq!(kept_reason(&stage, &agent).await, reason[2..]);
}
