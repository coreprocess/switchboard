//! Memory stores as directories: changes of other sessions come into the sandbox before a tool runs, changes of this
//! session are stored after it.
//!
//! A list in the sandbox says which content each file had when both sides last agreed. A file that differs from it
//! was changed here; a stored file that differs from it was changed by someone else.

use std::{
    collections::{BTreeMap, HashSet},
    fmt::Write as _,
};

use futures::{StreamExt, TryStreamExt, stream};
use switchboard_core::{
    Error,
    memory::{Memory, MemoryActor, content_hash, validate_memory_content, validate_memory_path},
    sandbox::SandboxError,
    session::MemoryAccess,
};
use switchboard_db::memories::{Expected, Written};

use super::{MEMORY_ROOT, Mount, Workspace, WorkspaceError, shell_word};

/// One line per file: hash, two spaces, `<store>/<path>`.
const AGREED: &str = "/var/lib/switchboard/memory";
const STAGE: &str = "/tmp/switchboard-memory";
const CONFLICTS: &str = "/tmp/memory-conflicts";

/// Concurrent writers of one file are merged this often before the file is left to the next tool call.
const MERGE_ATTEMPTS: usize = 4;
const PARALLEL_READS: usize = 8;
/// More than a memory may have, so that reading tells a file that is too large from one that fits.
const MAX_MEMORY_BYTES: usize = 1024 * 1024;
const MAX_LIST_BYTES: usize = 64 * 1024 * 1024;

/// A file's text, or why it cannot be a memory.
type ReadMemory = Result<String, &'static str>;

/// Compares the files with the list: lines only in the list, then (after a tab) lines only among the files.
const COMPARE: &str = r"mkdir -p /mnt/memory /var/lib/switchboard && touch /var/lib/switchboard/memory && cd /mnt/memory &&
find . -type f -printf '%P\0' | xargs -0 -r sha256sum -z | tr '\0' '\n' | LC_ALL=C sort > /tmp/.memory-now &&
LC_ALL=C sort /var/lib/switchboard/memory | LC_ALL=C comm -3 - /tmp/.memory-now";

/// Carries out the plan for every file that still has the content the plan expects; names the others.
const APPLY: &str = r#"cd /mnt/memory && while IFS=$'\t' read -r expected source path; do
  now=-; if [ -f "$path" ]; then now=$(sha256sum < "$path" | cut -c1-64); fi
  if [ "$now" != "$expected" ]; then printf '%s\n' "$path"; continue; fi
  if [ "$source" = - ]; then rm -f -- "$path"; else mkdir -p -- "$(dirname -- "$path")" && mv -f -- "$stage/$source" "$path"; fi
done < "$stage/plan"; rm -rf "$stage""#;

#[derive(Default)]
pub(super) struct MemoryState {
    /// The sandbox this is about; a new one starts without files.
    sandbox_id: String,
    /// Path below the memory root → hash both sides agree on; absent until it was read from the sandbox.
    agreed: Option<BTreeMap<String, String>>,
    /// Files that cannot be stored, as the model was told about them: path and hash.
    reported: HashSet<(String, String)>,
}

/// A change in the sandbox.
struct Change {
    path: String,
    /// The content the file must still have; absent when there must be none.
    expected: Option<String>,
    /// Absent to delete the file.
    content: Option<String>,
}

/// A file that differs from the list.
#[derive(Debug, Default, PartialEq, Eq)]
struct Difference {
    agreed: Option<String>,
    now: Option<String>,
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

    /// Brings changes of other sessions into the sandbox.
    pub async fn pull_memory(&self) -> Result<(), WorkspaceError> {
        if !self.has_memory() {
            return Ok(());
        }
        let mounts = self.mounts().await?;
        let mut state = self.memory.lock().await;
        self.know_sandbox(&mut state).await?;
        let agreed = match state.agreed.take() {
            Some(agreed) => agreed,
            None => self.read_agreed().await?,
        };
        let (agreed, result) = self.pull(mounts, agreed).await;
        state.agreed = Some(agreed);
        result
    }

