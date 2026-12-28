//! The configurations of MCP servers against a real PostgreSQL: who overwrites whom, and that none outlives the
//! workspace's permission for its server.

mod common;

use common::{environment, person};
use serde_json::json;
use switchboard_core::{
    Error,
    mcp_configuration::{Checked, McpConfiguration},
    space::{Person, SpaceSpec},
};
use switchboard_db::{Db, mcp_configurations::StoredValue, testing::TestDb};

const SERVER: &str = "https://mcp.example.com/mcp";
const OTHER: &str = "https://other.example.com/mcp";

fn checked(value: &str) -> Checked {
    Checked {
        value: value.to_owned(),
        summary: format!("about {value}"),
    }
}

/// Stores a configuration as if its server had checked it.
async fn store(
    db: &Db,
    space_id: &str,
    server: &str,
    based_on: Option<i64>,
    value: &str,
    by: &Person,
) -> Result<McpConfiguration, Error> {
    db.store_mcp_configuration(space_id, server, based_on, &checked(value), by)
        .await
}

/// Changes which servers the workspace allows.
async fn allow(db: &Db, space_id: &str, servers: &[&str]) -> Result<(), Error> {
    let space = db.space(space_id).await?.expect("the workspace");
    let spec = SpaceSpec {
        mcp_servers: servers.iter().map(|&server| server.to_owned()).collect(),
        ..space.spec
    };
    db.update_space(space_id, space.revision, &spec).await?;
    Ok(())
}

#[tokio::test]
async fn a_configuration_is_kept_per_workspace_and_server() {
    let test = TestDb::new().await;
    let db = &test.db;
    let ada = person("ada");
    let space = test.space().await;
    let refused = store(db, &space, SERVER, None, "1", &ada);
    assert!(
        matches!(refused.await, Err(Error::Invalid(_))),
        "not allowed yet"
    );
    allow(db, &space, &[&format!("{SERVER}/"), OTHER])
        .await
        .expect("allowed");

    // a slash at the end names the same server
    let with_slashes = format!("{SERVER}//");
    let first = store(db, &space, &with_slashes, None, "1", &ada);
    let first = first.await.expect("stored");
    assert_eq!(
        (first.server.as_str(), first.summary.as_str()),
        (SERVER, "about 1")
    );
    assert_eq!(first.saved_by, ada);
    let stored = db
        .mcp_configuration_value(&space, &format!("{SERVER}/"))
        .await;
    let expected = StoredValue {
        value: "1".to_owned(),
        revision: first.revision,
    };
    assert_eq!(stored.expect("read"), Some(expected));

    // whoever did not see what is stored does not overwrite it
    for based_on in [None, Some(first.revision + 1_000)] {
        let late = store(db, &space, SERVER, based_on, "2", &ada);
        assert!(
            matches!(late.await, Err(Error::Conflict(_))),
            "{based_on:?}"
        );
    }
    let bob = person("bob");
    let based_on = Some(first.revision);
    let second = store(db, &space, SERVER, based_on, "2", &bob);
    let second = second.await.expect("stored");
    assert!(second.revision > first.revision);
    assert_eq!(second.saved_by, bob);
    let late = store(db, &space, SERVER, based_on, "3", &ada);
    assert!(matches!(late.await, Err(Error::Conflict(_))));
    store(db, &space, OTHER, None, "4", &ada)
        .await
        .expect("stored");
    let listed = db.mcp_configurations(&space).await.expect("listed");
    let servers: Vec<&str> = listed.iter().map(|one| one.server.as_str()).collect();
    assert_eq!(servers, [SERVER, OTHER]);
    assert_eq!(listed[0], second);

    // what agents of the workspace's environments send, and nobody else
    let here = db.create_environment(&space, &environment("env")).await;
    let here = here.expect("created").id;
    let elsewhere: SpaceSpec =
        serde_json::from_value(json!({"name": "Second", "mcp_servers": [SERVER]}))
            .expect("a workspace");
    let elsewhere = db.create_space(&elsewhere).await.expect("created").id;
    let there = db.create_environment(&elsewhere, &environment("env")).await;
    let there = there.expect("created").id;
    let applies = db.mcp_configuration_for(&here, SERVER).await.expect("read");
    assert_eq!(applies.expect("one").value, "2");
    let revision = db
        .mcp_configuration_revision(&here, &format!("{SERVER}/"))
        .await;
    assert_eq!(revision.expect("read"), Some(second.revision));
    assert_eq!(
        db.mcp_configuration_for(&there, SERVER)
            .await
            .expect("read"),
        None
    );
    assert_eq!(
        db.mcp_configuration_revision(&there, SERVER)
            .await
            .expect("read"),
        None
    );

    // a configuration that is stored again has a revision it never had: pods tell them apart
    db.remove_mcp_configuration(&space, &format!("{SERVER}/"))
        .await
        .expect("removed");
    db.remove_mcp_configuration(&space, SERVER)
        .await
        .expect("removed twice");
    assert_eq!(
        db.mcp_configuration_value(&space, SERVER)
            .await
            .expect("read"),
        None
    );
    let again = store(db, &space, SERVER, None, "5", &ada);
    assert!(again.await.expect("stored").revision > second.revision);

    // a server the workspace allows no longer loses its configuration, the others keep theirs
    allow(db, &space, &[OTHER]).await.expect("changed");
    let left = db.mcp_configurations(&space).await.expect("listed");
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].server, OTHER);
    let unknown = store(db, "space_unknown1", SERVER, None, "1", &ada);
    assert!(matches!(unknown.await, Err(Error::NotFound(_))));

    // the database itself takes no more than the limits
    let large = "1".repeat(256_001);
    let refused = store(db, &space, OTHER, Some(left[0].revision), &large, &ada);
    assert!(matches!(refused.await, Err(Error::Internal(_))));
}

