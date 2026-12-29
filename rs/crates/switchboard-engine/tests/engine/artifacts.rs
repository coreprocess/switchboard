//! Artifacts: the tools, addresses in messages, and crews that are gone.

use std::sync::atomic::Ordering;

use serde_json::{Value, json};
use switchboard_artifacts::testing::URL;
use switchboard_core::{
    agent::{Agent, Source},
    artifact::{Artifacts, Outcome, Recipient, Right},
    event::EventBody,
    message::{CardAction, MessageArtifact, NewMessage, Sender},
    service::{AgentService, NewLead},
    setup::Deviations,
};

use crate::common::{Stage, from_person, obedient, pause, person, says};

fn bash(command: &str) -> (&'static str, Value) {
    ("bash", json!({"command": command}))
}

fn address(id: &str) -> String {
    format!("{URL}/a/{id}")
}

/// The ID in what a tool said.
fn id_in(text: &str) -> String {
    let start = text.find("art_").expect("an ID");
    let id = text[start..].chars();
    id.take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect()
}

/// What came with the agent's messages.
async fn passed(stage: &Stage, agent: &Agent) -> Vec<MessageArtifact> {
    let log = stage.log(agent).await;
    let artifacts = log.into_iter().filter_map(|body| match body {
        EventBody::MessageReceived { artifacts, .. } => Some(artifacts),
        _ => None,
    });
    artifacts.flatten().collect()
}

/// A crew of another workspace.
async fn crew_elsewhere(stage: &Stage) -> Agent {
    let space = json!({"name": "Elsewhere", "mcp_servers": []});
    let space = serde_json::from_value(space).expect("a workspace");
    let space = stage.db.create_space(&space).await.expect("created");
    let environment = stage.db.environment(&stage.environment_id).await;
    let spec = environment.expect("read").expect("there").spec;
    let environment = stage.db.create_environment(&space.id, &spec).await;
    let profession = json!({
        "name": "elsewhere", "environment_id": environment.expect("created").id, "model": {"id": "big"},
    });
    let profession = serde_json::from_value(profession).expect("a profession");
    let by = person("ada");
    let created = stage.db.create_profession(&space.id, &profession, &by);
    let new = NewLead {
        space_id: space.id.clone(),
        name: None,
        source: Source::Profession {
            profession_id: created.await.expect("created").id,
        },
        deviations: Deviations::default(),
        budget: None,
        started_by: Some(by),
        message: from_person("Hello"),
    };
    stage.engine.start(new).await.expect("an agent")
}

