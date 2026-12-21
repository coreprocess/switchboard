//! Workspaces against a real PostgreSQL: what belongs to one, who is a member, and what a member sees.

use std::collections::BTreeMap;

use serde_json::json;
use switchboard_core::{
    Error,
    agent::AgentSpec,
    content::ContentBlock,
    deployment::DeploymentSpec,
    environment::{EnvironmentConfig, EnvironmentSpec, Networking, Packages},
    event::IncomingEvent,
    service::EventQuery,
    session::{CREATED_BY_ID, Resource, SessionAgent},
    space::{Person, Rights, SpaceSpec},
    vault::CredentialAuth,
};
use switchboard_db::{
    Db,
    sessions::{SessionFilter, SessionRecord, Visible},
    testing::TestDb,
};

const SERVER: &str = "https://mcp.example.com/mcp";

fn space(name: &str, servers: &[&str]) -> SpaceSpec {
    SpaceSpec {
        name: name.to_owned(),
        mcp_servers: servers.iter().map(|&server| server.to_owned()).collect(),
    }
}

fn agent(name: &str, servers: &[&str]) -> AgentSpec {
    let servers: Vec<_> = servers
        .iter()
        .map(|url| json!({"name": "demo", "url": url}))
        .collect();
    serde_json::from_value(json!({"name": name, "model": {"id": "m"}, "mcp_servers": servers}))
        .expect("an agent")
}

fn environment(name: &str) -> EnvironmentSpec {
    serde_json::from_value(
        json!({"name": name, "config": {"networking": {"type": "unrestricted"}}}),
    )
    .expect("an environment")
}

fn person(id: &str) -> Person {
    Person {
        id: id.to_owned(),
        name: id.to_uppercase(),
    }
}

const RUN: Rights = Rights {
    run: true,
    read_all: false,
    continue_all: false,
    configure: false,
};

async fn session(
    db: &Db,
    space_id: &str,
    started_by: Option<&Person>,
    resources: Vec<Resource>,
) -> String {
    let agent: SessionAgent =
        serde_json::from_value(json!({"name": "ops", "model": {"id": "m"}})).expect("an agent");
    let metadata: BTreeMap<String, String> = started_by
        .map(|person| (CREATED_BY_ID.to_owned(), person.id.clone()))
        .into_iter()
        .collect();
    let record = SessionRecord {
        id: None,
        space_id: space_id.to_owned(),
        title: None,
        agent,
        deployment_id: None,
        environment_id: "env_1".into(),
        environment: EnvironmentConfig {
            packages: Packages::default(),
            networking: Networking::Unrestricted,
        },
        vault_ids: Vec::new(),
        resources,
        budget: None,
        metadata,
        first_message: vec![ContentBlock::text("Go")],
        uploads: Vec::new(),
        sender: started_by.cloned(),
    };
    db.create_session(&record).await.expect("a session").id
}

