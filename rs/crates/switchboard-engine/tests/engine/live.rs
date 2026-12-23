//! Changes of the setup reach agents at work, and nothing changes for them without one.

use serde_json::{Value, json};
use switchboard_core::{agent::BlockKind, skill::SkillFile};

use crate::common::{Stage, calls, latest, latest_raw, obedient, says};

fn skill(name: &str, text: &str) -> [SkillFile; 1] {
    let head = format!("---\nname: {name}\ndescription: Does {name}\n---\n{text}");
    [SkillFile {
        path: "SKILL.md".into(),
        content: head.into_bytes(),
    }]
}

async fn read_skill(stage: &Stage, agent: &switchboard_core::agent::Agent, name: &str) -> String {
    let command =
        format!("tail -n 1 /workspace/skills/{name}/SKILL.md 2>&1; echo; ls /workspace/skills");
    stage.call(agent, "bash", json!({"command": command})).await
}

#[tokio::test]
async fn skills_come_and_go_while_the_agent_works() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let (space, db) = (&stage.space_id, &stage.db);
    let one = db
        .create_skill(space, &skill("one", "first"))
        .await
        .expect("a skill");
    let two = db
        .create_skill(space, &skill("two", "second"))
        .await
        .expect("a skill");
    let lead = stage
        .profession("lead", json!({"skill_ids": [one.id]}))
        .await;
    let agent = stage.begin(&lead, "Hello").await;
    assert_eq!(read_skill(&stage, &agent, "one").await, "first\none");

    let changed = db.update_skill(&one.id, 1, &skill("one", "newer")).await;
    changed.expect("changed");
    stage
        .change_profession(&lead.id, json!({"skill_ids": [one.id, two.id]}))
        .await;
    assert_eq!(read_skill(&stage, &agent, "one").await, "newer\none\ntwo");
    stage
        .change_profession(&lead.id, json!({"skill_ids": [two.id]}))
        .await;
    assert_eq!(read_skill(&stage, &agent, "two").await, "second\ntwo");

    assert_eq!(
        stage.changes(&agent).await,
        [
            vec![
                "The skill \"one\" was changed; read /workspace/skills/one/SKILL.md again before you use it.",
                "New skill: \"two\" (/workspace/skills/two/SKILL.md).",
            ],
            vec!["The skill \"one\" was taken away."],
        ]
    );
}

#[tokio::test]
async fn a_change_applies_between_two_steps_of_a_turn() {
    let stage = Stage::new(|request| match latest(request).as_str() {
        "Go" => calls(&[("bash", json!({"command": "sleep 3; echo done"}))]),
        text => says(text),
    })
    .await;
    stage.start();
    let environment = stage.environment("changing", json!({})).await;
    let spec = json!({"environment_id": environment, "system": "Old."});
    let lead = stage.profession("lead", spec).await;
    let agent = stage.begin(&lead, "Go").await;
    stage.wait_for(&agent, "call.started").await;
    let rules = json!({"tools": {"tools": [
        {"name": "bash", "permission": "always_ask"}, {"name": "web_fetch", "enabled": false},
    ]}});
    stage.change_environment(&environment, rules).await;
    let change = json!({"system": "New.", "model": {"id": "free", "effort": "high"}});
    stage.change_profession(&lead.id, change).await;
    stage.rests(&agent).await;
    let requests = stage.models.requests();
    let (first, second) = (&requests[0], &requests[1]);
    assert!(first.system.starts_with("Old.") && second.system.starts_with("New."));
    assert_eq!(
        (first.model.as_str(), second.model.as_str()),
        ("big", "free")
    );
    let read = latest_raw(second);
    let expected = "[switchboard:setup-changed]\n- Your model is now \"free\", effort: high.\n- Your instructions were \
                    changed; what you see now counts.\n- Tools you do not have any more: web_fetch.\n- Calls that a \
                    person has to allow now: bash.";
    assert_eq!(read, format!("done\n{expected}"));
    let has = |request: &switchboard_core::model::ModelRequest, name: &str| {
        request.tools.iter().any(|tool| tool.name == name)
    };
    assert!(has(first, "web_fetch") && !has(second, "web_fetch"));
}

#[tokio::test]
async fn a_call_of_a_tool_that_is_gone_says_so() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let environment = stage.environment("changing", json!({})).await;
    let lead = stage
        .profession("lead", json!({"environment_id": environment}))
        .await;
    let agent = stage.begin(&lead, "Hello").await;
    stage.rests(&agent).await;
    let off = json!({"tools": {"tools": [{"name": "bash", "enabled": false}]}});
    stage.change_environment(&environment, off).await;
    let out = stage
        .run(&agent, &[("bash", json!({"command": "true"}))])
        .await;
    assert!(out[0].1, "{out:?}");
    assert!(
        stage.containers().await.is_empty(),
        "nothing was carried out"
    );
}

#[tokio::test]
async fn what_comes_down_the_chain_is_read_anew() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let lead = stage.profession("lead", json!({"system": "Old."})).await;
    let agent = stage.begin(&lead, "Hello").await;
    let extend = json!({"mode": "extend", "text": "Read logs."});
    let task: Value = json!({"name": "helper", "task": "Hello", "system": extend});
    stage.call(&agent, "start_agent", task).await;
    let helper = stage.named(&agent, "helper").await;
    stage.crew_rests(&agent).await;
    stage
        .change_profession(&lead.id, json!({"system": "New."}))
        .await;
    stage.say(&helper, "Again").await;
    stage.hears(&helper, "Your instructions were changed").await;
    let requests = stage.models.requests();
    let system = &requests.last().expect("a request").system;
    assert!(system.starts_with("New.\n\nRead logs.\n\n"), "{system}");
}

#[tokio::test]
async fn a_setup_that_cannot_be_used_blocks_the_agent() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let agent = stage.lead("Hello").await;
    stage.rests(&agent).await;
    let pool = stage.db.pool();
    // the database does not let this happen by itself
    sqlx::query(
        "update profession_versions set spec = jsonb_set(spec, '{environment_id}', '\"env_gone\"')",
    )
    .execute(pool)
    .await
    .expect("broken");
    stage.say(&agent, "Again").await;
    assert_eq!(stage.is_blocked(&agent).await, BlockKind::SetupInvalid);
}
