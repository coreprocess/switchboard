//! Storing one changed file, also when somebody else changed it at the same time.

use std::collections::HashSet;

use switchboard_core::{
    Error,
    memory::{Memory, MemoryAccess, content_hash, validate_memory_content},
};
use switchboard_db::memories::{Expected, Written};

use super::{
    super::{MEMORY_ROOT, Mount, Workspace, WorkspaceError},
    Note,
    files::Difference,
};

/// Where the agent finds its own version of a file that somebody else changed, too.
const CONFLICTS: &str = "/tmp/memory-conflicts";

/// Concurrent writers of one file are merged this often before the file is left to the next tool call.
const MERGE_ATTEMPTS: usize = 4;

/// A changed file, and where it is stored.
pub(super) struct Place<'a> {
    pub mount: &'a Mount,
    /// Below the memory root.
    pub full: &'a str,
    /// Below the store.
    pub path: &'a str,
    /// The agent whose tool ran.
    pub agent_id: &'a str,
}

impl Place<'_> {
    fn shown(&self) -> String {
        format!("{MEMORY_ROOT}/{}", self.full)
    }
}

/// What came of storing one changed file.
#[derive(Default)]
pub(super) struct Outcome {
    pub end: End,
    pub note: Option<Note>,
}

/// Contents are absent when there is no file.
#[derive(Default)]
pub(super) enum End {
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

impl Workspace {
    pub(super) async fn store(
        &self,
        place: &Place<'_>,
        difference: &Difference,
        content: Option<Result<&str, &'static str>>,
        reported: &mut HashSet<(String, String)>,
    ) -> Result<Outcome, WorkspaceError> {
        let shown = place.shown();
        if place.mount.access == MemoryAccess::ReadOnly {
            let stored = self
                .engine
                .db
                .memory(&place.mount.store.id, place.path)
                .await?;
            let content = stored.and_then(|memory| memory.content);
            return Ok(Outcome {
                end: End::Replace(content),
                note: Some(Note::new(format!(
                    "{shown}: this memory is read only; your change was undone."
                ))),
            });
        }
        let expected = match &difference.agreed {
            Some(hash) => Expected::Hash(hash),
            None => Expected::Absent,
        };
        let Some(content) = content else {
            return self.delete(place, expected).await;
        };
        let stored = match content {
            Ok(content) => match self.write(place, content, expected).await? {
                Ok(Written::Done) => Ok(Outcome::settled(Some(content.to_owned()))),
                Ok(Written::Changed(current)) => {
                    self.merge(place, difference, content, current).await?
                }
                Err(reason) => Err(reason),
            },
            Err(reason) => Err(reason.to_owned()),
        };
        Ok(stored.unwrap_or_else(|reason| {
            let hash = difference.now.clone().unwrap_or_default();
            let is_news = reported.insert((place.full.to_owned(), hash));
            Outcome {
                note: is_news.then(|| Note::new(format!("{shown} is NOT saved: {reason}."))),
                ..Outcome::default()
            }
        }))
    }

    /// Writes the stored file in the agent's name, or says why it cannot be stored.
    async fn write(
        &self,
        place: &Place<'_>,
        content: &str,
        expected: Expected<'_>,
    ) -> Result<Result<Written, String>, WorkspaceError> {
        let engine = &self.engine;
        let mut step = engine.db.step(place.agent_id, &engine.owner).await?;
        let store_id = &place.mount.store.id;
        match step
            .write_memory(store_id, place.path, content, expected)
            .await
        {
            Ok(written) => {
                step.commit().await?;
                Ok(Ok(written))
            }
            // the store was deleted just now
            Err(error @ (Error::Invalid(_) | Error::NotFound(_))) => Ok(Err(error.to_string())),
            Err(error) => Err(error.into()),
        }
    }

    async fn delete(
        &self,
        place: &Place<'_>,
        expected: Expected<'_>,
    ) -> Result<Outcome, WorkspaceError> {
        let engine = &self.engine;
        let mut step = engine.db.step(place.agent_id, &engine.owner).await?;
        let store_id = &place.mount.store.id;
        let deleted = match step.delete_memory(store_id, place.path, expected).await {
            Err(Error::NotFound(_)) => return Ok(Outcome::settled(None)),
            deleted => deleted?,
        };
        step.commit().await?;
        Ok(match deleted {
            Written::Done | Written::Changed(None) => Outcome::settled(None),
            Written::Changed(Some(memory)) => Outcome {
                end: End::Replace(memory.content),
                note: Some(Note::new(format!(
                    "{}: somebody else changed this file at the same time, so it was not deleted.",
                    place.shown()
                ))),
            },
        })
    }

    /// Someone else changed the file, too: both changes are kept when they touch different lines.
    async fn merge(
        &self,
        place: &Place<'_>,
        difference: &Difference,
        ours: &str,
        mut current: Option<Memory>,
    ) -> Result<Result<Outcome, String>, WorkspaceError> {
        let shown = place.shown();
        let base = match &difference.agreed {
            Some(hash) => self.content_with_hash(place, hash).await?,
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
                let copy = format!("{CONFLICTS}/{}", place.full);
                self.write_file(&copy, ours.as_bytes()).await?;
                return Ok(Ok(Outcome {
                    end: End::Replace(theirs),
                    note: Some(Note {
                        text: format!(
                            "{shown}: somebody else changed the same lines at the same time. The file now has their \
                             version, and yours is in {copy}. Read the file again and put in what is missing."
                        ),
                        is_conflict: true,
                    }),
                }));
            };
            let expected = match &current {
                Some(memory) => Expected::Hash(&memory.content_sha256),
                None => Expected::Absent,
            };
            match self.write(place, &merged, expected).await? {
                Ok(Written::Done) if merged == ours => {
                    return Ok(Ok(Outcome::settled(Some(merged))));
                }
                Ok(Written::Done) => {
                    return Ok(Ok(Outcome {
                        end: End::Replace(Some(merged)),
                        note: Some(Note::new(format!(
                            "{shown}: somebody else changed this file, too; both changes are in it now."
                        ))),
                    }));
                }
                Ok(Written::Changed(newer)) => current = newer,
                Err(reason) => return Ok(Err(reason)),
            }
        }
        // still not agreed upon: the next tool call tries again
        Ok(Ok(Outcome::default()))
    }

    async fn content_with_hash(
        &self,
        place: &Place<'_>,
        hash: &str,
    ) -> Result<Option<String>, Error> {
        let versions = self
            .engine
            .db
            .memory_versions(&place.mount.store.id, place.path, None, 100)
            .await?;
        Ok(versions
            .into_iter()
            .filter_map(|version| version.content)
            .find(|content| content_hash(content) == hash))
    }
}
