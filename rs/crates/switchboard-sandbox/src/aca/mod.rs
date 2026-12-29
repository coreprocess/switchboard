//! Azure Container Apps Sandboxes.

mod client;
mod config;
mod hook_wait;
mod policy;

use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};
use switchboard_core::{
    azure::TokenSource,
    sandbox::{ExecOutput, SandboxError, SandboxProvider, SandboxRecord, SandboxSpec},
};

use crate::command::{bounded, check_time};
use client::{Body, Call, CallError, Client};
pub use config::{AcaConfig, DEFAULT_HOOK_HEADERS, DiskImage, HookRouting, Vnet};
use hook_wait::{ANSWERED, NO_CURL, hooked_host, wait_command};
use policy::{egress_policy, open_policy};

const OWNER_LABEL: &str = "owner";
const AGENT_LABEL: &str = "agent";

/// For calls that only read or change the state of a sandbox. Stopping writes its memory to storage first.
const STATE_TIMEOUT: Duration = Duration::from_secs(120);
const FILE_TIMEOUT: Duration = Duration::from_secs(300);
/// The output of a command has at most 1 MiB.
const MAX_ANSWER_BYTES: usize = 32 * 1024 * 1024;
/// What an answer may take beyond the command itself.
const EXEC_MARGIN: Duration = Duration::from_secs(8);
const RESUME_TIMEOUT: Duration = Duration::from_secs(120);
const RESUME_PAUSE: Duration = Duration::from_millis(300);
/// How long a new sandbox waits for its egress hook. Its network was seen to need up to half a minute.
const HOOK_WAIT: Duration = Duration::from_secs(40);
/// What the wait may take beyond that: its last request and the pause after it.
const HOOK_WAIT_MARGIN: Duration = Duration::from_secs(8);

pub struct AcaSandboxes {
    client: Client,
    config: AcaConfig,
}

#[derive(Deserialize)]
struct Sandbox {
    id: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    labels: Option<BTreeMap<String, String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExecAnswer {
    exit_code: i32,
    #[serde(default)]
    stdout: String,
    #[serde(default)]
    stderr: String,
}

impl AcaSandboxes {
    pub fn new(config: AcaConfig, tokens: Arc<dyn TokenSource>) -> Result<Self, SandboxError> {
        let client = Client::new(&config.sandbox_group, &config.region, tokens)?;
        Ok(Self { client, config })
    }

    fn create_body(&self, spec: &SandboxSpec) -> Result<Value, SandboxError> {
        let config = &self.config;
        let mut body = json!({
            "labels": { OWNER_LABEL: config.owner, AGENT_LABEL: spec.agent_id },
            "sourcesRef": { "diskImage": match &config.image {
                DiskImage::Public(name) => json!({ "name": name, "isPublic": true }),
                DiskImage::Private(id) => json!({ "id": id }),
            } },
            "resources": {
                "cpu": format!("{}m", config.cpu_millicores),
                "memory": format!("{}Mi", config.memory_mib),
            },
            "environment": spec.env,
            "lifecycle": {
                "autoSuspendPolicy": {
                    "enabled": true,
                    "interval": config.suspend_after.as_secs(),
                    "mode": "Memory",
                },
                "autoDeletePolicy": {
                    "enabled": true,
                    "trigger": "AfterSuspend",
                    "deleteIntervalInSeconds": config.delete_after.as_secs(),
                },
            },
        });
        if let Some(disk) = config.disk_gib {
            body["resources"]["disk"] = json!(format!("{disk}Gi"));
        }
        if let Some(vnet) = &config.vnet {
            body["vnetConnectionName"] = json!(vnet.connection);
        }
        if let Some(policy) = self.policy(spec)? {
            body["egressPolicy"] = policy;
        }
        Ok(body)
    }

    fn policy(&self, spec: &SandboxSpec) -> Result<Option<Value>, SandboxError> {
        let config = &self.config;
        let routing = config
            .vnet
            .as_ref()
            .map_or(HookRouting::Default, |vnet| vnet.hook_routing);
        egress_policy(
            &spec.network,
            spec.hook.as_ref(),
            routing,
            &config.hook_headers,
        )
    }