#[tokio::test]
async fn names_are_taken_per_workspace_and_references_stay_inside() {
    let test = TestDb::new().await;
    let db = &test.db;
    let first = test.space().await;
    let second = db
        .create_space(&space("Second", &[]))
        .await
        .expect("a workspace")
        .id;
    assert!(matches!(
        db.create_space(&space("second", &[])).await,
        Err(Error::Conflict(_))
    ));

    let ops = db
        .create_agent(&first, &agent("ops", &[]))
        .await
        .expect("an agent");
    let twin = db.create_agent(&second, &agent("ops", &[])).await;
    assert_eq!(
        twin.expect("the name is free in another workspace")
            .space_id,
        second
    );
    assert!(matches!(
        db.create_agent("space_unknown1", &agent("ops", &[])).await,
        Err(Error::Invalid(_))
    ));

    let here = db
        .create_environment(&first, &environment("env"))
        .await
        .expect("stored");
    let there = db
        .create_environment(&second, &environment("env"))
        .await
        .expect("stored");
    let store = db
        .create_memory_store(&second, "notes", None)
        .await
        .expect("a store");
    let vault = db
        .create_vault(&second, "main", &BTreeMap::new())
        .await
        .expect("a vault");
    let deployment = |environment: &str, extra: serde_json::Value| -> DeploymentSpec {
        let mut spec =
            json!({"name": "ops", "agent": {"id": ops.id}, "environment_id": environment});
        for (name, value) in extra.as_object().expect("an object") {
            spec[name] = value.clone();
        }
        serde_json::from_value(spec).expect("a deployment")
    };
    let foreign = [
        deployment(&there.id, json!({})),
        deployment(&here.id, json!({"vault_ids": [vault.id]})),
        deployment(
            &here.id,
            json!({"resources": [{"type": "memory_store", "memory_store_id": store.id}]}),
        ),
    ];
    for spec in &foreign {
        let refused = db.create_deployment(&first, spec).await;
        assert!(matches!(refused, Err(Error::Invalid(_))), "{spec:?}");
    }
    let own = deployment(&here.id, json!({}));
    // the agent is the first workspace's
    assert!(matches!(
        db.create_deployment(&second, &own).await,
        Err(Error::Invalid(_))
    ));
    let saved = db.create_deployment(&first, &own).await.expect("stored");
    assert_eq!(saved.space_id, first);
    let moved = db.update_deployment(&saved.id, None, &foreign[0]).await;
    assert!(matches!(moved, Err(Error::Invalid(_))));

    assert!(matches!(
        db.delete_space(&second).await,
        Err(Error::Conflict(_))
    ));
    let empty = db
        .create_space(&space("Empty", &[]))
        .await
        .expect("a workspace");
    db.delete_space(&empty.id).await.expect("deleted");
    assert!(matches!(
        db.delete_space(&empty.id).await,
        Err(Error::NotFound(_))
    ));
}

#[tokio::test]
async fn a_workspace_allows_its_mcp_servers() {
    let test = TestDb::new().await;
    let db = &test.db;
    let open = db
        .create_space(&space("Open", &[SERVER]))
        .await
        .expect("a workspace");
    let closed = test.space().await;
    let named = agent("ops", &["https://mcp.example.com/mcp/"]);

    assert!(matches!(
        db.create_agent(&closed, &named).await,
        Err(Error::Invalid(_))
    ));
    let saved = db.create_agent(&open.id, &named).await.expect("stored");
    let plain = db
        .create_agent(&closed, &agent("ops", &[]))
        .await
        .expect("stored");
    assert!(matches!(
        db.update_agent(&plain.id, 1, &named).await,
        Err(Error::Invalid(_))
    ));

    let auth = CredentialAuth::StaticBearer {
        mcp_server_url: SERVER.into(),
    };
    let variable = CredentialAuth::EnvironmentVariable {
        secret_name: "TOKEN".into(),
        allowed_hosts: vec!["api.example.com".into()],
    };
    let vault = db
        .create_vault(&closed, "main", &BTreeMap::new())
        .await
        .expect("a vault");
    assert!(matches!(
        db.create_credential(&vault.id, "Demo", &auth, None).await,
        Err(Error::Invalid(_))
    ));
    db.create_credential(&vault.id, "Token", &variable, None)
        .await
        .expect("a variable names no server");
    let vault = db
        .create_vault(&open.id, "main", &BTreeMap::new())
        .await
        .expect("a vault");
    db.create_credential(&vault.id, "Demo", &auth, None)
        .await
        .expect("stored");

    // what was saved stays; the engine refuses it when a session starts
    db.update_space(&open.id, &space("Open", &[]))
        .await
        .expect("changed");
    assert!(matches!(
        db.update_agent(&saved.id, 1, &agent("renamed", &[SERVER]))
            .await,
        Err(Error::Invalid(_))
    ));
}