    async fn pull(
        &self,
        mounts: &[Mount],
        mut agreed: BTreeMap<String, String>,
    ) -> (BTreeMap<String, String>, Result<(), WorkspaceError>) {
        let result = async {
            // the files of a store that was renamed or archived meanwhile
            let mut changes: Vec<Change> = agreed
                .iter()
                .filter(|(path, _)| find_mount(mounts, path).is_none())
                .map(|(path, hash)| Change {
                    path: path.clone(),
                    expected: Some(hash.clone()),
                    content: None,
                })
                .collect();
            for mount in mounts {
                changes.extend(self.foreign_changes(mount, &agreed).await?);
            }
            if changes.is_empty() {
                return Ok(());
            }
            let skipped = self.apply(&changes).await?;
            for change in changes {
                if !skipped.contains(&change.path) {
                    agree(&mut agreed, change.path, change.content.as_deref());
                }
            }
            self.write_agreed(&agreed).await
        }
        .await;
        (agreed, result)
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

    /// Stores what a tool changed; returns what the model has to know about it.
    pub async fn push_memory(&self) -> Result<Vec<String>, WorkspaceError> {
        if !self.has_memory() {
            return Ok(Vec::new());
        }
        let mounts = self.mounts().await?;
        // before the files are compared: parallel tool calls would otherwise take the changes `apply` is making for
        // changes of the agent
        let mut state = self.memory.lock().await;
        let output = self.exec(COMPARE).await?;
        if output.exit_code != 0 {
            return Err(SandboxError::Failed(format!(
                "the memory files could not be compared: {}",
                output.stderr.trim()
            ))
            .into());
        }
        let differences = read_differences(&output.stdout);
        if differences.is_empty() {
            return Ok(Vec::new());
        }
        let contents = self.read_changed(&differences).await?;
        self.know_sandbox(&mut state).await?;
        let mut agreed = match state.agreed.take() {
            Some(agreed) => agreed,
            None => self.read_agreed().await?,
        };
        let mut notes = Vec::new();
        let mut changes = Vec::new();
        let mut result = Ok(());
        for (full, difference) in differences {
            let Some((mount, path)) = find_mount(mounts, &full) else {
                agreed.remove(&full);
                notes.extend(lost(mounts, full, difference, &mut state.reported));
                continue;
            };
            let content = contents.iter().find(|(path, _)| *path == full);
            let content = content.map(|(_, content)| content.as_deref().map_err(|why| *why));
            let outcome = self
                .store(mount, path, &difference, content, &mut state.reported)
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
                let skipped = self.apply(&changes).await?;
                for change in changes {
                    // a file that changed again stays a difference, which the next tool call stores
                    if !skipped.contains(&change.path) {
                        agree(&mut agreed, change.path, change.content.as_deref());
                    }
                }
            }
            self.write_agreed(&agreed).await
        }
        .await;
        state.agreed = Some(agreed);
        result.and(written).map(|()| notes)
    }

    /// The new contents of changed files, or why one cannot be stored.
    async fn read_changed(
        &self,
        differences: &BTreeMap<String, Difference>,
    ) -> Result<Vec<(String, ReadMemory)>, WorkspaceError> {
        let reads: Vec<_> = differences
            .iter()
            .filter(|(_, difference)| difference.now.is_some())
            .map(|(path, _)| self.read_memory(path))
            .collect();
        stream::iter(reads)
            .buffer_unordered(PARALLEL_READS)
            .try_collect()
            .await
    }

    async fn read_memory(&self, path: &str) -> Result<(String, ReadMemory), WorkspaceError> {
        let file = format!("{MEMORY_ROOT}/{path}");
        let content = match self.read_file(&file, MAX_MEMORY_BYTES).await {
            Ok(bytes) => String::from_utf8(bytes).map_err(|_| "it is not UTF-8 text"),
            Err(WorkspaceError::Sandbox(SandboxError::TooLarge(_))) => Err("it is too large"),
            Err(error) => return Err(error),
        };
        Ok((path.to_owned(), content))
    }