    /// A call without content about the sandbox itself.
    async fn send_plain(&self, method: Method, path: &[&str]) -> Result<Vec<u8>, CallError> {
        self.client
            .send(&Call {
                method,
                path,
                query: &[],
                body: Body::Empty,
                timeout: STATE_TIMEOUT,
                limit: MAX_ANSWER_BYTES,
            })
            .await
    }

    async fn state(&self, id: &str) -> Result<String, SandboxError> {
        let answer = self.send_plain(Method::GET, &["sandboxes", id]).await?;
        Ok(client::parse::<Sandbox>(&answer)?.state)
    }

    async fn resume(&self, id: &str) -> Result<(), SandboxError> {
        match self
            .send_plain(Method::POST, &["sandboxes", id, "resume"])
            .await
        {
            // Another pod, or an earlier try whose answer got lost, was faster
            Err(error) if error.is("InvalidSandboxState") => Ok(()),
            result => Ok(result.map(drop)?),
        }
    }

    /// Waits until the proxy of a new sandbox reaches the hook; see [`hook_wait`]. A sandbox whose hook is not seen
    /// to answer is used all the same: its requests to the hosts of credentials are refused until the hook answers.
    async fn await_hook(&self, id: &str, spec: &SandboxSpec) {
        let Some(host) = hooked_host(&spec.network, spec.hook.as_ref()) else {
            return;
        };
        let started = Instant::now();
        let command = wait_command(host, HOOK_WAIT);
        let outcome = self.exec(id, &command, HOOK_WAIT + HOOK_WAIT_MARGIN).await;
        let millis = started.elapsed().as_millis();
        match outcome {
            Ok(output) if output.exit_code == ANSWERED => {
                tracing::info!(sandbox = id, millis, "the egress hook answers");
            }
            Ok(output) if output.exit_code == NO_CURL => {
                tracing::debug!(
                    sandbox = id,
                    "without curl nothing waits for the egress hook"
                );
            }
            Ok(_) => {
                tracing::warn!(
                    sandbox = id,
                    millis,
                    "the egress hook did not answer in time"
                );
            }
            Err(error) => {
                tracing::warn!(sandbox = id, %error, "the wait for the egress hook failed");
            }
        }
    }

    /// Sends a call that needs a running sandbox. The service may suspend an idle sandbox at any moment; it refuses
    /// the call then without doing anything, so that it can be sent again.
    async fn send_running(&self, id: &str, call: &Call<'_>) -> Result<Vec<u8>, CallError> {
        match self.client.send(call).await {
            Err(error) if error.is("SandboxNotRunning") => {
                if let Err(error) = self.ensure_running(id).await {
                    tracing::debug!(sandbox = id, %error, "a suspended sandbox does not resume");
                }
                self.client.send(call).await
            }
            result => result,
        }
    }
}

#[async_trait]
impl SandboxProvider for AcaSandboxes {
    fn supports_egress_hook(&self) -> bool {
        true
    }

    /// When the answer gets lost (`Busy`), a sandbox may exist all the same; `list` shows it.
    async fn create(&self, spec: &SandboxSpec) -> Result<String, SandboxError> {
        let body = self.create_body(spec)?;
        let sandbox: Sandbox = self
            .client
            .json(&Call {
                method: Method::POST,
                path: &["sandboxes"],
                query: &[],
                body: Body::Json(&body),
                timeout: STATE_TIMEOUT,
                limit: MAX_ANSWER_BYTES,
            })
            .await?;
        self.ensure_running(&sandbox.id).await?;
        self.await_hook(&sandbox.id, spec).await;
        Ok(sandbox.id)
    }

    async fn set_network(&self, id: &str, spec: &SandboxSpec) -> Result<(), SandboxError> {
        let policy = self.policy(spec)?.unwrap_or_else(open_policy);
        let call = Call {
            method: Method::POST,
            path: &["sandboxes", id, "egresspolicy"],
            query: &[],
            body: Body::Json(&policy),
            timeout: STATE_TIMEOUT,
            limit: MAX_ANSWER_BYTES,
        };
        self.send_running(id, &call).await?;
        Ok(())
    }

