//! Memory stores in sandboxes: what one agent writes reaches the store and everyone who has it.

use std::time::Duration;

use serde_json::{Value, json};
use switchboard_core::{
    agent::Agent,
    memory::{MemoryActor, MemoryStore, content_hash},
};
use switchboard_db::memories::{Expected, Written};

use crate::common::{Stage, calls, is, latest, obedient, pause, says};

fn bash(command: &str) -> (&'static str, Value) {
    ("bash", json!({"command": command}))
}

async fn store(stage: &Stage, name: &str) -> MemoryStore {
    let created = stage.db.create_memory_store(&stage.space_id, name, None);
    created.await.expect("a store")
}

fn somebody() -> MemoryActor {
    MemoryActor::Person {
        name: "Ada".to_owned(),
    }
}

async fn write(stage: &Stage, store: &MemoryStore, path: &str, text: &str, before: Option<&str>) {
    let hash = before.map(content_hash);
    let expected = hash.as_deref().map_or(Expected::Absent, Expected::Hash);
    let written = stage
        .db
        .write_memory(&store.id, path, text, expected, &somebody())
        .await;
    assert_eq!(written.expect("asked"), Written::Done);
}

async fn delete(stage: &Stage, store: &MemoryStore, path: &str) {
    let deleted = stage
        .db
        .delete_memory(&store.id, path, Expected::Anything, &somebody())
        .await;
    assert_eq!(deleted.expect("asked"), Written::Done);
}

async fn content(stage: &Stage, store: &MemoryStore, path: &str) -> Option<String> {
    let memory = stage.db.memory(&store.id, path).await.expect("read");
    memory.and_then(|memory| memory.content)
}

/// A crew of its own whose lead has these stores.
async fn lead_with(stage: &Stage, name: &str, stores: Value) -> Agent {
    let profession = stage.profession(name, json!({"memory": stores})).await;
    let agent = stage.begin(&profession, "Hello").await;
    stage.rests(&agent).await
}

/// Has the agent change a line of `notes/log.md` after a while, and somebody else change the file before.
async fn collide(stage: &Stage, agent: &Agent, edit: &str, other: impl AsyncFnOnce()) -> String {
    let command = format!("sleep 4; sed -i '{edit}' /mnt/memory/notes/log.md");
    let calls = [bash(&command)];
    let (outcome, ()) = tokio::join!(stage.run(agent, &calls), async {
        tokio::time::sleep(Duration::from_secs(2)).await;
        other().await;
    });
    outcome.into_iter().next().expect("a result").0
}

