//! Servers that bring a configuration page: what requests carry, which tools agents get, and how a person's page
//! reaches the server.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::{Map, Value, json};
use switchboard_core::{
    credential::CredentialAuth,
    event::ProblemKind,
    mcp_configuration::{Checked, EXTENSION, MAX_RESULT_BYTES, McpConfiguration, PAGE_EXTENSION},
};
use switchboard_db::{Db, credentials::Secret, testing::TestDb};
use switchboard_engine::{
    EngineConfig,
    mcp::testing::{
        ConfiguredServer, OPTIONS_TOOL, PAGE, PAGE_ONLY_TOOL, UNCONFIGURED_TOOL, VALIDATE_TOOL,
    },
};

use super::{address, begin, problems, server::serve, told_of_demo, tool_names, with_server};
use crate::common::{Stage, latest, latest_raw, obedient, person};

/// The address `with_server` takes.
fn base(server: &ConfiguredServer) -> &str {
    server.url.trim_end_matches("/mcp")
}

/// Stores a configuration as if its server had checked it.
async fn store(
    db: &Db,
    stage: &Stage,
    server: &ConfiguredServer,
    based_on: Option<i64>,
    value: Value,
) -> McpConfiguration {
    store_in(
        db,
        &stage.space_id,
        &server.url,
        based_on,
        &value.to_string(),
    )
    .await
}

/// The same with the text the server wrote.
async fn store_in(
    db: &Db,
    space_id: &str,
    url: &str,
    based_on: Option<i64>,
    value: &str,
) -> McpConfiguration {
    let checked = Checked {
        value: value.to_owned(),
        summary: "some groups".to_owned(),
    };
    let by = person("ada");
    let stored = db.store_mcp_configuration(space_id, url, based_on, &checked, &by);
    stored.await.expect("stored")
}

/// What happens to the database while a model answers: something another pod does between the list of tools an
/// agent was given and the call it makes.
type Change = Box<dyn FnOnce() + Send>;

/// Where a test puts what is to happen during the next answer that calls a tool.
#[derive(Clone, Default)]
struct Meanwhile(Arc<Mutex<Option<Change>>>);

impl Meanwhile {
    fn next(&self, change: impl FnOnce() + Send + 'static) {
        *self.0.lock().expect("no panic") = Some(Box::new(change));
    }

    /// A stage whose model does as it is told, and lets the change happen before it calls a tool.
    async fn stage(&self) -> Stage {
        self.stage_with(EngineConfig::default()).await
    }

    async fn stage_with(&self, config: EngineConfig) -> Stage {
        let pending = self.clone();
        Stage::with_config(config, move |request| {
            if latest(request).starts_with("> ") {
                let change = pending.0.lock().expect("no panic").take();
                if let Some(change) = change {
                    change();
                }
            }
            obedient(request)
        })
        .await
    }
}

/// Works on the database as another pod, at once: the script of a model cannot wait, so this runs on a thread and
/// a connection of its own.
fn as_another_pod(url: &str, work: impl AsyncFnOnce(Db) + Send) {
    std::thread::scope(|scope| {
        let pod = scope.spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a runtime");
            runtime.block_on(async {
                let db = Db::connect(url, TestDb::cipher()).await;
                work(db.expect("a second connection")).await;
            });
        });
        pod.join().expect("no panic");
    });
}

/// The tools of the server `demo` that the model was offered last.
fn demo_tools(stage: &Stage) -> Vec<String> {
    let requests = stage.models.requests();
    let names = tool_names(requests.last().expect("a request")).into_iter();
    let of_demo = names.filter(|name| name.starts_with("demo__"));
    of_demo.map(str::to_owned).collect()
}

fn arguments(value: Value) -> Map<String, Value> {
    value.as_object().expect("an object").clone()
}