#[tokio::test]
async fn a_directory_becomes_an_artifact_and_comes_back() {
    let (stage, shelf) = Stage::with_shelf(obedient).await;
    stage.start();
    let lead = stage.lead("Hello").await;
    let made = stage
        .run(
            &lead,
            &[
                bash("mkdir -p out/data && echo '<h1>Post</h1>' > out/index.html && printf 'a b' > 'out/data/ä 1.csv' \
                      && ln -s /etc/passwd out/link && echo x > single.txt"),
                ("artifact_upload", json!({"path": "out", "title": "Post in November"})),
                ("artifact_upload", json!({"path": "single.txt", "title": "One file"})),
                ("artifact_upload", json!({"path": "missing", "title": "Nothing"})),
                ("artifact_upload", json!({"path": "out"})),
                ("artifact_list", json!({"search": "november"})),
            ],
        )
        .await;
    assert!(made[1].0.starts_with("Version 1 of art_"), "{made:?}");
    assert!(made[1].0.contains("\"data/ä 1.csv\" (3 bytes)"), "{made:?}");
    assert!(made[1].0.contains("Left out"), "{made:?}");
    assert!(made[1].0.contains("No person can open it"), "{made:?}");
    assert!(made[2].0.contains("\"single.txt\" (2 bytes)"), "{made:?}");
    assert_eq!(
        made[3],
        ("There is no file at /workspace/missing.".into(), true)
    );
    assert!(made[4].1, "it is neither new nor known: {made:?}");
    assert!(made[5].0.starts_with("- \"Post in November\""), "{made:?}");
    assert_eq!(made[5].0.lines().count(), 1, "{made:?}");
    let id = id_in(&made[1].0);
    let (_, files) = shelf.files(&id);
    let names: Vec<&String> = files.keys().collect();
    assert_eq!(names, ["data/ä 1.csv", "index.html"], "links stay behind");

    let back = stage
        .run(
            &lead,
            &[
                (
                    "artifact_download",
                    json!({"artifact": address(&id), "path": "in", "files": ["data"]}),
                ),
                bash("find in -type f && cat in/data/*"),
                (
                    "artifact_download",
                    json!({"artifact": id, "path": "in", "files": ["none"]}),
                ),
                bash("echo new > out/new.txt"),
                (
                    "artifact_upload",
                    json!({"path": "out/new.txt", "artifact": id, "based_on": 1, "keep_files": true}),
                ),
                (
                    "artifact_upload",
                    json!({"path": "out/new.txt", "artifact": id, "based_on": "1"}),
                ),
                (
                    "artifact_download",
                    json!({"artifact": id, "path": "old", "version": 1}),
                ),
                bash("ls old"),
                (
                    "artifact_upload",
                    json!({"path": "out/new.txt", "artifact": id, "keep_files": true}),
                ),
                bash("echo newer > out/new.txt"),
                (
                    "artifact_upload",
                    json!({"path": "out/new.txt", "artifact": id, "based_on": 2, "keep_files": true}),
                ),
                ("artifact_get", json!({"artifact": id, "skip_files": 2})),
            ],
        )
        .await;
    assert_eq!(back[1].0, "in/data/ä 1.csv\na b");
    assert!(
        back[2].0.contains("has no file \"none\". It has:\n- "),
        "{back:?}"
    );
    assert!(back[4].0.starts_with("Version 2 of"), "{back:?}");
    assert_eq!(back[5], ("The current version is 2.".into(), true));
    assert_eq!(back[7].0, "data\nindex.html");
    // whoever does not say what they worked from replaces nothing
    assert_eq!(back[8], ("The current version is 2.".into(), true));
    assert!(back[10].0.starts_with("Version 3 of"), "{back:?}");
    assert_eq!(back[11].0.lines().count(), 2, "{back:?}");
    let (version, files) = shelf.files(&id);
    assert_eq!((version, files.len()), (3, 3));
    assert_eq!(files["new.txt"], b"newer\n");
}

#[tokio::test]
async fn a_directory_that_cannot_be_read_as_a_whole_is_not_uploaded() {
    let (stage, _) = Stage::with_shelf(obedient).await;
    stage.start();
    let lead = stage.lead("Hello").await;
    // the agent is root there, so no real directory is closed to it
    let failing = "#!/bin/sh\nfound=$(command -v -p find)\n\"$found\" \"$@\"\necho \"closed: Permission denied\" >&2\nexit 1\n";
    let hide = format!(
        "mkdir out && echo a > out/a && printf '%s' '{failing}' > /usr/local/bin/find && chmod +x /usr/local/bin/find"
    );
    let out = stage
        .run(
            &lead,
            &[
                bash(&hide),
                ("artifact_upload", json!({"path": "out", "title": "Report"})),
                bash("rm /usr/local/bin/find; mkdir many; cd many; seq 2100 | xargs touch"),
                ("artifact_upload", json!({"path": "many", "title": "Many"})),
                ("artifact_list", json!({})),
            ],
        )
        .await;
    assert_eq!(
        out[1],
        ("closed: Permission denied".into(), true),
        "{out:?}"
    );
    assert!(
        out[3].1 && out[3].0.contains("more than 2000 files"),
        "{out:?}"
    );
    assert_eq!(out[4].0, "Your crew can open no such artifact.");
}

