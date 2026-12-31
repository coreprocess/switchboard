//! A sandbox whose disk fills up, and the ways out of a full one. No disk is filled: the sandbox is told how full
//! it is.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use serde_json::{Value, json};
use switchboard_core::{
    event::{EventBody, ProblemKind},
    sandbox::{ExecOutput, SandboxError, SandboxProvider, SandboxRecord, SandboxSpec},
    skill::SkillFile,
};
use switchboard_engine::EngineConfig;
use switchboard_sandbox::docker::DockerSandboxes;

use crate::common::{Stage, obedient};

/// Docker whose first sandbox takes no file while it is told so, as one with a full disk.
struct Tight {
    docker: DockerSandboxes,
    takes_no_file: Arc<AtomicBool>,
    first: Mutex<Option<String>>,
}

#[async_trait]
impl SandboxProvider for Tight {
    fn supports_egress_hook(&self) -> bool {
        self.docker.supports_egress_hook()
    }

    async fn create(&self, spec: &SandboxSpec) -> Result<String, SandboxError> {
        let id = self.docker.create(spec).await?;
        let mut first = self.first.lock().expect("no panic");
        first.get_or_insert_with(|| id.clone());
        Ok(id)
    }

    async fn set_network(&self, id: &str, spec: &SandboxSpec) -> Result<(), SandboxError> {
        self.docker.set_network(id, spec).await
    }

    async fn ensure_running(&self, id: &str) -> Result<(), SandboxError> {
        self.docker.ensure_running(id).await
    }

    async fn exec(
        &self,
        id: &str,
        command: &str,
        timeout: Duration,
    ) -> Result<ExecOutput, SandboxError> {
        self.docker.exec(id, command, timeout).await
    }

    async fn read_file(&self, id: &str, path: &str, limit: usize) -> Result<Vec<u8>, SandboxError> {
        self.docker.read_file(id, path, limit).await
    }

    async fn write_file(&self, id: &str, path: &str, content: &[u8]) -> Result<(), SandboxError> {
        let is_first = self.first.lock().expect("no panic").as_deref() == Some(id);
        if is_first && self.takes_no_file.load(Ordering::SeqCst) {
            return Err(SandboxError::Failed("no space left on device".to_owned()));
        }
        self.docker.write_file(id, path, content).await
    }

    async fn delete(&self, id: &str) -> Result<(), SandboxError> {
        self.docker.delete(id).await
    }

    async fn list(&self) -> Result<Vec<SandboxRecord>, SandboxError> {
        self.docker.list().await
    }
}

fn bash(command: &str) -> (&'static str, Value) {
    ("bash", json!({"command": command}))
}

