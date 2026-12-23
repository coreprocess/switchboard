//! Memory stores as directories: changes of others come into the sandbox before a tool runs, changes made in the sandbox
//! are stored after it, in the name of the agent whose tool ran.
//!
//! A list in the sandbox says which content each file had when both sides last agreed. A file that differs from it
//! was changed here; a stored file that differs from it was changed by someone else.

mod files;
mod store;

use std::collections::{BTreeMap, HashSet};

use switchboard_core::memory::content_hash;

use super::{MEMORY_ROOT, Mount, Workspace, WorkspaceError};
use files::{Change, Difference, Skipped};
use store::{End, Place};

#[derive(Default)]
pub(super) struct MemoryState {
    /// The sandbox this is about; a new one starts without files.
    sandbox_id: String,
    /// Path below the memory root → hash both sides agree on; absent until it was read from the sandbox.
    agreed: Option<BTreeMap<String, String>>,
    /// Directory → ID of the store that is in it. A store may get another name, and its old one another store, while a
    /// command runs.
    stores: BTreeMap<String, String>,
    /// Files that cannot be stored, as the model was told about them: path and hash.
    reported: HashSet<(String, String)>,
}

/// Something the agent has to know about its memory files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Note {
    pub text: String,
    /// Somebody else changed the same lines.
    pub is_conflict: bool,
}

impl Note {
    fn new(text: String) -> Self {
        Self {
            text,
            is_conflict: false,
        }
    }
}

impl Workspace {
    async fn know_sandbox(&self, state: &mut MemoryState) -> Result<(), WorkspaceError> {
        let id = self.id().await?;
        if state.sandbox_id != id {
            *state = MemoryState {
                sandbox_id: id,
                ..MemoryState::default()
            };
        }
        Ok(())
    }

    /// Brings changes of others into the sandbox; returns what the model has to know about it.
    pub(super) async fn pull_memory(
        &self,
        mounts: Vec<Mount>,
    ) -> Result<Vec<Note>, WorkspaceError> {
        let mut state = self.memory.lock().await;
        self.know_sandbox(&mut state).await?;
        let has_files = state
            .agreed
            .as_ref()
            .is_none_or(|agreed| !agreed.is_empty());
        // files of stores that were taken away have to go
        if mounts.is_empty() && !has_files {
            state.stores.clear();
            return Ok(Vec::new());
        }
        self.make_directories(&mounts, &mut state).await?;
        let mut agreed = match state.agreed.take() {
            Some(agreed) => agreed,
            None => self.read_agreed().await?,
        };
        let pulled = self.pull(&mounts, &mut agreed, &mut state).await;
        state.agreed = Some(agreed);
        pulled
    }

    /// An empty store is an empty directory, not a missing one.
    async fn make_directories(
        &self,
        mounts: &[Mount],
        state: &mut MemoryState,
    ) -> Result<(), WorkspaceError> {
        let missing: Vec<String> = mounts
            .iter()
            .filter(|mount| !state.stores.contains_key(&mount.store.name))
            .map(|mount| format!("{MEMORY_ROOT}/{}", mount.store.name))
            .collect();
        if !missing.is_empty() {
            // something in the way is named once a file of the store has to go there
            self.exec(&format!("mkdir -p {}", missing.join(" ")))
                .await?;
        }
        state.stores = mounts
            .iter()
            .map(|mount| (mount.store.name.clone(), mount.store.id.clone()))
            .collect();
        Ok(())
    }

    async fn pull(
        &self,
        mounts: &[Mount],
        agreed: &mut BTreeMap<String, String>,
        state: &mut MemoryState,
    ) -> Result<Vec<Note>, WorkspaceError> {
        // the files of a store that was renamed or taken away meanwhile
        let mut changes: Vec<Change> = agreed
            .iter()
            .filter(|(path, _)| find_mount(&state.stores, mounts, path).is_none())
            .map(|(path, hash)| Change {
                path: path.clone(),
                expected: Some(hash.clone()),
                content: None,
            })
            .collect();
        for mount in mounts {
            changes.extend(self.foreign_changes(mount, agreed).await?);
        }
        if changes.is_empty() {
            return Ok(Vec::new());
        }
        let notes = self.install(changes, agreed, &mut state.reported).await?;
        self.write_agreed(agreed).await?;
        Ok(notes)
    }

    /// Changes files in the sandbox. Only what was really done is agreed upon; the rest stays a difference, which the
    /// next tool call looks at again.
    async fn install(
        &self,
        changes: Vec<Change>,
        agreed: &mut BTreeMap<String, String>,
        reported: &mut HashSet<(String, String)>,
    ) -> Result<Vec<Note>, WorkspaceError> {
        let skipped = self.apply(&changes).await?;
        let mut notes = Vec::new();
        for Change { path, content, .. } in changes {
            match skipped.get(&path) {
                None => agree(agreed, path, content.as_deref()),
                Some(Skipped::Changed) => {}
                Some(Skipped::Failed) => {
                    let text = format!(
                        "{MEMORY_ROOT}/{path} is not as it is stored: something in the sandbox is in its way."
                    );
                    let hash = content.as_deref().map(content_hash).unwrap_or_default();
                    if reported.insert((path, hash)) {
                        notes.push(Note::new(text));
                    }
                }
            }
        }
        Ok(notes)
    }