#[tokio::test]
async fn every_request_for_an_agent_carries_the_configuration_of_its_workspace() {
    let server = ConfiguredServer::start(false).await;
    let stage = Stage::new(obedient).await;
    stage.start();
    let (_, caller) = with_server(&stage, base(&server), json!({})).await;
    let value = json!({"groups": ["beta", "alpha"]});
    store(&stage.db, &stage, &server, None, value.clone()).await;
    let agent = begin(&stage, &caller, "Hello").await;

    // what an agent writes into its input stays input: the field of the request is Switchboard's alone
    let own = json!({"text": "in", "_meta": {EXTENSION: {"configuring": true}}});
    assert_eq!(stage.call(&agent, "demo__alpha", own).await, "alpha: in");
    // neither the tools of pages nor a tool that says something unreadable about who may see it
    assert_eq!(demo_tools(&stage), ["demo__alpha", "demo__beta"]);
    let hidden = format!("demo__{PAGE_ONLY_TOOL}");
    let refused = stage.run(&agent, &[(&hidden, json!({}))]).await;
    assert!(
        refused[0].1 && refused[0].0.contains("There is no tool"),
        "{refused:?}"
    );

    let seen = server.seen();
    assert!(seen.iter().any(|request| request.method == "tools/call"));
    for request in &seen {
        match request.method.as_str() {
            "initialize" => {
                let declared = request.capabilities.as_ref().expect("capabilities");
                assert_eq!(declared, &json!({"extensions": {EXTENSION: {}}}));
                assert_eq!(request.field, None);
            }
            "notifications/initialized" => assert_eq!(request.field, None),
            _ => assert_eq!(request.field, Some(json!({"value": value})), "{request:?}"),
        }
        assert_ne!(request.tool.as_deref(), Some(PAGE_ONLY_TOOL));
    }
    // nothing of the configuration is said to the agent
    for request in stage.models.requests() {
        let said = format!("{} {}", request.system, latest_raw(&request));
        assert!(
            !said.contains("some groups") && !said.contains("\"groups\""),
            "{said}"
        );
    }
}

#[tokio::test]
async fn a_configuration_stored_by_another_pod_applies_before_the_next_call() {
    let server = ConfiguredServer::start(false).await;
    let stage = Stage::new(obedient).await;
    stage.start();
    let (_, caller) = with_server(&stage, base(&server), json!({})).await;
    let other_pod = Db::connect(&stage.test.url, TestDb::cipher()).await;
    let other_pod = other_pod.expect("a second connection");
    let first = store(
        &other_pod,
        &stage,
        &server,
        None,
        json!({"groups": ["alpha"]}),
    )
    .await;
    let agent = begin(&stage, &caller, "Hello").await;
    let text = |text: &str| json!({"text": text});
    assert_eq!(
        stage.call(&agent, "demo__alpha", text("one")).await,
        "alpha: one"
    );

    let based_on = Some(first.revision);
    let second = store(
        &other_pod,
        &stage,
        &server,
        based_on,
        json!({"groups": ["gamma"]}),
    )
    .await;
    assert!(second.revision > first.revision);
    assert_eq!(
        stage.call(&agent, "demo__gamma", text("two")).await,
        "gamma: two"
    );
    assert_eq!(demo_tools(&stage), ["demo__gamma"]);
    let told = stage.changes(&agent).await.concat().join("\n");
    assert!(told.contains("New tools: demo__gamma."), "{told}");
    assert!(
        told.contains("Tools you do not have any more: demo__alpha"),
        "{told}"
    );
    let gone = stage.run(&agent, &[("demo__alpha", text("three"))]).await;
    assert!(gone[0].1, "{gone:?}");

    // without a configuration, a server that does not require one offers what it has
    let removed = other_pod.remove_mcp_configuration(&stage.space_id, &server.url);
    removed.await.expect("removed");
    assert_eq!(
        stage.call(&agent, "demo__everything", text("")).await,
        "everything"
    );
    let calls = server.seen_of("tools/call");
    let fields: Vec<Option<Value>> = calls.into_iter().map(|call| call.field).collect();
    assert_eq!(
        fields,
        [
            Some(json!({"value": {"groups": ["alpha"]}})),
            Some(json!({"value": {"groups": ["gamma"]}})),
            None
        ]
    );
}

const NEEDS_ONE: &str =
    "the server needs a configuration, which an administrator sets in the web app";