/// Has the sandbox say from now on that so many of the 5242880 blocks of its disk are free.
fn tell(free_blocks: u32) -> [(&'static str, Value); 2] {
    let program = format!(
        "#!/bin/bash\nfor word; do [ \"$word\" = -f ] && echo '4096 5242880 {free_blocks} 1310720 900000' && exit; \
         done\nexec /usr/bin/stat.real \"$@\"\n"
    );
    let install = "chmod +x /tmp/fake-stat && mv /usr/bin/stat /usr/bin/stat.real && mv /tmp/fake-stat /usr/bin/stat";
    [
        (
            "write",
            json!({"file_path": "/tmp/fake-stat", "content": program}),
        ),
        bash(install),
    ]
}

fn skill(greeting: &str) -> [SkillFile; 2] {
    let script = format!("#!/bin/bash\necho \"{greeting} $1\"");
    [
        SkillFile {
            path: "SKILL.md".into(),
            content: b"---\nname: greet\ndescription: Greets people\n---\nSay hi.".to_vec(),
        },
        SkillFile {
            path: "bin/greet.sh".into(),
            content: script.into_bytes(),
        },
    ]
}

fn problems(log: &[EventBody], of: ProblemKind) -> Vec<&str> {
    log.iter()
        .filter_map(|body| match body {
            EventBody::Problem { kind, message, .. } if *kind == of => Some(message.as_str()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn an_agent_hears_when_its_disk_fills_up() {
    let stage = Stage::new(obedient).await;
    stage.start();
    let agent = stage.lead("Hello").await;
    // 3 of 20 GiB are free
    let told = stage.run(&agent, &tell(786_432)).await;
    let warning = "\n[switchboard:sandbox] The disk of your sandbox is filling up: 85 % of its space and 31 % of its \
                   inodes are in use.";
    assert!(told[1].0.contains(warning), "{told:?}");
    let out = stage.run(&agent, &[bash("echo fine; exit 2")]).await;
    assert!(!out[0].1, "{out:?}");
    assert!(out[0].0.starts_with("fine\n[exit code 2]\n"), "{out:?}");
    assert!(out[0].0.contains(warning), "{out:?}");
    assert!(out[0].0.contains("`replace_sandbox`"), "{out:?}");

    let room = bash("mv -f /usr/bin/stat.real /usr/bin/stat");
    let out = stage.run(&agent, &[room, bash("echo fine")]).await;
    assert_eq!(out[1].0, "fine");
}

#[tokio::test]
async fn on_a_full_disk_commands_run_all_the_same_and_the_agent_gets_a_new_sandbox() {
    let takes_no_file = Arc::new(AtomicBool::new(false));
    let tight = takes_no_file.clone();
    let stage = Stage::with_sandboxes(EngineConfig::default(), obedient, move |docker| {
        Arc::new(Tight {
            docker,
            takes_no_file: tight,
            first: Mutex::default(),
        })
    })
    .await;
    stage.start();
    let greet = stage.db.create_skill(&stage.space_id, &skill("hi")).await;
    let greet = greet.expect("a skill");
    let lead = stage
        .profession("lead", json!({"skill_ids": [greet.id]}))
        .await;
    let agent = stage.begin(&lead, "Hello").await;
    stage
        .run(&agent, &[bash("echo mine > own; export KEPT=yes")])
        .await;
    let [first] = stage.containers().await.try_into().expect("one sandbox");

    // the shell finds the disk full: the command runs without the files of the shell, and the agent is told
    stage.run(&agent, &tell(10)).await;
    let see = "echo \"kept: ${KEPT-no}\"; cat own; skills/greet/bin/greet.sh Ada; exit 4";
    let out = stage.run(&agent, &[bash(see)]).await;
    let limited = "\n[switchboard:sandbox] The disk of your sandbox is full (99 % of its space and 31 % of its inodes \
                   are in use), so this command ran in a limited way: for at most 30 seconds, ";
    assert!(!out[0].1, "{out:?}");
    assert!(
        out[0]
            .0
            .starts_with("kept: no\nmine\nhi Ada\n[exit code 4]\n"),
        "{out:?}"
    );
    assert!(out[0].0.contains(limited), "{out:?}");

    // a skill changed, and the sandbox takes no file: nothing can be prepared, but a command still runs
    takes_no_file.store(true, Ordering::SeqCst);
    let changed = stage
        .db
        .update_skill(&greet.id, greet.latest_version, &skill("hello"))
        .await;
    changed.expect("a new version");
    let read = ("read", json!({"file_path": "own"}));
    let slow = json!({"command": "echo before; sleep 300", "timeout_ms": 2000});
    let out = stage.run(&agent, &[read, bash(see), ("bash", slow)]).await;
    assert!(out[0].1, "{out:?}");
    assert!(
        out[0]
            .0
            .starts_with("The call was not started: the sandbox failed: no space left on device"),
        "{out:?}"
    );
    assert!(
        out[0]
            .0
            .ends_with("`bash` with `replace_sandbox` gives you a new, empty one."),
        "{out:?}"
    );
    assert!(!out[1].1, "{out:?}");
    assert!(
        out[1]
            .0
            .starts_with("kept: no\nmine\nhi Ada\n[exit code 4]\n"),
        "the old skill is still there: {out:?}"
    );
    let unprepared = "\n[switchboard:sandbox] The disk of your sandbox is full (99 % of its space and 31 % of its \
                      inodes are in use), so the sandbox could not be prepared for this call (\"the sandbox \
                      failed: no space left on device.\"): skills, ";
    assert!(out[1].0.contains(unprepared), "{out:?}");
    assert!(out[1].0.contains("`replace_sandbox`"), "{out:?}");
    assert!(out[2].1, "{out:?}");
    assert!(
        out[2]
            .0
            .starts_with("before\n[stopped after 2 seconds: the time was over]"),
        "{out:?}"
    );
    assert_eq!(stage.containers().await, std::slice::from_ref(&first));

    // the way out that needs nothing of the old sandbox
    let again = json!({"command": "ls; skills/greet/bin/greet.sh Ada", "replace_sandbox": true});
    let out = stage.run(&agent, &[("bash", again)]).await;
    assert!(!out[0].1, "{out:?}");
    assert!(out[0].0.starts_with("skills\nhello Ada\n"), "{out:?}");
    assert!(
        out[0]
            .0
            .contains("\n[switchboard:sandbox] You have a new, empty sandbox, as you asked: "),
        "{out:?}"
    );
    let [second] = stage.containers().await.try_into().expect("one sandbox");
    assert_ne!(first, second);
    let log = stage.log(&agent).await;
    let replaced = problems(&log, ProblemKind::SandboxReplaced);
    assert_eq!(replaced.len(), 1, "{replaced:?}");
    assert!(replaced[0].contains("asked for a new one"), "{replaced:?}");
    assert!(!problems(&log, ProblemKind::SandboxFailed).is_empty());
}
