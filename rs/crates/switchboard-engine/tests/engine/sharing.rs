//! Several agents in one sandbox, and sandboxes of their own.

use serde_json::{Value, json};
use switchboard_core::{agent::Agent, event::EventBody};

use crate::common::{Stage, obedient};

fn bash(command: &str) -> (&'static str, Value) {
    ("bash", json!({"command": command}))
}

async fn start(stage: &Stage, by: &Agent, name: &str, extra: Value) -> Agent {
    let mut input = json!({"name": name, "task": "Hello"});
    for (key, value) in extra.as_object().expect("an object") {
        input[key] = value.clone();
    }
    let said = stage.call(by, "start_agent", input).await;
    assert!(said.contains("was started"), "{said}");
    let agent = stage.named(by, name).await;
    stage.rests(&agent).await;
    stage.rests(by).await;
    agent
}

#[tokio::test]
async fn subagents_share_the_sandbox_but_not_the_shell() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let lead = stage.lead("Hello").await;
    let one = start(&stage, &lead, "one", json!({})).await;
    let two = start(&stage, &lead, "two", json!({})).await;
    stage
        .call(
            &lead,
            "bash",
            json!({"command": "echo shared > note; export WHO=lead"}),
        )
        .await;
    let home = |agent: &Agent| format!("/workspace/agents/{}", agent.id);
    let runs = [&one, &two].map(|agent| {
        let stage = &stage;
        async move {
            let first = bash("pwd; echo \"who: $WHO\"; cat /workspace/note; cd /tmp");
            let second = bash("pwd; cat own.txt 2>&1");
            let file = json!({"file_path": "own.txt", "content": agent.name});
            let read = json!({"file_path": "own.txt"});
            stage
                .run(agent, &[first, second, ("write", file), ("read", read)])
                .await
        }
    });
    let outcomes = futures::future::join_all(runs).await;
    for (agent, out) in [&one, &two].into_iter().zip(&outcomes) {
        assert_eq!(out[0].0, format!("{}\nwho: \nshared", home(agent)));
        assert!(
            out[1].0.starts_with("/tmp\n"),
            "a shell of its own: {out:?}"
        );
        assert_eq!(out[3].0, format!("     1\t{}\n", agent.name));
    }
    assert_eq!(stage.containers().await.len(), 1);
    let seen = stage
        .call(
            &lead,
            "bash",
            json!({"command": "cat agents/*/own.txt | wc -c"}),
        )
        .await;
    assert_eq!(seen, "6");
}

#[tokio::test]
async fn an_own_sandbox_begins_empty_and_files_travel_with_messages() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let lead = stage.lead("Hello").await;
    stage
        .call(
            &lead,
            "bash",
            json!({"command": "echo secret > private; echo data > data.txt"}),
        )
        .await;
    let missing = json!({"name": "x", "task": "Hello", "sandbox": "own", "files": ["nothing.txt"]});
    let refused = stage.run(&lead, &[("start_agent", missing)]).await;
    assert!(
        refused[0].1 && refused[0].0.contains("/workspace/nothing.txt"),
        "{refused:?}"
    );

    let files = json!({"sandbox": "own", "files": ["data.txt"]});
    let own = start(&stage, &lead, "own", files).await;
    let find = "ls -A /workspace; cat /mnt/files/*/data.txt; echo back > back.txt";
    let out = stage.call(&own, "bash", json!({"command": find})).await;
    assert_eq!(out, "skills\ndata");
    assert_eq!(stage.containers().await.len(), 2);

    let back = json!({"agent": "lead", "text": "Done", "files": ["back.txt"]});
    let sent = stage.call(&own, "send_message", back).await;
    assert!(sent.starts_with("Sent."), "{sent}");
    let text = stage.hears(&lead, "back.txt").await;
    let path = text
        .split_whitespace()
        .find(|word| word.starts_with("/mnt/files/"));
    let command = format!("cat {}", path.expect("a path"));
    assert_eq!(
        stage.call(&lead, "bash", json!({"command": command})).await,
        "back"
    );

    // with the agent goes its sandbox
    stage
        .call(&lead, "delete_agent", json!({"agent": "own"}))
        .await;
    assert_eq!(stage.containers().await.len(), 1);
}