#[tokio::test]
async fn an_artifact_is_shared_linked_changed_and_deleted_without_a_sandbox() {
    let (stage, shelf) = Stage::with_shelf(obedient).await;
    stage.start();
    let lead = stage.lead("Hello").await;
    let other = crew_elsewhere(&stage).await;
    let id = id_in(
        &stage
            .call(&lead, "artifact_create", json!({"title": "Export"}))
            .await,
    );
    let grace = json!({"kind": "person", "id": "grace"});
    let share = |with: Value, right: &str| {
        (
            "artifact_share",
            json!({"artifact": id, "with": with, "right": right}),
        )
    };
    let out = stage
        .run(
            &lead,
            &[
                ("artifact_get", json!({"artifact": id})),
                ("artifact_recipients", json!({"search": "gr"})),
                share(json!([grace]), "read"),
                share(
                    json!([{"kind": "crew", "id": other.crew_id}, {"kind": "organisation"}]),
                    "read",
                ),
                share(json!([grace]), "none"),
                share(json!([]), "read"),
                ("artifact_link", json!({"artifact": id, "for": "upload"})),
                ("artifact_link", json!({"artifact": id, "for": "both"})),
                (
                    "artifact_update",
                    json!({"artifact": id, "title": "Done", "keep_hours": 48}),
                ),
                ("artifact_update", json!({"artifact": id})),
                (
                    "artifact_get",
                    json!({"artifact": "https://example.com/a/art_0123456789"}),
                ),
            ],
        )
        .await;
    assert!(out[0].0.contains("no files yet"), "{out:?}");
    assert!(out[1].0.contains("- person grace: \"Grace gr\""), "{out:?}");
    assert!(out[1].0.contains("- group ops: \"Ops\""), "{out:?}");
    // somebody has to look after what people can open
    assert!(out[2].0.contains("ADA (edit)"), "{out:?}");
    assert!(out[3].1 && out[3].0.contains("There is no crew"), "{out:?}");
    assert!(
        out[3].0.contains("everyone in the organisation (read)"),
        "the rest is done: {out:?}"
    );
    assert!(!out[4].1 && out[5].1, "{out:?}");
    assert!(out[6].0.starts_with(&format!("{URL}/l/")), "{out:?}");
    assert!(out[7].1 && out[9].1 && out[10].1, "{out:?}");
    assert!(out[8].0.contains("is called \"Done\" now."), "{out:?}");
    assert_eq!(shelf.crew_can(&other.crew_id, &id), None);

    stage
        .call(&lead, "artifact_delete", json!({"artifact": id}))
        .await;
    assert!(!shelf.exists(&id));
    assert_eq!(
        stage.containers().await.len(),
        0,
        "none of this needs a sandbox"
    );
}

#[tokio::test]
async fn an_upload_does_not_claim_the_files_of_somebody_else() {
    let (stage, shelf) = Stage::with_shelf(obedient).await;
    stage.start();
    let lead = stage.lead("Hello").await;
    shelf.is_contested.store(true, Ordering::SeqCst);
    let out = stage
        .run(
            &lead,
            &[
                bash("echo a > mine.txt"),
                (
                    "artifact_upload",
                    json!({"path": "mine.txt", "title": "Report"}),
                ),
            ],
        )
        .await;
    assert!(out[1].0.starts_with("Version 1 of art_"), "{out:?}");
    assert!(out[1].0.contains("It is version 2 now."), "{out:?}");
    assert!(!out[1].0.contains("theirs.txt"), "{out:?}");
}