    async fn foreign_changes(
        &self,
        mount: &Mount,
        agreed: &BTreeMap<String, String>,
    ) -> Result<Vec<Change>, WorkspaceError> {
        let db = &self.engine.db;
        let prefix = format!("{}/", mount.store.name);
        let stored: BTreeMap<String, String> = db
            .memories(&mount.store.id, false)
            .await?
            .into_iter()
            .map(|memory| (memory.path, memory.content_sha256))
            .collect();
        let newer: Vec<String> = stored
            .iter()
            .filter(|(path, hash)| agreed.get(&format!("{prefix}{path}")) != Some(hash))
            .map(|(path, _)| path.clone())
            .collect();
        let mut changes: Vec<Change> = agreed
            .iter()
            .filter(|(full, _)| {
                full.strip_prefix(&prefix)
                    .is_some_and(|path| !stored.contains_key(path))
            })
            .map(|(path, hash)| Change {
                path: path.clone(),
                expected: Some(hash.clone()),
                content: None,
            })
            .collect();
        if !newer.is_empty() {
            for memory in db.memories_at(&mount.store.id, &newer).await? {
                let path = format!("{prefix}{}", memory.path);
                changes.push(Change {
                    expected: agreed.get(&path).cloned(),
                    path,
                    content: memory.content,
                });
            }
        }
        Ok(changes)
    }

    /// Stores what a tool of the agent changed; returns what the model has to know about it.
    pub(super) async fn push_memory(
        &self,
        mounts: Vec<Mount>,
        agent_id: &str,
    ) -> Result<Vec<Note>, WorkspaceError> {
        // before the files are compared: parallel tool calls would otherwise take the changes `apply` is making for
        // changes of the agent
        let mut state = self.memory.lock().await;
        if state.stores.is_empty() {
            return Ok(Vec::new());
        }
        let differences = self.compare_files().await?;
        if differences.is_empty() {
            return Ok(Vec::new());
        }
        let contents = self.read_changed(&differences).await?;
        self.know_sandbox(&mut state).await?;
        let state = &mut *state;
        let mut agreed = match state.agreed.take() {
            Some(agreed) => agreed,
            None => self.read_agreed().await?,
        };
        let mut notes = Vec::new();
        let mut changes = Vec::new();
        let mut result = Ok(());
        // a file that was deleted may have made room for others
        let mut differences: Vec<(String, Difference)> = differences.into_iter().collect();
        differences.sort_by_key(|(_, difference)| difference.now.is_some());
        for (full, difference) in differences {
            let Some((mount, path)) = find_mount(&state.stores, &mounts, &full) else {
                agreed.remove(&full);
                notes.extend(lost(&mounts, full, difference, &mut state.reported));
                continue;
            };
            let content = contents.iter().find(|(path, _)| *path == full);
            let content = content.map(|(_, content)| content.as_deref().map_err(|why| *why));
            let place = Place {
                mount,
                full: &full,
                path,
                agent_id,
            };
            let outcome = self
                .store(&place, &difference, content, &mut state.reported)
                .await;
            match outcome {
                Ok(outcome) => {
                    match outcome.end {
                        End::Open => {}
                        End::Settled(content) => agree(&mut agreed, full, content.as_deref()),
                        End::Replace(content) => changes.push(Change {
                            path: full,
                            expected: difference.now,
                            content,
                        }),
                    }
                    notes.extend(outcome.note);
                }
                Err(error) => {
                    result = Err(error);
                    break;
                }
            }
        }
        // what was stored until an error is agreed upon, whatever the error was
        let written = async {
            if !changes.is_empty() {
                let installed = self
                    .install(changes, &mut agreed, &mut state.reported)
                    .await?;
                notes.extend(installed);
            }
            self.write_agreed(&agreed).await
        }
        .await;
        state.agreed = Some(agreed);
        result.and(written).map(|()| notes)
    }
}

fn agree(agreed: &mut BTreeMap<String, String>, path: String, content: Option<&str>) {
    match content {
        Some(content) => agreed.insert(path, content_hash(content)),
        None => agreed.remove(&path),
    };
}

/// Tells about a change in a directory no memory store has (any more), once.
fn lost(
    mounts: &[Mount],
    path: String,
    difference: Difference,
    reported: &mut HashSet<(String, String)>,
) -> Option<Note> {
    let hash = difference.now?;
    let mut text =
        format!("{MEMORY_ROOT}/{path} is NOT saved: no memory store has this directory.");
    if !mounts.is_empty() {
        let directories: Vec<String> = mounts
            .iter()
            .map(|mount| format!("{MEMORY_ROOT}/{}", mount.store.name))
            .collect();
        text.push_str(&format!(" The stores are in {}.", directories.join(", ")));
    }
    reported.insert((path, hash)).then(|| Note::new(text))
}

/// The store a file of the sandbox belongs to, if the setup still has it, and the file's path in it.
fn find_mount<'a, 'b>(
    stores: &BTreeMap<String, String>,
    mounts: &'a [Mount],
    full: &'b str,
) -> Option<(&'a Mount, &'b str)> {
    let (directory, path) = full.split_once('/')?;
    let store_id = stores.get(directory)?;
    let mount = mounts.iter().find(|mount| mount.store.id == *store_id)?;
    Some((mount, path))
}
