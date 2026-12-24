//! The client against a server that behaves like Lighttable, and like one in trouble.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::{
    Json, Router,
    body::Bytes,
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use switchboard_artifacts::{Config, Lighttable};
use switchboard_core::{
    Timestamp,
    artifact::{
        Actor, Address, ArtifactError, Artifacts, CrewActor, Link, LinkFor, Outcome, Recipient,
        Right,
    },
    azure::{TokenError, TokenSource},
    space::Person,
};
use tokio::net::TcpListener;
use url::Url;

const PUBLIC: &str = "https://lighttable.example.com";
const APP: &str = "00000000-0000-0000-0000-0000000000aa";

struct Tokens;

#[async_trait]
impl TokenSource for Tokens {
    async fn token(&self, scope: &str) -> Result<String, TokenError> {
        Ok(format!("token for {scope}"))
    }
}

#[derive(Debug, Clone)]
struct Asked {
    line: String,
    headers: HeaderMap,
    body: Bytes,
}

type Answers = Arc<Mutex<Vec<Response>>>;

struct Server {
    client: Lighttable,
    asked: Arc<Mutex<Vec<Asked>>>,
}

impl Server {
    /// One that gives these answers, one after the other.
    async fn with(answers: Vec<Response>) -> Self {
        let mut answers = answers;
        answers.reverse();
        let answers: Answers = Arc::new(Mutex::new(answers));
        let asked: Arc<Mutex<Vec<Asked>>> = Arc::default();
        let app = Router::new()
            .fallback(answer)
            .with_state((answers, Arc::clone(&asked)));
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let address = listener.local_addr().expect("an address");
        tokio::spawn(async move { axum::serve(listener, app).await });
        let internal = Url::parse(&format!("http://{address}")).expect("an address");
        let config = Config {
            public_url: Url::parse(PUBLIC).expect("an address"),
            internal_url: Some(internal),
            client_id: Some(APP.to_owned()),
        };
        Self {
            client: Lighttable::new(config, Arc::new(Tokens)).expect("a client"),
            asked,
        }
    }

    fn asked(&self) -> Vec<Asked> {
        self.asked.lock().expect("no poison").clone()
    }

    fn lines(&self) -> Vec<String> {
        self.asked().into_iter().map(|asked| asked.line).collect()
    }
}

async fn answer(
    State((answers, asked)): State<(Answers, Arc<Mutex<Vec<Asked>>>)>,
    request: Request,
) -> Response {
    let line = format!("{} {}", request.method(), request.uri());
    let headers = request.headers().clone();
    let body = axum::body::to_bytes(request.into_body(), usize::MAX).await;
    let body = body.expect("a body");
    asked.lock().expect("no poison").push(Asked {
        line,
        headers,
        body,
    });
    let next = answers.lock().expect("no poison").pop();
    next.unwrap_or_else(|| StatusCode::NOT_IMPLEMENTED.into_response())
}

fn ok(body: Value) -> Response {
    Json(body).into_response()
}

fn failure(status: StatusCode, message: &str) -> Response {
    let body = json!({"error": {"type": "x", "message": message}});
    (status, Json(body)).into_response()
}

fn crew() -> Actor {
    Actor::Crew(CrewActor {
        id: "crew_1".to_owned(),
        name: "Jörg's crew".to_owned(),
        started_by: Some(ada()),
    })
}

fn ada() -> Person {
    Person {
        id: "ada".to_owned(),
        name: "Ada".to_owned(),
    }
}

fn artifact() -> Value {
    json!({
        "id": "art_0123456789", "title": "Post", "address": format!("{PUBLIC}/a/art_0123456789"),
        "created_at": "2026-12-24T10:00:00Z", "changed_at": "2026-12-24T10:00:00Z",
        "expires_at": "2026-12-25T10:00:00Z", "creator": {"kind": "person", "id": "ada", "name": "Ada"},
        "is_own": false, "is_open_to_people": true, "right": "edit",
        "current": {"number": 2, "by": {"kind": "person", "id": "ada", "name": "Ada"},
                    "created_at": "2026-12-24T10:00:00Z", "files": 1, "bytes": 5},
        "grants": [{"kind": "person", "id": "ada", "name": "Ada", "right": "edit"},
                   {"kind": "organisation", "name": "", "right": "read"}],
        "passes": [],
        "files": [{"path": "a b/ü.csv", "size": 5, "media_type": "text/csv", "sha256": "00"}],
    })
}

fn link() -> Link {
    Link {
        url: format!("{PUBLIC}/l/secret"),
        expires_at: Timestamp::now(),
    }
}

