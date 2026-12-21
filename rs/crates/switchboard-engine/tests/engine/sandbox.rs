//! The built-in tools, skills, files and memory in real sandboxes. Needs the development database, Docker and the
//! image built from `sandbox/`.

use crate::common::{Stage, calls, latest, says};
use serde_json::{Value, json};
use switchboard_core::{
    agent::SkillRef,
    content::ContentBlock,
    event::{EventBody, StopReason},
    memory::MemoryActor,
    service::SessionService,
    session::Session,
    skill::SkillFile,
};
use switchboard_db::memories::{Expected, Written};

/// The script of an agent whose messages are tool calls: `tool {json}` per line. It answers with the results.
fn obedient(
    request: &switchboard_core::model::ModelRequest,
) -> Result<switchboard_core::model::ModelResponse, switchboard_core::model::ModelError> {
    let text = latest(request);
    let commands: Option<Vec<(&str, Value)>> = text
        .lines()
        .map(|line| {
            let (tool, input) = line.strip_prefix("> ")?.split_once(' ')?;
            Some((tool, serde_json::from_str(input).ok()?))
        })
        .collect();
    match commands {
        Some(commands) if !commands.is_empty() => calls(&commands),
        _ => says(&text),
    }
}

async fn results(stage: &Stage, session: &Session) -> Vec<(String, bool)> {
    stage
        .events(session)
        .await
        .into_iter()
        .filter_map(|event| match event.body {
            EventBody::AgentToolResult {
                content, is_error, ..
            } => Some((switchboard_core::content::text_of(&content), is_error)),
            _ => None,
        })
        .collect()
}

