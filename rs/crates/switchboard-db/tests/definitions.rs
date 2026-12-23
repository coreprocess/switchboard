//! Professions, environments with their credentials, memory and skills against a real PostgreSQL.

mod common;

use common::{World, environment, person};
use serde_json::json;
use switchboard_core::{
    Error, Timestamp,
    credential::{CredentialAuth, CredentialStatus},
    memory::MemoryActor,
    model::ModelNote,
    skill::SkillFile,
};
use switchboard_db::{
    Db,
    credentials::Secret,
    memories::{Expected, Written},
    testing::TestDb,
};

#[tokio::test]
async fn professions_keep_their_versions() {
    let world = World::new().await;
    let db = &world.db;
    let (ada, bob) = (person("ada"), person("bob"));
    let first = world.profession("ops", json!({})).await;
    let twin = world.profession_spec("OPS", json!({}));
    assert!(matches!(
        db.create_profession(&world.space_id, &twin, &ada).await,
        Err(Error::Conflict(_))
    ));

    let spec = world.profession_spec("ops", json!({"system": "Be brief."}));
    let second = db.update_profession(&first.id, 1, &spec, &bob).await;
    let second = second.expect("changed");
    assert_eq!((second.version, second.updated_by), (2, Some(bob.clone())));
    let same = db.update_profession(&first.id, 2, &spec, &ada).await;
    assert_eq!(same.expect("unchanged").version, 2);
    let late = db.update_profession(&first.id, 1, &twin, &ada).await;
    assert!(matches!(late, Err(Error::Conflict(_))));
    let versions = db.profession_versions(&first.id).await.expect("versions");
    let systems: Vec<_> = versions
        .iter()
        .map(|version| version.spec.setup.system.as_deref())
        .collect();
    assert_eq!(systems, [Some("Be brief."), Some("You are the ops.")]);

    db.delete_profession(&first.id).await.expect("deleted");
    assert!(db.professions().await.expect("listed").is_empty());
    world.profession("ops", json!({})).await;
}

#[tokio::test]
async fn admins_describe_the_models() {
    let test = TestDb::new().await;
    let db = &test.db;
    let note = |league, strengths: &str| ModelNote {
        league: Some(league),
        strengths: Some(strengths.to_owned()),
    };
    for text in ["Code", " Long tasks "] {
        db.set_model_note("sol", &note(1, text), &person("ada"))
            .await
            .expect("saved");
    }
    let notes = db.model_notes().await.expect("notes");
    assert_eq!(notes["sol"], note(1, "Long tasks"));
}

#[tokio::test]
async fn of_two_changes_on_the_same_state_one_is_refused() {
    let test = TestDb::new().await;
    let space = test.space().await;
    let other_pod = Db::connect(&test.url, TestDb::cipher())
        .await
        .expect("a second connection");
    let spec = environment;
    let seen = test
        .db
        .create_environment(&space, &spec("env"))
        .await
        .expect("created");
    let (one, two) = (spec("one"), spec("two"));
    let (one, two) = tokio::join!(
        test.db.update_environment(&seen.id, seen.updated_at, &one),
        other_pod.update_environment(&seen.id, seen.updated_at, &two),
    );
    let ((Ok(saved), Err(Error::Conflict(_))) | (Err(Error::Conflict(_)), Ok(saved))) = (one, two)
    else {
        panic!("exactly one of them is saved");
    };
    let saved_at = saved.updated_at;
    let stored = test.db.environment(&seen.id).await.expect("read");
    assert_eq!(stored, Some(saved));
    assert!(matches!(
        test.db
            .update_environment("env_unknown1", saved_at, &spec("x"))
            .await,
        Err(Error::NotFound(_))
    ));
}

#[tokio::test]
async fn secrets_are_encrypted_and_bound_to_their_server() {
    let test = TestDb::new().await;
    let db = &test.db;
    let space = test.space().await;
    test.allow_servers(&["https://mcp.example.com/mcp"]).await;
    let environment = db
        .create_environment(&space, &environment("env"))
        .await
        .expect("environment");
    let auth = CredentialAuth::StaticBearer {
        mcp_server_url: "https://mcp.example.com/mcp".into(),
    };
    let created = db
        .create_credential(&environment.id, "logs", &auth, None)
        .await
        .expect("created");
    assert_eq!(created.status, CredentialStatus::NeedsAttention);

    db.store_secret(
        &created.id,
        &Secret::Token {
            token: "s3cret-value".into(),
        },
    )
    .await
    .expect("stored");
    let found = db
        .credential_for_server(&environment.id, "https://mcp.example.com/mcp/")
        .await
        .expect("read")
        .expect("found");
    assert_eq!(
        (found.id.as_str(), found.status),
        (created.id.as_str(), CredentialStatus::Active)
    );
    let (raw,): (Vec<u8>,) = sqlx::query_as("select secret from credentials")
        .fetch_one(db.pool())
        .await
        .expect("raw");
    assert!(!String::from_utf8_lossy(&raw).contains("s3cret-value"));

    let elsewhere = CredentialAuth::StaticBearer {
        mcp_server_url: "https://evil.example.com/mcp".into(),
    };
    assert!(matches!(
        db.update_credential(&created.id, 1, "logs", &elsewhere)
            .await,
        Err(Error::Invalid(_))
    ));
    // the slash at the end makes no other server of it
    for url in [
        "https://mcp.example.com/mcp",
        "https://mcp.example.com/mcp/",
    ] {
        let auth = CredentialAuth::StaticBearer {
            mcp_server_url: url.into(),
        };
        let second = db
            .create_credential(&environment.id, "again", &auth, None)
            .await;
        assert!(matches!(second, Err(Error::Conflict(_))), "{url}");
    }

    let soon = Timestamp::now() + std::time::Duration::from_secs(60);
    db.start_flow("state", &created.id, "ada", &"verifier", soon)
        .await
        .expect("started");
    let foreign: Option<(String, String)> = db.take_flow("state", "bob").await.expect("read");
    assert_eq!(foreign, None, "it stays for who began it");
    let taken: Option<(String, String)> = db.take_flow("state", "ada").await.expect("taken");
    assert_eq!(taken, Some((created.id, "verifier".into())));
    assert!(
        db.take_flow::<String>("state", "ada")
            .await
            .expect("read")
            .is_none(),
        "a sign-in works once"
    );
}

