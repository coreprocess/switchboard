//! The sandbox of an agent, and of those of its subagents that share it: created when a tool first needs it, with
//! skills, files and memory in place, and kept in line with the setups of its users.

mod access;
mod desk;
mod equipment;
mod memory;
mod packages;
mod paths;
mod prepare;
mod skills;

use std::{
    collections::HashSet,
    future::Future,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

use switchboard_core::{
    Error,
    event::{EventBody, ProblemKind},
    sandbox::{ExecOutput, SandboxError},
};
use switchboard_sandbox::shell::{Disk, Shell, ShellOutput};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::{Engine, flow::Halt};
pub(crate) use desk::Desk;
pub(crate) use equipment::{Mount, Variable};
use memory::MemoryState;
pub(crate) use memory::Note;
pub(crate) use paths::{
    FILES_ROOT, MEMORY_ROOT, SKILLS_ROOT, WORKSPACE, file_path, home_of, plain_name, shell_word,
    skill_dir,
};

/// A sandbox that answered within this time still runs; after it, it may have been suspended.
const SURELY_RUNNING: Duration = Duration::from_secs(60);
/// How long a busy provider is asked again.
const PATIENCE: Duration = Duration::from_secs(120);
const SHORT_COMMAND: Duration = Duration::from_secs(50);

/// What went wrong with a sandbox. The model hears about the first kind; the second ends the call.
#[derive(Debug, thiserror::Error)]
pub(crate) enum WorkspaceError {
    #[error(transparent)]
    Sandbox(#[from] SandboxError),
    #[error("{0}")]
    Internal(#[from] Error),
}

impl WorkspaceError {
    /// What the model is told, or why nothing can be told.
    pub fn for_model(self) -> Result<String, Halt> {
        match self {
            Self::Sandbox(SandboxError::Gone) => Ok(format!(
                "The sandbox was lost, and with it every file outside {MEMORY_ROOT}. The next tool call starts a new \
                 one."
            )),
            Self::Sandbox(error) => Ok(format!("{error}.")),
            // what is noted about the sandbox and its memory is written only by the pod that runs the crew
            Self::Internal(error) => Err(Halt::of_step(error)),
        }
    }
}

pub(crate) struct Workspace {
    engine: Engine,
    crew_id: String,
    /// The agent the sandbox belongs to.
    owner_id: String,
    /// Held while the sandbox is created or changed.
    sandbox: Mutex<Option<Sandbox>>,
    memory: Mutex<MemoryState>,
    /// Held while files of messages are written into the sandbox.
    placing: Mutex<()>,
    /// The calls that use the sandbox now.
    users: AtomicUsize,
}

/// What this pod knows about the running sandbox.
struct Sandbox {
    id: String,
    /// Directories and packages are in place, so somebody may have worked in it.
    ready: bool,
    answered: Instant,
    /// What it was made from.
    fingerprint: String,
    /// What it may reach.
    access: String,
    /// The skills in it; absent until this pod looked.
    skills: Option<String>,
    /// The working directories that are there.
    homes: HashSet<String>,
}

/// Counts one user of the sandbox for as long as it lives.
pub(crate) struct Visit<'a>(&'a Workspace);

impl Drop for Visit<'_> {
    fn drop(&mut self) {
        self.0.users.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Workspace {
    pub fn new(engine: Engine, crew_id: &str, owner_id: &str) -> Self {
        Self {
            engine,
            crew_id: crew_id.to_owned(),
            owner_id: owner_id.to_owned(),
            sandbox: Mutex::default(),
            memory: Mutex::default(),
            placing: Mutex::default(),
            users: AtomicUsize::new(0),
        }
    }

    fn visit(&self) -> Visit<'_> {
        self.users.fetch_add(1, Ordering::SeqCst);
        Visit(self)
    }

    /// Runs a command of the model and waits for its end.
    async fn run(
        &self,
        shell_id: &str,
        command: &str,
        timeout: Duration,
        output_limit: usize,
        cancel: &CancellationToken,
    ) -> Result<ShellOutput, WorkspaceError> {
        let id = self.id().await?;
        let shell = Shell::new(&*self.engine.sandboxes, &id, output_limit);
        let output = shell.run(shell_id, command, timeout, cancel).await;
        self.seen(&id, output).await
    }

    /// Runs a command of the model without any file in the sandbox, which is taken as it is: the way that is left
    /// when its disk is full.
    async fn run_directly(
        &self,
        command: &str,
        timeout: Duration,
        output_limit: usize,
        cancel: &CancellationToken,
    ) -> Result<ShellOutput, WorkspaceError> {
        let id = self.id().await?;
        let shell = Shell::new(&*self.engine.sandboxes, &id, output_limit);
        let output = shell.run_directly(command, timeout, cancel).await;
        self.seen(&id, output).await
    }

    /// The disk of the sandbox, when the sandbox is there and says that it is full.
    async fn full_disk(&self) -> Option<Disk> {
        let id = self.id().await.ok()?;
        let shell = Shell::new(&*self.engine.sandboxes, &id, 0);
        let disk = shell.disk().await.ok().flatten()?;
        disk.is_full().then_some(disk)
    }

    async fn restart_shell(&self, shell_id: &str) -> Result<(), WorkspaceError> {
        let id = self.id().await?;
        let shell = Shell::new(&*self.engine.sandboxes, &id, 0);
        self.seen(&id, shell.restart(shell_id).await).await
    }

    /// Runs a short command of Switchboard itself.
    async fn exec(&self, command: &str) -> Result<ExecOutput, WorkspaceError> {
        let id = self.id().await?;
        let sandboxes = &self.engine.sandboxes;
        let output = patiently(|| sandboxes.exec(&id, command, SHORT_COMMAND)).await;
        self.seen(&id, output).await
    }

    async fn read_file(&self, path: &str, limit: usize) -> Result<Vec<u8>, WorkspaceError> {
        let id = self.id().await?;
        let sandboxes = &self.engine.sandboxes;
        let content = patiently(|| sandboxes.read_file(&id, path, limit)).await;
        self.seen(&id, content).await
    }

    async fn write_file(&self, path: &str, content: &[u8]) -> Result<(), WorkspaceError> {
        let id = self.id().await?;
        let sandboxes = &self.engine.sandboxes;
        let written = patiently(|| sandboxes.write_file(&id, path, content)).await;
        self.seen(&id, written).await
    }

    /// The sandbox that was made ready.
    async fn id(&self) -> Result<String, WorkspaceError> {
        let sandbox = self.sandbox.lock().await;
        // another call lost it: this one does not go on in an empty one unnoticed
        let known = sandbox.as_ref().ok_or(SandboxError::Gone)?;
        Ok(known.id.clone())
    }

    /// Remembers what an answer says about the sandbox it came from.
    async fn seen<T>(
        &self,
        id: &str,
        result: Result<T, SandboxError>,
    ) -> Result<T, WorkspaceError> {
        let mut sandbox = self.sandbox.lock().await;
        // a late answer says nothing about the sandbox that took the place of the lost one
        let Some(known) = sandbox.as_mut().filter(|known| known.id == id) else {
            return Ok(result?);
        };
        match &result {
            Err(SandboxError::Gone) => {
                *sandbox = None;
                self.forget_lost().await?;
            }
            // the next call asks first whether it still runs
            Err(SandboxError::Failed(_)) => {
                if let Some(long_ago) = Instant::now().checked_sub(2 * SURELY_RUNNING) {
                    known.answered = long_ago;
                }
            }
            _ => known.answered = Instant::now(),
        }
        Ok(result?)
    }

    /// The provider does not have the sandbox any more.
    async fn forget_lost(&self) -> Result<(), WorkspaceError> {
        self.engine
            .db
            .remove_sandbox(&self.owner_id, &self.engine.owner)
            .await?;
        self.report_replaced("The sandbox was lost; its files are gone.")
            .await
    }

    /// Shows in the log of everyone who uses the sandbox that its files are gone. The agents themselves are told with
    /// their next request, when they see that their sandbox is another one.
    async fn report_replaced(&self, message: &str) -> Result<(), WorkspaceError> {
        tracing::warn!(agent = %self.owner_id, "{message}");
        let db = &self.engine.db;
        let agents = db
            .agents_of_crews(std::slice::from_ref(&self.crew_id))
            .await?;
        for agent in agents
            .iter()
            .filter(|agent| agent.sandbox_of == self.owner_id)
        {
            let mut step = match db.step(&agent.id, &self.engine.owner).await {
                Ok(step) => step,
                Err(Error::NotFound(_)) => continue,
                Err(error) => return Err(error.into()),
            };
            step.event(&EventBody::Problem {
                kind: ProblemKind::SandboxReplaced,
                message: message.to_owned(),
                retrying: false,
            })
            .await?;
            step.commit().await?;
        }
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