#[tokio::test]
async fn memory_is_shared_between_crews() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let (notes, rules, empty) = (
        store(&stage, "notes").await,
        store(&stage, "rules").await,
        store(&stage, "empty").await,
    );
    write(&stage, &notes, "log.md", "a\nb\nc\nd\ne\n", None).await;
    write(&stage, &notes, "deep/er/a b.md", "spaces", None).await;
    write(&stage, &rules, "rule.md", "fixed", None).await;
    let stores = json!([
        {"memory_store_id": empty.id},
        {"memory_store_id": notes.id, "instructions": "Look here [teams] first."},
        {"memory_store_id": rules.id, "access": "read_only"},
    ]);
    let one = lead_with(&stage, "one", stores.clone()).await;
    let two = lead_with(&stage, "two", stores).await;
    let system = stage.models.requests()[0].system.clone();
    assert!(
        system.contains(&format!(
            "- `/mnt/memory/rules` (`{}`, read only)",
            rules.id
        )),
        "{system}"
    );
    assert!(
        system.contains("Look here") && !system.contains("[teams] first"),
        "{system}"
    );

    let look =
        "cd /mnt/memory && ls -A empty && cat notes/log.md 'notes/deep/er/a b.md' rules/rule.md";
    assert_eq!(
        stage.run(&one, &[bash(look)]).await[0].0,
        "a\nb\nc\nd\ne\nspacesfixed"
    );
    stage.run(&two, &[bash("true")]).await;

    // new, changed and deleted files reach the store and the other crew
    let new = json!({"file_path": "/mnt/memory/notes/new.md", "content": "new"});
    let change =
        "rm '/mnt/memory/notes/deep/er/a b.md'; sed -i 's/^a$/A/' /mnt/memory/notes/log.md";
    let changed = stage.run(&one, &[("write", new), bash(change)]).await;
    assert!(
        !changed[1].0.contains("[switchboard:memory]"),
        "{changed:?}"
    );
    assert_eq!(
        content(&stage, &notes, "new.md").await.as_deref(),
        Some("new")
    );
    assert_eq!(content(&stage, &notes, "deep/er/a b.md").await, None);
    let versions = stage
        .db
        .memory_versions(&notes.id, "new.md", None, 5)
        .await
        .expect("read");
    let by = serde_json::to_value(&versions[0])
        .expect("json")
        .to_string();
    assert!(by.contains(&one.id), "{by}");
    let look = "cd /mnt/memory && find notes -type f | sort && head -1 notes/log.md";
    assert_eq!(
        stage.run(&two, &[bash(look)]).await[0].0,
        "notes/log.md\nnotes/new.md\nA"
    );

    // a change by someone else while a command runs: different lines are merged, the same line is a conflict
    let merged = collide(&stage, &one, "s/^A$/mine/", async || {
        write(
            &stage,
            &notes,
            "log.md",
            "A\nb\nc\nd\ntheirs\n",
            Some("A\nb\nc\nd\ne\n"),
        )
        .await;
    })
    .await;
    assert!(merged.contains("both changes are in it"), "{merged}");
    let both = "mine\nb\nc\nd\ntheirs\n";
    assert_eq!(
        content(&stage, &notes, "log.md").await.as_deref(),
        Some(both)
    );
    let conflict = collide(&stage, &one, "s/^theirs$/my last/", async || {
        write(
            &stage,
            &notes,
            "log.md",
            "mine\nb\nc\nd\ntheir last\n",
            Some(both),
        )
        .await;
    })
    .await;
    assert!(
        conflict.contains("/tmp/memory-conflicts/notes/log.md"),
        "{conflict}"
    );
    let look = "tail -n 1 /mnt/memory/notes/log.md /tmp/memory-conflicts/notes/log.md -q";
    assert_eq!(
        stage.run(&one, &[bash(look)]).await[0].0,
        "their last\nmy last"
    );
    assert!(stage.types(&one).await.contains(&"problem"));

    // what cannot be stored is named, what must not be changed is restored
    let refused = stage
        .run(
            &one,
            &[
                bash("echo broken > /mnt/memory/rules/rule.md; echo y > /mnt/memory/rules/y"),
                bash("cat /mnt/memory/rules/*; head -c 200000 /dev/zero | tr '\\0' 'x' > /mnt/memory/notes/big.md"),
                bash("true"),
            ],
        )
        .await;
    assert!(
        refused[0].0.contains("read only; your change was undone"),
        "{refused:?}"
    );
    assert!(refused[1].0.starts_with("fixed"), "{refused:?}");
    assert!(refused[1].0.contains("big.md is NOT saved"), "{refused:?}");
    assert!(
        !refused[2].0.contains("NOT saved"),
        "told once: {refused:?}"
    );
    assert_eq!(
        content(&stage, &rules, "rule.md").await.as_deref(),
        Some("fixed")
    );
}

#[tokio::test]
async fn agents_that_work_side_by_side_leave_the_memory_alone() {
    let stage = Stage::new(|request| {
        if is(request, "lead") {
            return obedient(request);
        }
        if request.messages.len() < 12 {
            return calls(&[("bash", json!({"command": "true"}))]);
        }
        says("done")
    })
    .await;
    stage.start();
    let notes = store(&stage, "notes").await;
    for number in 0..40 {
        let text = format!("{number}\n").repeat(3_000);
        write(&stage, &notes, &format!("{number}.md"), &text, None).await;
    }
    let lead = lead_with(&stage, "lead", json!([{"memory_store_id": notes.id}])).await;
    let start = |name: &str| ("start_agent", json!({"name": name, "task": "work"}));
    stage.run(&lead, &[start("one"), start("two")]).await;
    stage.crew_rests(&lead).await;
    for name in ["one", "two"] {
        let agent = stage.named(&lead, name).await;
        assert_eq!(stage.texts(&agent).await, ["done"]);
    }
    for number in 0..40 {
        let versions = stage
            .db
            .memory_versions(&notes.id, &format!("{number}.md"), None, 10)
            .await;
        assert_eq!(
            versions.expect("read").len(),
            1,
            "nobody changed {number}.md"
        );
    }
}

#[tokio::test]
async fn everyone_in_a_sandbox_sees_and_writes_the_same_memory() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let notes = store(&stage, "notes").await;
    let lead = lead_with(&stage, "lead", json!([{"memory_store_id": notes.id}])).await;
    stage
        .run(
            &lead,
            &[("start_agent", json!({"name": "one", "task": "Hello"}))],
        )
        .await;
    let one = stage.named(&lead, "one").await;
    stage.crew_rests(&lead).await;
    let file = json!({"file_path": "/mnt/memory/notes/a.md", "content": "from one"});
    stage.run(&one, &[("write", file)]).await;
    assert_eq!(
        content(&stage, &notes, "a.md").await.as_deref(),
        Some("from one")
    );
    let versions = stage
        .db
        .memory_versions(&notes.id, "a.md", None, 5)
        .await
        .expect("read");
    let by = serde_json::to_value(&versions[0])
        .expect("json")
        .to_string();
    assert!(by.contains(&one.id), "{by}");
    assert_eq!(
        stage
            .run(&lead, &[bash("cat /mnt/memory/notes/a.md")])
            .await[0]
            .0,
        "from one"
    );
}