#[tokio::test]
async fn memory_writes_notice_each_other() {
    let test = TestDb::new().await;
    let db = &test.db;
    let space = test.space().await;
    let store = db
        .create_memory_store(&space, "registry", None)
        .await
        .expect("store")
        .id;
    let actor = MemoryActor::Agent {
        agent_id: "agent_1".into(),
        name: "ops".into(),
    };
    let write = |content: &'static str, expected: Expected<'static>| {
        let (db, store, actor) = (db.clone(), store.clone(), actor.clone());
        async move {
            db.write_memory(&store, "a/state.md", content, expected, &actor)
                .await
                .expect("written")
        }
    };
    // two agents create the same file at once: one is told
    let (left, right) = tokio::join!(
        write("one", Expected::Absent),
        write("two", Expected::Absent)
    );
    assert!((left == Written::Done) != (right == Written::Done));

    let current = db
        .memory(&store, "a/state.md")
        .await
        .expect("read")
        .expect("found");
    let stale = db
        .write_memory(
            &store,
            "a/state.md",
            "three",
            Expected::Hash("stale"),
            &actor,
        )
        .await
        .expect("answered");
    assert_eq!(stale, Written::Changed(Some(current.clone())));
    db.delete_memory(
        &store,
        "a/state.md",
        Expected::Hash(&current.content_sha256),
        &actor,
    )
    .await
    .expect("deleted");
    assert_eq!(
        db.memory_versions(&store, "a/state.md", None, 10)
            .await
            .expect("versions")
            .len(),
        2
    );
    assert!(
        db.write_memory(&store, "../x", "", Expected::Anything, &actor)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_path_is_a_file_or_a_directory() {
    let test = TestDb::new().await;
    let db = &test.db;
    let space = test.space().await;
    let store = db.create_memory_store(&space, "registry", None).await;
    let store = store.expect("a store").id;
    let actor = MemoryActor::Person { name: "Ada".into() };
    let write = async |path: &str| {
        db.write_memory(&store, path, "text", Expected::Absent, &actor)
            .await
    };
    assert_eq!(write("a/b").await.expect("written"), Written::Done);
    for clash in ["a", "a/b/c", "a/b/c/d"] {
        let refused = write(clash).await;
        assert!(matches!(refused, Err(Error::Invalid(_))), "{clash}");
    }
    for fine in ["a/bc", "a/c", "ab", "a_b"] {
        assert_eq!(write(fine).await.expect("written"), Written::Done, "{fine}");
    }
    // two writers at once: one of them is refused
    let (left, right) = tokio::join!(write("x"), write("x/y"));
    assert!(left.is_ok() != right.is_ok());
    db.delete_memory_store(&store).await.expect("deleted");
    assert!(matches!(write("z").await, Err(Error::NotFound(_))));
}

#[tokio::test]
async fn skills_keep_every_version() {
    let test = TestDb::new().await;
    let db = &test.db;
    let space = test.space().await;
    let files = |text: &str| {
        vec![
            SkillFile {
                path: "SKILL.md".into(),
                content: format!("---\nname: ops\ndescription: {text}\n---\n").into(),
            },
            SkillFile {
                path: "references/a.md".into(),
                content: text.into(),
            },
        ]
    };
    let skill = db
        .create_skill(&space, &files("one"))
        .await
        .expect("created");
    let skill = db
        .update_skill(&skill.id, 1, &files("two"))
        .await
        .expect("changed");
    assert_eq!(
        (skill.latest_version, skill.description.as_str()),
        (2, "two")
    );
    assert_eq!(
        db.skill_files(&skill.id, 1).await.expect("files")[1].content,
        b"one"
    );
    let same = db.update_skill(&skill.id, 2, &files("two")).await;
    assert_eq!(same.expect("unchanged").latest_version, 2);
    db.delete_skill(&skill.id).await.expect("deleted");
    let gone = db.delete_skill(&skill.id).await;
    assert!(matches!(gone, Err(Error::NotFound(_))));
}