    async fn store(
        &self,
        mount: &Mount,
        path: &str,
        difference: &Difference,
        content: Option<Result<&str, &'static str>>,
        reported: &mut HashSet<(String, String)>,
    ) -> Result<Outcome, WorkspaceError> {
        let db = &self.engine.db;
        let shown = format!("{MEMORY_ROOT}/{}/{path}", mount.store.name);
        if mount.access == MemoryAccess::ReadOnly {
            let stored = db.memory(&mount.store.id, path).await?;
            let content = stored.and_then(|memory| memory.content);
            return Ok(Outcome {
                end: End::Replace(content),
                note: Some(format!(
                    "{shown}: this memory is read only; your change was undone."
                )),
            });
        }
        let actor = MemoryActor::Session {
            session_id: self.session_id.clone(),
        };
        let expected = match &difference.agreed {
            Some(hash) => Expected::Hash(hash),
            None => Expected::Absent,
        };
        let Some(content) = content else {
            return self.delete(mount, path, expected, &actor, &shown).await;
        };
        let storable = content.map_err(str::to_owned).and_then(|content| {
            validate_memory_path(path)
                .and_then(|()| validate_memory_content(content))
                .map(|()| content)
                .map_err(|error| error.to_string())
        });
        let content = match storable {
            Ok(content) => content,
            Err(reason) => {
                let hash = difference.now.clone().unwrap_or_default();
                let is_news = reported.insert((shown.clone(), hash));
                return Ok(Outcome {
                    note: is_news.then(|| format!("{shown} is NOT saved: {reason}.")),
                    ..Outcome::default()
                });
            }
        };
        let written = db
            .write_memory(&mount.store.id, path, content, expected, &actor)
            .await?;
        let current = match written {
            Written::Done => return Ok(Outcome::settled(Some(content.to_owned()))),
            Written::Changed(current) => current,
        };
        self.merge(mount, path, difference, content, current, &actor, &shown)
            .await
    }

    async fn delete(
        &self,
        mount: &Mount,
        path: &str,
        expected: Expected<'_>,
        actor: &MemoryActor,
        shown: &str,
    ) -> Result<Outcome, WorkspaceError> {
        let deleted = self
            .engine
            .db
            .delete_memory(&mount.store.id, path, expected, actor)
            .await?;
        Ok(match deleted {
            Written::Done | Written::Changed(None) => Outcome::settled(None),
            Written::Changed(Some(memory)) => Outcome {
                end: End::Replace(memory.content),
                note: Some(format!(
                    "{shown}: another session changed this file at the same time, so it was not deleted."
                )),
            },
        })
    }