#[tokio::test]
async fn an_agent_learns_that_a_store_has_moved() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let notes = store(&stage, "notes").await;
    write(&stage, &notes, "log.md", "one\n", None).await;
    let agent = lead_with(&stage, "lead", json!([{"memory_store_id": notes.id}])).await;
    assert_eq!(
        stage
            .run(&agent, &[bash("cat /mnt/memory/notes/log.md")])
            .await[0]
            .0,
        "one"
    );
    let renamed = stage
        .db
        .update_memory_store(&notes.id, notes.updated_at, "journal", None)
        .await;
    renamed.expect("renamed");
    let command =
        "cat /mnt/memory/journal/log.md; ls /mnt/memory/notes; echo two > /mnt/memory/notes/log.md";
    let lost = stage.run(&agent, &[bash(command), bash("true")]).await;
    assert!(lost[0].0.starts_with("one\n"), "{lost:?}");
    let told = "/mnt/memory/notes/log.md is NOT saved: no memory store has this directory. The stores are in \
                /mnt/memory/journal.";
    assert!(lost[0].0.contains(told), "{lost:?}");
    let told = lost.iter().filter(|(text, _)| text.contains("NOT saved"));
    assert_eq!(told.count(), 1, "{lost:?}");
    let read = stage.models.requests();
    let changes = read
        .iter()
        .map(latest)
        .find(|text| text.contains("[switchboard:setup-changed]"));
    let changes = changes.expect("the agent is told");
    assert!(
        changes.contains("- New memory store: /mnt/memory/journal, to read and write."),
        "{changes}"
    );
    assert!(
        changes.contains("- The memory store /mnt/memory/notes was taken away."),
        "{changes}"
    );
}

/// Every path with its content, in order.
async fn all(stage: &Stage, store: &MemoryStore) -> Vec<(String, String)> {
    let memories = stage.db.memories(&store.id, true).await.expect("read");
    memories
        .into_iter()
        .map(|memory| (memory.path, memory.content.unwrap_or_default()))
        .collect()
}

fn files(files: &[(&str, &str)]) -> Vec<(String, String)> {
    let owned = |(path, content): &(&str, &str)| ((*path).to_owned(), (*content).to_owned());
    files.iter().map(owned).collect()
}

/// A comparison that is not complete says nothing about which files are gone.
#[tokio::test]
async fn nothing_is_deleted_because_files_could_not_be_compared() {
    let stage = Stage::new(obedient).await;
    stage.start();
    // its name looks like an option
    let odd = store(&stage, "-ops").await;
    write(&stage, &odd, "file", "one", None).await;
    let agent = lead_with(&stage, "lead", json!([{"memory_store_id": odd.id}])).await;
    let ran = stage
        .run(&agent, &[bash("cat /mnt/memory/-ops/file"), bash("true")])
        .await;
    assert_eq!(ran[0].0, "one");
    assert_eq!(all(&stage, &odd).await, files(&[("file", "one")]));

    // a file that cannot be read makes the comparison fail
    let broken = "mv /usr/bin/sha256sum /usr/bin/kept; printf '#!/bin/bash\necho broken >&2; exit 1' > \
                  /usr/bin/sha256sum; chmod +x /usr/bin/sha256sum; echo two > /mnt/memory/-ops/new";
    let failed = stage.run(&agent, &[bash(broken)]).await;
    assert!(failed[0].0.contains("may not be saved yet"), "{failed:?}");
    assert_eq!(all(&stage, &odd).await, files(&[("file", "one")]));
    let repaired = stage
        .run(&agent, &[bash("mv /usr/bin/kept /usr/bin/sha256sum")])
        .await;
    assert!(
        !repaired[0].0.contains("[switchboard:memory]"),
        "{repaired:?}"
    );
    assert_eq!(
        all(&stage, &odd).await,
        files(&[("file", "one"), ("new", "two\n")])
    );
}