/// Sends one message with tool calls and returns what came of them.
async fn run(stage: &Stage, session: &Session, calls: &[(&str, Value)]) -> Vec<(String, bool)> {
    let before = results(stage, session).await.len();
    let lines: Vec<String> = calls
        .iter()
        .map(|(tool, input)| format!("> {tool} {input}"))
        .collect();
    stage.say(session, &lines.join("\n")).await;
    for _ in 0..600 {
        let results = results(stage, session).await;
        if results.len() >= before + calls.len() {
            assert_eq!(stage.idle(session).await, StopReason::EndTurn);
            return results[before..].to_vec();
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("the tools did not end: {:#?}", stage.events(session).await);
}

fn toolset() -> Value {
    json!([{"type": "agent_toolset_20260401"}])
}

#[tokio::test]
async fn the_tools_work_on_files_skills_and_uploads() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let db = &stage.test_db.db;
    let space = stage.test_db.space().await;
    let skill = [
        SkillFile {
            path: "SKILL.md".into(),
            content: b"---\nname: greet\ndescription: Greets people\n---\nSay hi.".to_vec(),
        },
        SkillFile {
            path: "bin/greet.sh".into(),
            content: b"#!/bin/bash\necho \"hi $1\"".to_vec(),
        },
    ];
    let skill = db.create_skill(&space, &skill).await.expect("a skill");
    let file = stage
        .engine
        .put_file("data.csv", "text/csv", b"a,b\n1,2\n".to_vec())
        .await
        .expect("a file");
    let reference = SkillRef {
        skill_id: skill.id,
        version: None,
    };
    let deployment = stage
        .deploy(
            json!({"name": "a", "model": {"id": "big"}, "tools": toolset(), "skills": [reference]}),
            json!({"resources": [{"type": "file", "file_id": file}]}),
        )
        .await;
    let session = stage.begin(&deployment, "Hello").await;
    stage.idle(&session).await;

    let out = run(
        &stage,
        &session,
        &[
            ("bash", json!({"command": "cd /tmp && export NAME=Ada"})),
            (
                "bash",
                json!({"command": "pwd; /workspace/skills/greet/bin/greet.sh $NAME; exit 3"}),
            ),
            (
                "read",
                json!({"file_path": "/mnt/session/uploads/data.csv"}),
            ),
            (
                "write",
                json!({"file_path": "src/it's.txt", "content": "one\ntwo\nthree"}),
            ),
            (
                "edit",
                json!({"file_path": "src/it's.txt", "old_string": "two", "new_string": "2"}),
            ),
            (
                "read",
                json!({"file_path": "src/it's.txt", "view_range": [2, 3]}),
            ),
            ("glob", json!({"pattern": "src/**/*.{txt,md}"})),
            ("grep", json!({"pattern": "^TH", "-i": true, "path": "src"})),
            ("grep", json!({"pattern": "nowhere"})),
            ("read", json!({"file_path": "missing.txt"})),
            ("edit", json!({"file_path": "src/it's.txt"})),
            ("bash", json!({"command": "sleep 30", "timeout_ms": 1500})),
            ("read", json!({"file_path": "src"})),
        ],
    )
    .await;
    let text = |index: usize| out[index].0.as_str();
    assert_eq!(text(0), "(no output)");
    assert_eq!(text(1), "/tmp\nhi Ada\n[exit code 3]");
    assert_eq!(text(2), "     1\ta,b\n     2\t1,2\n");
    assert_eq!(text(5), "     2\t2\n     3\tthree\n");
    assert_eq!(text(6), "/workspace/src/it's.txt");
    assert_eq!(text(7), "/workspace/src/it's.txt:3:three");
    assert_eq!(text(8), "Nothing matches.");
    assert!(
        out[9].1 && text(9).contains("no file /workspace/missing.txt"),
        "{}",
        text(9)
    );
    assert!(out[10].1 && text(10).contains("old_string"), "{}", text(10));
    assert!(
        out[11].1 && text(11).contains("time was over"),
        "{}",
        text(11)
    );
    assert!(out[12].1 && text(12).contains("directory"), "{}", text(12));
    {
        let requests = stage.models.requests.lock().expect("no panic");
        let system = &requests[0].system;
        assert!(
            system.contains("- greet: Greets people (`/workspace/skills/greet/SKILL.md`)"),
            "{system}"
        );
        assert!(
            system.contains("`/mnt/session/uploads/data.csv` (text/csv, 8 bytes)"),
            "{system}"
        );
        assert!(
            requests.iter().all(|request| request.system == *system),
            "the prompt never changes"
        );
    }

    // the sandbox disappears: the model hears of it, and the next call gets a new one
    let state = db
        .sandbox(&session.id)
        .await
        .expect("read")
        .expect("a sandbox");
    let removed = tokio::process::Command::new("docker")
        .args(["rm", "-f", &state.id])
        .output()
        .await
        .expect("docker runs");
    assert!(removed.status.success());
    let lost = run(&stage, &session, &[("bash", json!({"command": "ls src"}))]).await;
    assert!(
        lost[0].1 && lost[0].0.contains("sandbox was lost"),
        "{lost:?}"
    );
    let again = run(
        &stage,
        &session,
        &[("bash", json!({"command": "ls /workspace/skills"}))],
    )
    .await;
    assert_eq!(again[0].0, "greet");
    stage
        .engine
        .delete_session(&session.id)
        .await
        .expect("deleted");
}

#[tokio::test]
async fn memory_is_shared_between_sessions() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let db = &stage.test_db.db;
    let space = stage.test_db.space().await;
    let notes = db
        .create_memory_store(&space, "notes", Some("What we know"))
        .await
        .expect("a store");
    let rules = db
        .create_memory_store(&space, "rules", None)
        .await
        .expect("a store");
    for (store, path, content) in [
        (&notes, "log.md", "a\nb\nc\nd\ne\n"),
        (&notes, "deep/er/a b.md", "spaces"),
        (&rules, "rule.md", "fixed"),
    ] {
        db.write_memory(
            &store.id,
            path,
            content,
            Expected::Absent,
            &MemoryActor::Import,
        )
        .await
        .expect("written");
    }
    let empty = db
        .create_memory_store(&space, "empty", None)
        .await
        .expect("a store");
    let resources = json!({"resources": [
        {"type": "memory_store", "memory_store_id": empty.id},
        {"type": "memory_store", "memory_store_id": notes.id},
        {"type": "memory_store", "memory_store_id": rules.id, "access": "read_only"},
    ]});
    let deployment = stage
        .deploy(
            json!({"name": "a", "model": {"id": "big"}, "tools": toolset()}),
            resources,
        )
        .await;
    let one = stage.begin(&deployment, "Hello").await;
    let two = stage.begin(&deployment, "Hello").await;
    stage.idle(&one).await;
    stage.idle(&two).await;
    let content = async |path: &str| {
        let memory = db.memory(&notes.id, path).await.expect("read");
        memory.and_then(|memory| memory.content)
    };
    let bash = |command: &str| ("bash", json!({"command": command}));

    let seen = run(
        &stage,
        &one,
        &[bash(
            "cd /mnt/memory && ls -A empty && cat notes/log.md 'notes/deep/er/a b.md' rules/rule.md",
        )],
    )
    .await;
    assert_eq!(seen[0].0, "a\nb\nc\nd\ne\nspacesfixed");
    run(&stage, &two, &[bash("true")]).await;

    // new, changed and deleted files reach the store and the other session
    let changed = run(
        &stage,
        &one,
        &[
            (
                "write",
                json!({"file_path": "/mnt/memory/notes/new.md", "content": "new"}),
            ),
            bash(
                "rm '/mnt/memory/notes/deep/er/a b.md'; sed -i 's/^a$/A/' /mnt/memory/notes/log.md",
            ),
        ],
    )
    .await;
    assert!(
        !changed[1].0.contains("[switchboard:memory]"),
        "{changed:?}"
    );
    assert_eq!(content("new.md").await.as_deref(), Some("new"));
    assert_eq!(content("deep/er/a b.md").await, None);
    let listed = run(
        &stage,
        &two,
        &[bash(
            "cd /mnt/memory && find notes -type f | sort && head -1 notes/log.md",
        )],
    )
    .await;
    assert_eq!(listed[0].0, "notes/log.md\nnotes/new.md\nA");

    // a change by someone else while a command runs: different lines are merged, the same line is a conflict
    let store = async |expected: &str, text: &str| {
        let hash = switchboard_core::memory::content_hash(expected);
        let written = db
            .write_memory(
                &notes.id,
                "log.md",
                text,
                Expected::Hash(&hash),
                &MemoryActor::Import,
            )
            .await
            .expect("written");
        assert_eq!(written, Written::Done);
    };
    let slow = |edit: &str| {
        format!(
            "> bash {}",
            json!({"command": format!("sleep 4; sed -i '{edit}' /mnt/memory/notes/log.md")})
        )
    };
    let before = results(&stage, &one).await.len();
    stage.say(&one, &slow("s/^A$/mine/")).await;
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    store("A\nb\nc\nd\ne\n", "A\nb\nc\nd\ntheirs\n").await;
    let merged = wait_result(&stage, &one, before).await;
    assert!(merged.contains("both changes are in it"), "{merged}");
    assert_eq!(
        content("log.md").await.as_deref(),
        Some("mine\nb\nc\nd\ntheirs\n")
    );

    stage.say(&one, &slow("s/^theirs$/my last/")).await;
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    store("mine\nb\nc\nd\ntheirs\n", "mine\nb\nc\nd\ntheir last\n").await;
    let conflict = wait_result(&stage, &one, before + 1).await;
    assert!(
        conflict.contains("/tmp/memory-conflicts/notes/log.md"),
        "{conflict}"
    );
    let both = run(
        &stage,
        &one,
        &[bash(
            "tail -n 1 /mnt/memory/notes/log.md /tmp/memory-conflicts/notes/log.md -q",
        )],
    )
    .await;
    assert_eq!(both[0].0, "their last\nmy last");

    // what cannot be stored is named, what must not be changed is restored
    let refused = run(
        &stage,
        &one,
        &[
            bash("echo broken > /mnt/memory/rules/rule.md; rm -f /mnt/memory/rules/x; echo y > /mnt/memory/rules/y"),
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
    let rule = db
        .memory(&rules.id, "rule.md")
        .await
        .expect("read")
        .expect("there");
    assert_eq!(rule.content.as_deref(), Some("fixed"));
    for session in [&one, &two] {
        stage
            .engine
            .delete_session(&session.id)
            .await
            .expect("deleted");
    }
}

async fn wait_result(stage: &Stage, session: &Session, index: usize) -> String {
    for _ in 0..300 {
        if let Some((text, _)) = results(stage, session).await.get(index) {
            stage.idle(session).await;
            return text.clone();
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("there is no result {index}");
}

#[tokio::test]
async fn a_file_in_a_message_reaches_the_model() {
    let stage = Stage::new(|request| says(&format!("{:?}", request.messages[0].content[0]))).await;
    stage.start();
    let file = stage
        .engine
        .put_file("notes.txt", "text/plain", b"written down".to_vec())
        .await
        .expect("a file");
    let document = json!({"type": "document", "source": {"type": "file", "file_id": file}, "title": "notes.txt"});
    let document: ContentBlock = serde_json::from_value(document).expect("a document");
    let deployment = stage
        .deploy(
            json!({"name": "a", "model": {"id": "big"}}),
            json!({"initial_message": [document]}),
        )
        .await;
    let session = stage.begin(&deployment, "Read it").await;
    stage.idle(&session).await;
    let messages = stage.messages(&session).await;
    assert!(messages[0].contains("written down"), "{messages:?}");
}

#[tokio::test]
async fn parallel_tool_calls_leave_the_memory_alone() {
    let stage = Stage::new(|request| {
        if latest(request) == "Go" {
            let work = json!({"prompt": "work"});
            return calls(&[("start_subagent", work.clone()), ("start_subagent", work)]);
        }
        if request.system.contains("You are a subagent") && request.messages.len() < 12 {
            return calls(&[("bash", json!({"command": "true"}))]);
        }
        says("done")
    })
    .await;
    stage.start();
    let db = &stage.test_db.db;
    let space = stage.test_db.space().await;
    let notes = db
        .create_memory_store(&space, "notes", None)
        .await
        .expect("a store");
    for number in 0..40 {
        let content = format!("{number}\n").repeat(3_000);
        db.write_memory(
            &notes.id,
            &format!("{number}.md"),
            &content,
            Expected::Absent,
            &MemoryActor::Import,
        )
        .await
        .expect("written");
    }
    let deployment = stage
        .deploy(
            json!({
                "name": "a", "model": {"id": "big"}, "tools": toolset(),
                "multiagent": {"inline_subagents": true},
            }),
            json!({"resources": [{"type": "memory_store", "memory_store_id": notes.id}]}),
        )
        .await;
    let session = stage.begin(&deployment, "Go").await;
    assert_eq!(stage.idle(&session).await, StopReason::EndTurn);
    for number in 0..40 {
        let versions = db
            .memory_versions(&notes.id, &format!("{number}.md"), 10)
            .await
            .expect("read");
        assert_eq!(versions.len(), 1, "nobody changed {number}.md");
    }
    stage
        .engine
        .delete_session(&session.id)
        .await
        .expect("deleted");
}

#[tokio::test]
async fn the_agent_learns_that_a_memory_store_has_moved() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let db = &stage.test_db.db;
    let space = stage.test_db.space().await;
    let notes = db
        .create_memory_store(&space, "notes", None)
        .await
        .expect("a store");
    db.write_memory(
        &notes.id,
        "log.md",
        "one\n",
        Expected::Absent,
        &MemoryActor::Import,
    )
    .await
    .expect("written");
    let deployment = stage
        .deploy(
            json!({"name": "a", "model": {"id": "big"}, "tools": toolset()}),
            json!({"resources": [{"type": "memory_store", "memory_store_id": notes.id}]}),
        )
        .await;
    let session = stage.begin(&deployment, "hello").await;
    stage.idle(&session).await;
    let bash = |command: &str| ("bash", json!({"command": command}));
    let seen = run(&stage, &session, &[bash("cat /mnt/memory/notes/log.md")]).await;
    assert_eq!(seen[0].0, "one");

    db.update_memory_store(&notes.id, "journal", None)
        .await
        .expect("renamed");
    let lost = run(
        &stage,
        &session,
        &[
            bash("cat /mnt/memory/journal/log.md; ls /mnt/memory/notes; echo two > /mnt/memory/notes/log.md"),
            bash("true"),
        ],
    )
    .await;
    assert!(lost[0].0.starts_with("one\n"), "{lost:?}");
    assert!(
        lost[0].0.contains(
            "/mnt/memory/notes/log.md is NOT saved: no memory store has this directory. The stores are in \
             /mnt/memory/journal."
        ),
        "{lost:?}"
    );
    assert_eq!(
        lost.iter()
            .filter(|(text, _)| text.contains("NOT saved"))
            .count(),
        1,
        "{lost:?}"
    );
    stage
        .engine
        .delete_session(&session.id)
        .await
        .expect("deleted");
}

#[tokio::test]
async fn a_file_that_is_no_image_is_not_shown_as_one() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let deployment = stage
        .deploy(
            json!({"name": "a", "model": {"id": "big"}, "tools": toolset()}),
            json!({}),
        )
        .await;
    let session = stage.begin(&deployment, "hello").await;
    stage.idle(&session).await;
    let command = "echo '<html>404</html>' > logo.png; truncate -s 3G large.pdf";
    let results = run(
        &stage,
        &session,
        &[
            ("bash", json!({"command": command})),
            ("read", json!({"file_path": "logo.png"})),
            ("read", json!({"file_path": "large.pdf"})),
        ],
    )
    .await;
    assert!(results[1].1 && results[1].0.contains("is not an image"));
    assert!(
        results[2].1 && results[2].0.contains("more than"),
        "{results:?}"
    );
    stage
        .engine
        .delete_session(&session.id)
        .await
        .expect("deleted");
}