const CANNOT_READ: &str =
    "the server cannot read its configuration, which an administrator has to renew in the web app";

#[tokio::test]
async fn a_server_that_requires_a_configuration_is_missing_until_it_has_one() {
    let server = ConfiguredServer::start(true).await;
    let stage = Stage::new(obedient).await;
    stage.start();
    let (_, caller) = with_server(&stage, base(&server), json!({})).await;
    let agent = begin(&stage, &caller, "Hello").await;
    stage.rests(&agent).await;

    // the server said that it requires one when the session was opened: it is not asked for lists that would be
    // empty, and the agent and the readers of its log are told what is missing
    assert_eq!(demo_tools(&stage), Vec::<String>::new());
    let missing = format!("{NEEDS_ONE}: it offers nothing without one");
    let reported = (
        ProblemKind::McpConnectionFailed,
        format!("The agent goes on without the MCP server 'demo': {missing}"),
    );
    assert_eq!(problems(&stage, &agent).await, [reported]);
    let told = told_of_demo(&stage);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(
        told[0].contains("is not available") && told[0].contains(&missing),
        "{told:?}"
    );
    let asked: Vec<String> = server
        .seen()
        .into_iter()
        .map(|request| request.method)
        .collect();
    assert!(asked.contains(&"initialize".to_owned()), "{asked:?}");
    // a state that lasts is news once: the agent is woken again and again, and its log says it one time
    for _ in 0..2 {
        stage.say(&agent, "Again").await;
        stage.rests(&agent).await;
    }
    assert_eq!(problems(&stage, &agent).await.len(), 1);
    assert_eq!(told_of_demo(&stage).len(), 1);
    assert!(
        !asked.iter().any(|method| method.starts_with("tools/")),
        "{asked:?}"
    );

    // a configuration the server cannot read is a failure of its own for the readers, and an admin can repair it
    let unreadable = store(
        &stage.db,
        &stage,
        &server,
        None,
        json!({"groups": ["unknown"]}),
    )
    .await;
    stage.say(&agent, "Again").await;
    stage.rests(&agent).await;
    let shown = problems(&stage, &agent).await;
    assert_eq!(shown.len(), 2, "{shown:?}");
    assert_eq!(shown[1].0, ProblemKind::McpConnectionFailed);
    assert!(shown[1].1.contains(CANNOT_READ), "{shown:?}");
    assert_eq!(demo_tools(&stage), Vec::<String>::new());
    assert_eq!(server.seen_of("tools/call"), []);

    let based_on = Some(unreadable.revision);
    store(
        &stage.db,
        &stage,
        &server,
        based_on,
        json!({"groups": ["beta"]}),
    )
    .await;
    let said = stage
        .call(&agent, "demo__beta", json!({"text": "in"}))
        .await;
    assert_eq!(said, "beta: in");
    let told = told_of_demo(&stage);
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(told[1].contains("is available now"), "{told:?}");
    assert_eq!(problems(&stage, &agent).await, shown);
}

#[tokio::test]
async fn a_configuration_the_server_cannot_read_is_told_to_the_agent() {
    let server = ConfiguredServer::start(false).await;
    let stage = Stage::new(obedient).await;
    stage.start();
    let (_, caller) = with_server(&stage, base(&server), json!({})).await;
    let unknown = json!({"groups": ["unknown"]});
    store(&stage.db, &stage, &server, None, unknown).await;
    let agent = begin(&stage, &caller, "Hello").await;
    stage.rests(&agent).await;
    assert_eq!(demo_tools(&stage), Vec::<String>::new());
    let told = told_of_demo(&stage);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(
        told[0].contains("is not available") && told[0].contains(CANNOT_READ),
        "{told:?}"
    );
    let shown = problems(&stage, &agent).await;
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert!(shown[0].1.contains(CANNOT_READ), "{shown:?}");
}