#[tokio::test]
async fn of_two_pods_that_store_at_once_one_is_refused() {
    let test = TestDb::new().await;
    let space = test.space().await;
    let other_pod = Db::connect(&test.url, TestDb::cipher()).await;
    let other_pod = other_pod.expect("a second connection");
    allow(&test.db, &space, &[SERVER]).await.expect("allowed");
    let (ada, bob) = (person("ada"), person("bob"));
    let mut based_on = None;
    for round in 0..10 {
        let (one, two) = (format!("[{round},1]"), format!("[{round},2]"));
        let (one, two) = tokio::join!(
            store(&test.db, &space, SERVER, based_on, &one, &ada),
            store(&other_pod, &space, SERVER, based_on, &two, &bob),
        );
        let ((Ok(saved), Err(Error::Conflict(_))) | (Err(Error::Conflict(_)), Ok(saved))) =
            (one, two)
        else {
            panic!("round {round}: exactly one of them is saved");
        };
        let listed = test.db.mcp_configurations(&space).await.expect("listed");
        based_on = Some(saved.revision);
        assert_eq!(listed, [saved], "round {round}");
    }
}

#[tokio::test]
async fn no_configuration_outlives_the_permission_for_its_server() {
    let test = TestDb::new().await;
    let space = test.space().await;
    let other_pod = Db::connect(&test.url, TestDb::cipher()).await;
    let other_pod = other_pod.expect("a second connection");
    let ada = person("ada");
    let mut stored_first = 0;
    for round in 0..20 {
        allow(&test.db, &space, &[SERVER, OTHER])
            .await
            .expect("allowed");
        let value = round.to_string();
        // one pod stores a configuration while the other takes the server away; each begins first in turn
        let seen = test
            .db
            .space(&space)
            .await
            .expect("read")
            .expect("the workspace");
        let without = SpaceSpec {
            mcp_servers: vec![OTHER.to_owned()],
            ..seen.spec
        };
        let storing = store(&test.db, &space, SERVER, None, &value, &ada);
        let taking = other_pod.update_space(&space, seen.revision, &without);
        let (stored, taken) = match round % 2 {
            0 => tokio::join!(storing, taking),
            _ => {
                let (taken, stored) = tokio::join!(taking, storing);
                (stored, taken)
            }
        };
        taken.expect("the workspace is changed");
        match stored {
            Ok(_) => stored_first += 1,
            Err(Error::Invalid(reason)) => assert!(reason.contains("does not allow"), "{reason}"),
            Err(other) => panic!("round {round}: {other}"),
        }
        // whichever came first: nothing is left for the server
        let left = test.db.mcp_configurations(&space).await.expect("listed");
        assert_eq!(left, [], "round {round}");
    }
    // not a rule, but both orders should have happened for the test to mean something
    if stored_first == 0 || stored_first == 20 {
        eprintln!("only one order was tried: {stored_first} of 20 were stored first");
    }
}