    /// Someone else changed the file, too: both changes are kept when they touch different lines.
    #[expect(
        clippy::too_many_arguments,
        reason = "one step of `store`, in a function of its own"
    )]
    async fn merge(
        &self,
        mount: &Mount,
        path: &str,
        difference: &Difference,
        ours: &str,
        mut current: Option<Memory>,
        actor: &MemoryActor,
        shown: &str,
    ) -> Result<Outcome, WorkspaceError> {
        let db = &self.engine.db;
        let base = match &difference.agreed {
            Some(hash) => self.content_with_hash(mount, path, hash).await?,
            None => None,
        };
        for _ in 0..MERGE_ATTEMPTS {
            let theirs = current.as_ref().and_then(|memory| memory.content.clone());
            let merged = match (&base, &theirs) {
                // deleted by the others, changed here: the change wins
                (_, None) => Some(ours.to_owned()),
                (_, Some(theirs)) if theirs == ours => Some(ours.to_owned()),
                (Some(base), Some(theirs)) => diffy::merge(base, ours, theirs).ok(),
                (None, Some(_)) => None,
            };
            let Some(merged) = merged.filter(|text| validate_memory_content(text).is_ok()) else {
                let copy = format!("{CONFLICTS}/{}/{path}", mount.store.name);
                self.write_file(&copy, ours.as_bytes()).await?;
                return Ok(Outcome {
                    end: End::Replace(theirs),
                    note: Some(format!(
                        "{shown}: another session changed the same lines at the same time. The file now has its \
                         version, and yours is in {copy}. Read the file again and put in what is missing."
                    )),
                });
            };
            let expected = match &current {
                Some(memory) => Expected::Hash(&memory.content_sha256),
                None => Expected::Absent,
            };
            let written = db
                .write_memory(&mount.store.id, path, &merged, expected, actor)
                .await?;
            match written {
                Written::Done if merged == ours => {
                    return Ok(Outcome::settled(Some(merged)));
                }
                Written::Done => {
                    return Ok(Outcome {
                        end: End::Replace(Some(merged)),
                        note: Some(format!(
                            "{shown}: another session changed this file, too; both changes are in it now."
                        )),
                    });
                }
                Written::Changed(newer) => current = newer,
            }
        }
        // still not agreed upon: the next tool call tries again
        Ok(Outcome::default())
    }

    async fn content_with_hash(
        &self,
        mount: &Mount,
        path: &str,
        hash: &str,
    ) -> Result<Option<String>, Error> {
        let versions = self
            .engine
            .db
            .memory_versions(&mount.store.id, path, 100)
            .await?;
        Ok(versions
            .into_iter()
            .filter_map(|version| version.content)
            .find(|content| content_hash(content) == hash))
    }

    /// Changes files in the sandbox and returns the paths that had another content than expected.
    async fn apply(&self, changes: &[Change]) -> Result<HashSet<String>, WorkspaceError> {
        let mut plan = String::new();
        let mut archive = tar::Builder::new(Vec::new());
        for (number, change) in changes.iter().enumerate() {
            let expected = change.expected.as_deref().unwrap_or("-");
            match &change.content {
                Some(content) => {
                    append(&mut archive, &number.to_string(), content)?;
                    let _ = writeln!(plan, "{expected}\t{number}\t{}", change.path);
                }
                None => {
                    let _ = writeln!(plan, "{expected}\t-\t{}", change.path);
                }
            }
        }
        append(&mut archive, "plan", &plan)?;
        let archive = archive.into_inner().map_err(Error::internal)?;
        let tar = format!("{STAGE}.tar");
        self.write_file(&tar, &archive).await?;
        let script = format!(
            "stage={}; mkdir -p {MEMORY_ROOT} \"$stage\" && tar -xf {tar} -C \"$stage\" --no-same-owner && rm {tar} \
             && {APPLY}",
            shell_word(STAGE)
        );
        let output = self.exec(&script).await?;
        if output.exit_code != 0 {
            return Err(SandboxError::Failed(format!(
                "the memory files could not be written: {}",
                output.stderr.trim()
            ))
            .into());
        }
        Ok(output.stdout.lines().map(str::to_owned).collect())
    }

    async fn read_agreed(&self) -> Result<BTreeMap<String, String>, WorkspaceError> {
        let content = match self.read_file(AGREED, MAX_LIST_BYTES).await {
            Ok(content) => content,
            Err(WorkspaceError::Sandbox(SandboxError::NoFile(_))) => Vec::new(),
            Err(error) => return Err(error),
        };
        let text = String::from_utf8_lossy(&content);
        Ok(text
            .lines()
            .filter_map(read_line)
            .map(|(hash, path)| (path.to_owned(), hash.to_owned()))
            .collect())
    }

    async fn write_agreed(&self, agreed: &BTreeMap<String, String>) -> Result<(), WorkspaceError> {
        let mut text = String::new();
        for (path, hash) in agreed {
            let _ = writeln!(text, "{hash}  {path}");
        }
        self.write_file(AGREED, text.as_bytes()).await
    }
}

