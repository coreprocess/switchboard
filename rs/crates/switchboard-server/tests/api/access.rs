//! Who gets in.

use std::collections::{BTreeSet, HashMap};

use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use base64::{Engine, prelude::BASE64_STANDARD};
use serde_json::{Value, json};
use switchboard_db::calls::CallStatus;
use switchboard_server::identity::Authenticator;

use crate::{
    common::{Server, data_of, id_of, read, start_of},
    entra::{APP, Entra, TENANT},
    pod::Pod,
    teams::{POSTED, Teams},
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
            let path = path
                .replace("{version}", "1")
                .replace('{', "x_")
                .replace('}', "");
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
    /// By the second part of the path that names a thing (`agents`, `crews`, …), and by the names of further
    /// parameters (`{file_id}`, …).
    ids: HashMap<&'static str, String>,
    profession: Value,
    spare_environment: Value,
    store_saved_at: Value,
}

const ADA: &str = "ada";
/// The state of a sign-in to an MCP server that Ada began.
const SIGN_IN: &str = "begun-by-ada";
const SKILL: &str = "---\nname: ops\ndescription: Looks at logs\n---\n";

fn message(text: &str) -> Value {
    json!({"text": text})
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
        let store = json!({"name": "notes"});
        let store = server.create("/v1/memory-stores", store).await;
        let store_saved_at = store["updated_at"].clone();
        let store = id_of(&store);
        let memory = format!("/v1/memory-stores/{store}/memory?path=notes.md");
        let note = json!({"content": "Remember."});
        server.ok("PUT", &memory, Some(note)).await;
        let skill = server.create("/v1/skills", skill_files(SKILL)).await;
        // the profession works in the first environment; the spare one can be deleted
        let setup =
            json!({"memory": [{"memory_store_id": store}], "skill_ids": [skill["id"].clone()]});
        let profession = server.profession("ops", setup).await;
        let profession = format!("/v1/professions/{profession}");
        let profession = server.ok("GET", &profession, None).await;
        let spare_environment = server.environment(&space, "spare").await;
        let spare_environment = format!("/v1/environments/{spare_environment}");
        let spare_environment = server.ok("GET", &spare_environment, None).await;
        let environment = profession["environment_id"].as_str().expect("an ID");
        let credentials = format!("/v1/environments/{environment}/credentials");
        let credential = Some(token_credential("TOKEN"));
        let credential = server.ok("POST", &credentials, credential).await;

        let file = upload(&server, "notes.txt").await;
        let mut start = start_of(&space, &id_of(&profession), "Hello");
        start["message"]["file_ids"] = json!([file]);
        let agent = server.ok("POST", "/v1/crews", Some(start)).await;
        let pod = Pod::of(server.db(), &id_of(&agent)).await;
        let call = pod.calls(CallStatus::NeedsApproval, json!({})).await;
        let card = pod.places_card().await;
        let own_loop = pod.repeats("Look again").await;
        let channel = Teams::joins(server.db(), "ops").await;

        server
            .begin_sign_in(SIGN_IN, &id_of(&credential), ADA)
            .await;

        let ids = HashMap::from([
            ("agents", id_of(&agent)),
            (
                "crews",
                agent["crew_id"].as_str().expect("an ID").to_owned(),
            ),
            ("professions", id_of(&profession)),
            ("environments", id_of(&spare_environment)),
            ("credentials", id_of(&credential)),
            ("memory-stores", store),
            ("skills", id_of(&skill)),
            ("spaces", empty_space.clone()),
            ("channels", channel),
            ("models", "sol".to_owned()),
            ("{call_id}", call),
            ("{card_id}", card),
            ("{loop_id}", own_loop),
            ("{file_id}", file),
            ("{person_id}", ADA.to_owned()),
            ("{version}", "1".to_owned()),
            ("{token}", POSTED.to_owned()),
        ]);
        Self {
            entra,
            server,
            space,
            empty_space,
            ids,
            profession,
            spare_environment,
            store_saved_at,
        }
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

    /// The same for anyone: they sign in, and the admin makes them a member or changes what they may do.
    async fn give(&mut self, name: &str, space: &str, rights: &[&str]) {
        self.be(name);
        self.server.ok("GET", "/v1/me", None).await;
        self.be("root");
        let path = format!("/v1/spaces/{space}/members");
        let members = self.server.ok("GET", &path, None).await;
        let members = members["data"].as_array().expect("a list");
        let before = members.iter().find(|member| member["id"] == name);
        let path = format!("{path}/{name}");
        let mut rights: Value = rights.iter().map(|&right| (right, true)).collect();
        rights["based_on"] = json!(before);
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
const START: &[&str] = &["run", "configure"];
const MEMBER: &[&str] = &["run", "read_all", "configure"];
// the stage's agent was started by somebody else
const READ_ALL: &[&str] = &["read_all"];
const CONTINUE_ALL: &[&str] = &["continue_all"];
const WRITE: &[&str] = &["run", "continue_all", "configure"];
const RUN: &[&str] = &["run"];

/// Every operation of the API with what it asks. The agent is another person's.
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
    let with = |mut body: Value, field: &str, value: Value| {
        body[field] = value;
        body
    };
    let second = |body: Value| with(body, "name", json!("second"));
    let on_file = |operation: Operation| Operation {
        query: "?path=notes.md",
        ..operation
    };
    let not_made_for_it = |operation: Operation| Operation {
        ends: Some(StatusCode::BAD_REQUEST),
        ..operation
    };
    let second_skill = skill_files(&SKILL.replace("ops", "second"));
    let same_store = json!({"name": "notes", "expected_updated_at": stage.store_saved_at});
    let same_profession = with(stage.profession.clone(), "based_on", json!(1));
    let same_environment = with(
        stage.spare_environment.clone(),
        "expected_updated_at",
        stage.spare_environment["updated_at"].clone(),
    );
    vec![
        get("/v1/me", Nothing),
        get("/v1/models", Nothing),
        get("/v1/posted_files/{token}", Nothing),
        put("/v1/models/{id}/note", Admin, json!({"league": 1})),
        get("/v1/spaces", Nothing),
        post(
            "/v1/spaces",
            Admin,
            json!({"name": "Third", "mcp_servers": []}),
        ),
        put(
            "/v1/spaces/{id}",
            Admin,
            json!({"based_on": 1, "name": "Renamed", "mcp_servers": []}),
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
        get("/v1/channels", Admin),
        put(
            "/v1/channels/{id}/agent",
            Admin,
            json!({"agent_id": stage.id("agents")}),
        ),
        get("/v1/professions", Listed(MEMBER)),
        post(
            "/v1/professions",
            One(CONFIGURE),
            second(stage.profession.clone()),
        ),
        get("/v1/professions/{id}", One(CONFIGURE)),
        put("/v1/professions/{id}", One(CONFIGURE), same_profession),
        delete("/v1/professions/{id}", One(CONFIGURE)),
        get("/v1/professions/{id}/versions", One(CONFIGURE)),
        get("/v1/professions/{id}/affected", One(CONFIGURE)),
        get("/v1/crews", Listed(READ_ALL)),
        post(
            "/v1/crews",
            One(START),
            start_of(space, stage.id("professions"), "Go"),
        ),
        get("/v1/crews/{id}", One(READ_ALL)),
        put(
            "/v1/crews/{id}/budget",
            One(CONFIGURE),
            json!({"budget": {"type": "unlimited"}}),
        ),
        get("/v1/agents/{id}", One(READ_ALL)),
        put(
            "/v1/agents/{id}",
            One(CONFIGURE),
            json!({"based_on": 1, "name": "watch", "deviations": {"effort": "low"}}),
        ),
        delete("/v1/agents/{id}", One(CONFIGURE)),
        get("/v1/agents/{id}/setup", One(CONFIGURE)),
        post("/v1/agents/{id}/messages", One(CONTINUE_ALL), message("Hi")),
        post("/v1/agents/{id}/stop", One(CONTINUE_ALL), nothing()),
        get("/v1/agents/{id}/events", One(READ_ALL)),
        get("/v1/agents/{id}/stream", One(READ_ALL)),
        get("/v1/agents/{id}/loops", One(READ_ALL)),
        delete("/v1/agents/{id}/loops/{loop_id}", One(CONTINUE_ALL)),
        get("/v1/agents/{id}/cards", One(READ_ALL)),
        post(
            "/v1/agents/{id}/cards/{card_id}/click",
            One(CONTINUE_ALL),
            json!({"version": 1, "data": {"answer": "yes"}}),
        ),
        post(
            "/v1/agents/{id}/calls/{call_id}/decision",
            One(CONTINUE_ALL),
            json!({"allowed": false}),
        ),
        get("/v1/agents/{id}/places", One(READ_ALL)),
        get("/v1/agents/{id}/files/{file_id}", One(READ_ALL)),
        get("/v1/environments", Listed(CONFIGURE)),
        post(
            "/v1/environments",
            One(CONFIGURE),
            second(stage.spare_environment.clone()),
        ),
        get("/v1/environments/{id}", One(CONFIGURE)),
        put("/v1/environments/{id}", One(CONFIGURE), same_environment),
        delete("/v1/environments/{id}", One(CONFIGURE)),
        get("/v1/environments/{id}/affected", One(CONFIGURE)),
        get("/v1/environments/{id}/credentials", One(CONFIGURE)),
        post(
            "/v1/environments/{id}/credentials",
            One(CONFIGURE),
            token_credential("OTHER"),
        ),
        put(
            "/v1/credentials/{id}",
            One(CONFIGURE),
            with(token_credential("TOKEN"), "based_on", json!(1)),
        ),
        delete("/v1/credentials/{id}", One(CONFIGURE)),
        put(
            "/v1/credentials/{id}/secret",
            One(CONFIGURE),
            json!({"based_on": 1, "token": "x"}),
        ),
        not_made_for_it(post(
            "/v1/credentials/{id}/sign_in",
            One(CONFIGURE),
            nothing(),
        )),
        not_made_for_it(post(
            "/v1/credential_sign_ins",
            One(CONFIGURE),
            json!({"state": SIGN_IN, "error": "access_denied"}),
        )),
        not_made_for_it(post(
            "/v1/credentials/{id}/check",
            One(CONFIGURE),
            nothing(),
        )),
        get("/v1/memory-stores", Listed(READ)),
        post(
            "/v1/memory-stores",
            One(CONFIGURE),
            second(json!({"space_id": space})),
        ),
        get("/v1/memory-stores/{id}", One(READ)),
        put("/v1/memory-stores/{id}", One(CONFIGURE), same_store),
        delete("/v1/memory-stores/{id}", One(CONFIGURE)),
        get("/v1/memory-stores/{id}/affected", One(CONFIGURE)),
        get("/v1/memory-stores/{id}/memories", One(READ)),
        on_file(get("/v1/memory-stores/{id}/memory", One(READ))),
        on_file(put(
            "/v1/memory-stores/{id}/memory",
            One(CONFIGURE),
            json!({"content": "New."}),
        )),
        on_file(delete("/v1/memory-stores/{id}/memory", One(CONFIGURE))),
        on_file(get("/v1/memory-stores/{id}/memory_versions", One(READ))),
        get("/v1/skills", Listed(CONFIGURE)),
        post(
            "/v1/skills",
            One(CONFIGURE),
            with(second_skill, "space_id", json!(space)),
        ),
        get("/v1/skills/{id}", One(CONFIGURE)),
        put(
            "/v1/skills/{id}",
            One(CONFIGURE),
            with(skill_files(SKILL), "based_on", json!(1)),
        ),
        delete("/v1/skills/{id}", One(CONFIGURE)),
        get("/v1/skills/{id}/versions/{version}", One(CONFIGURE)),
        get("/v1/skills/{id}/affected", One(CONFIGURE)),
        Operation {
            query: "?name=x.txt",
            ..post("/v1/files", Anywhere(WRITE), json!("x"))
        },
    ]
}

impl Operation {
    /// Reading comes first, then changes, then what deletes things: those deepest in the path first.
    fn rank(&self) -> (usize, usize) {
        let order = ["GET", "PUT", "POST", "DELETE"];
        let position = order.iter().position(|&method| method == self.method);
        let depth = self.path.matches('/').count();
        (position.expect("a known method"), usize::MAX - depth)
    }

    fn address(&self, stage: &Stage) -> String {
        let kind = self.path.split('/').nth(2).expect("a kind");
        let id = stage.ids.get(kind).map_or("", String::as_str);
        let further = stage.ids.iter().filter(|(name, _)| name.starts_with('{'));
        let path = further.fold(self.path.replace("{id}", id), |path, (name, id)| {
            path.replace(name, id)
        });
        format!("{path}{}", self.query)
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
async fn who_may_run_agents_starts_them_and_sees_no_others() {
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
async fn who_may_continue_all_writes_to_the_agents_of_others() {
    let mut stage = Stage::new().await;
    let space = stage.space.clone();
    let rights = ["read_all", "continue_all"];
    stage.give_ada(&space, &rights).await;
    everything_answers(&stage, &rights, false, false).await;
}

#[tokio::test]
async fn who_may_configure_changes_definitions_and_reads_no_agents() {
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
async fn people_work_with_the_agents_they_started() {
    let mut stage = Stage::new().await;
    let space = stage.space.clone();
    stage.give("bob", &space, RUN).await;
    stage.give_ada(&space, RUN).await;
    let profession = stage.id("professions").to_owned();

    // enough of a profession to choose it, not how its agents are set up
    let listed = stage.server.ok("GET", "/v1/professions", None).await;
    let listed = &data_of(&listed)[0];
    assert_eq!(listed["name"], "ops");
    for hidden in ["system", "environment_id", "skill_ids", "memory"] {
        assert!(listed.get(hidden).is_none(), "{hidden}: {listed}");
    }

    let mut start = start_of(&space, &profession, "Mine");
    start["name"] = json!("Night watch");
    start["deviations"] = json!({"model": "luna", "effort": "low"});
    let agent = stage.server.ok("POST", "/v1/crews", Some(start)).await;
    assert_eq!(agent["started_by"], json!({"id": ADA, "name": ADA}));
    assert_eq!(agent["name"], "Night watch");
    assert_eq!(agent["deviations"], json!({}), "{agent}");
    let path = format!("/v1/agents/{}", id_of(&agent));
    let messages = format!("{path}/messages");
    stage
        .server
        .ok("POST", &messages, Some(message("More")))
        .await;
    let listed = stage.server.ok("GET", "/v1/crews", None).await;
    assert_eq!(data_of(&listed).len(), 1, "only her own: {listed}");
    assert_eq!(listed["data"][0]["agents"][0]["id"], agent["id"]);
    // her own, but not how it is set up
    stage.refused("GET", &format!("{path}/setup"), None).await;
    let change = json!({"based_on": 1, "name": "x", "deviations": {}});
    stage.refused("PUT", &path, Some(change)).await;
    let budget = format!(
        "/v1/crews/{}/budget",
        agent["crew_id"].as_str().expect("an ID")
    );
    let unlimited = json!({"budget": {"type": "unlimited"}});
    stage.refused("PUT", &budget, Some(unlimited)).await;

    // nobody but an admin sees all channels, but everyone sees those of an agent they may read
    let channel = stage.id("channels").to_owned();
    stage.be("root");
    let assigned = Some(json!({"agent_id": agent["id"]}));
    stage
        .server
        .ok("PUT", &format!("/v1/channels/{channel}/agent"), assigned)
        .await;
    stage.be(ADA);
    stage.refused("GET", "/v1/channels", None).await;
    let listed = stage.server.ok("GET", "/v1/crews", None).await;
    assert_eq!(listed["data"][0]["agents"][0]["channels"], json!(["ops"]));

    stage.be("bob");
    let listed = stage.server.ok("GET", "/v1/crews", None).await;
    assert_eq!(listed["data"], json!([]));
    for (method, rest, body) in [
        ("GET", "", None),
        ("GET", "/events", None),
        ("GET", "/stream", None),
        ("POST", "/messages", Some(message("Me too"))),
        ("POST", "/stop", None),
        ("DELETE", "", None),
    ] {
        let refused = stage.refused(method, &format!("{path}{rest}"), body).await;
        assert!(refused.contains("do not cover"), "{refused}");
    }

    // an admin sees how the agent is set up, and writes under their own name
    stage.be("root");
    let full = stage.server.ok("GET", &path, None).await;
    assert_eq!(full["deviations"]["model"], "luna");
    stage
        .server
        .ok("POST", &messages, Some(message("From the admin")))
        .await;
    let sent = format!("{path}/events?types=message.received");
    let sent = stage.server.ok("GET", &sent, None).await;
    let senders: Vec<&str> = data_of(&sent)
        .iter()
        .map(|event| event["from"]["person"]["name"].as_str().expect("a sender"))
        .collect();
    assert_eq!(senders, [ADA, ADA, "root"]);

    stage.be(ADA);
    stage.server.ok("DELETE", &path, None).await;
    let (status, _) = stage.server.call("GET", &path, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn only_who_configures_decides_what_a_new_agent_reaches() {
    let mut stage = Stage::new().await;
    let space = stage.space.clone();
    let start = start_of(&space, stage.id("professions"), "Go");
    let with = |field: &str, value: Value| {
        let mut start = start.clone();
        start[field] = value;
        start
    };
    let own = json!({"environment_id": stage.id("environments"), "model": "sol"});
    let mut free = with("source", json!({"type": "own"}));
    free["name"] = json!("Free");
    free["deviations"] = own;
    let more = [
        free,
        with("deviations", json!({"reads_histories": true})),
        with("deviations", json!({"reachable_over_mcp": true})),
        with("budget", json!({"type": "unlimited"})),
    ];
    stage.give_ada(&space, RUN).await;
    for start in &more {
        let refused = stage.refused("POST", "/v1/crews", Some(start.clone()));
        assert!(refused.await.contains("do not cover"), "{start}");
    }
    stage.give_ada(&space, CONFIGURE).await;
    for start in more {
        let agent = stage.server.ok("POST", "/v1/crews", Some(start)).await;
        // what one started oneself is one's own, also without `run`
        let path = format!("/v1/agents/{}/events", id_of(&agent));
        stage.server.ok("GET", &path, None).await;
    }
}

#[tokio::test]
async fn a_file_is_used_by_who_uploaded_it() {
    let mut stage = Stage::new().await;
    let space = stage.space.clone();
    stage.give_ada(&space, RUN).await;
    let profession = stage.id("professions").to_owned();
    let theirs = stage.ids["{file_id}"].clone();
    let agent = stage.server.start(&profession, "Mine").await;
    let path = format!("/v1/agents/{agent}");
    let with_file = |file: &str| json!({"text": "", "file_ids": [file]});

    // the file of the admin's agent stays closed, like the agent, and one's own agent is no way around that
    let elsewhere = format!("/v1/agents/{}/files/{theirs}", stage.id("agents"));
    stage.refused("GET", &elsewhere, None).await;
    let through_own = format!("{path}/files/{theirs}");
    let (status, _) = stage.server.call("GET", &through_own, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let messages = format!("{path}/messages");
    let mut start = start_of(&space, &profession, "Look");
    start["message"] = with_file(&theirs);
    for (path, body) in [
        (messages.as_str(), with_file(&theirs)),
        ("/v1/crews", start),
    ] {
        let (status, answer) = stage.server.call("POST", path, Some(body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    }

    let hers = upload(&stage.server, "hers.txt").await;
    stage
        .server
        .ok("POST", &messages, Some(with_file(&hers)))
        .await;
    let read_back = format!("{path}/files/{hers}");
    let (status, _) = stage.server.call("GET", &read_back, None).await;
    assert_eq!(status, StatusCode::OK);
    // what an agent has can be named again by everyone who writes to it, but nowhere else
    stage.be("root");
    stage
        .server
        .ok("POST", &messages, Some(with_file(&hers)))
        .await;
    let mut start = start_of(&space, &profession, "Look");
    start["message"] = with_file(&hers);
    let (status, _) = stage.server.call("POST", "/v1/crews", Some(start)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "admins are no exception");
}

#[tokio::test]
async fn a_posted_file_is_read_with_its_link() {
    let mut stage = Stage::new().await;
    stage.be(ADA);
    let (status, body) = stage
        .server
        .call("GET", &format!("/v1/posted_files/{POSTED}"), None)
        .await;
    assert_eq!((status, &body), (StatusCode::OK, &json!([1, 2])));
    let (status, _) = stage
        .server
        .call("GET", "/v1/posted_files/other", None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn what_the_path_names_belongs_together() {
    let stage = Stage::new().await;
    let other = stage.server.start(stage.id("professions"), "Other").await;
    let ids = |name: &str| stage.ids[name].clone();
    for (method, rest, body) in [
        (
            "POST",
            format!("cards/{}/click", ids("{card_id}")),
            Some(json!({"version": 1, "data": {}})),
        ),
        (
            "POST",
            format!("calls/{}/decision", ids("{call_id}")),
            Some(json!({"allowed": true})),
        ),
        ("DELETE", format!("loops/{}", ids("{loop_id}")), None),
        ("GET", format!("files/{}", ids("{file_id}")), None),
    ] {
        let path = format!("/v1/agents/{other}/{rest}");
        let (status, answer) = stage.server.call(method, &path, body).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {answer}");
    }
}

#[tokio::test]
async fn some_changes_stay_with_admins() {
    let mut stage = Stage::new().await;
    let space = stage.space.clone();
    stage.give_ada(&space, CONFIGURE).await;

    // an open network
    let open = json!({"space_id": space, "name": "open", "networking": {"type": "unrestricted"}});
    let refused = stage
        .refused("POST", "/v1/environments", Some(open.clone()))
        .await;
    assert!(refused.contains("Only administrators"), "{refused}");
    let environment = format!("/v1/environments/{}", stage.id("environments"));
    let mut opened = open.clone();
    opened["expected_updated_at"] = stage.spare_environment["updated_at"].clone();
    stage.refused("PUT", &environment, Some(opened)).await;

    // credentials that lend Switchboard's own standing
    let credentials = format!("{environment}/credentials");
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
    let mut change = token_credential("OWN");
    change["based_on"] = json!(1);
    let credential = format!("/v1/credentials/{}", id_of(&credential));
    stage.be(ADA);
    // not even to turn it into something else
    stage.refused("PUT", &credential, Some(change)).await;
    stage.refused("DELETE", &credential, None).await;
    // nor by deleting its environment, which deletes the credentials
    let refused = stage.refused("DELETE", &environment, None).await;
    assert!(refused.contains("Only administrators"), "{refused}");
    let own = format!("/v1/credentials/{}", stage.id("credentials"));
    let turned = json!({"based_on": 1, "display_name": "TOKEN", "auth": identity});
    stage.refused("PUT", &own, Some(turned)).await;

    // the MCP servers a workspace's environments may name
    let server = "https://mcp.example.com/mcp";
    let connected = json!({
        "space_id": space, "name": "connected", "networking": {"type": "limited"},
        "mcp_servers": [{"name": "data", "url": server}],
    });
    let sign_in =
        json!({"display_name": "Data", "auth": {"type": "mcp_oauth", "mcp_server_url": server}});
    for (path, body) in [
        ("/v1/environments", &connected),
        (credentials.as_str(), &sign_in),
    ] {
        let (status, answer) = stage.server.call("POST", path, Some(body.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        let message = answer["error"]["message"].as_str().expect("a message");
        assert!(
            message.contains("does not allow the MCP server"),
            "{message}"
        );
    }
    stage.be("root");
    let allowed = json!({"based_on": 1, "name": "Default", "mcp_servers": [format!("{server}/")]});
    let path = format!("/v1/spaces/{space}");
    let allowed = stage.server.ok("PUT", &path, Some(allowed)).await;
    // the slash at the end makes no other server of it
    assert_eq!(allowed["mcp_servers"], json!([format!("{server}/")]));
    stage.be(ADA);
    stage
        .server
        .ok("POST", "/v1/environments", Some(connected))
        .await;
    stage.server.ok("POST", &credentials, Some(sign_in)).await;
}

#[tokio::test]
async fn things_of_one_workspace_are_not_used_in_another() {
    let mut stage = Stage::new().await;
    let (space, other) = (stage.space.clone(), stage.empty_space.clone());
    stage.give_ada(&space, CONFIGURE).await;
    stage.give_ada(&other, CONFIGURE).await;
    // the same name, once per workspace
    let profession = stage.server.profession_in(&other, "ops", json!({})).await;
    let path = format!("/v1/professions/{profession}");
    let spec = stage.server.ok("GET", &path, None).await;
    let (status, _) = stage
        .server
        .call("POST", "/v1/professions", Some(spec.clone()))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    for space in [&space, &other] {
        let within = format!("/v1/professions?space_id={space}");
        let listed = stage.server.ok("GET", &within, None).await;
        assert_eq!(data_of(&listed).len(), 1);
        assert_eq!(listed["data"][0]["space_id"], json!(space));
    }

    let foreign = [
        ("environment_id", stage.profession["environment_id"].clone()),
        (
            "memory",
            json!([{"memory_store_id": stage.id("memory-stores")}]),
        ),
        ("skill_ids", json!([stage.id("skills")])),
        ("profession_ids", json!([stage.id("professions")])),
    ];
    for (field, value) in foreign {
        let mut mixed = spec.clone();
        mixed["name"] = json!("mixed");
        mixed[field] = value.clone();
        let (status, answer) = stage
            .server
            .call("POST", "/v1/professions", Some(mixed))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{field}: {answer}");
        // nor by way of an agent's deviations
        let mut start = start_of(&other, &profession, "Go");
        start["deviations"][field] = match field {
            "environment_id" => value,
            _ => json!({"type": "extend", "items": value}),
        };
        let (status, answer) = stage.server.call("POST", "/v1/crews", Some(start)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{field}: {answer}");
    }
    let start = start_of(&other, stage.id("professions"), "Go");
    let (status, answer) = stage.server.call("POST", "/v1/crews", Some(start)).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");

    // a workspace stays while it holds something
    stage.be("root");
    let space = format!("/v1/spaces/{other}");
    let (status, answer) = stage.server.call("DELETE", &space, None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    // a change of a workspace says all of it: a list that is left out would take every server away
    let only_name = Some(json!({"based_on": 1, "name": "Other"}));
    let (status, answer) = stage.server.call("PUT", &space, only_name).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    stage.server.ok("DELETE", &path, None).await;
    let environment = spec["environment_id"].as_str().expect("an ID");
    let environment = format!("/v1/environments/{environment}");
    stage.server.ok("DELETE", &environment, None).await;
    stage.server.ok("DELETE", &space, None).await;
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

    let allowed =
        json!({"based_on": 1, "name": "Default", "mcp_servers": ["https://mcp.example.com/mcp"]});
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
    let agent = format!("/v1/agents/{}", stage.id("agents"));
    stage.server.ok("GET", &agent, None).await;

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
    let (status, _) = stage.server.call("GET", &agent, None).await;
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