#[tokio::test]
async fn a_directory_becomes_a_file_and_back() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let notes = store(&stage, "notes").await;
    write(&stage, &notes, "p/x/y", "deep", None).await;
    write(&stage, &notes, "q", "plain", None).await;
    let agent = lead_with(&stage, "lead", json!([{"memory_store_id": notes.id}])).await;
    stage.run(&agent, &[bash("true")]).await;

    // by others
    delete(&stage, &notes, "p/x/y").await;
    write(&stage, &notes, "p", "now a file", None).await;
    delete(&stage, &notes, "q").await;
    write(&stage, &notes, "q/r", "now below", None).await;
    let stored = files(&[("p", "now a file"), ("q/r", "now below")]);
    let look = "cd /mnt/memory/notes && find . -type f | sort && cat p q/r";
    let seen = stage.run(&agent, &[bash(look), bash("true")]).await;
    assert_eq!(seen[0].0, "./p\n./q/r\nnow a filenow below");
    assert_eq!(all(&stage, &notes).await, stored);

    // by the agent
    let turn =
        "cd /mnt/memory/notes && rm p && mkdir p && printf in > p/x && rm -r q && printf on > q";
    let turned = stage.run(&agent, &[bash(turn)]).await;
    assert_eq!(turned[0].0, "(no output)");
    assert_eq!(
        all(&stage, &notes).await,
        files(&[("p/x", "in"), ("q", "on")])
    );
}

#[tokio::test]
async fn what_is_in_the_way_is_named_and_nothing_is_lost() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let notes = store(&stage, "notes").await;
    let agent = lead_with(&stage, "lead", json!([{"memory_store_id": notes.id}])).await;
    stage.run(&agent, &[bash("true")]).await;
    let command = "mkdir /mnt/memory/notes/p && echo mine > /mnt/memory/notes/p/x";
    // somebody else uses the directory's name for a file while the command runs
    let calls = [bash(&format!("sleep 4; {command}"))];
    let (saved, ()) = tokio::join!(stage.run(&agent, &calls), async {
        tokio::time::sleep(Duration::from_secs(2)).await;
        write(&stage, &notes, "p", "theirs", None).await;
    });
    let text = "/mnt/memory/notes/p/x is NOT saved: the store has the file 'p', and a path cannot be a file and a \
                directory.";
    assert!(saved[0].0.contains(text), "{saved:?}");
    let next = stage.run(&agent, &[bash("ls /mnt/memory/notes/p")]).await;
    assert!(next[0].0.starts_with("x\n"), "{next:?}");
    assert!(
        next[0]
            .0
            .contains("/mnt/memory/notes/p is not as it is stored"),
        "{next:?}"
    );
    assert_eq!(all(&stage, &notes).await, files(&[("p", "theirs")]));
}

#[tokio::test]
async fn a_change_reaches_the_store_it_was_made_in() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let (old, other) = (store(&stage, "ops").await, store(&stage, "other").await);
    let stores = json!([{"memory_store_id": old.id}, {"memory_store_id": other.id}]);
    let agent = lead_with(&stage, "lead", stores).await;
    let calls = [bash("sleep 4; echo new > /mnt/memory/ops/report")];
    let (ran, ()) = tokio::join!(stage.run(&agent, &calls), async {
        tokio::time::sleep(Duration::from_secs(2)).await;
        for (store, name) in [(&old, "archive"), (&other, "ops")] {
            let renamed = stage
                .db
                .update_memory_store(&store.id, store.updated_at, name, None);
            renamed.await.expect("renamed");
        }
    });
    assert_eq!(ran[0].0, "(no output)");
    assert_eq!(all(&stage, &old).await, files(&[("report", "new\n")]));
    let look = "cd /mnt/memory && cat archive/report && ls -A ops";
    assert_eq!(stage.run(&agent, &[bash(look)]).await[0].0, "new");
    assert!(all(&stage, &other).await.is_empty());
}

#[tokio::test]
async fn a_pod_that_lost_the_crew_leaves_the_memory_alone() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let notes = store(&stage, "notes").await;
    write(&stage, &notes, "kept", "one", None).await;
    let agent = lead_with(&stage, "lead", json!([{"memory_store_id": notes.id}])).await;
    stage.run(&agent, &[bash("true")]).await;
    let container = stage.containers().await.pop().expect("a sandbox");
    let change = json!({"command": "touch /tmp/started; until [ -e /tmp/go ]; do sleep 0.1; done; cd /mnt/memory/notes; rm kept; echo x > new; touch /tmp/changed"});
    stage.say(&agent, &format!("> bash {change}")).await;
    let in_container = async |command: &str| {
        for _ in 0..300 {
            let done = tokio::process::Command::new("docker")
                .args(["exec", &container, "bash", "-c", command])
                .status()
                .await;
            if done.expect("docker runs").success() {
                return;
            }
            pause().await;
        }
        panic!("never succeeded: {command}");
    };
    in_container("[ -e /tmp/started ]").await;
    // another pod has the crew now, and this one does not know it yet
    sqlx::query(
        "update crews set lease_owner = 'another', lease_until = now() + interval '1 hour'",
    )
    .execute(stage.db.pool())
    .await
    .expect("taken over");
    in_container("touch /tmp/go").await;
    in_container("[ -e /tmp/changed ]").await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(all(&stage, &notes).await, files(&[("kept", "one")]));
    let versions = stage.db.memory_versions(&notes.id, "new", None, 5).await;
    assert!(versions.expect("read").is_empty());
}
