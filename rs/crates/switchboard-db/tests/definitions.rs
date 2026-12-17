//! Agents, vaults, memory and the other definitions against a real PostgreSQL.

use std::collections::BTreeMap;

use serde_json::json;
use switchboard_core::{
    Error, Timestamp,
    agent::AgentSpec,
    deployment::DeploymentSpec,
    environment::EnvironmentSpec,
    memory::MemoryActor,
    skill::SkillFile,
    vault::{CredentialAuth, CredentialStatus},
};
use switchboard_db::{
    credentials::Secret,
    memories::{Expected, Written},
    testing::TestDb,
};

fn agent(name: &str) -> AgentSpec {
    serde_json::from_value(json!({"name": name, "model": {"id": "m"}})).expect("an agent")
}

#[tokio::test]
async fn agents_keep_their_versions() {
    let test = TestDb::new().await;
    let db = &test.db;
    let first = db.create_agent(None, &agent("ops")).await.expect("created");
    assert!(matches!(
        db.create_agent(None, &agent("OPS")).await,
        Err(Error::Conflict(_))
    ));

    let mut spec = first.spec.clone();
    spec.system = Some("Be brief.".into());
    let second = db.update_agent(&first.id, 1, &spec).await.expect("changed");
    assert_eq!(second.version, 2);
    assert_eq!(
        db.update_agent(&first.id, 2, &spec)
            .await
            .expect("unchanged")
            .version,
        2
    );
    assert!(matches!(
        db.update_agent(&first.id, 1, &agent("x")).await,
        Err(Error::Conflict(_))
    ));
    let pinned = db
        .agent(&first.id, Some(1))
        .await
        .expect("read")
        .expect("found");
    assert_eq!(pinned.spec.system, None);

    db.archive_agent(&first.id).await.expect("archived");
    assert!(db.agents(false).await.expect("listed").is_empty());
    db.create_agent(None, &agent("ops"))
        .await
        .expect("the name is free again");
}

#[tokio::test]
async fn deployments_protect_what_they_use() {
    let test = TestDb::new().await;
    let db = &test.db;
    let agent = db.create_agent(None, &agent("ops")).await.expect("agent");
    let environment: EnvironmentSpec = serde_json::from_value(
        json!({"name": "env", "config": {"networking": {"type": "unrestricted"}}}),
    )
    .expect("env");
    let environment = db
        .create_environment(None, &environment)
        .await
        .expect("environment");
    let store = db
        .create_memory_store(None, "registry", None)
        .await
        .expect("store");
    let vault = db
        .create_vault(None, "main", &BTreeMap::new())
        .await
        .expect("vault");
    let spec = |vault: &str| -> DeploymentSpec {
        serde_json::from_value(json!({
            "name": "ops", "agent": {"id": agent.id}, "environment_id": environment.id, "vault_ids": [vault],
            "resources": [{"type": "memory_store", "memory_store_id": store.id}],
        }))
        .expect("a deployment")
    };
    assert!(matches!(
        db.create_deployment(None, &spec("vlt_unknown1")).await,
        Err(Error::Invalid(_))
    ));
    let deployment = db
        .create_deployment(None, &spec(&vault.id))
        .await
        .expect("deployment");
    for refused in [
        db.archive_agent(&agent.id).await,
        db.archive_environment(&environment.id).await,
        db.archive_memory_store(&store.id).await,
        db.archive_vault(&vault.id).await,
    ] {
        assert!(matches!(refused, Err(Error::Conflict(_))));
    }
    db.archive_deployment(&deployment.id)
        .await
        .expect("archived");
    db.archive_vault(&vault.id).await.expect("free now");
}

#[tokio::test]
async fn secrets_are_encrypted_and_bound_to_their_server() {
    let test = TestDb::new().await;
    let db = &test.db;
    let vault = db
        .create_vault(None, "main", &BTreeMap::new())
        .await
        .expect("vault");
    let auth = CredentialAuth::StaticBearer {
        mcp_server_url: "https://mcp.example.com/mcp".into(),
    };
    let created = db
        .create_credential(None, &vault.id, "logs", &auth, None)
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
        .credential_for_server(
            std::slice::from_ref(&vault.id),
            "https://mcp.example.com/mcp/",
        )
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
        db.update_credential(&created.id, "logs", &elsewhere).await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        db.create_credential(None, &vault.id, "again", &auth, None)
            .await,
        Err(Error::Conflict(_))
    ));

    let soon = Timestamp::now() + std::time::Duration::from_secs(60);
    db.start_flow("state", &created.id, &"verifier", soon)
        .await
        .expect("started");
    let taken: Option<(String, String)> = db.take_flow("state").await.expect("taken");
    assert_eq!(taken, Some((created.id, "verifier".into())));
    assert!(
        db.take_flow::<String>("state")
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
    let store = db
        .create_memory_store(None, "registry", None)
        .await
        .expect("store")
        .id;
    let actor = MemoryActor::Session {
        session_id: "sesn_1".into(),
    };
    let write = |content: &'static str, expected: Expected<'static>| {
        let (db, store, actor) = (db.clone(), store.clone(), actor.clone());
        async move {
            db.write_memory(&store, "a/state.md", content, expected, &actor)
                .await
                .expect("written")
        }
    };
    // two sessions create the same file at once: one is told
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
        db.memory_versions(&store, "a/state.md", 10)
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
async fn skills_keep_every_version() {
    let test = TestDb::new().await;
    let db = &test.db;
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
    let skill = db.create_skill(None, &files("one")).await.expect("created");
    let skill = db
        .update_skill(&skill.id, &files("two"))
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
    let mut spec = agent("ops");
    spec.skills = serde_json::from_value(json!([{"skill_id": skill.id}])).expect("a reference");
    db.create_agent(None, &spec).await.expect("agent");
    assert!(matches!(
        db.delete_skill(&skill.id).await,
        Err(Error::Conflict(_))
    ));
}