#[tokio::test]
async fn members_have_rights_per_workspace() {
    let test = TestDb::new().await;
    let db = &test.db;
    let first = test.space().await;
    let second = db
        .create_space(&space("Second", &[]))
        .await
        .expect("a workspace")
        .id;
    let (ada, bob) = (person("ada"), person("bob"));

    let unknown = db.set_member(&first, &ada.id, RUN, "admin").await;
    assert!(
        matches!(unknown, Err(Error::NotFound(_))),
        "nobody signed in yet"
    );
    db.see_person(&ada).await.expect("seen");
    db.see_person(&bob).await.expect("seen");
    db.see_person(&Person {
        name: "Ada L.".into(),
        ..ada.clone()
    })
    .await
    .expect("seen again");
    let people = db.people().await.expect("people");
    assert_eq!(
        people
            .iter()
            .map(|person| person.name.as_str())
            .collect::<Vec<_>>(),
        ["Ada L.", "BOB"]
    );

    db.set_member(&first, &ada.id, RUN, "admin")
        .await
        .expect("a member");
    let all = Rights::ALL;
    db.set_member(&first, &ada.id, all, "admin")
        .await
        .expect("changed");
    db.set_member(&second, &ada.id, RUN, "admin")
        .await
        .expect("a member");
    let writes_blind = Rights {
        continue_all: true,
        ..RUN
    };
    for refused in [Rights::default(), writes_blind] {
        let result = db.set_member(&second, &bob.id, refused, "admin").await;
        assert!(matches!(result, Err(Error::Invalid(_))), "{refused:?}");
    }
    assert!(matches!(
        db.set_member("space_unknown1", &bob.id, RUN, "admin").await,
        Err(Error::NotFound(_))
    ));

    let rights = db.rights_of(&ada.id).await.expect("rights");
    assert_eq!((rights[&first], rights[&second]), (all, RUN));
    assert!(db.rights_of(&bob.id).await.expect("rights").is_empty());
    let members = db.members(&first).await.expect("members");
    assert_eq!(members.len(), 1);
    assert_eq!(
        (members[0].person.name.as_str(), members[0].rights),
        ("Ada L.", all)
    );

    db.remove_member(&first, &ada.id).await.expect("removed");
    db.remove_member(&first, &ada.id)
        .await
        .expect("gone already");
    let rights = db.rights_of(&ada.id).await.expect("rights");
    assert_eq!(rights.keys().collect::<Vec<_>>(), [&second]);
}

