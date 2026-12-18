//! A session's sandbox: created when a tool first needs it, with skills, files and memory in place.

mod memory;
mod setup;
mod uploads;

use std::{
    collections::BTreeMap,
    future::Future,
    time::{Duration, Instant},
};

use switchboard_core::{
    Error,
    memory::MemoryStore,
    sandbox::{ExecOutput, SandboxError},
    session::{MemoryAccess, Resource, Session, SessionSkill},
    vault::{CredentialAuth, GITHUB_HOSTS, GithubApp},
};
use switchboard_sandbox::shell::{Shell, ShellOutput};
use tokio::sync::{Mutex, OnceCell};
use tokio_util::sync::CancellationToken;

use crate::{Engine, run::Halt};
use memory::MemoryState;

pub(crate) const WORKSPACE: &str = "/workspace";
pub(crate) const SKILLS_ROOT: &str = "/workspace/skills";
pub(crate) const MEMORY_ROOT: &str = "/mnt/memory";
pub(crate) const UPLOADS_ROOT: &str = "/mnt/session/uploads";

/// A sandbox that answered within this time still runs; after it, it may have been suspended.
const SURELY_RUNNING: Duration = Duration::from_secs(60);

/// How long a busy provider is asked again.
const PATIENCE: Duration = Duration::from_secs(120);

const SHORT_COMMAND: Duration = Duration::from_secs(50);

/// What went wrong with a sandbox. The model hears about the first kind; the second ends the run.
#[derive(Debug, thiserror::Error)]
pub(crate) enum WorkspaceError {
    #[error(transparent)]
    Sandbox(#[from] SandboxError),
    #[error("{0}")]
    Session(#[from] Error),
}

impl WorkspaceError {
    /// What the model is told, or why the run ends.
    pub fn for_model(self) -> Result<String, Halt> {
        match self {
            Self::Sandbox(SandboxError::Gone) => Ok(format!(
                "The sandbox was lost, and with it every file outside {MEMORY_ROOT}. The next tool call starts a new \
                 one."
            )),
            Self::Sandbox(error) => Ok(format!("{error}.")),
            Self::Session(error) => Err(error.into()),
        }
    }
}

/// An environment variable with a credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Variable {
    pub name: String,
    pub credential_id: String,
    pub hosts: Vec<String>,
    /// Whose tokens it stands for, when it belongs to a GitHub App.
    pub github: Option<GithubApp>,
}

/// A memory store as the session sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Mount {
    pub store: MemoryStore,
    pub access: MemoryAccess,
    pub instructions: Option<String>,
}

pub(crate) struct Workspace {
    engine: Engine,
    session_id: String,
    vault_ids: Vec<String>,
    resources: Vec<Resource>,
    /// Of all agents of the session: they share the sandbox.
    skills: Vec<SessionSkill>,
    session: Session,
    sandbox: Mutex<Option<Sandbox>>,
    memory: Mutex<MemoryState>,
    mounts: OnceCell<Vec<Mount>>,
    variables: OnceCell<Vec<Variable>>,
    /// Held while a subagent is started, so that two calls don't take the same one.
    pub starting: Mutex<()>,
    /// Held while uploads are written into the sandbox.
    placing: Mutex<()>,
}

struct Sandbox {
    id: String,
    answered: Instant,
}

/// The directory of a skill.
pub(crate) fn skill_dir(name: &str) -> String {
    format!("{SKILLS_ROOT}/{name}")
}

/// Where an uploaded file is found. Its name comes from outside and must not lead elsewhere.
pub(crate) fn upload_path(mount_path: Option<&str>, name: &str) -> String {
    let parts: Vec<String> = mount_path
        .unwrap_or(name)
        .split('/')
        .map(|part| part.chars().filter(|c| !c.is_control()).collect::<String>())
        .filter(|part| !matches!(part.trim(), "" | "." | ".."))
        .collect();
    let inner = if parts.is_empty() {
        "file".to_owned()
    } else {
        parts.join("/")
    };
    format!("{UPLOADS_ROOT}/{inner}")
}

