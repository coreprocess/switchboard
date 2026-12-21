//! Who gets in.

use std::{
    collections::{BTreeSet, HashMap},
    time::Duration,
};

use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use base64::{Engine, prelude::BASE64_STANDARD};
use serde_json::{Value, json};
use switchboard_core::session::SessionStatus;
use switchboard_server::identity::Authenticator;

use crate::{
    common::{Server, read},
    entra::{APP, Entra, TENANT},
};

type Change = fn(&mut Value);

async fn server(entra: &Entra) -> Server {
    let variables = [("ENTRA_TENANT_ID", TENANT), ("ENTRA_CLIENT_ID", APP)];
    Server::with(&variables, |sign_in| {
        Authenticator::with_authority(sign_in, &entra.authority).expect("set up")
    })
    .await
}

#[tokio::test]
async fn nothing_is_readable_without_a_sign_in() {
    let entra = Entra::start().await;
    let server = server(&entra).await;
    let document: Value =
        serde_json::from_str(&switchboard_server::openapi_json()).expect("the description");
    let mut checked = 0;
    for (path, item) in document["paths"].as_object().expect("paths") {
        for method in ["get", "post", "put", "delete"] {
            if item.get(method).is_none() || path == "/v1/sign_in_config" {
                continue;
            }
            let path = ["{id}", "{person_id}", "{file_id}"]
                .iter()
                .fold(path.replace("{version}", "1"), |path, name| {
                    path.replace(name, "x_12345678")
                });
            let (status, body) = server.call(&method.to_uppercase(), &path, None).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path}");
            assert_eq!(body["error"]["type"], "authentication_error");
            checked += 1;
        }
    }
    assert!(checked > 50, "{checked} routes");
    let config = server.ok("GET", "/v1/sign_in_config", None).await;
    assert_eq!(config["scope"], format!("{APP}/.default"));
}

