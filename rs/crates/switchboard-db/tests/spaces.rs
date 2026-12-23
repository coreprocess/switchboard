//! Workspaces against a real PostgreSQL: what belongs to one, who is a member, and what it allows.

mod common;

use common::{environment, person};
use serde_json::json;
use switchboard_core::{
    Error,
    credential::CredentialAuth,
    environment::EnvironmentSpec,
    profession::ProfessionSpec,
    space::{Person, Rights, SpaceSpec},
};
use switchboard_db::{Db, testing::TestDb};

const SERVER: &str = "https://mcp.example.com/mcp";

fn space(name: &str, servers: &[&str]) -> SpaceSpec {
    serde_json::from_value(json!({"name": name, "mcp_servers": servers})).expect("a workspace")
}

fn with_server(name: &str, url: &str) -> EnvironmentSpec {
    serde_json::from_value(json!({
        "name": name, "networking": {"type": "limited"}, "mcp_servers": [{"name": "demo", "url": url}],
    }))
    .expect("an environment")
}

const RUN: Rights = Rights {
    run: true,
    read_all: false,
    continue_all: false,
    configure: false,
};

#[tokio::test]
async fn names_are_taken_per_workspace_and_references_stay_inside() {
    let test = TestDb::new().await;
    let db = &test.db;
    let ada = person("ada");
    let first = test.space().await;
    let second = db.create_space(&space("Second", &[])).await;
    let second = second.expect("a workspace").id;
    assert!(matches!(
        db.create_space(&space("second", &[])).await,
        Err(Error::Conflict(_))
    ));
    let here = db.create_environment(&first, &environment("env")).await;
    let there = db.create_environment(&second, &environment("env")).await;
    let (here, there) = (here.expect("stored").id, there.expect("stored").id);
    assert!(matches!(
        db.create_environment("space_unknown1", &environment("env"))
            .await,
        Err(Error::Invalid(_))
    ));
    let store = db.create_memory_store(&second, "notes", None).await;
    let store = store.expect("a store").id;
    let profession = |extra: serde_json::Value| -> ProfessionSpec {
        let mut spec = json!({"name": "ops", "environment_id": here, "model": {"id": "m"}});
        for (key, value) in extra.as_object().expect("an object") {
            spec[key] = value.clone();
        }
        serde_json::from_value(spec).expect("a profession")
    };
    let foreign = [
        json!({"environment_id": there}),
        json!({"memory": [{"memory_store_id": store}]}),
        json!({"skill_ids": ["skill_unknown1"]}),
        json!({"profession_ids": ["prof_unknown1"]}),
    ];
    for extra in &foreign {
        let spec = profession(extra.clone());
        let refused = db.create_profession(&first, &spec, &ada).await;
        assert!(matches!(refused, Err(Error::Invalid(_))), "{extra}");
    }
    let own = db
        .create_profession(&first, &profession(json!({})), &ada)
        .await
        .expect("stored");
    let spec = profession(foreign[0].clone());
    let moved = db.update_profession(&own.id, 1, &spec, &ada).await;
    assert!(matches!(moved, Err(Error::Invalid(_))));

    assert!(matches!(
        db.delete_space(&second).await,
        Err(Error::Conflict(_))
    ));
    let empty = db.create_space(&space("Empty", &[])).await;
    let empty = empty.expect("a workspace").id;
    db.delete_space(&empty).await.expect("deleted");
    assert!(matches!(
        db.delete_space(&empty).await,
        Err(Error::NotFound(_))
    ));
}

#[tokio::test]
async fn a_workspace_allows_its_mcp_servers() {
    let test = TestDb::new().await;
    let db = &test.db;
    let open = db.create_space(&space("Open", &[SERVER])).await;
    let open = open.expect("a workspace");
    let closed = test.space().await;
    let named = with_server("env", "https://mcp.example.com/mcp/");
    assert!(matches!(
        db.create_environment(&closed, &named).await,
        Err(Error::Invalid(_))
    ));
    let outside = db.create_environment(&open.id, &named).await;
    let outside = outside.expect("stored");
    let inside = db.create_environment(&closed, &environment("env")).await;
    let inside = inside.expect("stored");
    assert!(matches!(
        db.update_environment(&inside.id, inside.updated_at, &named)
            .await,
        Err(Error::Invalid(_))
    ));

    let auth = CredentialAuth::StaticBearer {
        mcp_server_url: SERVER.into(),
    };
    let variable = CredentialAuth::EnvironmentVariable {
        secret_name: "TOKEN".into(),
        allowed_hosts: vec!["api.example.com".into()],
    };
    assert!(matches!(
        db.create_credential(&inside.id, "Demo", &auth, None).await,
        Err(Error::Invalid(_))
    ));
    db.create_credential(&inside.id, "Token", &variable, None)
        .await
        .expect("a variable names no server");
    db.create_credential(&outside.id, "Demo", &auth, None)
        .await
        .expect("stored");

    // what was saved stays; whoever calls the server asks the workspace again
    db.update_space(&open.id, open.revision, &space("Open", &[]))
        .await
        .expect("changed");
    assert!(matches!(
        db.update_environment(&outside.id, outside.updated_at, &with_server("new", SERVER))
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

    let unknown = db.set_member(&first, &ada.id, None, RUN, "admin").await;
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

    db.set_member(&first, &ada.id, None, RUN, "admin")
        .await
        .expect("a member");
    let all = Rights::ALL;
    db.set_member(&first, &ada.id, Some(RUN), all, "admin")
        .await
        .expect("changed");
    db.set_member(&second, &ada.id, None, RUN, "admin")
        .await
        .expect("a member");
    // who did not see what the member may do now changes nothing
    for before in [None, Some(RUN)] {
        let late = db.set_member(&first, &ada.id, before, RUN, "admin").await;
        assert!(matches!(late, Err(Error::Conflict(_))), "{before:?}");
    }
    let gone = db
        .set_member(&first, &bob.id, Some(RUN), all, "admin")
        .await;
    assert!(
        matches!(gone, Err(Error::Conflict(_))),
        "no member any more"
    );
    let writes_blind = Rights {
        continue_all: true,
        ..RUN
    };
    for refused in [Rights::default(), writes_blind] {
        let result = db
            .set_member(&second, &bob.id, None, refused, "admin")
            .await;
        assert!(matches!(result, Err(Error::Invalid(_))), "{refused:?}");
    }
    assert!(matches!(
        db.set_member("space_unknown1", &bob.id, None, RUN, "admin")
            .await,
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
async fn one_of_two_admins_who_add_the_same_person_learns_of_the_other() {
    let test = TestDb::new().await;
    let other = Db::connect(&test.url, TestDb::cipher())
        .await
        .expect("a second pod");
    let space = test.space().await;
    let ada = person("ada");
    test.db.see_person(&ada).await.expect("seen");
    let (here, there) = tokio::join!(
        test.db.set_member(&space, &ada.id, None, RUN, "one"),
        other.set_member(&space, &ada.id, None, Rights::ALL, "two"),
    );
    assert_ne!(here.is_ok(), there.is_ok(), "{here:?} {there:?}");
    let kept = if here.is_ok() { RUN } else { Rights::ALL };
    let rights = other.rights_of(&ada.id).await.expect("rights");
    assert_eq!(rights[&space], kept);
}