#[tokio::test]
async fn another_environment_makes_a_new_sandbox_when_nobody_works_in_the_old_one() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let lead = stage.lead("Hello").await;
    let one = start(&stage, &lead, "one", json!({})).await;
    stage
        .call(&lead, "bash", json!({"command": "echo old > note"}))
        .await;
    stage
        .call(&one, "bash", json!({"command": "echo old > note"}))
        .await;
    let [before] = stage.containers().await.try_into().expect("one sandbox");

    // hosts apply at once, without a new sandbox
    let limited = json!({"networking": {"type": "limited", "allowed_hosts": ["example.com"]}});
    stage
        .change_environment(&stage.environment_id, limited)
        .await;
    assert_eq!(
        stage
            .call(&lead, "bash", json!({"command": "cat note"}))
            .await,
        "old"
    );
    assert_eq!(stage.containers().await, std::slice::from_ref(&before));

    let sleep = json!({"command": "sleep 5; cat note"});
    stage.say(&one, &format!("> bash {sleep}")).await;
    stage.db.agent(&one.id).await.expect("read");
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let packages = json!({"packages": {"pip": []}, "networking": {"type": "unrestricted"}});
    stage
        .change_environment(&stage.environment_id, packages)
        .await;
    let elsewhere = stage.environment("elsewhere", json!({})).await;
    let profession = stage.agent(&lead.id).await.source;
    let switchboard_core::agent::Source::Profession { profession_id } = profession else {
        panic!("a profession");
    };
    stage
        .change_profession(&profession_id, json!({"environment_id": elsewhere}))
        .await;
    // one still works in it
    assert_eq!(
        stage
            .call(&lead, "bash", json!({"command": "cat note"}))
            .await,
        "old"
    );
    stage.rests(&one).await;
    stage.crew_rests(&lead).await;
    let out = stage.run(&lead, &[bash("cat note")]).await;
    assert!(out[0].0.contains("No such file"), "{out:?}");
    assert!(out[0].0.contains("[switchboard:sandbox]"), "{out:?}");
    let [after] = stage.containers().await.try_into().expect("one sandbox");
    assert_ne!(before, after);
    // the other one hears of it with its next message
    stage.say(&one, "Still there?").await;
    let text = stage.hears(&one, "Still there?").await;
    assert!(
        text.contains("- Your sandbox was replaced by a new one"),
        "{text}"
    );
    for agent in [&lead, &one] {
        let log = stage.log(agent).await;
        let replaced = log.iter().any(|body| {
            matches!(body, EventBody::Problem { message, .. } if message.contains("was replaced"))
        });
        assert!(replaced, "{}", agent.name);
    }
}

#[tokio::test]
async fn an_agent_that_asks_for_it_gets_a_new_sandbox_and_the_others_hear_of_it() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let lead = stage.lead("Hello").await;
    let one = start(&stage, &lead, "one", json!({})).await;
    stage
        .call(&lead, "bash", json!({"command": "echo old > note"}))
        .await;
    let seen = stage.call(&one, "bash", json!({"command": "cat ../../note"}));
    assert_eq!(seen.await, "old");
    let [before] = stage.containers().await.try_into().expect("one sandbox");

    let asked = json!({"command": "pwd; ls /workspace", "replace_sandbox": true});
    let out = stage.run(&one, &[("bash", asked)]).await;
    let home = format!("/workspace/agents/{}", one.id);
    assert!(
        out[0].0.starts_with(&format!(
            "{home}\nagents\nskills\n\n[switchboard:sandbox] You have a new, empty sandbox, as you asked: "
        )),
        "{out:?}"
    );
    let [after] = stage.containers().await.try_into().expect("one sandbox");
    assert_ne!(before, after);

    // the other one hears of it with its next message, and works in the new one
    stage.say(&lead, "Still there?").await;
    let text = stage.hears(&lead, "Still there?").await;
    assert!(
        text.contains("- Your sandbox was replaced by a new one"),
        "{text}"
    );
    let out = stage.run(&lead, &[bash("cat note; echo new > note")]).await;
    assert!(out[0].0.contains("No such file"), "{out:?}");
    assert!(!out[0].0.contains("[switchboard:sandbox]"), "{out:?}");
    assert_eq!(stage.containers().await, std::slice::from_ref(&after));
    for agent in [&lead, &one] {
        let log = stage.log(agent).await;
        let replaced = log.iter().any(|body| {
            matches!(body, EventBody::Problem { message, .. } if message.contains("asked for a new one"))
        });
        assert!(replaced, "{}", agent.name);
    }

    // without a command, and by whoever works in it
    let out = stage
        .run(&lead, &[("bash", json!({"replace_sandbox": true}))])
        .await;
    assert!(
        !out[0].1
            && out[0]
                .0
                .starts_with("The sandbox was replaced.\n\n[switchboard:sandbox]"),
        "{out:?}"
    );
    let [last] = stage.containers().await.try_into().expect("one sandbox");
    assert_ne!(after, last);
    let gone = stage.call(&one, "bash", json!({"command": "ls /workspace"}));
    assert_eq!(gone.await, "agents\nskills");
}
