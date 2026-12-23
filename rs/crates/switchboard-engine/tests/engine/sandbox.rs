//! The built-in tools, skills and files in real sandboxes.

use serde_json::{Value, json};
use switchboard_core::{
    event::EventBody, message::NewMessage, service::AgentService, skill::SkillFile,
};

use crate::common::{Stage, from_person, latest_raw, obedient, says};

fn skill(name: &str) -> [SkillFile; 2] {
    let head = format!("---\nname: {name}\ndescription: Greets people\n---\nSay hi.");
    [
        SkillFile {
            path: "SKILL.md".into(),
            content: head.into_bytes(),
        },
        SkillFile {
            path: "bin/greet.sh".into(),
            content: b"#!/bin/bash\necho \"hi $1\"".to_vec(),
        },
    ]
}

fn bash(command: &str) -> (&'static str, Value) {
    ("bash", json!({"command": command}))
}

#[tokio::test]
async fn the_tools_work_on_files_and_skills() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let greet = stage
        .db
        .create_skill(&stage.space_id, &skill("greet"))
        .await;
    let greet = greet.expect("a skill").id;
    let lead = stage
        .profession("lead", json!({"skill_ids": [greet]}))
        .await;
    let agent = stage.begin(&lead, "Hello").await;
    let out = stage
        .run(
            &agent,
            &[
                bash("cd /tmp && export NAME=Ada"),
                bash("pwd; /workspace/skills/greet/bin/greet.sh $NAME; exit 3"),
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
    assert_eq!(text(4), "     2\t2\n     3\tthree\n");
    assert_eq!(text(5), "/workspace/src/it's.txt");
    assert_eq!(text(6), "/workspace/src/it's.txt:3:three");
    assert_eq!(text(7), "Nothing matches.");
    for (index, words) in [
        (8, "no file /workspace/missing.txt"),
        (9, "old_string"),
        (10, "time was over"),
        (11, "directory"),
    ] {
        assert!(
            out[index].1 && text(index).contains(words),
            "{}",
            text(index)
        );
    }
    let requests = stage.models.requests();
    let system = &requests[0].system;
    let line = format!("- greet (`{greet}`): Greets people (`/workspace/skills/greet/SKILL.md`)");
    assert!(system.contains(&line), "{system}");
    assert!(
        requests.iter().all(|request| request.system == *system),
        "the prompt does not change by itself"
    );
}

#[tokio::test]
async fn long_files_are_read_to_the_end() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let agent = stage.lead("Hello").await;
    let files = "seq 2001 | head -c -1 > lines; \
                 { head -c 150000 /dev/zero | tr '\\0' x; echo; echo end; } > wide; \
                 { head -c 98985 /dev/zero | tr '\\0' x; echo; echo end; } > full";
    let read = |path: &str, first: i64| {
        let input = json!({"file_path": path, "view_range": [first, -1]});
        ("read", input)
    };
    let out = stage
        .run(
            &agent,
            &[
                bash(files),
                read("lines", 1),
                read("lines", 2001),
                read("lines", 2002),
                read("wide", 1),
                read("wide", 2),
                read("full", 1),
                read("full", 2),
            ],
        )
        .await;
    let text = |index: usize| out[index].0.as_str();
    assert!(text(1).ends_with(
        "  2000\t2000\n\n[lines 1 to 2000 of 2001; read the next ones with view_range]"
    ));
    assert_eq!(text(2), "  2001\t2001\n");
    assert!(
        text(3).ends_with("has no line 2002: it has 2001 lines."),
        "{}",
        text(3)
    );
    assert!(text(4).contains("x\n\n[line 1 is longer and cut here;"));
    assert!(text(4).contains("[lines 1 to 1 of 2;"));
    assert!(text(6).ends_with("x\n\n[lines 1 to 1 of 2; read the next ones with view_range]"));
    assert_eq!([text(5), text(7)], ["     2\tend\n"; 2]);
}

#[tokio::test]
async fn searches_leave_git_out_and_failed_downloads_leave_nothing() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let agent = stage.lead("Hello").await;
    let server = "import socket; s = socket.socket(); s.bind(('127.0.0.1', 8099)); s.listen(); c = s.accept()[0]; \
                  c.recv(9999); c.sendall(b'HTTP/1.1 200 OK\\r\\nContent-Length: 99\\r\\n\\r\\nhalf'); c.close()";
    let prepare = format!(
        "mkdir -p '/tmp/a|b&c/.git' && cd '/tmp/a|b&c' && echo hit | tee .git/x.md > y.md; \
         nohup python3 -c \"{server}\" > /dev/null 2>&1 & sleep 1"
    );
    let out = stage
        .run(
            &agent,
            &[
                bash(&prepare),
                ("glob", json!({"pattern": "**/*.md", "path": "/tmp/a|b&c"})),
                (
                    "grep",
                    json!({"pattern": "hit", "glob": "**", "path": "/tmp/a|b&c"}),
                ),
                ("web_fetch", json!({"url": "http://127.0.0.1:8099/"})),
                bash("ls /tmp/web-fetch-* 2>/dev/null; echo none"),
            ],
        )
        .await;
    assert_eq!(out[1].0, "/tmp/a|b&c/y.md");
    assert_eq!(out[2].0, "/tmp/a|b&c/y.md:1:hit");
    assert!(
        out[3].1 && out[3].0.contains("could not be loaded"),
        "{out:?}"
    );
    assert_eq!(out[4].0, "none");
}

