//! Credentials for scripts: the sandbox sees placeholders, and what the environment says applies at once.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use serde_json::json;
use switchboard_core::{
    agent::Agent,
    credential::CredentialAuth,
    event::{EventBody, ProblemKind},
    sandbox::{
        EgressHook, ExecOutput, NetworkPolicy, SandboxError, SandboxProvider, SandboxRecord,
        SandboxSpec,
    },
};
use switchboard_db::credentials::Secret;
use switchboard_engine::EngineConfig;
use switchboard_sandbox::{docker::DockerSandboxes, hook::HookRequest};

use crate::common::{Stage, obedient};

pub type Seen = Arc<Mutex<Vec<SandboxSpec>>>;

/// Docker that says it had an egress hook, and notes what it is told about each sandbox.
struct Hooked {
    docker: DockerSandboxes,
    seen: Seen,
    /// The first sandbox is of no use: every command in it fails.
    first_is_broken: bool,
    first: Mutex<Option<String>>,
}

impl Hooked {
    fn new(docker: DockerSandboxes, seen: Seen, first_is_broken: bool) -> Self {
        Self {
            docker,
            seen,
            first_is_broken,
            first: Mutex::default(),
        }
    }
}

fn without_hook(spec: &SandboxSpec) -> SandboxSpec {
    SandboxSpec {
        hook: None,
        ..spec.clone()
    }
}

#[async_trait]
impl SandboxProvider for Hooked {
    fn supports_egress_hook(&self) -> bool {
        true
    }

    async fn create(&self, spec: &SandboxSpec) -> Result<String, SandboxError> {
        self.seen.lock().expect("no panic").push(spec.clone());
        let id = self.docker.create(&without_hook(spec)).await?;
        let mut first = self.first.lock().expect("no panic");
        first.get_or_insert_with(|| id.clone());
        Ok(id)
    }

    async fn set_network(&self, id: &str, spec: &SandboxSpec) -> Result<(), SandboxError> {
        self.seen.lock().expect("no panic").push(spec.clone());
        self.docker.set_network(id, &without_hook(spec)).await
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
        let is_first = self.first.lock().expect("no panic").as_deref() == Some(id);
        if self.first_is_broken && is_first {
            return Err(SandboxError::Failed("the disk is broken".to_owned()));
        }
        self.docker.exec(id, command, timeout).await
    }

    async fn read_file(&self, id: &str, path: &str, limit: usize) -> Result<Vec<u8>, SandboxError> {
        self.docker.read_file(id, path, limit).await
    }

    async fn write_file(&self, id: &str, path: &str, content: &[u8]) -> Result<(), SandboxError> {
        self.docker.write_file(id, path, content).await
    }

    async fn delete(&self, id: &str) -> Result<(), SandboxError> {
        self.docker.delete(id).await
    }

    async fn list(&self) -> Result<Vec<SandboxRecord>, SandboxError> {
        self.docker.list().await
    }
}

/// A pod whose sandboxes have an egress hook.
pub fn hooked() -> EngineConfig {
    EngineConfig {
        egress_hook_url: Some("https://switchboard.example.com/hooks/egress".to_owned()),
        ..EngineConfig::default()
    }
}

pub async fn stage(first_is_broken: bool) -> (Stage, Seen) {
    let seen = Seen::default();
    let config = hooked();
    let known = seen.clone();
    let stage = Stage::with_sandboxes(config, obedient, move |docker| {
        Arc::new(Hooked::new(docker, known, first_is_broken))
    })
    .await;
    (stage, seen)
}

async fn add_variable(stage: &Stage, name: &str, host: &str, secret: &str) -> String {
    let auth = CredentialAuth::EnvironmentVariable {
        secret_name: name.to_owned(),
        allowed_hosts: vec![host.to_owned()],
    };
    let token = Secret::Token {
        token: secret.to_owned(),
    };
    let environment = &stage.environment_id;
    let created = stage
        .db
        .create_credential(environment, name, &auth, Some(&token))
        .await;
    created.expect("a credential").id
}

/// What the header `x-key` of a request becomes on its way out; `None` when the hook does not know the sandbox.
async fn sent(stage: &Stage, hook: &EgressHook, host: &str, header: &str) -> Option<String> {
    let request: HookRequest = serde_json::from_value(json!({
        "apiVersion": "adc.egress.hook/v1", "sandboxId": "sandbox",
        "request": {"scheme": "https", "host": host, "headers": {"x-key": header}},
    }))
    .expect("a request");
    let answer = stage.engine.answer_hook(&hook.token, &request).await;
    let answer = serde_json::to_value(answer.expect("answered")?).expect("json");
    let changed = answer["decision"]["headers"][0]["value"].as_str();
    Some(changed.unwrap_or(header).to_owned())
}

pub async fn variable(stage: &Stage, agent: &Agent, name: &str) -> String {
    let command = format!("printenv {name} || echo none");
    stage.call(agent, "bash", json!({"command": command})).await
}

pub fn last(seen: &Seen) -> SandboxSpec {
    let seen = seen.lock().expect("no panic");
    seen.last().expect("a sandbox").clone()
}