#[tokio::test]
async fn a_failed_upload_is_continued() {
    let (stage, shelf) = Stage::with_shelf(obedient).await;
    stage.start();
    let lead = stage.lead("Hello").await;
    shelf.uploads_left.store(1, Ordering::SeqCst);
    let out = stage
        .run(
            &lead,
            &[
                bash("mkdir out && echo a > out/a && echo b > out/b"),
                ("artifact_upload", json!({"path": "out", "title": "Report"})),
            ],
        )
        .await;
    assert!(out[1].1 && out[1].0.contains("Try again later"), "{out:?}");
    shelf.is_down.store(false, Ordering::SeqCst);
    shelf.uploads_left.store(10, Ordering::SeqCst);
    let mine = stage.call(&lead, "artifact_list", json!({})).await;
    // it has no version that anybody could take for the report
    assert!(mine.contains("no files yet"), "{mine}");
    let id = id_in(&out[1].0);
    assert!(mine.contains(&id), "{out:?}");
    let again = stage
        .call(
            &lead,
            "artifact_upload",
            // the version the agent reads about an artifact without files
            json!({"path": "out", "artifact": id, "based_on": 0}),
        )
        .await;
    assert!(again.starts_with(&format!("Version 1 of {id}")), "{again}");

    shelf.is_incomplete.store(true, Ordering::SeqCst);
    let mine = stage.call(&lead, "artifact_list", json!({})).await;
    assert!(
        mine.contains(&id) && mine.contains("Try again later"),
        "{mine}"
    );
}

#[tokio::test]
async fn an_address_works_as_far_as_its_sender_can() {
    let (stage, shelf) = Stage::with_shelf(obedient).await;
    stage.start();
    let (ada, eve) = (person("ada"), person("eve"));
    let theirs = shelf.put(&ada, "Plan", &[("plan.md", b"one")]);
    let secret = shelf.put(&eve, "Secret", &[("x", b"x")]);
    let text = format!(
        "Look at {} and {} and {URL}/a/art_00000000",
        address(&theirs),
        address(&secret)
    );
    let lead = stage.lead(&text).await;
    let said = stage.hears(&lead, "[switchboard:artifact]").await;
    assert!(
        said.contains(&format!(
            "[switchboard:artifact] id={theirs} right=read title=\"Plan\" version=1 files=1 bytes=3"
        )),
        "{said}"
    );
    assert!(said.contains("Open to: \"ADA (edit)\""), "{said}");
    assert!(
        said.contains(&format!("id={secret} outcome=no-access")),
        "{said}"
    );
    assert!(!said.contains("Secret"), "{said}");
    assert!(said.contains("id=art_00000000 outcome=unknown"), "{said}");
    assert_eq!(shelf.crew_can(&lead.crew_id, &theirs), Some(Right::Read));
    assert_eq!(shelf.crew_can(&lead.crew_id, &secret), None);

    let (get, write) = (
        json!({"artifact": theirs}),
        json!({"artifact": theirs, "title": "Mine"}),
    );
    let out = stage
        .run(
            &lead,
            &[
                ("artifact_get", get.clone()),
                ("artifact_update", write.clone()),
            ],
        )
        .await;
    assert!(!out[0].1 && out[1].1, "{out:?}");
    stage
        .say(&lead, &format!("Change {}/edit", address(&theirs)))
        .await;
    let out = stage.run(&lead, &[("artifact_update", write)]).await;
    assert!(!out[0].1, "{out:?}");

    shelf.set_right(&theirs, Recipient::Person { id: ada.id }, None);
    let out = stage.run(&lead, &[("artifact_get", get)]).await;
    assert!(out[0].1, "the sender lost the right: {out:?}");
}