/// What came of storing one changed file.
#[derive(Default)]
struct Outcome {
    end: End,
    note: Option<String>,
}

/// Contents are absent when there is no file.
#[derive(Default)]
enum End {
    /// Both sides still differ.
    #[default]
    Open,
    /// Both sides have this now.
    Settled(Option<String>),
    /// The sandbox's file has to become this.
    Replace(Option<String>),
}

impl Outcome {
    fn settled(content: Option<String>) -> Self {
        Self {
            end: End::Settled(content),
            ..Self::default()
        }
    }
}

fn agree(agreed: &mut BTreeMap<String, String>, path: String, content: Option<&str>) {
    match content {
        Some(content) => agreed.insert(path, content_hash(content)),
        None => agreed.remove(&path),
    };
}

fn append(
    archive: &mut tar::Builder<Vec<u8>>,
    name: &str,
    content: &str,
) -> Result<(), WorkspaceError> {
    let mut header = tar::Header::new_gnu();
    header.set_size(content.len() as u64);
    header.set_mode(0o644);
    archive
        .append_data(&mut header, name, content.as_bytes())
        .map_err(Error::internal)?;
    Ok(())
}

/// Tells about a change in a directory no memory store has (any more), once.
fn lost(
    mounts: &[Mount],
    path: String,
    difference: Difference,
    reported: &mut HashSet<(String, String)>,
) -> Option<String> {
    let hash = difference.now?;
    let mut text = format!("{MEMORY_ROOT}/{path} is NOT saved: no memory store has this directory");
    if !reported.insert((path, hash)) {
        return None;
    }
    if !mounts.is_empty() {
        let directories: Vec<String> = mounts
            .iter()
            .map(|mount| format!("{MEMORY_ROOT}/{}", mount.store.name))
            .collect();
        let _ = write!(text, ". The stores are in {}", directories.join(", "));
    }
    Some(text + ".")
}

fn find_mount<'a, 'b>(mounts: &'a [Mount], full: &'b str) -> Option<(&'a Mount, &'b str)> {
    let (store, path) = full.split_once('/')?;
    let mount = mounts.iter().find(|mount| mount.store.name == store)?;
    Some((mount, path))
}

/// Hash and path of a line of `sha256sum`.
fn read_line(line: &str) -> Option<(&str, &str)> {
    let (hash, path) = line.split_once("  ")?;
    let is_hash = hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit());
    (is_hash && !path.is_empty()).then_some((hash, path))
}

fn read_differences(output: &str) -> BTreeMap<String, Difference> {
    let mut differences: BTreeMap<String, Difference> = BTreeMap::new();
    for line in output.lines() {
        let (is_now, line) = match line.strip_prefix('\t') {
            Some(line) => (true, line),
            None => (false, line),
        };
        // parts of a name with a line break don't look like this; such a file is not stored
        let Some((hash, path)) = read_line(line) else {
            continue;
        };
        let difference = differences.entry(path.to_owned()).or_default();
        if is_now {
            difference.now = Some(hash.to_owned());
        } else {
            difference.agreed = Some(hash.to_owned());
        }
    }
    differences
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn differences_are_read() {
        let (old, new) = ("a".repeat(64), "b".repeat(64));
        let output = format!(
            "{old}  notes/changed.md\n\t{new}  notes/changed.md\n{old}  notes/deleted.md\n\t{new}  notes/new one.md\n\
             \tsecond half of a name\n"
        );
        let differences = read_differences(&output);
        assert_eq!(differences.len(), 3);
        assert_eq!(
            differences["notes/changed.md"],
            Difference {
                agreed: Some(old.clone()),
                now: Some(new.clone())
            }
        );
        assert_eq!(differences["notes/deleted.md"].now, None);
        assert_eq!(differences["notes/new one.md"].agreed, None);
    }
}
