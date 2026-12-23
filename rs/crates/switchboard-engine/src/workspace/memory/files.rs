//! The files of the memory in the sandbox, and the list of what both sides agreed on.

use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
};

use futures::{StreamExt, TryStreamExt, stream};
use switchboard_core::{Error, sandbox::SandboxError};

use super::super::{MEMORY_ROOT, Workspace, WorkspaceError};

/// One line per file: hash, two spaces, `<store>/<path>`.
const AGREED: &str = "/var/lib/switchboard/memory";
const STAGE: &str = "/tmp/switchboard-memory";

const PARALLEL_READS: usize = 8;

/// More than a memory may have, so that reading tells a file that is too large from one that fits.
const MAX_MEMORY_BYTES: usize = 1024 * 1024;
const MAX_LIST_BYTES: usize = 64 * 1024 * 1024;

/// A file's text, or why it cannot be a memory.
pub(super) type ReadMemory = Result<String, &'static str>;

/// Compares the files with the list: lines only in the list, then (after a tab) lines only among the files. A file
/// that could not be read must not look like one that was deleted, so a failure of any part is one of the whole.
const COMPARE: &str = r"set -o pipefail
mkdir -p /mnt/memory /var/lib/switchboard && touch /var/lib/switchboard/memory && cd /mnt/memory &&
find . -type f -printf '%P\0' | xargs -0 -r sha256sum -z -- | tr '\0' '\n' | LC_ALL=C sort > /tmp/.memory-now &&
LC_ALL=C sort /var/lib/switchboard/memory | LC_ALL=C comm -3 - /tmp/.memory-now";

/// Carries out the plan for every file that still has the content the plan expects. Names the others, and those that
/// could not be written, each after a word that says which it is. Empty directories make room for a file.
const APPLY: &str = r#"trap 'rm -rf "$stage" "$stage.tar"' EXIT
mkdir -p /mnt/memory "$stage" && tar -xf "$stage.tar" -C "$stage" --no-same-owner && cd /mnt/memory || exit 1
put() {
  if [ -d "$2" ]; then find "./$2" -type d -empty -delete; fi
  mkdir -p -- "$(dirname -- "$2")" && mv -fT -- "$1" "$2"
}
while IFS=$'\t' read -r expected source path; do
  now=-; if [ -f "$path" ]; then now=$(sha256sum < "$path" | cut -c1-64); fi
  if [ "$now" != "$expected" ]; then printf 'changed %s\n' "$path"
  elif [ "$source" = - ]; then rm -f -- "$path" || printf 'failed %s\n' "$path"
  else put "$stage/$source" "$path" || printf 'failed %s\n' "$path"
  fi
done < "$stage/plan""#;

/// A change in the sandbox.
pub(super) struct Change {
    pub path: String,
    /// The content the file must still have; absent when there must be none.
    pub expected: Option<String>,
    /// Absent to delete the file.
    pub content: Option<String>,
}

/// Why a change was not made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Skipped {
    /// The file has another content than expected.
    Changed,
    /// Something is in its way.
    Failed,
}

/// A file that differs from the list.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Difference {
    pub agreed: Option<String>,
    pub now: Option<String>,
}

impl Workspace {
    /// The files that are not as both sides agreed.
    pub(super) async fn compare_files(
        &self,
    ) -> Result<BTreeMap<String, Difference>, WorkspaceError> {
        let output = self.exec(COMPARE).await?;
        if output.exit_code != 0 {
            return Err(SandboxError::Failed(format!(
                "the memory files could not be compared: {}",
                output.stderr.trim()
            ))
            .into());
        }
        Ok(read_differences(&output.stdout))
    }

    /// The new contents of changed files, or why one cannot be stored.
    pub(super) async fn read_changed(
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

    /// Changes files in the sandbox and returns the paths where that was not done.
    pub(super) async fn apply(
        &self,
        changes: &[Change],
    ) -> Result<HashMap<String, Skipped>, WorkspaceError> {
        let mut plan = String::new();
        let mut archive = tar::Builder::new(Vec::new());
        // what is deleted may be in the way of what is written
        let deleted = changes.iter().filter(|change| change.content.is_none());
        let written = changes.iter().filter(|change| change.content.is_some());
        for (number, change) in deleted.chain(written).enumerate() {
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
        self.write_file(&format!("{STAGE}.tar"), &archive).await?;
        let output = self.exec(&format!("stage={STAGE}\n{APPLY}")).await?;
        if output.exit_code != 0 {
            return Err(SandboxError::Failed(format!(
                "the memory files could not be written: {}",
                output.stderr.trim()
            ))
            .into());
        }
        Ok(output.stdout.lines().filter_map(read_skipped).collect())
    }

    pub(super) async fn read_agreed(&self) -> Result<BTreeMap<String, String>, WorkspaceError> {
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

    pub(super) async fn write_agreed(
        &self,
        agreed: &BTreeMap<String, String>,
    ) -> Result<(), WorkspaceError> {
        let mut text = String::new();
        for (path, hash) in agreed {
            let _ = writeln!(text, "{hash}  {path}");
        }
        self.write_file(AGREED, text.as_bytes()).await
    }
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

/// Hash and path of a line of `sha256sum`.
fn read_line(line: &str) -> Option<(&str, &str)> {
    let (hash, path) = line.split_once("  ")?;
    let is_hash = hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit());
    (is_hash && !path.is_empty()).then_some((hash, path))
}

fn read_skipped(line: &str) -> Option<(String, Skipped)> {
    let (why, path) = line.split_once(' ')?;
    let why = match why {
        "changed" => Skipped::Changed,
        _ => Skipped::Failed,
    };
    Some((path.to_owned(), why))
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