#[tokio::test]
async fn wrong_tokens_are_refused() {
    let entra = Entra::start().await;
    let mut server = server(&entra).await;
    let wrong: [(&str, Change); 5] = [
        ("another app", |claims| claims["aud"] = json!("other")),
        ("another issuer", |claims| {
            claims["iss"] = json!("https://login.example.com");
        }),
        ("another tenant", |claims| claims["tid"] = json!("other")),
        ("an old token", |claims| claims["exp"] = json!(1_000_000)),
        ("no person", |claims| {
            claims.as_object_mut().expect("claims").remove("oid");
        }),
    ];
    for (what, change) in wrong {
        server.token = Some(entra.token(change));
        let (status, _) = server.call("GET", "/v1/me", None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{what}");
    }
    let other_key = Entra::start().await;
    server.token = Some(other_key.token(|_| {}));
    let (status, _) = server.call("GET", "/v1/me", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "another key");

    server.token = Some(entra.token(|claims| claims["roles"] = json!(["Reader"])));
    let (status, _) = server.call("GET", "/v1/me", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "no role");
}

/// A server with two workspaces. The first one holds one thing of every kind, made by an admin; the second one is
/// empty. Ada has signed in and has no right anywhere.
struct Stage {
    entra: Entra,
    server: Server,
    space: String,
    empty_space: String,
    /// What a new deployment names.
    deployed: Value,
    /// By the second part of the path that names a thing: `agents`, `sessions`, …
    ids: HashMap<&'static str, String>,
    file: String,
}

const ADA: &str = "ada";
const SKILL: &str = "---\nname: ops\ndescription: Looks at logs\n---\n";

fn id_of(thing: &Value) -> String {
    thing["id"].as_str().expect("an ID").to_owned()
}

fn message(text: &str) -> Value {
    json!({"events": [{"type": "user.message", "content": [{"type": "text", "text": text}]}]})
}

fn skill_files(main: &str) -> Value {
    json!({"files": [{"path": "SKILL.md", "content": BASE64_STANDARD.encode(main)}]})
}

fn token_credential(name: &str) -> Value {
    let auth = json!({"type": "environment_variable", "secret_name": name, "allowed_hosts": ["api.example.com"]});
    json!({"display_name": name, "auth": auth})
}

impl Stage {
    async fn new() -> Self {
        let entra = Entra::start().await;
        let mut server = server(&entra).await;
        server.token = Some(person(&entra, ADA, "Switchboard.User"));
        let me = server.ok("GET", "/v1/me", None).await;
        assert_eq!((&me["name"], &me["role"]), (&json!(ADA), &json!("user")));

        server.token = Some(person(&entra, "root", "Switchboard.Admin"));
        let space = server.space().await;
        let empty_space = json!({"name": "Empty", "mcp_servers": []});
        let empty_space = id_of(&server.ok("POST", "/v1/spaces", Some(empty_space)).await);
        // the deployment uses the first agent and environment; the spare ones can be archived
        let [environment, spare_environment] = ["limited", "spare"].map(|name| {
            let limited = json!({"name": name, "config": {"networking": {"type": "limited"}}});
            server.create("/v1/environments", limited)
        });
        let (environment, spare_environment) = (environment.await, spare_environment.await);
        let [agent, spare_agent] = ["echo", "spare"].map(|name| {
            let agent = json!({"name": name, "model": {"id": "echo"}, "system": "Be brief."});
            server.create("/v1/agents", agent)
        });
        let (agent, spare_agent) = (agent.await, spare_agent.await);
        let vault = json!({"display_name": "main"});
        let vault = id_of(&server.create("/v1/vaults", vault).await);
        // archiving a vault takes its credentials along: the one of the table lives in another vault
        let kept = json!({"display_name": "kept"});
        let kept = id_of(&server.create("/v1/vaults", kept).await);
        let credentials = format!("/v1/vaults/{kept}/credentials");
        let credential = Some(token_credential("TOKEN"));
        let credential = server.ok("POST", &credentials, credential).await;
        let store = json!({"name": "notes"});
        let store = id_of(&server.create("/v1/memory_stores", store).await);
        let memory = format!("/v1/memory_stores/{store}/memory?path=notes.md");
        let note = json!({"content": "Remember."});
        server.ok("PUT", &memory, Some(note)).await;
        let skill = server.create("/v1/skills", skill_files(SKILL)).await;
        let deployed = json!({"agent": {"id": agent["id"]}, "environment_id": environment["id"]});
        let mut deployment = deployed.clone();
        deployment["name"] = json!("echo");
        deployment["vault_ids"] = json!([vault]);
        deployment["initial_message"] = json!([{"type": "text", "text": "Hello"}]);
        deployment["resources"] = json!([{"type": "memory_store", "memory_store_id": store}]);
        let deployment = id_of(&server.create("/v1/deployments", deployment).await);

        let file = upload(&server, "notes.txt").await;
        let attached = json!([{"type": "document", "source": {"type": "file", "file_id": file}}]);
        let start = json!({"deployment_id": deployment, "content": attached});
        let session = server.ok("POST", "/v1/sessions", Some(start)).await;

        let ids = HashMap::from([
            ("agents", id_of(&spare_agent)),
            ("environments", id_of(&spare_environment)),
            ("vaults", vault),
            ("credentials", id_of(&credential)),
            ("memory_stores", store),
            ("skills", id_of(&skill)),
            ("deployments", deployment),
            ("sessions", id_of(&session)),
            ("spaces", empty_space.clone()),
        ]);
        Self {
            entra,
            server,
            space,
            empty_space,
            deployed,
            ids,
            file,
        }
    }

    /// A session that runs is not archived.
    async fn session_rests(&self) {
        let db = &self.server.test_db.db;
        let rests = async {
            loop {
                let session = db.session(self.id("sessions")).await.expect("a session");
                if session.expect("still there").status == SessionStatus::Idle {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(30), rests)
            .await
            .expect("the session rests");
    }

    fn id(&self, kind: &str) -> &str {
        &self.ids[kind]
    }

    /// Whose requests follow.
    fn be(&mut self, name: &str) {
        let role = match name {
            "root" => "Switchboard.Admin",
            _ => "Switchboard.User",
        };
        self.server.token = Some(person(&self.entra, name, role));
    }

    /// The admin gives Ada these rights in a workspace; her requests follow.
    async fn give_ada(&mut self, space: &str, rights: &[&str]) {
        self.give(ADA, space, rights).await;
    }

    /// The same for anyone: they sign in, and the admin makes them a member.
    async fn give(&mut self, name: &str, space: &str, rights: &[&str]) {
        self.be(name);
        self.server.ok("GET", "/v1/me", None).await;
        self.be("root");
        let path = format!("/v1/spaces/{space}/members/{name}");
        let rights: Value = rights.iter().map(|&right| (right, true)).collect();
        self.server.ok("PUT", &path, Some(rights)).await;
        self.be(name);
    }

    async fn refused(&self, method: &str, path: &str, body: Option<Value>) -> String {
        let (status, answer) = self.server.call(method, path, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {answer}");
        assert_eq!(answer["error"]["type"], "permission_error");
        answer["error"]["message"]
            .as_str()
            .expect("a message")
            .to_owned()
    }
}

fn person(entra: &Entra, name: &str, role: &str) -> String {
    entra.token(|claims| {
        claims["oid"] = json!(name);
        claims["name"] = json!(name);
        claims["roles"] = json!([role]);
    })
}

/// Uploads a file as the person whose requests follow, and returns its ID.
async fn upload(server: &Server, name: &str) -> String {
    let upload = Request::post(format!("/v1/files?name={name}"))
        .header(header::AUTHORIZATION, bearer(server))
        .body(Body::from("A note"))
        .expect("a request");
    let (status, file) = read(server.raw(upload).await).await;
    assert_eq!(status, StatusCode::CREATED);
    id_of(&file)
}

fn bearer(server: &Server) -> String {
    format!("Bearer {}", server.token.as_deref().expect("a token"))
}

/// What an operation asks of the person behind a request.
#[derive(Clone, Copy)]
enum Asks {
    /// To have signed in.
    Nothing,
    /// The same, but the list holds something only for who has one of the rights in a workspace.
    Listed(&'static [&'static str]),
    /// One of the rights in the workspace concerned. To everyone else the thing does not exist.
    One(&'static [&'static str]),
    /// One of the rights in any workspace.
    Anywhere(&'static [&'static str]),
    /// To be an admin.
    Admin,
}

struct Operation {
    method: &'static str,
    /// As the API's description names it.
    path: &'static str,
    query: &'static str,
    asks: Asks,
    body: Option<Value>,
    /// How it ends for who may use it, when that is not a success: the request is right, the thing is not made for it.
    ends: Option<StatusCode>,
}

const CONFIGURE: &[&str] = &["configure"];
const READ: &[&str] = &["read_all", "configure"];
const MEMBER: &[&str] = &["run", "read_all", "configure"];
// the stage's session was started by somebody else
const READ_ALL: &[&str] = &["read_all"];
const CONTINUE_ALL: &[&str] = &["continue_all"];
const RUN: &[&str] = &["run"];

/// Every operation of the API with what it asks. The session is another person's.
fn operations(stage: &Stage) -> Vec<Operation> {
    use Asks::{Admin, Anywhere, Listed, Nothing, One};
    let space = &stage.space;
    let operation = |method, path, asks| Operation {
        method,
        path,
        query: "",
        asks,
        body: None,
        ends: None,
    };
    let get = |path, asks| operation("GET", path, asks);
    let delete = |path, asks| operation("DELETE", path, asks);
    let post = |path, asks, body: Value| Operation {
        body: Some(body),
        ..operation("POST", path, asks)
    };
    let put = |path, asks, body: Value| Operation {
        body: Some(body),
        ..operation("PUT", path, asks)
    };
    let nothing = || json!({});
    let agent = json!({"model": {"id": "echo"}});
    let environment = json!({"config": {"networking": {"type": "limited"}}});
    let deployment = stage.deployed.clone();
    let named = |mut body: Value, name: &str| {
        body["name"] = json!(name);
        body
    };
    let seen = |mut body: Value| {
        body["version"] = json!(1);
        body
    };
    let new = |mut body: Value| {
        body["space_id"] = json!(space);
        named(body, "second")
    };
    let on_file = |operation: Operation| Operation {
        query: "?path=notes.md",
        ..operation
    };
    let not_made_for_it = |operation: Operation| Operation {
        ends: Some(StatusCode::BAD_REQUEST),
        ..operation
    };
    let second_skill = skill_files(&SKILL.replace("ops", "second"));
    vec![
        get("/v1/me", Nothing),
        get("/v1/models", Nothing),
        get("/v1/spaces", Nothing),
        post(
            "/v1/spaces",
            Admin,
            json!({"name": "Third", "mcp_servers": []}),
        ),
        put(
            "/v1/spaces/{id}",
            Admin,
            json!({"name": "Renamed", "mcp_servers": []}),
        ),
        delete("/v1/spaces/{id}", Admin),
        get("/v1/spaces/{id}/members", Admin),
        put(
            "/v1/spaces/{id}/members/{person_id}",
            Admin,
            json!({"run": true}),
        ),
        delete("/v1/spaces/{id}/members/{person_id}", Admin),
        get("/v1/people", Admin),
        // what uses other things comes first: it is archived first
        get("/v1/deployments", Listed(MEMBER)),
        post("/v1/deployments", One(CONFIGURE), new(deployment.clone())),
        get("/v1/deployments/{id}", One(MEMBER)),
        put(
            "/v1/deployments/{id}",
            One(CONFIGURE),
            named(deployment, "echo"),
        ),
        post("/v1/deployments/{id}/archive", One(CONFIGURE), nothing()),
        get("/v1/sessions", Listed(READ_ALL)),
        post(
            "/v1/sessions",
            One(RUN),
            json!({"deployment_id": stage.id("deployments")}),
        ),
        get("/v1/sessions/{id}", One(READ_ALL)),
        delete("/v1/sessions/{id}", One(CONFIGURE)),
        get("/v1/sessions/{id}/events", One(READ_ALL)),
        post("/v1/sessions/{id}/events", One(CONTINUE_ALL), message("Hi")),
        get("/v1/sessions/{id}/events/stream", One(READ_ALL)),
        post("/v1/sessions/{id}/archive", One(CONTINUE_ALL), nothing()),
        get("/v1/sessions/{id}/files/{file_id}/content", One(READ_ALL)),
        get("/v1/agents", Listed(CONFIGURE)),
        post("/v1/agents", One(CONFIGURE), new(agent.clone())),
        get("/v1/agents/{id}", One(CONFIGURE)),
        put(
            "/v1/agents/{id}",
            One(CONFIGURE),
            seen(named(agent, "spare")),
        ),
        post("/v1/agents/{id}/archive", One(CONFIGURE), nothing()),
        get("/v1/agents/{id}/versions", One(CONFIGURE)),
        get("/v1/environments", Listed(CONFIGURE)),
        post("/v1/environments", One(CONFIGURE), new(environment.clone())),
        get("/v1/environments/{id}", One(CONFIGURE)),
        put(
            "/v1/environments/{id}",
            One(CONFIGURE),
            named(environment, "spare"),
        ),
        post("/v1/environments/{id}/archive", One(CONFIGURE), nothing()),
        get("/v1/vaults", Listed(CONFIGURE)),
        post(
            "/v1/vaults",
            One(CONFIGURE),
            json!({"space_id": space, "display_name": "second"}),
        ),
        get("/v1/vaults/{id}", One(CONFIGURE)),
        put(
            "/v1/vaults/{id}",
            One(CONFIGURE),
            json!({"display_name": "main"}),
        ),
        post("/v1/vaults/{id}/archive", One(CONFIGURE), nothing()),
        get("/v1/vaults/{id}/credentials", One(CONFIGURE)),
        post(
            "/v1/vaults/{id}/credentials",
            One(CONFIGURE),
            token_credential("OTHER"),
        ),
        put(
            "/v1/credentials/{id}",
            One(CONFIGURE),
            token_credential("TOKEN"),
        ),
        delete("/v1/credentials/{id}", One(CONFIGURE)),
        put(
            "/v1/credentials/{id}/secret",
            One(CONFIGURE),
            json!({"token": "x"}),
        ),
        not_made_for_it(post(
            "/v1/credentials/{id}/sign_in",
            One(CONFIGURE),
            nothing(),
        )),
        not_made_for_it(post(
            "/v1/credentials/{id}/check",
            One(CONFIGURE),
            nothing(),
        )),
        get("/v1/memory_stores", Listed(READ)),
        post("/v1/memory_stores", One(CONFIGURE), new(nothing())),
        get("/v1/memory_stores/{id}", One(READ)),
        put(
            "/v1/memory_stores/{id}",
            One(CONFIGURE),
            json!({"name": "notes"}),
        ),
        post("/v1/memory_stores/{id}/archive", One(CONFIGURE), nothing()),
        get("/v1/memory_stores/{id}/memories", One(READ)),
        on_file(get("/v1/memory_stores/{id}/memory", One(READ))),
        on_file(put(
            "/v1/memory_stores/{id}/memory",
            One(CONFIGURE),
            json!({"content": "New."}),
        )),
        on_file(delete("/v1/memory_stores/{id}/memory", One(CONFIGURE))),
        on_file(get("/v1/memory_stores/{id}/memory_versions", One(READ))),
        get("/v1/skills", Listed(CONFIGURE)),
        post("/v1/skills", One(CONFIGURE), new(second_skill)),
        get("/v1/skills/{id}", One(CONFIGURE)),
        put("/v1/skills/{id}", One(CONFIGURE), skill_files(SKILL)),
        delete("/v1/skills/{id}", One(CONFIGURE)),
        get("/v1/skills/{id}/versions/{version}", One(CONFIGURE)),
        Operation {
            query: "?name=x.txt",
            ..post("/v1/files", Anywhere(&["run", "configure"]), json!("x"))
        },
    ]
}

impl Operation {
    /// Reading comes first, then changes, then what ends things.
    fn rank(&self) -> (usize, usize) {
        let ending = usize::from(self.path.ends_with("/archive"));
        let order = ["GET", "PUT", "POST", "DELETE"];
        let position = order.iter().position(|&method| method == self.method);
        // a member is removed before the workspace is deleted
        let depth = self.path.matches('/').count();
        (
            position.expect("a known method") + ending,
            usize::MAX - depth,
        )
    }

    fn address(&self, stage: &Stage) -> String {
        let kind = self.path.split('/').nth(2).expect("a kind");
        let id = stage.ids.get(kind).map_or("", String::as_str);
        let path = self.path.replace("{id}", id);
        let path = path.replace("{person_id}", ADA);
        let path = path.replace("{file_id}", &stage.file);
        format!("{}{}", path.replace("{version}", "1"), self.query)
    }
}

/// Uses every operation with the rights Ada has in the stage's first workspace, and tells what must come of it.
async fn everything_answers(stage: &Stage, rights: &[&str], is_admin: bool, has_elsewhere: bool) {
    let mut operations = operations(stage);
    let described: Value =
        serde_json::from_str(&switchboard_server::openapi_json()).expect("the description");
    let described = described["paths"].as_object().expect("paths").iter();
    let described: BTreeSet<(String, &str)> = described
        .flat_map(|(path, item)| {
            let methods = ["GET", "POST", "PUT", "DELETE"].into_iter();
            let used = methods.filter(|method| item.get(method.to_lowercase()).is_some());
            used.map(move |method| (path.clone(), method))
        })
        .filter(|(path, _)| path != "/v1/sign_in_config")
        .collect();
    let covered = operations.iter();
    let covered: BTreeSet<(String, &str)> = covered
        .map(|operation| (operation.path.to_owned(), operation.method))
        .collect();
    assert_eq!(covered, described, "every operation has its line");

    operations.sort_by_key(Operation::rank);
    let has = |wanted: &[&str]| is_admin || wanted.iter().any(|right| rights.contains(right));
    for operation in &operations {
        let address = operation.address(stage);
        if operation.path == "/v1/sessions/{id}/archive" {
            stage.session_rests().await;
        }
        let what = format!("{} {address} with {rights:?}", operation.method);
        let response = stage
            .server
            .send(operation.method, &address, operation.body.clone())
            .await;
        let status = response.status();
        // a stream that was opened does not end
        let is_stream = operation.path.ends_with("/stream") && status.is_success();
        let answer = match is_stream {
            true => Value::Null,
            false => read(response).await.1,
        };
        let done = operation.ends.unwrap_or(status);
        let is_done = status == done && (status.is_success() || operation.ends.is_some());
        let (expected, is_as_expected) = match operation.asks {
            Asks::Nothing | Asks::Listed(_) => ("done", is_done),
            Asks::One(wanted) if has(wanted) => ("done", is_done),
            Asks::Anywhere(wanted) if has(wanted) || has_elsewhere => ("done", is_done),
            Asks::Admin if is_admin => ("done", is_done),
            Asks::One(_) if rights.is_empty() => ("not found", status == StatusCode::NOT_FOUND),
            Asks::One(_) | Asks::Anywhere(_) | Asks::Admin => {
                ("refused", status == StatusCode::FORBIDDEN)
            }
        };
        assert!(is_as_expected, "{what}: {status}, not {expected}: {answer}");
        if let Asks::Listed(wanted) = operation.asks {
            let is_empty = answer["data"].as_array().expect("a list").is_empty();
            assert_eq!(is_empty, !has(wanted), "{what}: {answer}");
        }
    }
}

#[tokio::test]
async fn a_workspace_does_not_exist_for_who_has_no_right_in_it() {
    let mut stage = Stage::new().await;
    stage.be(ADA);
    everything_answers(&stage, &[], false, false).await;
    // rights in another workspace open nothing here
    let all = ["run", "read_all", "continue_all", "configure"];
    let elsewhere = stage.empty_space.clone();
    stage.give_ada(&elsewhere, &all).await;
    everything_answers(&stage, &[], false, true).await;
}

#[tokio::test]
async fn who_may_run_agents_starts_sessions_and_sees_no_others() {
    let mut stage = Stage::new().await;
    let space = stage.space.clone();
    stage.give_ada(&space, RUN).await;
    everything_answers(&stage, RUN, false, false).await;
}

#[tokio::test]
async fn who_may_read_all_reads_and_changes_nothing() {
    let mut stage = Stage::new().await;
    let space = stage.space.clone();
    stage.give_ada(&space, READ_ALL).await;
    everything_answers(&stage, READ_ALL, false, false).await;
}

#[tokio::test]
async fn who_may_continue_all_writes_to_the_sessions_of_others() {
    let mut stage = Stage::new().await;
    let space = stage.space.clone();
    let rights = ["read_all", "continue_all"];
    stage.give_ada(&space, &rights).await;
    everything_answers(&stage, &rights, false, false).await;
}

#[tokio::test]
async fn who_may_configure_changes_definitions_and_reads_no_sessions() {
    let mut stage = Stage::new().await;
    let space = stage.space.clone();
    stage.give_ada(&space, CONFIGURE).await;
    everything_answers(&stage, CONFIGURE, false, false).await;
}

#[tokio::test]
async fn admins_may_do_everything_everywhere() {
    let mut stage = Stage::new().await;
    // another admin than the one who made everything, and a member of no workspace
    stage.server.token = Some(person(&stage.entra, "second root", "Switchboard.Admin"));
    everything_answers(&stage, &[], true, false).await;
}

#[tokio::test]
async fn people_work_with_the_sessions_they_started() {
    let mut stage = Stage::new().await;
    let space = stage.space.clone();
    stage.give("bob", &space, RUN).await;
    stage.give_ada(&space, RUN).await;
    let deployment = stage.id("deployments").to_owned();

    // enough of a deployment to choose it, not how it is set up
    let shown = format!("/v1/deployments/{deployment}");
    let shown = stage.server.ok("GET", &shown, None).await;
    assert_eq!(shown["initial_message"][0]["text"], "Hello");
    assert_eq!(
        (&shown["vault_ids"], &shown["resources"]),
        (&json!([]), &json!([]))
    );

    let start = json!({"deployment_id": deployment, "content": [{"type": "text", "text": "Mine"}]});
    let session = stage.server.ok("POST", "/v1/sessions", Some(start)).await;
    let created_by = (
        &session["metadata"]["created_by"],
        &session["metadata"]["created_by_id"],
    );
    assert_eq!(created_by, (&json!(ADA), &json!(ADA)));
    assert_eq!(session["agent"]["name"], "echo");
    assert!(session["agent"].get("system").is_none(), "{session}");
    assert_eq!(
        (&session["vault_ids"], &session["resources"]),
        (&json!([]), &json!([]))
    );
    let path = format!("/v1/sessions/{}", id_of(&session));
    let events = format!("{path}/events");
    stage
        .server
        .ok("POST", &events, Some(message("More")))
        .await;
    let listed = stage.server.ok("GET", "/v1/sessions", None).await;
    let listed: Vec<&Value> = listed["data"].as_array().expect("a list").iter().collect();
    assert_eq!(listed.len(), 1, "only her own: {listed:?}");
    assert_eq!(listed[0]["id"], session["id"]);

    let result =
        json!({"events": [{"type": "user.custom_tool_result", "custom_tool_use_id": "x"}]});
    let refused = stage.refused("POST", &events, Some(result)).await;
    assert!(refused.contains("Only administrators"), "{refused}");
    stage.refused("DELETE", &path, None).await;

    stage.be("bob");
    let listed = stage.server.ok("GET", "/v1/sessions", None).await;
    assert_eq!(listed["data"], json!([]));
    for (method, rest, body) in [
        ("GET", "", None),
        ("GET", "/events", None),
        ("GET", "/events/stream", None),
        ("POST", "/events", Some(message("Me too"))),
        ("POST", "/archive", None),
    ] {
        let refused = stage.refused(method, &format!("{path}{rest}"), body).await;
        assert!(refused.contains("do not cover"), "{refused}");
    }

    // an admin sees how the agent is set up, and writes under their own name
    stage.be("root");
    let full = stage.server.ok("GET", &path, None).await;
    assert_eq!(full["agent"]["system"], "Be brief.");
    assert_eq!(full["vault_ids"], json!([stage.id("vaults")]));
    stage
        .server
        .ok("POST", &events, Some(message("From the admin")))
        .await;
    let sent = format!("{events}?types=user.message");
    let sent = stage.server.ok("GET", &sent, None).await;
    let senders: Vec<&Value> = sent["data"].as_array().expect("a list").iter().collect();
    let senders: Vec<&str> = senders
        .iter()
        .map(|event| event["sent_by"]["name"].as_str().expect("a sender"))
        .collect();
    assert_eq!(senders, [ADA, ADA, "root"]);

    stage.be(ADA);
    let own = stage.server.ok("GET", &path, None).await;
    assert_eq!(own["id"], session["id"]);
    // the file of the admin's session stays closed, like the session
    let file = format!(
        "/v1/sessions/{}/files/{}/content",
        stage.id("sessions"),
        stage.file
    );
    stage.refused("GET", &file, None).await;
    // a file is read through a session that knows it, not through one's own
    let foreign = format!("{path}/files/{}/content", stage.file);
    let (status, _) = stage.server.call("GET", &foreign, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // and a file's ID does not get it into one's own session: people attach what they uploaded themselves
    let attached = |file: &str| {
        let document = json!({"type": "document", "source": {"type": "file", "file_id": file}});
        json!({"events": [{"type": "user.message", "content": [document]}]})
    };
    let not_hers = Some(attached(&stage.file));
    let (status, answer) = stage.server.call("POST", &events, not_hers).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    let start = json!({"deployment_id": stage.id("deployments"), "content": attached(&stage.file)["events"][0]["content"]});
    let (status, answer) = stage.server.call("POST", "/v1/sessions", Some(start)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    let (status, _) = stage.server.call("GET", &foreign, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let hers = upload(&stage.server, "hers.txt").await;
    stage
        .server
        .ok("POST", &events, Some(attached(&hers)))
        .await;
    let read_back = format!("{path}/files/{hers}/content");
    let (status, _) = stage.server.call("GET", &read_back, None).await;
    assert_eq!(status, StatusCode::OK);
    // what the session has can be named again
    stage
        .server
        .ok("POST", &events, Some(attached(&hers)))
        .await;
}

#[tokio::test]
async fn some_changes_stay_with_admins() {
    let mut stage = Stage::new().await;
    let space = stage.space.clone();
    stage.give_ada(&space, CONFIGURE).await;

    // an open network
    let open = json!({"space_id": space, "name": "open", "config": {"networking": {"type": "unrestricted"}}});
    let refused = stage
        .refused("POST", "/v1/environments", Some(open.clone()))
        .await;
    assert!(refused.contains("Only administrators"), "{refused}");
    let environment = format!("/v1/environments/{}", stage.id("environments"));
    stage.refused("PUT", &environment, Some(open.clone())).await;

    // a deployment that local agents reach: what its agent says leaves Switchboard
    let mut reachable = stage.deployed.clone();
    reachable["space_id"] = json!(space);
    reachable["name"] = json!("reachable");
    reachable["for_local_agents"] = json!(true);
    let refused = stage
        .refused("POST", "/v1/deployments", Some(reachable.clone()))
        .await;
    assert!(refused.contains("Only administrators"), "{refused}");
    let deployment = format!("/v1/deployments/{}", stage.id("deployments"));
    let closed = stage.server.ok("GET", &deployment, None).await;
    assert_eq!(
        closed["for_local_agents"], false,
        "closed unless an admin opens it"
    );
    let mut opened = closed.clone();
    opened["for_local_agents"] = json!(true);
    stage
        .refused("PUT", &deployment, Some(opened.clone()))
        .await;
    stage.be("root");
    stage
        .server
        .ok("PUT", &deployment, Some(opened.clone()))
        .await;
    stage.be(ADA);
    // nor do others change one that is open, but they may close it
    opened["description"] = json!("With more reach");
    stage.refused("PUT", &deployment, Some(opened)).await;
    let closed = stage.server.ok("PUT", &deployment, Some(closed)).await;
    assert_eq!(closed["for_local_agents"], false);

    // credentials that lend Switchboard's own standing
    let vault = stage.id("vaults").to_owned();
    let credentials = format!("/v1/vaults/{vault}/credentials");
    let github = json!({
        "type": "github_app", "app_client_id": "Iv1.0000000000000000",
        "key_url": "https://example.vault.azure.net/keys/app", "accounts": ["acme"],
        "secret_name": "GITHUB_TOKEN",
    });
    let identity =
        json!({"type": "azure_identity", "mcp_server_url": "https://mcp.example.com/mcp"});
    for auth in [&github, &identity] {
        let credential = json!({"display_name": "Own", "auth": auth});
        stage.refused("POST", &credentials, Some(credential)).await;
    }
    stage.be("root");
    stage
        .server
        .ok("POST", "/v1/environments", Some(open))
        .await;
    let credential = json!({"display_name": "Own", "auth": github});
    let credential = stage
        .server
        .ok("POST", &credentials, Some(credential))
        .await;
    let credential = format!("/v1/credentials/{}", id_of(&credential));
    stage.be(ADA);
    // not even to turn it into something else
    stage
        .refused("PUT", &credential, Some(token_credential("OWN")))
        .await;
    stage.refused("DELETE", &credential, None).await;
    // nor by archiving its vault, which deletes the credentials
    let archive = format!("/v1/vaults/{vault}/archive");
    let refused = stage.refused("POST", &archive, None).await;
    assert!(refused.contains("Only administrators"), "{refused}");
    let own = format!("/v1/credentials/{}", stage.id("credentials"));
    let turned = json!({"display_name": "TOKEN", "auth": identity});
    stage.refused("PUT", &own, Some(turned)).await;

    // the MCP servers a workspace's agents may name
    let server = "https://mcp.example.com/mcp";
    let agent = json!({
        "space_id": space, "name": "connected", "model": {"id": "echo"},
        "mcp_servers": [{"name": "data", "url": server}],
    });
    let sign_in =
        json!({"display_name": "Data", "auth": {"type": "mcp_oauth", "mcp_server_url": server}});
    for (path, body) in [("/v1/agents", &agent), (credentials.as_str(), &sign_in)] {
        let (status, answer) = stage.server.call("POST", path, Some(body.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        let message = answer["error"]["message"].as_str().expect("a message");
        assert!(
            message.contains("does not allow the MCP server"),
            "{message}"
        );
    }
    stage.be("root");
    let allowed = json!({"name": "Default", "mcp_servers": [format!("{server}/")]});
    let path = format!("/v1/spaces/{space}");
    let allowed = stage.server.ok("PUT", &path, Some(allowed)).await;
    // the slash at the end makes no other server of it
    assert_eq!(allowed["mcp_servers"], json!([format!("{server}/")]));
    stage.be(ADA);
    stage.server.ok("POST", "/v1/agents", Some(agent)).await;
    stage.server.ok("POST", &credentials, Some(sign_in)).await;
}

#[tokio::test]
async fn things_of_one_workspace_are_not_used_in_another() {
    let mut stage = Stage::new().await;
    let (space, other) = (stage.space.clone(), stage.empty_space.clone());
    stage.give_ada(&space, CONFIGURE).await;
    stage.give_ada(&other, CONFIGURE).await;
    // the same name, once per workspace
    let agent = json!({"space_id": other, "name": "echo", "model": {"id": "echo"}});
    let agent = stage
        .server
        .ok("POST", "/v1/agents", Some(agent.clone()))
        .await;
    let again = json!({"space_id": other, "name": "Echo", "model": {"id": "echo"}});
    let (status, _) = stage.server.call("POST", "/v1/agents", Some(again)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let within = |space: &str| format!("/v1/agents?space_id={space}");
    for (space, expected) in [(&space, 2), (&other, 1)] {
        let listed = stage.server.ok("GET", &within(space), None).await;
        assert_eq!(listed["data"].as_array().expect("a list").len(), expected);
    }

    let environment = json!({"space_id": other, "name": "limited", "config": {"networking": {"type": "limited"}}});
    let environment = stage
        .server
        .ok("POST", "/v1/environments", Some(environment));
    let environment = environment.await;
    let mut deployment = json!({
        "space_id": other, "name": "echo", "agent": {"id": agent["id"]}, "environment_id": environment["id"],
    });
    let foreign = [
        ("agent", stage.deployed["agent"].clone()),
        ("environment_id", stage.deployed["environment_id"].clone()),
        ("vault_ids", json!([stage.id("vaults")])),
        (
            "resources",
            json!([{"type": "memory_store", "memory_store_id": stage.id("memory_stores")}]),
        ),
    ];
    for (field, value) in foreign {
        let mut mixed = deployment.clone();
        mixed[field] = value;
        let (status, answer) = stage
            .server
            .call("POST", "/v1/deployments", Some(mixed))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{field}: {answer}");
    }
    let subagent = json!({
        "space_id": other, "name": "lead", "model": {"id": "echo"},
        "multiagent": {"subagents": [{"id": stage.id("agents")}]},
    });
    let (status, answer) = stage
        .server
        .call("POST", "/v1/agents", Some(subagent))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    deployment["description"] = json!("All from here");
    // files belong to no workspace, but to who uploaded them
    let with_file = |file: &str| {
        let mut with_file = deployment.clone();
        with_file["resources"] = json!([{"type": "file", "file_id": file}]);
        with_file
    };
    let not_hers = Some(with_file(&stage.file));
    let (status, answer) = stage
        .server
        .call("POST", "/v1/deployments", not_hers.clone())
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    let hers = upload(&stage.server, "hers.txt").await;
    let saved = with_file(&hers);
    let saved = stage
        .server
        .ok("POST", "/v1/deployments", Some(saved))
        .await;
    let saved = format!("/v1/deployments/{}", id_of(&saved));
    let (status, answer) = stage.server.call("PUT", &saved, not_hers).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    // what a deployment has stays when somebody else changes it
    stage.give("bob", &other, CONFIGURE).await;
    let mut renamed = with_file(&hers);
    renamed["description"] = json!("Bob's words");
    stage.server.ok("PUT", &saved, Some(renamed)).await;

    // a workspace stays while it holds something that is in use
    stage.be("root");
    let path = format!("/v1/spaces/{other}");
    let (status, answer) = stage.server.call("DELETE", &path, None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    // a change of a workspace says all of it: a list that is left out would take every server away
    let only_name = Some(json!({"name": "Other"}));
    let (status, answer) = stage.server.call("PUT", &path, only_name).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    // what is archived goes with its workspace
    let archive = format!("{saved}/archive");
    stage.server.ok("POST", &archive, None).await;
    for (kind, id) in [
        ("agents", &agent["id"]),
        ("environments", &environment["id"]),
    ] {
        let archive = format!("/v1/{kind}/{}/archive", id.as_str().expect("an ID"));
        stage.server.ok("POST", &archive, None).await;
    }
    stage.server.ok("DELETE", &path, None).await;
    let (status, _) = stage.server.call("GET", &saved, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn admins_decide_who_may_do_what() {
    let mut stage = Stage::new().await;
    let space = stage.space.clone();
    stage.be("root");
    // people are known from their first sign-in on
    let people = stage.server.ok("GET", "/v1/people", None).await;
    assert_eq!(people["data"], json!([{"id": ADA, "name": ADA}]));
    stage.server.ok("GET", "/v1/me", None).await;
    let people = stage.server.ok("GET", "/v1/people", None).await;
    assert_eq!(
        people["data"],
        json!([{"id": ADA, "name": ADA}, {"id": "root", "name": "root"}])
    );
    let member = format!("/v1/spaces/{space}/members/{ADA}");
    let wrong = [
        ("no right at all", json!({})),
        (
            "writing without reading",
            json!({"run": true, "continue_all": true}),
        ),
    ];
    for (what, rights) in wrong {
        let (status, _) = stage.server.call("PUT", &member, Some(rights)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{what}");
    }
    let unknown = [
        format!("/v1/spaces/{space}/members/nobody"),
        format!("/v1/spaces/space_unknown1/members/{ADA}"),
    ];
    for path in unknown {
        let run = Some(json!({"run": true}));
        let (status, _) = stage.server.call("PUT", &path, run).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }

    let allowed = json!({"name": "Default", "mcp_servers": ["https://mcp.example.com/mcp"]});
    let path = format!("/v1/spaces/{space}");
    stage.server.ok("PUT", &path, Some(allowed)).await;
    stage.give_ada(&space, &["run", "read_all"]).await;
    let rights = json!({"run": true, "read_all": true, "continue_all": false, "configure": false});
    let spaces = stage.server.ok("GET", "/v1/spaces", None).await;
    let spaces = spaces["data"].as_array().expect("a list");
    assert_eq!(spaces.len(), 1, "not the empty one: {spaces:?}");
    // which servers it allows is for who configures it
    assert_eq!(spaces[0]["mcp_servers"], json!([]));
    assert_eq!(
        (&spaces[0]["name"], &spaces[0]["rights"]),
        (&json!("Default"), &rights)
    );
    let session = format!("/v1/sessions/{}", stage.id("sessions"));
    stage.server.ok("GET", &session, None).await;

    stage.be("root");
    let members = format!("/v1/spaces/{space}/members");
    let members = stage.server.ok("GET", &members, None).await;
    let mut ada = rights;
    ada["id"] = json!(ADA);
    ada["name"] = json!(ADA);
    assert_eq!(members["data"], json!([ada]));
    // what was taken away is gone with the next request
    stage.server.ok("DELETE", &member, None).await;
    stage.be(ADA);
    let (status, _) = stage.server.call("GET", &session, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let spaces = stage.server.ok("GET", "/v1/spaces", None).await;
    assert_eq!(spaces["data"], json!([]));
}

#[tokio::test]
async fn files_are_moved_with_a_link_only() {
    let entra = Entra::start().await;
    let variables = [
        ("ENTRA_TENANT_ID", TENANT),
        ("ENTRA_CLIENT_ID", APP),
        ("AZURE_FEDERATED_TOKEN_FILE", "/nowhere"),
    ];
    let mut server = Server::with(&variables, |sign_in| {
        Authenticator::with_authority(sign_in, &entra.authority).expect("set up")
    })
    .await;
    for token in [None, Some(entra.token(|_| {}))] {
        server.token = token;
        for method in ["GET", "PUT"] {
            let path = "/transfers/forged/report.csv";
            let (status, body) = server.call(method, path, None).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method}");
            assert_eq!(body["error"]["type"], "not_found_error");
        }
    }
}