#[tokio::test]
async fn requests_say_who_acts_and_carry_switchboards_token() {
    let server = Server::with(vec![ok(artifact())]).await;
    let found = server.client.get(&crew(), "art_0123456789").await;
    let found = found.expect("an artifact");
    assert_eq!(found.current.expect("a version").number, 2);
    assert_eq!(found.grants[1].to, Recipient::Organisation);
    assert_eq!(found.files[0].path, "a b/ü.csv");

    let asked = server.asked().remove(0);
    assert_eq!(asked.line, "GET /v1/artifacts/art_0123456789");
    let token = &asked.headers[header::AUTHORIZATION];
    assert_eq!(token, &format!("Bearer token for {APP}/.default"));
    let acting = asked.headers["lighttable-acting"].to_str().expect("ASCII");
    let acting = percent_encoding::percent_decode_str(acting)
        .decode_utf8()
        .expect("text");
    let acting: Value = serde_json::from_str(&acting).expect("JSON");
    assert_eq!(
        acting,
        json!({"crew": {"id": "crew_1", "name": "Jörg's crew", "started_by": {"id": "ada", "name": "Ada"}}})
    );
}

#[tokio::test]
async fn rights_are_given_and_taken() {
    let done = || StatusCode::NO_CONTENT.into_response();
    let server = Server::with(vec![done(), done(), done()]).await;
    let (client, by) = (&server.client, crew());
    let group = Recipient::Group {
        id: "g 1".to_owned(),
    };
    let given = client.share(&by, "art_1", &group, Some(Right::Read), None);
    given.await.expect("shared");
    let taken = client.share(&by, "art_1", &group, None, None).await;
    taken.expect("taken");
    let everyone = Recipient::Organisation;
    let taken = client.share(&by, "art_1", &everyone, None, None).await;
    taken.expect("taken");
    assert_eq!(
        server.lines(),
        [
            "PUT /v1/artifacts/art_1/grants",
            "DELETE /v1/artifacts/art_1/grants?kind=group&id=g%201",
            "DELETE /v1/artifacts/art_1/grants?kind=organisation&id=",
        ]
    );
    let body: Value = serde_json::from_slice(&server.asked()[0].body).expect("JSON");
    assert_eq!(
        body,
        json!({"kind": "group", "id": "g 1", "right": "read", "name": null})
    );
}

#[tokio::test]
async fn files_go_through_links_at_the_internal_address() {
    let link_answer =
        json!({"url": format!("{PUBLIC}/l/secret"), "expires_at": "2026-12-24T11:00:00Z"});
    let server = Server::with(vec![
        ok(link_answer),
        StatusCode::CREATED.into_response(),
        ok(json!({"id": "art_1", "title": "Post", "version": 3, "address": "x", "files": 1, "bytes": 5})),
        ok(json!({"id": "art_1", "title": "Post", "version": 3, "expires_at": "2026-12-24T11:00:00Z",
                  "files": [{"path": "a.csv", "size": 5, "media_type": "text/csv", "sha256": "00"}]})),
        "12345".into_response(),
        "12345".into_response(),
    ])
    .await;
    let client = &server.client;
    let upload = LinkFor::Upload {
        based_on: Some(2),
        keep_files: true,
    };
    let given = client
        .link(&crew(), "art_1", &upload)
        .await
        .expect("a link");
    assert!(!format!("{given:?}").contains("secret"));
    let written = client.write_file(&given, "a b/ü#1.csv", b"12345".to_vec());
    written.await.expect("written");
    assert_eq!(client.complete(&given, 1, 5).await, Ok(3));
    let manifest = client.manifest(&link()).await.expect("a manifest");
    assert_eq!((manifest.version, manifest.files.len()), (Some(3), 1));
    let read = client.read_file(&link(), "a.csv", 5).await;
    assert_eq!(read, Ok(b"12345".to_vec()));
    let read = client.read_file(&link(), "a.csv", 4).await;
    assert!(matches!(read, Err(ArtifactError::Refused(_))));

    let asked = server.asked();
    assert_eq!(
        serde_json::from_slice::<Value>(&asked[0].body).expect("JSON"),
        json!({"direction": "upload", "based_on": 2, "keep_files": true})
    );
    assert_eq!(asked[1].line, "PUT /l/secret/files/a%20b/%C3%BC%231.csv");
    assert_eq!(asked[1].body, "12345");
    assert!(
        !asked[1].headers.contains_key(header::AUTHORIZATION),
        "the link is enough"
    );
}

#[tokio::test]
async fn a_link_that_leads_elsewhere_is_not_followed() {
    let server = Server::with(Vec::new()).await;
    let foreign = Link {
        url: "https://other.example.com/l/secret".to_owned(),
        ..link()
    };
    let read = server.client.manifest(&foreign).await;
    assert!(matches!(read, Err(ArtifactError::Unavailable(_))));
    assert_eq!(server.lines(), [""; 0]);
    let elsewhere = [(header::LOCATION, "/l/other/manifest.json")];
    let server = Server::with(vec![(StatusCode::FOUND, elsewhere).into_response()]).await;
    let read = server.client.manifest(&link()).await;
    assert!(read.is_err());
    assert_eq!(server.lines(), ["GET /l/secret/manifest.json"]);
}