#[tokio::test]
async fn a_lost_sandbox_is_replaced_and_the_agent_told() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let greet = stage
        .db
        .create_skill(&stage.space_id, &skill("greet"))
        .await;
    let greet = greet.expect("a skill").id;
    let lead = stage
        .profession("lead", json!({"skill_ids": [greet]}))
        .await;
    let agent = stage.begin(&lead, "Hello").await;
    let file = stage.engine.put_file("a.csv", "text/csv", b"a,b\n").await;
    let file = file.expect("stored");
    let message = NewMessage {
        file_ids: vec![file.id.clone()],
        ..from_person("Here")
    };
    stage.engine.send(&agent.id, message).await.expect("sent");
    let path = format!("/mnt/files/{}/a.csv", file.id);
    let read = stage
        .run(&agent, &[bash(&format!("cat {path}; echo mine > own"))])
        .await;
    assert_eq!(read[0].0, "a,b");

    let [container] = stage.containers().await.try_into().expect("one sandbox");
    let removed = tokio::process::Command::new("docker")
        .args(["rm", "-f", &container])
        .output()
        .await
        .expect("docker runs");
    assert!(removed.status.success());
    let lost = stage.run(&agent, &[bash("ls")]).await;
    assert!(
        lost[0].1 && lost[0].0.contains("sandbox was lost"),
        "{lost:?}"
    );
    let again = stage
        .run(&agent, &[bash(&format!("ls; ls skills; cat {path}"))])
        .await;
    assert_eq!(again[0].0, "skills\ngreet\na,b");
    let told = stage.changes(&agent).await.concat();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].starts_with("Your sandbox was replaced"), "{told:?}");
}

#[tokio::test]
async fn files_come_with_messages_and_go_to_people() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let agent = stage.lead("Hello").await;
    let image = b"\x89PNG\r\n\x1a\nimage".to_vec();
    let mut file_ids = Vec::new();
    for (name, media_type, content) in [
        ("data.csv", "text/csv", b"a,b\n1,2\n".to_vec()),
        ("[teams] it's $(id).png", "image/png", image),
    ] {
        let stored = stage.engine.put_file(name, media_type, &content).await;
        file_ids.push(stored.expect("stored").id);
    }
    let message = NewMessage {
        file_ids: file_ids.clone(),
        ..from_person("")
    };
    stage.engine.send(&agent.id, message).await.expect("sent");
    stage.hears(&agent, "[switchboard:files]").await;
    stage.rests(&agent).await;
    let requests = stage.models.requests();
    let read = latest_raw(requests.last().expect("a request"));
    let data = format!("/mnt/files/{}/data.csv", file_ids[0]);
    assert!(
        read.contains(&format!("- {data} (text/csv, 8 bytes)")),
        "{read}"
    );
    let image = format!("/mnt/files/{}/_teams_ it_s _(id).png", file_ids[1]);
    assert!(read.contains(&image), "{read}");
    assert!(read.contains("Image { source: Base64"), "{read}");

    let out = stage
        .run(
            &agent,
            &[
                bash(&format!("tr , ';' < {data} > out.csv; wc -c < '{image}'")),
                ("share_file", json!({"file_path": "out.csv"})),
                ("share_file", json!({"file_path": "none.csv"})),
            ],
        )
        .await;
    assert_eq!(out[0].0, "13");
    assert!(!out[1].1 && out[2].1, "{out:?}");
    let EventBody::AgentFile { file } = stage.wait_for(&agent, "agent.file").await.body else {
        panic!("a file");
    };
    let (shared, content) = stage
        .engine
        .file(&file.id)
        .await
        .expect("read")
        .expect("there");
    assert_eq!(
        (shared.name.as_str(), content.as_slice()),
        ("out.csv", b"a;b\n1;2\n".as_slice())
    );
}

#[tokio::test]
async fn an_agent_without_a_sandbox_reads_texts_in_the_message() {
    let stage = Stage::new(|request| says(&latest_raw(request))).await;
    stage.start();
    let bare = json!({"tools": {"defaults": {"enabled": false}}});
    let bare = stage.environment("bare", bare).await;
    let bare = stage
        .profession("bare", json!({"environment_id": bare}))
        .await;
    let agent = stage.begin(&bare, "Hello").await;
    let mut file_ids = Vec::new();
    for (name, media_type) in [("notes.txt", "text/plain"), ("a.zip", "application/zip")] {
        let stored = stage
            .engine
            .put_file(name, media_type, b"[teams] written down")
            .await;
        file_ids.push(stored.expect("stored").id);
    }
    let message = NewMessage {
        file_ids,
        ..from_person("Read it")
    };
    stage.engine.send(&agent.id, message).await.expect("sent");
    let text = stage.hears(&agent, "written down").await;
    assert!(!text.contains("[teams]"), "{text}");
    assert!(
        text.contains("The file \"a.zip\" came along, but you cannot open it"),
        "{text}"
    );
    let requests = stage.models.requests();
    assert!(requests[0].tools.iter().all(|tool| tool.name != "bash"));
    assert!(!requests[0].system.contains("# Your sandbox"));
}

#[tokio::test]
async fn a_file_that_is_no_image_is_not_shown_as_one() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let agent = stage.lead("Hello").await;
    let results = stage
        .run(
            &agent,
            &[
                bash("echo '<html>404</html>' > logo.png; truncate -s 3G large.pdf"),
                ("read", json!({"file_path": "logo.png"})),
                ("read", json!({"file_path": "large.pdf"})),
            ],
        )
        .await;
    assert!(
        results[1].1 && results[1].0.contains("is not an image"),
        "{results:?}"
    );
    assert!(
        results[2].1 && results[2].0.contains("more than"),
        "{results:?}"
    );
}
