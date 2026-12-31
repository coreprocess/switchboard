//! Creating a sandbox, finding the one there is, and replacing one that was made from another environment.

use std::{
    collections::HashSet,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

use sha2::{Digest, Sha256};
use switchboard_core::{
    Error,
    sandbox::{ExecOutput, SandboxError},
};
use switchboard_db::sandboxes::NewSandbox;

use super::{
    FILES_ROOT, MEMORY_ROOT, SHORT_COMMAND, SKILLS_ROOT, SURELY_RUNNING, Sandbox, WORKSPACE,
    Workspace, WorkspaceError, equipment::Equipment, paths::STATE_ROOT, patiently, shell_word,
};

/// How long to wait for a call that only looks at what is known about the sandbox.
const SHORT_WAIT: Duration = Duration::from_secs(1);

const REPLACED: &str =
    "The sandbox was replaced, since the environment changed; the files of the old one are gone.";
const ASKED_FOR: &str = "The sandbox was replaced, since an agent that works in it asked for a new one; the files of the old one are gone.";

impl Workspace {
    /// Makes the sandbox as the setups of its users say now. Says whether an older one with its files was given up.
    pub(super) async fn prepare(
        &self,
        agent_id: &str,
        home: &str,
        equipment: &Equipment,
    ) -> Result<bool, WorkspaceError> {
        let mut sandbox = self.sandbox.lock().await;
        self.find(&mut sandbox).await?;
        let fingerprint = fingerprint(equipment);
        let old = sandbox
            .as_ref()
            .filter(|known| known.fingerprint != fingerprint)
            .map(|known| (known.id.clone(), known.ready));
        let mut is_replaced = false;
        // nobody works in one that never got ready, and what kept it from that may be what was changed
        if let Some((old, was_ready)) = old
            && (!was_ready || self.is_free(agent_id).await?)
        {
            *sandbox = None;
            self.give_up(&old).await?;
            if was_ready {
                self.report_replaced(REPLACED).await?;
            }
            is_replaced = was_ready;
        }
        let known = match sandbox.as_mut() {
            Some(known) => known,
            None => sandbox.insert(self.create(equipment, fingerprint).await?),
        };
        // the packages come over the network the environment has now
        self.update_access(known, equipment).await?;
        if !known.ready {
            self.fill(&known.id, equipment).await?;
            known.ready = true;
        }
        self.update_skills(known).await?;
        if !known.homes.contains(home) {
            self.command(&known.id, &format!("mkdir -p {}", shell_word(home)))
                .await?;
            known.homes.insert(home.to_owned());
        }
        Ok(is_replaced)
    }

    /// Gives a sandbox that is there the access its environment allows now, without waiting for the next tool: what
    /// was taken away must not stay open for a process that still runs in it.
    pub async fn follow_access(&self, equipment: &Equipment) -> Result<(), WorkspaceError> {
        // whoever holds it longer is preparing the sandbox, which includes this
        let Ok(mut sandbox) = tokio::time::timeout(SHORT_WAIT, self.sandbox.lock()).await else {
            return Ok(());
        };
        self.find(&mut sandbox).await?;
        match sandbox.as_mut() {
            Some(known) => self.update_access(known, equipment).await,
            None => Ok(()),
        }
    }

    /// Looks for the sandbox there is, and makes sure that it runs.
    async fn find(&self, sandbox: &mut Option<Sandbox>) -> Result<(), WorkspaceError> {
        let Some(known) = sandbox.as_mut() else {
            *sandbox = self.find_stored().await?;
            return Ok(());
        };
        if known.answered.elapsed() <= SURELY_RUNNING {
            return Ok(());
        }
        let id = known.id.clone();
        known.answered = Instant::now();
        if let Err(error) = self.wake(&id).await {
            // the next call looks at what is stored
            *sandbox = None;
            return Err(error);
        }
        Ok(())
    }

    /// Whether nobody but the call that asks works in the sandbox.
    async fn is_free(&self, agent_id: &str) -> Result<bool, WorkspaceError> {
        if self.users.load(Ordering::SeqCst) > 1 {
            return Ok(false);
        }
        let is_busy = self
            .engine
            .db
            .is_sandbox_busy(&self.owner_id, agent_id)
            .await?;
        Ok(!is_busy)
    }

    async fn wake(&self, id: &str) -> Result<(), WorkspaceError> {
        let woken = patiently(|| self.engine.sandboxes.ensure_running(id)).await;
        if woken == Err(SandboxError::Gone) {
            self.forget_lost().await?;
        }
        Ok(woken?)
    }

    /// The sandbox another run of the crew left. One whose creation was never recorded is found by the cleanup.
    async fn find_stored(&self) -> Result<Option<Sandbox>, WorkspaceError> {
        let db = &self.engine.db;
        let Some(state) = db.sandbox(&self.owner_id).await? else {
            return Ok(None);
        };
        let Some(id) = state.provider_id else {
            return Ok(None);
        };
        self.wake(&id).await?;
        Ok(Some(Sandbox {
            id,
            ready: state.ready,
            answered: Instant::now(),
            fingerprint: state.fingerprint,
            access: state.access,
            skills: None,
            homes: HashSet::new(),
        }))
    }

    async fn create(
        &self,
        equipment: &Equipment,
        fingerprint: String,
    ) -> Result<Sandbox, WorkspaceError> {
        let engine = &self.engine;
        let access = self.access_of(equipment);
        let grant = self.grant(equipment, &Default::default()).await?;
        // before the sandbox exists: its first request may be fast
        let new = NewSandbox {
            fingerprint: &fingerprint,
            access: &access,
            hook_token_hash: grant.hook_token_hash.as_deref(),
            placeholders: &grant.placeholders,
        };
        engine
            .db
            .prepare_sandbox(&self.owner_id, &engine.owner, &new)
            .await?;
        let id = patiently(|| engine.sandboxes.create(&grant.spec)).await?;
        tracing::info!(agent = %self.owner_id, sandbox = %id, "sandbox created");
        let stored = engine
            .db
            .set_sandbox_created(&self.owner_id, &engine.owner, &id)
            .await;
        if let Err(error) = stored {
            // nobody else knows it; the cleanup finds it when this fails, too
            let _ = engine.sandboxes.delete(&id).await;
            return Err(error.into());
        }
        Ok(Sandbox {
            id,
            ready: false,
            answered: Instant::now(),
            fingerprint,
            access,
            skills: None,
            homes: HashSet::new(),
        })
    }

    async fn fill(&self, id: &str, equipment: &Equipment) -> Result<(), WorkspaceError> {
        let directories = [WORKSPACE, SKILLS_ROOT, MEMORY_ROOT, FILES_ROOT, STATE_ROOT];
        self.command(id, &format!("mkdir -p {}", directories.join(" ")))
            .await?;
        self.install_packages(id, &equipment.environment.spec.packages)
            .await?;
        self.engine
            .db
            .set_sandbox_ready(&self.owner_id, &self.engine.owner)
            .await?;
        Ok(())
    }

    /// Gives the sandbox up because an agent that works in it asked for a new one: in whatever state it is, and
    /// whoever else works in it. The next call creates the new one.
    pub(super) async fn replace(&self) -> Result<(), WorkspaceError> {
        let mut sandbox = self.sandbox.lock().await;
        let old = match sandbox.take() {
            Some(known) => Some((known.id, known.ready)),
            // this pod has not looked at it yet, and one that is given up is not woken first
            None => {
                let stored = self.engine.db.sandbox(&self.owner_id).await?;
                stored.and_then(|state| Some((state.provider_id?, state.ready)))
            }
        };
        let Some((id, was_ready)) = old else {
            return Ok(());
        };
        self.give_up(&id).await?;
        if was_ready {
            self.report_replaced(ASKED_FOR).await?;
        }
        Ok(())
    }

    async fn give_up(&self, id: &str) -> Result<(), WorkspaceError> {
        let engine = &self.engine;
        engine
            .db
            .remove_sandbox(&self.owner_id, &engine.owner)
            .await?;
        if let Err(error) = engine.sandboxes.delete(id).await {
            tracing::warn!(sandbox = id, %error, "a sandbox was not deleted yet");
        }
        Ok(())
    }

    /// Runs a command of the setup, which must succeed.
    pub(super) async fn command(
        &self,
        id: &str,
        command: &str,
    ) -> Result<ExecOutput, WorkspaceError> {
        let sandboxes = &self.engine.sandboxes;
        let output = patiently(|| sandboxes.exec(id, command, SHORT_COMMAND)).await?;
        if output.exit_code == 0 {
            return Ok(output);
        }
        Err(SandboxError::Failed(format!(
            "the sandbox was not set up: {}",
            output.stderr.trim()
        ))
        .into())
    }
}

/// What a sandbox cannot get later: another value calls for a new one.
fn fingerprint(equipment: &Equipment) -> String {
    let environment = &equipment.environment;
    digest(&serde_json::json!([
        environment.id,
        environment.spec.packages
    ]))
}

pub(super) fn digest(value: &serde_json::Value) -> String {
    Sha256::digest(value.to_string().as_bytes())
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Archives are made in memory; writing there cannot fail.
pub(super) fn archive_error(error: std::io::Error) -> WorkspaceError {
    Error::internal(error).into()
}