    async fn ensure_running(&self, id: &str) -> Result<(), SandboxError> {
        let started = Instant::now();
        loop {
            let busy = match self.state(id).await {
                Ok(state) => match state.as_str() {
                    "Running" => return Ok(()),
                    "Deleting" => return Err(SandboxError::Gone),
                    // it does not recover; the cleanup deletes it once no agent uses it
                    "Failed" => {
                        tracing::warn!(sandbox = id, "the sandbox is broken");
                        return Err(SandboxError::Gone);
                    }
                    "Stopped" | "Suspended" | "Idle" => match self.resume(id).await {
                        Ok(()) => None,
                        Err(SandboxError::Busy(reason)) => Some(reason),
                        Err(error) => return Err(error),
                    },
                    // It is being created, stopped or resumed
                    _ => Some(format!("its state is {state}")),
                },
                Err(SandboxError::Busy(reason)) => Some(reason),
                Err(error) => return Err(error),
            };
            if started.elapsed() > RESUME_TIMEOUT {
                let reason = busy.unwrap_or_else(|| "it does not resume".to_owned());
                return Err(SandboxError::Busy(reason));
            }
            tokio::time::sleep(RESUME_PAUSE).await;
        }
    }

    /// `Busy` does not say whether the command ran. The service cuts the output off at 1 MiB and kills the command.
    async fn exec(
        &self,
        id: &str,
        command: &str,
        timeout: Duration,
    ) -> Result<ExecOutput, SandboxError> {
        let body = json!({ "command": bounded(command, timeout), "shell": "/bin/bash" });
        let call = Call {
            method: Method::POST,
            path: &["sandboxes", id, "executeShellCommand"],
            query: &[],
            body: Body::Json(&body),
            timeout: timeout + EXEC_MARGIN,
            limit: MAX_ANSWER_BYTES,
        };
        let started = Instant::now();
        let answer = self.send_running(id, &call).await?;
        let answer: ExecAnswer = client::parse(&answer)?;
        check_time(answer.exit_code, started.elapsed(), timeout)?;
        Ok(ExecOutput {
            exit_code: answer.exit_code,
            stdout: answer.stdout,
            stderr: answer.stderr,
        })
    }

    async fn read_file(&self, id: &str, path: &str, limit: usize) -> Result<Vec<u8>, SandboxError> {
        let call = Call {
            method: Method::GET,
            path: &["sandboxes", id, "files"],
            query: &[("path", path)],
            body: Body::Empty,
            timeout: FILE_TIMEOUT,
            limit,
        };
        match self.send_running(id, &call).await {
            Err(error) if error.is("FileNotFound") => Err(SandboxError::NoFile(path.to_owned())),
            Err(CallError::TooLarge) => Err(SandboxError::TooLarge(path.to_owned())),
            result => Ok(result?),
        }
    }

    async fn write_file(&self, id: &str, path: &str, content: &[u8]) -> Result<(), SandboxError> {
        let call = Call {
            method: Method::POST,
            path: &["sandboxes", id, "files"],
            query: &[("path", path), ("createDirs", "true")],
            body: Body::Bytes(content),
            timeout: FILE_TIMEOUT,
            limit: MAX_ANSWER_BYTES,
        };
        self.send_running(id, &call).await?;
        Ok(())
    }

    async fn delete(&self, id: &str) -> Result<(), SandboxError> {
        match self.send_plain(Method::DELETE, &["sandboxes", id]).await {
            Err(error) if error.is("SandboxNotFound") => Ok(()),
            result => Ok(result.map(drop)?),
        }
    }

    async fn list(&self) -> Result<Vec<SandboxRecord>, SandboxError> {
        let filter = format!("{OWNER_LABEL}={}", self.config.owner);
        let sandboxes: Vec<Sandbox> = self
            .client
            .pages(&Call {
                method: Method::GET,
                path: &["sandboxes"],
                query: &[("labels", &filter)],
                body: Body::Empty,
                timeout: STATE_TIMEOUT,
                limit: MAX_ANSWER_BYTES,
            })
            .await?;
        Ok(sandboxes
            .into_iter()
            .filter_map(|sandbox| {
                let mut labels = sandbox.labels.unwrap_or_default();
                // What is listed may be deleted: the filter is not left to the service alone
                if labels.get(OWNER_LABEL) != Some(&self.config.owner) {
                    return None;
                }
                Some(SandboxRecord {
                    id: sandbox.id,
                    agent_id: labels.remove(AGENT_LABEL)?,
                })
            })
            .collect())
    }
}