#[tokio::test]
async fn no_secret_enters_a_sandbox_and_its_rights_follow_the_environment() {
    let (stage, seen) = stage(false).await;
    stage.start();
    let first = add_variable(&stage, "API_KEY", "api.example.com", "real-secret").await;
    let agent = stage.lead("Hello").await;
    let placeholder = variable(&stage, &agent, "API_KEY").await;
    assert!(placeholder.starts_with("swb_"), "{placeholder}");
    let spec = last(&seen);
    assert_eq!(
        spec.env,
        BTreeMap::from([("API_KEY".to_owned(), placeholder.clone())])
    );
    assert_eq!(spec.network, NetworkPolicy::Unrestricted);
    let hook = spec.hook.expect("a hook");
    assert_eq!(hook.hosts, ["api.example.com"]);
    let system = stage.models.requests()[0].system.clone();
    assert!(system.contains("- `API_KEY`: api.example.com"), "{system}");
    assert_eq!(
        sent(&stage, &hook, "api.example.com", &placeholder)
            .await
            .as_deref(),
        Some("real-secret")
    );
    assert_eq!(
        sent(&stage, &hook, "other.example.com", &placeholder).await,
        Some(placeholder.clone())
    );

    // another credential and a narrower network, while the shell lives on
    add_variable(&stage, "OTHER_KEY", "other.example.com", "other-secret").await;
    let limited = json!({"networking": {"type": "limited", "allowed_hosts": ["example.com"]}});
    stage
        .change_environment(&stage.environment_id, limited)
        .await;
    let other = variable(&stage, &agent, "OTHER_KEY").await;
    assert!(other.starts_with("swb_") && other != placeholder, "{other}");
    assert_eq!(
        variable(&stage, &agent, "API_KEY").await,
        placeholder,
        "it stays the same"
    );
    let spec = last(&seen);
    let hosts = vec!["example.com".to_owned()];
    assert_eq!(spec.network, NetworkPolicy::Limited { hosts });
    let renewed = spec.hook.expect("a hook");
    assert_eq!(
        sent(&stage, &hook, "api.example.com", &placeholder).await,
        None,
        "the old token ended"
    );
    assert_eq!(
        sent(&stage, &renewed, "other.example.com", &other)
            .await
            .as_deref(),
        Some("other-secret")
    );
    assert_eq!(
        stage.changes(&agent).await,
        [[
            "The hosts your sandbox reaches were changed; your instructions name them.",
            "New environment variable with a credential: OTHER_KEY, for other.example.com.",
        ]]
    );

    // a credential that is gone is worth nothing at once, and the shell forgets it
    stage.db.delete_credential(&first).await.expect("deleted");
    let kept = sent(&stage, &renewed, "api.example.com", &placeholder).await;
    assert_eq!(kept, Some(placeholder.clone()));
    assert_eq!(variable(&stage, &agent, "API_KEY").await, "none");
    assert_eq!(variable(&stage, &agent, "OTHER_KEY").await, other);
    assert_eq!(stage.containers().await.len(), 1, "it is the same sandbox");
}

#[tokio::test]
async fn without_an_address_for_the_hook_no_sandbox_gets_a_secret() {
    let stage = Stage::with_sandboxes(EngineConfig::default(), obedient, |docker| {
        Arc::new(Hooked::new(docker, Seen::default(), false))
    })
    .await;
    stage.start();
    add_variable(&stage, "API_KEY", "api.example.com", "real-secret").await;
    let agent = stage.lead("Hello").await;
    let refused = stage
        .run(&agent, &[("bash", json!({"command": "env"}))])
        .await;
    assert!(
        refused[0].1 && refused[0].0.contains("egress hook"),
        "{refused:?}"
    );
    assert!(stage.containers().await.is_empty());
}

#[tokio::test]
async fn access_that_is_taken_away_ends_with_the_next_request() {
    let (stage, seen) = stage(false).await;
    stage.start();
    let agent = stage.lead("Hello").await;
    stage.call(&agent, "bash", json!({"command": "true"})).await;
    let limited = json!({"networking": {"type": "limited", "allowed_hosts": ["example.com"]}});
    let environment = &stage.environment_id;
    stage.change_environment(environment, limited).await;
    assert_eq!(last(&seen).network, NetworkPolicy::Unrestricted);
    // no tool is called
    stage.say(&agent, "How are you?").await;
    stage.rests(&agent).await;
    let hosts = vec!["example.com".to_owned()];
    assert_eq!(last(&seen).network, NetworkPolicy::Limited { hosts });
}

#[tokio::test]
async fn a_sandbox_that_never_got_ready_is_replaced_when_the_environment_changes() {
    let (stage, _) = stage(true).await;
    stage.start();
    let environment = &stage.environment_id;
    let packages = |npm: &[&str]| json!({"packages": {"npm": npm}});
    stage
        .change_environment(environment, packages(&["left-pad"]))
        .await;
    let agent = stage.lead("Hello").await;
    let bash = [("bash", json!({"command": "echo works"}))];
    for _ in 0..2 {
        let failed = stage.run(&agent, &bash).await;
        assert!(
            failed[0].1 && failed[0].0.contains("the disk is broken"),
            "{failed:?}"
        );
    }
    let first = stage.containers().await;
    stage.change_environment(environment, packages(&[])).await;
    assert_eq!(stage.run(&agent, &bash).await[0].0, "works");
    let now = stage.containers().await;
    assert!(now.len() == 1 && now != first, "{now:?}");
    // nothing was lost, so there is nothing to tell
    assert!(stage.log(&agent).await.iter().all(|body| !matches!(
        body,
        EventBody::Problem {
            kind: ProblemKind::SandboxReplaced,
            ..
        }
    )));
}