#[tokio::test]
async fn an_address_counts_only_when_a_person_sends_it() {
    let (stage, shelf) = Stage::with_shelf(obedient).await;
    stage.start();
    let id = shelf.put(&person("ada"), "Plan", &[("plan.md", b"one")]);
    let lead = stage.lead("Hello").await;
    let outside = NewMessage::text(
        Sender::Integration {
            person: None,
            place: "ops".into(),
            url: None,
            header: "[teams] from=\"a program\"".into(),
        },
        address(&id),
    );
    stage.engine.send(&lead.id, outside).await.expect("sent");
    stage.rests(&lead).await;
    assert_eq!(passed(&stage, &lead).await, []);
    assert_eq!(shelf.crew_can(&lead.crew_id, &id), None);

    // a quote is not what the person wrote, it may be of the agent
    let quote = format!("> {}\n\nWhat is this?", address(&id));
    stage
        .engine
        .send(&lead.id, from_person(&quote))
        .await
        .expect("sent");
    stage.rests(&lead).await;
    assert_eq!(shelf.crew_can(&lead.crew_id, &id), None);

    // on a card it counts for whoever enters it, not when the agent wrote it there
    let secret = shelf.put(&person("ada"), "Secret", &[("x", b"x")]);
    // the input drops the line break
    let broken = format!("{}/edit", address(&secret)).replace("/a/", "/a\r\n/");
    let card = json!({
        "type": "AdaptiveCard",
        "body": [{"type": "Input.Text", "id": "note", "value": broken}],
        "actions": [{"type": "Action.Submit", "title": "OK", "data": {"more": address(&secret)}}],
    });
    stage.call(&lead, "show_card", json!({"card": card})).await;
    // the test told the agent in a person's name what to show
    shelf.forget_crew(&lead.crew_id).await.expect("forgotten");
    let before = passed(&stage, &lead).await.len();
    let card = stage.db.cards(&lead.id).await.expect("cards").remove(0);
    let click = async |version: i32, by: &str| {
        let action = CardAction {
            card_id: card.id.clone(),
            data: json!({
                "more": address(&secret), "note": format!("{}/edit", address(&secret)),
                "files": [{"where": address(&id)}],
            }),
        };
        let by = person(by);
        stage
            .engine
            .click_card(&lead.id, action, version, &by)
            .await
    };
    // nor when the click does not count
    click(2, "ada").await.expect_err("another version");
    assert_eq!(shelf.crew_can(&lead.crew_id, &id), None);
    click(1, "ada").await.expect("a click");
    stage.rests(&lead).await;
    let artifacts = passed(&stage, &lead).await.split_off(before);
    assert_eq!(artifacts.len(), 1, "{artifacts:?}");
    assert_eq!(
        (&artifacts[0].id, artifacts[0].outcome),
        (&id, Outcome::Given)
    );
    assert_eq!(shelf.crew_can(&lead.crew_id, &id), Some(Right::Read));
    assert_eq!(shelf.crew_can(&lead.crew_id, &secret), None);

    // the same for a card in a channel; an address to edit is more than the one to read that stands there
    let click = NewMessage {
        card: Some(CardAction {
            card_id: "card_teams".into(),
            data: json!({"own": address(&secret), "note": format!("{}/edit", address(&id))}),
        }),
        card_content: Some(json!({"body": [address(&secret), address(&id)]})),
        ..from_person("")
    };
    stage.engine.send(&lead.id, click).await.expect("sent");
    assert_eq!(shelf.crew_can(&lead.crew_id, &id), Some(Right::Edit));
    assert_eq!(shelf.crew_can(&lead.crew_id, &secret), None);
}

#[tokio::test]
async fn a_message_arrives_although_the_service_does_not_answer() {
    let (stage, shelf) = Stage::with_shelf(obedient).await;
    stage.start();
    let id = shelf.put(&person("ada"), "Plan", &[("plan.md", b"one")]);
    shelf.is_down.store(true, Ordering::SeqCst);
    let lead = stage.lead(&format!("Look at {}", address(&id))).await;
    let said = stage.hears(&lead, "outcome=unavailable").await;
    assert!(
        said.contains("ask the sender to send you the address again"),
        "{said}"
    );
    shelf.is_down.store(false, Ordering::SeqCst);

    // a delivery that is repeated passes nothing on again
    let keyed = || NewMessage {
        delivery_key: Some("teams-1".into()),
        ..from_person(&address(&id))
    };
    let first = stage.engine.send(&lead.id, keyed()).await.expect("sent");
    assert_eq!(shelf.crew_can(&lead.crew_id, &id), Some(Right::Read));
    shelf.forget_crew(&lead.crew_id).await.expect("forgotten");
    let second = stage.engine.send(&lead.id, keyed()).await.expect("sent");
    assert_eq!(first, second);
    assert_eq!(shelf.crew_can(&lead.crew_id, &id), None);
}