#[tokio::test]
async fn a_server_that_begins_to_require_a_configuration_is_missing_from_its_first_refusal() {
    let server = ConfiguredServer::start(false).await;
    let meanwhile = Meanwhile::default();
    let stage = meanwhile.stage().await;
    stage.start();
    let (_, caller) = with_server(&stage, base(&server), json!({})).await;
    let agent = begin(&stage, &caller, "Hello").await;
    stage.rests(&agent).await;
    let everything = format!("demo__{UNCONFIGURED_TOOL}");
    assert_eq!(demo_tools(&stage), std::slice::from_ref(&everything));
    assert_eq!(problems(&stage, &agent).await, []);
    let text = json!({"text": "in"});

    // the server changes its mind between the list and the call, on a connection that was opened with what it
    // declared before: the server itself refuses the call
    let changing = server.clone();
    meanwhile.next(move || changing.require(true));
    let refusal = format!("{NEEDS_ONE}: this server works only with a configuration");
    let refused = stage.run(&agent, &[(&everything, text.clone())]).await;
    let failed = format!("The call of the MCP server 'demo' failed: {refusal}");
    assert_eq!(refused, [(failed, true)]);

    // from its next step on the server is missing for the agent, like one that required a configuration from the
    // start: the agent and the readers of its log are told
    let reported = (
        ProblemKind::McpConnectionFailed,
        format!("The agent goes on without the MCP server 'demo': {refusal}"),
    );
    assert_eq!(
        problems(&stage, &agent).await,
        std::slice::from_ref(&reported)
    );
    let told = told_of_demo(&stage);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(
        told[0].contains("is not available") && told[0].contains(&refusal),
        "{told:?}"
    );

    // and nothing is asked of it any more, although the agent still has the tool it was given
    let listed = server.seen_of("tools/list").len();
    let again = stage.run(&agent, &[(&everything, text.clone())]).await;
    assert_eq!(again.len(), 1);
    let unavailable = format!("The MCP server 'demo' is not available: {NEEDS_ONE}");
    assert!(
        again[0].0.starts_with(&unavailable) && again[0].1,
        "{again:?}"
    );
    assert_eq!(server.seen_of("tools/call").len(), 1);
    assert_eq!(server.seen_of("tools/list").len(), listed);
    // what the server waits for is the same, whoever says it and in which words: it was shown once
    assert_eq!(problems(&stage, &agent).await, [reported]);

    // an admin configures it: the agent goes on with what the configuration chooses
    store(
        &stage.db,
        &stage,
        &server,
        None,
        json!({"groups": ["alpha"]}),
    )
    .await;
    assert_eq!(stage.call(&agent, "demo__alpha", text).await, "alpha: in");
    let told = told_of_demo(&stage);
    assert!(
        told.last()
            .is_some_and(|told| told.contains("is available now")),
        "{told:?}"
    );
}