#[tokio::test]
async fn a_list_shows_the_sessions_a_person_may_read() {
    let test = TestDb::new().await;
    let db = &test.db;
    let first = test.space().await;
    let second = db
        .create_space(&space("Second", &[]))
        .await
        .expect("a workspace")
        .id;
    let (ada, bob) = (person("ada"), person("bob"));
    let own = session(db, &first, Some(&ada), Vec::new()).await;
    let foreign = session(db, &first, Some(&bob), Vec::new()).await;
    let of_teams = session(db, &first, None, Vec::new()).await;
    let elsewhere = session(db, &second, Some(&ada), Vec::new()).await;

    let listed = |visible: Option<Visible>, space_id: Option<&str>| {
        let filter = SessionFilter {
            visible,
            space_id: space_id.map(str::to_owned),
            limit: 50,
            ..SessionFilter::default()
        };
        async move {
            let mut ids: Vec<String> = db
                .sessions(&filter)
                .await
                .expect("listed")
                .into_iter()
                .map(|s| s.id)
                .collect();
            ids.sort();
            ids
        }
    };
    let sorted = |ids: &[&String]| {
        let mut ids: Vec<String> = ids.iter().map(|&id| id.clone()).collect();
        ids.sort();
        ids
    };
    let sees = |read_all: &[&String], run: &[&String]| Visible {
        person_id: ada.id.clone(),
        read_all: read_all.iter().map(|&id| id.clone()).collect(),
        run: run.iter().map(|&id| id.clone()).collect(),
    };

    assert_eq!(listed(None, None).await.len(), 4);
    assert_eq!(listed(None, Some(&second)).await, sorted(&[&elsewhere]));
    assert_eq!(
        listed(Some(sees(&[], &[&first])), None).await,
        sorted(&[&own])
    );
    assert_eq!(
        listed(Some(sees(&[], &[&first, &second])), None).await,
        sorted(&[&own, &elsewhere])
    );
    assert_eq!(
        listed(Some(sees(&[&first], &[])), None).await,
        sorted(&[&own, &foreign, &of_teams])
    );
    assert!(listed(Some(sees(&[], &[])), None).await.is_empty());
    assert!(
        listed(Some(sees(&[&first], &[])), Some(&second))
            .await
            .is_empty()
    );

    // who sent what
    let message = IncomingEvent::Message {
        content: vec![ContentBlock::text("And this")],
    };
    db.send_from(&foreign, Some(&ada), vec![message], &[])
        .await
        .expect("sent");
    let events = db
        .events(&foreign, &EventQuery::default())
        .await
        .expect("events");
    let senders: Vec<_> = events
        .iter()
        .filter(|event| event.body.type_name() == "user.message")
        .map(|event| event.sent_by.as_ref().map(|person| person.id.as_str()))
        .collect();
    assert_eq!(senders, [Some("bob"), Some("ada")]);
    let by_switchboard = events
        .iter()
        .find(|event| event.body.type_name() != "user.message");
    assert_eq!(by_switchboard.expect("a status").sent_by, None);
}

#[tokio::test]
async fn a_session_knows_its_files() {
    let test = TestDb::new().await;
    let db = &test.db;
    let space = test.space().await;
    let put = |name: &'static str| async move {
        db.put_file(name, "text/plain", b"x", None)
            .await
            .expect("stored")
    };
    let (resource, attached, stray) = (put("a").await, put("b").await, put("c").await);
    let upload = db.put_upload("d.csv", b"1").await.expect("stored");
    let resources = vec![Resource::File {
        file_id: resource.clone(),
        mount_path: None,
    }];
    let one = session(db, &space, None, resources).await;
    let other = session(db, &space, None, Vec::new()).await;
    let message: IncomingEvent = serde_json::from_value(json!({
        "type": "user.message",
        "content": [{"type": "text", "text": stray},
                    {"type": "image", "source": {"type": "file", "file_id": attached}}],
    }))
    .expect("a message");
    db.send_from(&one, None, vec![message], std::slice::from_ref(&upload))
        .await
        .expect("sent");

    for known in [&resource, &attached, &upload] {
        assert!(
            db.session_has_file(&one, known).await.expect("checked"),
            "{known}"
        );
        assert!(
            !db.session_has_file(&other, known).await.expect("checked"),
            "{known}"
        );
    }
    // a file's ID in a text names no file
    assert!(!db.session_has_file(&one, &stray).await.expect("checked"));

    // and neither does one the model writes, for instance into a tool's input
    let pool = sqlx::PgPool::connect(&test.url).await.expect("connected");
    sqlx::query(
        "insert into events (session_id, seq, id, type, body)
         values ($1, 1000, 'sevt_written', 'agent.tool_use', jsonb_build_object('input', jsonb_build_object('file_id', $2::text)))",
    )
    .bind(&one)
    .bind(&stray)
    .execute(&pool)
    .await
    .expect("recorded");
    assert!(!db.session_has_file(&one, &stray).await.expect("checked"));

    let own = db.put_file("e", "text/plain", b"x", Some("ada"));
    let own = own.await.expect("stored");
    assert!(db.is_upload_of("ada", &own).await.expect("checked"));
    assert!(!db.is_upload_of("bob", &own).await.expect("checked"));
    assert!(!db.is_upload_of("ada", &stray).await.expect("checked"));
}