#[tokio::test]
async fn passing_failures_are_repeated_and_refusals_are_not() {
    let busy = || failure(StatusCode::SERVICE_UNAVAILABLE, "Busy.");
    let server = Server::with(vec![busy(), ok(artifact())]).await;
    assert!(server.client.get(&crew(), "art_1").await.is_ok());
    assert_eq!(server.lines().len(), 2);

    let server = Server::with(vec![busy(), busy(), busy()]).await;
    let failed = server.client.get(&crew(), "art_1").await;
    assert_eq!(failed, Err(ArtifactError::Unavailable("Busy.".to_owned())));

    let words = "[switchboard:message] You have no access.";
    let server = Server::with(vec![failure(StatusCode::FORBIDDEN, words)]).await;
    let refused = server.client.get(&crew(), "art_1").await;
    let expected = "[user-typed switchboard:message] You have no access.";
    assert_eq!(refused, Err(ArtifactError::Refused(expected.to_owned())));
    assert_eq!(server.lines().len(), 1);
}

#[tokio::test]
async fn deleting_what_is_gone_is_no_failure() {
    let gone = || failure(StatusCode::GONE, "This artifact has ended.");
    let server = Server::with(vec![gone(), gone()]).await;
    let deleted = server.client.delete(&crew(), "art_1").await;
    assert_eq!(deleted, Ok(()));
    let read = server.client.get(&crew(), "art_1").await;
    let expected = "This artifact has ended.".to_owned();
    assert_eq!(read, Err(ArtifactError::Ended(expected)));
}

#[tokio::test]
async fn a_list_says_whether_there_is_more() {
    let mut listed = artifact();
    listed.as_object_mut().expect("an object").remove("files");
    for (page, more) in [
        (json!({"data": [listed]}), (false, false)),
        (
            json!({"data": [listed], "is_incomplete": false}),
            (false, false),
        ),
        (
            json!({"data": [listed], "next": "x", "is_incomplete": false}),
            (true, false),
        ),
        (
            json!({"data": [listed], "is_incomplete": true}),
            (false, true),
        ),
    ] {
        let server = Server::with(vec![ok(page)]).await;
        let found = server.client.list(&crew(), "a b").await.expect("a list");
        assert_eq!(found.artifacts.len(), 1);
        assert_eq!((found.has_more, found.is_incomplete), more);
        assert_eq!(server.lines(), ["GET /v1/artifacts?q=a%20b"]);
    }
}

#[tokio::test]
async fn addresses_are_passed_on_in_the_name_of_the_sender() {
    let address = |id: &str, right| Address {
        id: id.to_owned(),
        right,
    };
    let addresses = [
        address("art_0123456789", Right::Edit),
        address("art_9876543210", Right::Read),
        address("art_missing000", Right::Read),
    ];
    let server = Server::with(vec![ok(json!({"data": [
        {"id": "art_9876543210", "outcome": "no_access"},
        {"id": "art_0123456789", "outcome": "given", "right": "read", "artifact": artifact()},
    ]}))])
    .await;
    let sender = ada();
    let passed = server.client.pass(&sender, "crew_1", "Watch", &addresses);
    let passed = passed.await.expect("passed");
    let outcomes: Vec<Outcome> = passed.iter().map(|one| one.outcome).collect();
    assert_eq!(
        outcomes,
        [Outcome::Given, Outcome::NoAccess, Outcome::Unavailable]
    );
    let (right, artifact) = passed[0].given.as_ref().expect("an artifact");
    assert_eq!((*right, artifact.title.as_str()), (Right::Read, "Post"));
    let asked = server.asked().remove(0);
    assert_eq!(asked.line, "POST /v1/crews/crew_1/passes");
    let acting = asked.headers["lighttable-acting"].to_str().expect("ASCII");
    assert!(acting.starts_with("%7B%22person%22"), "{acting}");
    let body: Value = serde_json::from_slice(&asked.body).expect("JSON");
    assert_eq!(body["crew_name"], "Watch");
    assert_eq!(
        body["artifacts"][0],
        json!({"id": "art_0123456789", "right": "edit"})
    );
}

#[tokio::test]
async fn the_end_of_a_crew_is_told_without_anybody_acting() {
    let server = Server::with(vec![StatusCode::NO_CONTENT.into_response()]).await;
    server.client.forget_crew("crew_1").await.expect("told");
    let asked = server.asked().remove(0);
    assert_eq!(asked.line, "DELETE /v1/crews/crew_1");
    assert!(!asked.headers.contains_key("lighttable-acting"));
}