#[tokio::test]
async fn a_page_reaches_its_server_only_through_the_tools_kept_for_it() {
    let server = ConfiguredServer::start(true).await;
    let stage = Stage::new(obedient).await;
    let mcp = stage.engine.mcp();

    let offer = mcp.configuration_offer(&server.url, None).await;
    let offer = offer.expect("an answer").expect("declared");
    assert!(offer.required);
    assert_eq!(
        (offer.options.as_str(), offer.validate.as_str()),
        (OPTIONS_TOOL, VALIDATE_TOOL)
    );

    let stored = r#"{"groups":["alpha"]}"#;
    let page = mcp
        .configuration_page(&server.url, None, Some(stored))
        .await;
    let page = page.expect("a page");
    assert_eq!(page.html, PAGE);
    assert_eq!(
        page.arguments.get(),
        r#"{"configuration":{"groups":["alpha"]}}"#
    );
    let result: Value = serde_json::from_str(page.result.get()).expect("JSON");
    assert_eq!(result["structuredContent"]["is_readable"], true);
    let first = mcp.configuration_page(&server.url, None, None).await;
    assert_eq!(
        first.expect("a page").arguments.get(),
        r#"{"configuration":null}"#
    );

    let chosen = arguments(json!({"configuration": {"groups": ["gamma", "alpha", "gamma"]}}));
    let checked = mcp
        .call_for_page(&server.url, None, VALIDATE_TOOL, &chosen)
        .await;
    let checked = checked.expect("checked");
    assert!(checked.is_check);
    let kept = Checked::read(&checked.result).expect("a configuration");
    assert_eq!(kept.value, r#"{"groups":["alpha","gamma"]}"#);
    assert_eq!(kept.summary, "2 of 3 groups");
    let other = mcp
        .call_for_page(&server.url, None, OPTIONS_TOOL, &chosen)
        .await;
    assert!(!other.expect("answered").is_check);

    // a tool the server does not list for its page is not called at all
    for tool in ["alpha", PAGE_ONLY_TOOL, "tools/list"] {
        let refused = mcp
            .call_for_page(&server.url, None, tool, &Map::new())
            .await;
        let refused = refused.expect_err("not for pages").to_string();
        assert!(refused.contains("offers no such tool"), "{refused}");
    }
    let seen = server.seen();
    // an answer no browser should get is not passed on
    let filling = "x".repeat(MAX_RESULT_BYTES);
    let large = arguments(json!({"configuration": {"groups": [], "filling": filling}}));
    let large = mcp
        .call_for_page(&server.url, None, VALIDATE_TOOL, &large)
        .await;
    let large = large.expect_err("too large").to_string();
    assert!(large.contains("larger than 5 MB"), "{large}");
    let called: Vec<&str> = seen
        .iter()
        .filter_map(|request| request.tool.as_deref())
        .collect();
    assert_eq!(
        called,
        [OPTIONS_TOOL, OPTIONS_TOOL, VALIDATE_TOOL, OPTIONS_TOOL]
    );
    // only who configures says that it shows pages, and says with every request that it configures
    let mut sessions = seen.split(|request| request.method == "initialize");
    assert_eq!(sessions.next().map(<[_]>::len), Some(0));
    for (number, opening) in server.seen_of("initialize").iter().enumerate() {
        let declared = opening.capabilities.as_ref().expect("capabilities");
        assert_eq!(
            declared["extensions"].get(PAGE_EXTENSION).is_some(),
            number > 0,
            "{number}"
        );
    }
    let configuring = sessions.skip(1).flatten();
    for request in configuring.filter(|request| request.method != "notifications/initialized") {
        assert_eq!(
            request.field,
            Some(json!({"configuring": true})),
            "{request:?}"
        );
    }
}

#[tokio::test]
async fn a_server_without_the_extension_has_no_page() {
    let plain = serve(None).await;
    let url = format!("{}/mcp", address(&plain));
    let stage = Stage::new(obedient).await;
    let mcp = stage.engine.mcp();
    assert_eq!(
        mcp.configuration_offer(&url, None)
            .await
            .expect("an answer"),
        None
    );
    let refused = mcp.configuration_page(&url, None, None).await;
    let refused = refused.expect_err("no page").to_string();
    assert!(
        refused.contains("brings no configuration page"),
        "{refused}"
    );
    let down = mcp
        .configuration_offer("http://127.0.0.1:9/mcp", None)
        .await;
    let down = down.expect_err("nobody there").to_string();
    assert!(down.contains("cannot be reached"), "{down}");
}

/// Doubles a quick reader changes in their last digit, an integer no machine number holds, and the server's own
/// way of writing.
const EXACT: &str = r#"{"double": 0.9073038322028689, "more": [0.1, 0.30000000000000004, 1.0, 1e2], "integer" : 12345678901234567890123}"#;

#[tokio::test]
async fn a_configuration_goes_back_to_its_server_as_the_server_wrote_it() {
    let server = ConfiguredServer::start(false).await;
    server.keep_exactly(EXACT);
    let stage = Stage::new(obedient).await;
    stage.start();
    let (_, caller) = with_server(&stage, base(&server), json!({})).await;
    let mcp = stage.engine.mcp();

    // what the server answers when it checks is what is kept
    let chosen = arguments(json!({"configuration": {"groups": ["alpha"]}}));
    let checked = mcp
        .call_for_page(&server.url, None, VALIDATE_TOOL, &chosen)
        .await;
    let kept = Checked::read(&checked.expect("checked").result).expect("a configuration");
    let written = format!(r#"{{"groups":["alpha"],"exact":{EXACT}}}"#);
    assert_eq!(kept.value, written);
    store_in(&stage.db, &stage.space_id, &server.url, None, &kept.value).await;

    // every request of an agent carries it, and so does the page that is opened again
    let agent = begin(&stage, &caller, "Hello").await;
    let said = stage
        .call(&agent, "demo__alpha", json!({"text": "in"}))
        .await;
    assert_eq!(said, "alpha: in");
    let stored = stage
        .db
        .mcp_configuration_value(&stage.space_id, &server.url);
    let stored = stored.await.expect("read").expect("stored");
    assert_eq!(stored.value, written);
    let page = mcp
        .configuration_page(&server.url, None, Some(&stored.value))
        .await;
    let input = format!(r#"{{"configuration":{written}}}"#);
    assert_eq!(page.expect("a page").arguments.get(), input);
    let carried = Some(format!(r#"{{"value":{written}}}"#));
    for request in server.seen() {
        match (request.method.as_str(), request.field) {
            ("tools/list" | "tools/call", Some(field)) if field.get("value").is_some() => {
                assert_eq!(request.field_text, carried);
            }
            ("tools/call", _) if request.tool.as_deref() == Some(OPTIONS_TOOL) => {
                assert_eq!(request.arguments_text.as_deref(), Some(input.as_str()));
            }
            _ => {}
        }
    }
    let calls = server.seen_of("tools/call");
    let fields = calls.iter().filter(|call| call.field_text == carried);
    assert_eq!(fields.count(), 1, "{calls:?}");
}

#[tokio::test]
async fn a_tool_a_server_takes_back_for_its_pages_is_not_called_for_an_agent() {
    let server = ConfiguredServer::start(false).await;
    let meanwhile = Meanwhile::default();
    let stage = meanwhile.stage().await;
    stage.start();
    let (_, caller) = with_server(&stage, base(&server), json!({})).await;
    let first = store(
        &stage.db,
        &stage,
        &server,
        None,
        json!({"groups": ["alpha", "beta"]}),
    )
    .await;
    let agent = begin(&stage, &caller, "Hello").await;
    stage.rests(&agent).await;
    assert_eq!(demo_tools(&stage), ["demo__alpha", "demo__beta"]);

    // the agent was offered the tool; before it calls it, the server keeps it for its pages
    let (database, space, url) = (
        stage.test.url.clone(),
        stage.space_id.clone(),
        server.url.clone(),
    );
    meanwhile.next(move || {
        as_another_pod(&database, async |db| {
            let kept = r#"{"groups":["alpha","beta"],"for_pages":["alpha"]}"#;
            store_in(&db, &space, &url, Some(first.revision), kept).await;
        });
    });
    let text = json!({"text": "in"});
    let refused = stage.run(&agent, &[("demo__alpha", text.clone())]).await;
    assert_eq!(
        refused,
        [(
            "The MCP server 'demo' does not offer the tool 'alpha' to agents.".to_owned(),
            true
        )]
    );
    assert_eq!(server.seen_of("tools/call"), []);
    // from its next step on the agent does not have the tool, and the others work
    assert_eq!(stage.call(&agent, "demo__beta", text).await, "beta: in");
    assert_eq!(demo_tools(&stage), ["demo__beta"]);
}

#[tokio::test]
async fn a_call_the_server_refuses_for_its_configuration_tells_the_agent_who_repairs_it() {
    let server = ConfiguredServer::start(true).await;
    let meanwhile = Meanwhile::default();
    let stage = meanwhile.stage().await;
    stage.start();
    let (_, caller) = with_server(&stage, base(&server), json!({})).await;
    let value = json!({"groups": ["alpha"]});
    store(&stage.db, &stage, &server, None, value.clone()).await;
    let agent = begin(&stage, &caller, "Hello").await;
    stage.rests(&agent).await;
    let text = json!({"text": "in"});

    // the configuration is removed between the list and the call: the server requires one
    let (database, space, url) = (
        stage.test.url.clone(),
        stage.space_id.clone(),
        server.url.clone(),
    );
    meanwhile.next(move || {
        as_another_pod(&database, async |db| {
            let removed = db.remove_mcp_configuration(&space, &url);
            removed.await.expect("removed");
        });
    });
    // Switchboard knows from the server's declaration that it offers nothing now, and does not call it
    let required = stage.run(&agent, &[("demo__alpha", text.clone())]).await;
    assert_eq!(
        required,
        [(
            format!(
                "The MCP server 'demo' is not available: {NEEDS_ONE}: it offers nothing without one"
            ),
            true
        )]
    );
    assert_eq!(server.seen_of("tools/call"), []);
    // the readers of the log are shown what the call found, with the agent's next step
    let missing = (
        ProblemKind::McpConnectionFailed,
        format!(
            "The agent goes on without the MCP server 'demo': {NEEDS_ONE}: it offers nothing without one"
        ),
    );
    assert_eq!(
        problems(&stage, &agent).await,
        std::slice::from_ref(&missing)
    );

    // the server stops reading the configuration it listed its tools with
    store(&stage.db, &stage, &server, None, value).await;
    assert_eq!(
        stage.call(&agent, "demo__alpha", text.clone()).await,
        "alpha: in"
    );
    let outdated = server.clone();
    meanwhile.next(move || outdated.stop_reading());
    let invalid = stage.run(&agent, &[("demo__alpha", text)]).await;
    assert_eq!(
        invalid,
        [(
            "The call of the MCP server 'demo' failed: the server cannot read its configuration, which an \
             administrator has to renew in the web app: the configuration cannot be read"
                .to_owned(),
            true
        )]
    );
    let calls = server.seen_of("tools/call");
    let fields: Vec<Option<Value>> = calls.into_iter().map(|call| call.field).collect();
    let carried = Some(json!({"value": {"groups": ["alpha"]}}));
    assert_eq!(fields, [carried.clone(), carried]);
    // a failure after the server was available again is news, and so is another cause
    let unreadable = (
        ProblemKind::McpConnectionFailed,
        format!(
            "The agent goes on without the MCP server 'demo': {CANNOT_READ}: the configuration cannot be read"
        ),
    );
    assert_eq!(problems(&stage, &agent).await, [missing, unreadable]);
}

#[tokio::test]
async fn a_failure_found_while_a_tool_is_called_is_shown_with_the_next_step() {
    // a server that failed is asked again after half a second
    let retry = Duration::from_millis(500);
    let config = EngineConfig {
        mcp_retry: retry,
        ..EngineConfig::default()
    };
    let server = ConfiguredServer::start(false).await;
    let meanwhile = Meanwhile::default();
    let stage = meanwhile.stage_with(config).await;
    stage.start();
    let (_, caller) = with_server(&stage, base(&server), json!({})).await;
    let agent = begin(&stage, &caller, "Hello").await;
    stage.rests(&agent).await;
    let everything = format!("demo__{UNCONFIGURED_TOOL}");
    assert_eq!(demo_tools(&stage), std::slice::from_ref(&everything));

    // the server breaks down: shown once, however often the agent is woken and the server asked again
    server.break_down(true);
    for _ in 0..3 {
        stage.say(&agent, "Again").await;
        stage.rests(&agent).await;
        tokio::time::sleep(retry).await;
    }
    let down = (
        ProblemKind::McpConnectionFailed,
        "The agent goes on without the MCP server 'demo': the server answered with status 503"
            .to_owned(),
    );
    assert_eq!(problems(&stage, &agent).await, std::slice::from_ref(&down));
    assert_eq!(told_of_demo(&stage).len(), 1);

    // while the model writes a call, the server comes back as one that requires a configuration, and the time
    // after which it is asked again passes: the call is what asks it, and finds another failure
    let changing = server.clone();
    meanwhile.next(move || {
        changing.break_down(false);
        changing.require(true);
        std::thread::sleep(retry + Duration::from_millis(200));
    });
    let found = stage
        .run(&agent, &[(&everything, json!({"text": "in"}))])
        .await;
    let missing = format!("{NEEDS_ONE}: it offers nothing without one");
    assert_eq!(
        found,
        [(
            format!("The MCP server 'demo' is not available: {missing}"),
            true
        )]
    );
    assert_eq!(server.seen_of("tools/call"), []);
    // the agent's next step shows it, although that step did not ask the server itself
    let required = (
        ProblemKind::McpConnectionFailed,
        format!("The agent goes on without the MCP server 'demo': {missing}"),
    );
    assert_eq!(problems(&stage, &agent).await, [down, required]);
    // the agent was told once that the server is missing, in the words of then
    assert_eq!(told_of_demo(&stage).len(), 1);
}

#[tokio::test]
async fn every_agent_of_a_crew_is_shown_the_failure_of_a_server_they_share() {
    let server = ConfiguredServer::start(true).await;
    let stage = Stage::new(obedient).await;
    stage.start();
    let (_, caller) = with_server(&stage, base(&server), json!({})).await;
    let lead = begin(&stage, &caller, "Hello").await;
    stage.rests(&lead).await;
    let reported = (
        ProblemKind::McpConnectionFailed,
        format!(
            "The agent goes on without the MCP server 'demo': {NEEDS_ONE}: it offers nothing without one"
        ),
    );
    assert_eq!(
        problems(&stage, &lead).await,
        std::slice::from_ref(&reported)
    );

    // a subagent works in the same environment, over the connections of its crew, and has a log of its own
    let task = json!({"name": "helper", "task": "Look at it."});
    let said = stage.call(&lead, "start_agent", task).await;
    assert!(said.contains("was started"), "{said}");
    let helper = stage.named(&lead, "helper").await;
    stage.crew_rests(&lead).await;
    assert_eq!(helper.crew_id, lead.crew_id);
    assert_eq!(
        problems(&stage, &helper).await,
        std::slice::from_ref(&reported)
    );
    // and the lead, which went on meanwhile, was shown it once
    assert_eq!(problems(&stage, &lead).await, [reported]);
    assert_eq!(server.seen_of("tools/list"), []);
}

#[tokio::test]
async fn a_page_reaches_its_server_with_the_credential_it_is_given() {
    let plain = serve(Some("the-token")).await;
    let server = ConfiguredServer::start(false).await;
    let stage = Stage::new(obedient).await;
    let (environment, _) = with_server(&stage, base(&server), json!({})).await;
    let auth = CredentialAuth::StaticBearer {
        mcp_server_url: server.url.clone(),
    };
    let token = Secret::Token {
        token: "the-token".to_owned(),
    };
    let created = stage
        .db
        .create_credential(&environment, "Demo", &auth, Some(&token));
    created.await.expect("a credential");
    let credential = stage.db.credential_for_server(&environment, &server.url);
    let credential = credential.await.expect("read").expect("a credential");
    let mcp = stage.engine.mcp();

    let chosen = arguments(json!({"configuration": {"groups": ["alpha"]}}));
    let with = Some(credential.clone());
    mcp.configuration_offer(&server.url, with.clone())
        .await
        .expect("an offer");
    mcp.configuration_page(&server.url, with.clone(), None)
        .await
        .expect("a page");
    mcp.call_for_page(&server.url, with, VALIDATE_TOOL, &chosen)
        .await
        .expect("checked");
    let seen = server.seen();
    assert!(seen.len() > 8, "{seen:?}");
    for request in &seen {
        assert_eq!(
            request.authorization.as_deref(),
            Some("Bearer the-token"),
            "{request:?}"
        );
    }
    mcp.configuration_offer(&server.url, None)
        .await
        .expect("an offer");
    let without = server.seen().split_off(seen.len());
    assert!(!without.is_empty());
    for request in &without {
        assert_eq!(request.authorization, None, "{request:?}");
    }

    // a server that wants a sign-in says so to who comes without one
    let url = format!("{}/mcp", address(&plain));
    let refused = mcp.configuration_offer(&url, None).await;
    let refused = refused.expect_err("no credential").to_string();
    assert!(refused.contains("wants a sign-in"), "{refused}");
}