#[tokio::test]
async fn the_service_hears_of_crews_that_are_gone() {
    let (stage, shelf) = Stage::with_shelf(obedient).await;
    let id = shelf.put(&person("ada"), "Plan", &[("plan.md", b"one")]);
    let lead = stage.lead("Hello").await;
    let kept = stage.profession("kept", json!({})).await;
    let kept = stage.begin(&kept, &address(&id)).await;
    // one that is not started after its artifacts were passed on
    let failed = stage
        .engine
        .start(NewLead {
            space_id: stage.space_id.clone(),
            name: None,
            source: Source::Profession {
                profession_id: "prof_missing".into(),
            },
            deviations: Deviations::default(),
            budget: None,
            started_by: Some(person("ada")),
            message: from_person(&address(&id)),
        })
        .await;
    assert!(failed.is_err());
    stage.engine.delete(&lead.id).await.expect("deleted");
    shelf.is_down.store(true, Ordering::SeqCst);
    let waiting = stage.db.gone_crews(10).await.expect("read");
    assert_eq!(
        waiting,
        std::slice::from_ref(&lead.crew_id),
        "the other one may still start"
    );
    let mut failed: Vec<String> = sqlx::query_scalar(
        "update gone_crews set gone_at = now() where gone_at > now() returning id",
    )
    .fetch_all(stage.db.pool())
    .await
    .expect("time passes");
    assert_eq!(failed.len(), 1);
    failed.push(lead.crew_id.clone());
    let waiting = failed;
    assert!(waiting.contains(&lead.crew_id));
    assert!(!waiting.contains(&kept.crew_id));

    // two pods may tell it; none while the service is down
    shelf.is_down.store(false, Ordering::SeqCst);
    let other = stage.other_engine().await;
    let other = other.with_artifacts(Some(shelf.clone()));
    stage.start();
    tokio::spawn(other.run(Vec::new(), stage.shutdown.clone()));
    // Counted, not asked for with `gone_crews`: that locks what it reads, a pod passes over what is locked, and a pod
    // looks only once in the time this waits.
    let mut left = waiting.len();
    for _ in 0..200 {
        let count: i64 = sqlx::query_scalar("select count(*) from gone_crews")
            .fetch_one(stage.db.pool())
            .await
            .expect("counted");
        left = usize::try_from(count).expect("a count");
        if left == 0 {
            break;
        }
        pause().await;
    }
    assert_eq!(left, 0, "every note is checked off");
    let told = shelf.forgotten();
    assert!(waiting.iter().all(|id| told.contains(id)), "{told:?}");
    assert!(!told.contains(&kept.crew_id));
}

#[tokio::test]
async fn without_a_service_there_are_no_tools_for_artifacts() {
    let names = |request: &switchboard_core::model::ModelRequest| {
        let names: Vec<&str> = request
            .tools
            .iter()
            .map(|tool| tool.name.as_str())
            .collect();
        let told = request.system.contains("## Artifacts");
        says(&format!("{} told={told}", names.join(" ")))
    };
    let stage = Stage::new(names).await;
    stage.start();
    let lead = stage.lead(&address("art_00000000")).await;
    let said = stage.hears(&lead, "bash").await;
    assert!(
        !said.contains("artifact_") && said.ends_with("told=false"),
        "{said}"
    );
    assert_eq!(passed(&stage, &lead).await, []);

    let (stage, _) = Stage::with_shelf(names).await;
    stage.start();
    let only = json!({"tools": {
        "defaults": {"enabled": false}, "tools": [{"name": "artifact_get", "enabled": true}],
    }});
    let environment = stage.environment("no-sandbox", only).await;
    let profession = stage
        .profession("reader", json!({"environment_id": environment}))
        .await;
    let reader = stage.begin(&profession, "Hello").await;
    let said = stage.hears(&reader, "artifact_get").await;
    assert!(
        said.starts_with("artifact_get list_crew") && said.ends_with("told=true"),
        "{said}"
    );
}