/// A text as one word of a shell command.
pub(crate) fn shell_word(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

impl Workspace {
    pub fn new(engine: Engine, session: &Session) -> Self {
        let mut skills: Vec<SessionSkill> = Vec::new();
        let agents = std::iter::once(&session.agent).chain(&session.agent.subagents);
        for skill in agents.flat_map(|agent| &agent.skills) {
            // one directory per name: the session's own agent comes first
            if !skills.iter().any(|known| known.name == skill.name) {
                skills.push(skill.clone());
            }
        }
        Self {
            engine,
            session_id: session.id.clone(),
            vault_ids: session.vault_ids.clone(),
            resources: session.resources.clone(),
            skills,
            session: session.clone(),
            sandbox: Mutex::default(),
            memory: Mutex::default(),
            mounts: OnceCell::new(),
            variables: OnceCell::new(),
            starting: Mutex::default(),
            placing: Mutex::default(),
        }
    }

    /// The credentials the session's scripts may use; of two with the same name, the first vault's.
    pub async fn variables(&self) -> Result<&[Variable], Error> {
        let load = async {
            let mut variables: BTreeMap<String, Variable> = BTreeMap::new();
            for vault_id in &self.vault_ids {
                for credential in self.engine.db.credentials(vault_id).await? {
                    let (name, hosts, github) = match credential.auth {
                        CredentialAuth::EnvironmentVariable {
                            secret_name,
                            allowed_hosts,
                        } => (secret_name, allowed_hosts, None),
                        CredentialAuth::GithubApp(app) => {
                            let hosts = GITHUB_HOSTS.map(str::to_owned).into();
                            (app.secret_name.clone(), hosts, Some(app))
                        }
                        CredentialAuth::StaticBearer { .. }
                        | CredentialAuth::McpOauth { .. }
                        | CredentialAuth::AzureIdentity { .. } => continue,
                    };
                    variables.entry(name.clone()).or_insert(Variable {
                        name,
                        credential_id: credential.id,
                        hosts,
                        github,
                    });
                }
            }
            Ok(variables.into_values().collect())
        };
        Ok(self.variables.get_or_try_init(|| load).await?)
    }

    pub fn has_memory(&self) -> bool {
        self.resources
            .iter()
            .any(|resource| matches!(resource, Resource::MemoryStore { .. }))
    }

    pub async fn mounts(&self) -> Result<&[Mount], Error> {
        let load = async {
            let mut mounts: Vec<Mount> = Vec::new();
            for resource in &self.resources {
                let Resource::MemoryStore {
                    memory_store_id,
                    access,
                    instructions,
                } = resource
                else {
                    continue;
                };
                let store = self.engine.db.memory_store(memory_store_id).await?;
                let Some(store) = store.filter(|store| store.archived_at.is_none()) else {
                    tracing::warn!(session = %self.session_id, store = %memory_store_id, "the memory store is gone");
                    continue;
                };
                if !mounts.iter().any(|mount| mount.store.id == store.id) {
                    mounts.push(Mount {
                        store,
                        access: *access,
                        instructions: instructions.clone(),
                    });
                }
            }
            Ok(mounts)
        };
        Ok(self.mounts.get_or_try_init(|| load).await?)
    }

    /// Runs a command of the model and waits for its end.
    pub async fn run(
        &self,
        thread_id: &str,
        command: &str,
        timeout: Duration,
        output_limit: usize,
        cancel: &CancellationToken,
    ) -> Result<ShellOutput, WorkspaceError> {
        let id = self.id().await?;
        let shell = Shell::new(&*self.engine.sandboxes, &id, output_limit);
        let output = shell.run(thread_id, command, timeout, cancel).await;
        self.seen(&id, output).await
    }

    pub async fn restart_shell(&self, thread_id: &str) -> Result<(), WorkspaceError> {
        let id = self.id().await?;
        let shell = Shell::new(&*self.engine.sandboxes, &id, 0);
        self.seen(&id, shell.restart(thread_id).await).await
    }

    /// Runs a short command of Switchboard itself.
    pub async fn exec(&self, command: &str) -> Result<ExecOutput, WorkspaceError> {
        let id = self.id().await?;
        let sandboxes = &self.engine.sandboxes;
        let output = patiently(|| sandboxes.exec(&id, command, SHORT_COMMAND)).await;
        self.seen(&id, output).await
    }

    /// Reads a file of at most `limit` bytes.
    pub async fn read_file(&self, path: &str, limit: usize) -> Result<Vec<u8>, WorkspaceError> {
        let id = self.id().await?;
        let sandboxes = &self.engine.sandboxes;
        let content = patiently(|| sandboxes.read_file(&id, path, limit)).await;
        self.seen(&id, content).await
    }

    pub async fn write_file(&self, path: &str, content: &[u8]) -> Result<(), WorkspaceError> {
        let id = self.id().await?;
        let sandboxes = &self.engine.sandboxes;
        let written = patiently(|| sandboxes.write_file(&id, path, content)).await;
        self.seen(&id, written).await
    }

    /// Makes sure that the sandbox runs and has the latest uploads and the newest memory.
    pub async fn ready(&self) -> Result<(), WorkspaceError> {
        self.place_uploads().await?;
        self.pull_memory().await
    }

    /// The running sandbox; created and filled when there is none yet.
    async fn id(&self) -> Result<String, WorkspaceError> {
        let mut sandbox = self.sandbox.lock().await;
        if let Some(known) = &mut *sandbox {
            let id = known.id.clone();
            if known.answered.elapsed() > SURELY_RUNNING {
                if let Err(error) = self.wake(&id).await {
                    // the next use looks at what is stored, and creates a new one when nothing is
                    *sandbox = None;
                    return Err(error);
                }
                known.answered = Instant::now();
            }
            return Ok(id);
        }
        let id = self.prepare().await?;
        *sandbox = Some(Sandbox {
            id: id.clone(),
            answered: Instant::now(),
        });
        Ok(id)
    }

    async fn wake(&self, id: &str) -> Result<(), WorkspaceError> {
        let woken = patiently(|| self.engine.sandboxes.ensure_running(id)).await;
        if woken == Err(SandboxError::Gone) {
            self.forget_stored().await?;
        }
        Ok(woken?)
    }

    /// Remembers what an answer says about the sandbox it came from.
    async fn seen<T>(
        &self,
        id: &str,
        result: Result<T, SandboxError>,
    ) -> Result<T, WorkspaceError> {
        let mut sandbox = self.sandbox.lock().await;
        // a late answer says nothing about the sandbox that took the place of the lost one
        if sandbox.as_ref().is_none_or(|known| known.id != id) {
            return Ok(result?);
        }
        match &result {
            Err(SandboxError::Gone) => {
                *sandbox = None;
                self.forget_stored().await?;
            }
            // the next use asks first whether it still runs
            Err(SandboxError::Failed(_)) => *sandbox = None,
            _ => {
                if let Some(sandbox) = &mut *sandbox {
                    sandbox.answered = Instant::now();
                }
            }
        }
        Ok(result?)
    }

    /// The session has no sandbox any more.
    async fn forget_stored(&self) -> Result<(), WorkspaceError> {
        tracing::warn!(session = %self.session_id, "the sandbox is gone");
        self.engine
            .db
            .set_sandbox(&self.session_id, &self.engine.owner, None)
            .await?;
        Ok(())
    }
}

/// Repeats a call while the provider is busy.
async fn patiently<T, F>(call: impl Fn() -> F) -> Result<T, SandboxError>
where
    F: Future<Output = Result<T, SandboxError>>,
{
    let started = Instant::now();
    let mut pause = Duration::from_millis(500);
    loop {
        match call().await {
            Err(SandboxError::Busy(_)) if started.elapsed() < PATIENCE => {
                tokio::time::sleep(pause).await;
                pause = (pause * 2).min(Duration::from_secs(10));
            }
            result => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uploads_stay_in_their_directory() {
        assert_eq!(
            upload_path(None, "report 1.pdf"),
            "/mnt/session/uploads/report 1.pdf"
        );
        assert_eq!(
            upload_path(Some("in/data.csv"), "x"),
            "/mnt/session/uploads/in/data.csv"
        );
        for bad in [
            "../../etc/passwd",
            "/etc/passwd",
            "a/../../etc/passwd",
            "..",
            "",
        ] {
            let path = upload_path(None, bad);
            assert!(path.starts_with("/mnt/session/uploads/"), "{path}");
            assert!(!path.contains(".."), "{path}");
        }
    }

    #[test]
    fn words_carry_no_commands() {
        assert_eq!(shell_word("a'; rm -rf / #"), r"'a'\''; rm -rf / #'");
    }
}
