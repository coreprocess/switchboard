//! `artifact_upload` and `artifact_download`: files between a sandbox and an artifact. Switchboard carries them, so
//! the sandbox need not reach the service, and never sees a link.

use std::collections::BTreeMap;

use futures::{StreamExt, TryStreamExt, stream};
use serde::Deserialize;
use switchboard_core::artifact::{Actor, ArtifactFile, Artifacts, Link, LinkFor};

use super::{followed, id_of, input, list_files, shown, small};
use crate::{
    calls::CallEnd,
    tools::{ToolError, ToolResult, files::load, refused},
    workspace::{Desk, shell_word},
};

/// A file is held in memory on its way.
const MAX_FILE_BYTES: usize = 30 * 1024 * 1024;
const MAX_FILES: usize = 2_000;
const FILES_AT_ONCE: usize = 4;
const LISTED_FILES: usize = 20;

#[derive(Deserialize)]
pub(super) struct UploadInput {
    #[serde(alias = "file_path")]
    path: String,
    title: Option<String>,
    artifact: Option<String>,
    #[serde(default, deserialize_with = "input::number")]
    based_on: Option<u64>,
    #[serde(default, deserialize_with = "input::flag")]
    keep_files: bool,
}

#[derive(Deserialize)]
pub(super) struct DownloadInput {
    artifact: String,
    #[serde(alias = "file_path")]
    path: String,
    #[serde(default)]
    files: Vec<String>,
    #[serde(default, deserialize_with = "input::number")]
    version: Option<u64>,
}

/// What is to be uploaded: where it is in the sandbox, and its files relative to that.
struct Load {
    root: String,
    files: Vec<ArtifactFile>,
    /// Symbolic links, which are not followed.
    left_out: usize,
}

pub(super) async fn upload(
    desk: &Desk,
    artifacts: &dyn Artifacts,
    by: &Actor,
    input: UploadInput,
    key: &str,
) -> ToolResult {
    let known = match (&input.title, &input.artifact) {
        (None, Some(artifact)) => Some(id_of(artifacts, artifact)?),
        (Some(_), None) => None,
        _ => {
            return Err(refused(
                "Give either `title` for a new artifact or `artifact` for a new version of one.",
            ));
        }
    };
    // before anything is created
    let load = find(desk, &desk.absolute(&input.path)).await?;
    let (id, link_for) = match (known, &input.title) {
        (Some(id), _) => {
            let link_for = LinkFor::Upload {
                based_on: followed(input.based_on),
                keep_files: input.keep_files,
            };
            (id, link_for)
        }
        (None, title) => {
            let title = title.as_deref().unwrap_or_default();
            let made = artifacts.create(by, title, None, key).await?;
            let link_for = LinkFor::Upload {
                based_on: None,
                keep_files: false,
            };
            (made.id, link_for)
        }
    };
    let uploaded = async {
        let link = artifacts.link(by, &id, &link_for).await?;
        send(desk, artifacts, &link, &load, input.keep_files).await
    };
    let uploaded = match uploaded.await {
        Err(ToolError::Workspace(error)) => Err(refused(error.for_model()?)),
        uploaded => uploaded,
    };
    let version = match uploaded {
        // the crew has the artifact already, and other agents of it may be using it
        Err(ToolError::Refused(why)) if input.title.is_some() => {
            return Err(refused(format!(
                "{why}\n\nThe artifact {id} was created, but the upload into it was not confirmed. Go on with \
                 `artifact` instead of `title`, or delete it."
            )));
        }
        uploaded => uploaded?,
    };
    let artifact = match artifacts.get(by, &id).await {
        Ok(artifact) => artifact,
        Err(error) => {
            tracing::warn!(artifact = %id, %error, "an artifact was not read after an upload");
            return Ok(CallEnd::text(format!(
                "Version {version} of {id} has the files now. `artifact_get` shows it with its address."
            )));
        }
    };
    let current = artifact.current.as_ref().map(|current| current.number);
    let mut text = if current == Some(version) {
        format!(
            "Version {version} of {id} has these files now. Its address: {}{}",
            artifact.address,
            list_files(&artifact.files, LISTED_FILES)
        )
    } else {
        // the files that were read are those of somebody else
        let newer = current.map_or_else(String::new, |current| {
            format!(" It is version {current} now.")
        });
        format!(
            "Version {version} of {id} has the files. Somebody replaced it right afterwards.{newer} `artifact_get` \
             shows what it holds. Its address: {}",
            artifact.address
        )
    };
    if load.left_out > 0 {
        text.push_str(&format!(
            "\n\nLeft out, since links are not followed: {} symbolic links.",
            load.left_out
        ));
    }
    if !artifact.is_open_to_people {
        text.push_str(
            "\n\nNo person can open it so far. Share it before you give people its address.",
        );
    }
    Ok(CallEnd::text(text))
}

/// The files at a path: a file itself, or everything in a directory.
async fn find(desk: &Desk, path: &str) -> Result<Load, ToolError> {
    let word = shell_word(path);
    let most = MAX_FILES + 1;
    // one entry per file: kind, size and the path below the directory, which is empty for a file; what cannot be read
    // is an error, except that `find` is cut off (141) after enough entries
    let script = format!(
        "[ -e {word} ] || exit 0; \
         find -H {word} \\( -type f -o -type l \\) -printf '%y %s %P\\0' | head -z -n {most}; \
         ends=(${{PIPESTATUS[@]}}); [ ${{ends[1]}} -eq 0 ] && [ ${{ends[0]}} -eq 0 -o ${{ends[0]}} -eq 141 ]"
    );
    let output = desk
        .exec(&format!("bash -c {}", shell_word(&script)))
        .await?;
    if output.exit_code != 0 {
        return Err(refused(output.stderr.trim()));
    }
    let entries: Vec<(&str, u64, &str)> = output
        .stdout
        .split_terminator('\0')
        .filter_map(|entry| {
            let mut parts = entry.splitn(3, ' ');
            let (kind, size) = (parts.next()?, parts.next()?.parse().ok()?);
            Some((kind, size, parts.next()?))
        })
        .collect();
    let left_out = entries.iter().filter(|(kind, ..)| *kind == "l").count();
    if entries.len() > MAX_FILES {
        return Err(refused(format!(
            "{path} has more than {MAX_FILES} files; pack them into an archive, or choose a smaller directory."
        )));
    }
    let mut files = Vec::with_capacity(entries.len());
    for (_, size, below) in entries.into_iter().filter(|(kind, ..)| *kind == "f") {
        if size > MAX_FILE_BYTES as u64 {
            return Err(refused(format!(
                "{} has {size} bytes, more than the {MAX_FILE_BYTES} of one file here; compress or split it.",
                shown(if below.is_empty() { path } else { below })
            )));
        }
        files.push(ArtifactFile {
            path: below.to_owned(),
            size,
        });
    }
    let mut root = path.to_owned();
    if let [file] = files.as_mut_slice()
        && file.path.is_empty()
        && let Some((directory, name)) = path.rsplit_once('/')
    {
        root = directory.to_owned();
        name.clone_into(&mut file.path);
    }
    if files.is_empty() {
        return Err(refused(format!("There is no file at {path}.")));
    }
    Ok(Load {
        root,
        files,
        left_out,
    })
}

/// Fills a new version and makes it the current one. Returns its number.
async fn send(
    desk: &Desk,
    artifacts: &dyn Artifacts,
    link: &Link,
    found: &Load,
    keep_files: bool,
) -> Result<u32, ToolError> {
    // what the version begins with is announced, too
    let mut sizes: BTreeMap<String, u64> = BTreeMap::new();
    if keep_files {
        let kept = artifacts.manifest(link).await?.files;
        sizes.extend(kept.into_iter().map(|file| (file.path, file.size)));
    }
    // what is really read counts: a file may have changed since it was found
    let sent: Vec<(String, u64)> = stream::iter(found.files.clone())
        .map(|file| async move {
            let path = format!("{}/{}", found.root, file.path);
            let content = load(desk, &path, MAX_FILE_BYTES).await?;
            let size = content.len() as u64;
            artifacts.write_file(link, &file.path, content).await?;
            Ok::<_, ToolError>((file.path, size))
        })
        .buffer_unordered(FILES_AT_ONCE)
        .try_collect()
        .await?;
    sizes.extend(sent);
    Ok(artifacts
        .complete(link, sizes.len(), sizes.values().sum())
        .await?)
}

pub(super) async fn download(
    desk: &Desk,
    artifacts: &dyn Artifacts,
    by: &Actor,
    input: DownloadInput,
) -> ToolResult {
    let id = id_of(artifacts, &input.artifact)?;
    let root = desk.absolute(&input.path);
    let link_for = LinkFor::Read {
        version: small(input.version),
    };
    let link = artifacts.link(by, &id, &link_for).await?;
    let manifest = artifacts.manifest(&link).await?;
    let wanted = choose(&manifest.files, &input.files)?;
    let (link, root) = (&link, root.trim_end_matches('/'));
    let written: Vec<ArtifactFile> = stream::iter(wanted)
        .map(|file| async move {
            let content = artifacts
                .read_file(link, &file.path, MAX_FILE_BYTES)
                .await?;
            let path = format!("{}/{}", root, file.path);
            desk.write_file(&path, &content).await?;
            Ok::<_, ToolError>(ArtifactFile {
                path,
                size: content.len() as u64,
            })
        })
        .buffered(FILES_AT_ONCE)
        .try_collect()
        .await?;
    let version = manifest
        .version
        .map(|number| format!("version {number} of "));
    Ok(CallEnd::text(format!(
        "Written from {}{id}:{}",
        version.unwrap_or_default(),
        list_files(&written, LISTED_FILES)
    )))
}

/// The files that are asked for, by their paths or those of their directories; all when nothing is named.
fn choose(files: &[ArtifactFile], names: &[String]) -> Result<Vec<ArtifactFile>, ToolError> {
    let is_named = |file: &ArtifactFile, name: &str| {
        let name = name.trim_start_matches("./").trim_end_matches('/');
        let below = file.path.strip_prefix(name);
        below.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    if let Some(missing) = names
        .iter()
        .find(|name| !files.iter().any(|file| is_named(file, name)))
    {
        return Err(refused(format!(
            "The artifact has no file {}. It has:{}",
            shown(missing),
            list_files(files, LISTED_FILES)
        )));
    }
    let chosen: Vec<ArtifactFile> = files
        .iter()
        .filter(|file| names.is_empty() || names.iter().any(|name| is_named(file, name)))
        .cloned()
        .collect();
    if chosen.is_empty() {
        return Err(refused("The artifact has no files yet."));
    }
    if chosen.len() > MAX_FILES {
        return Err(refused(format!(
            "These are {} files, more than {MAX_FILES} at once; choose some with `files`.",
            chosen.len()
        )));
    }
    // the service checks paths, too; what is written into a sandbox does not depend on it
    if let Some(bad) = chosen.iter().find(|file| !is_relative(&file.path)) {
        return Err(refused(format!(
            "The path {} leads out of the directory; nothing was written.",
            shown(&bad.path)
        )));
    }
    let too_large: Vec<String> = chosen
        .iter()
        .filter(|file| file.size > MAX_FILE_BYTES as u64)
        .map(|file| shown(&file.path))
        .collect();
    if !too_large.is_empty() {
        return Err(refused(format!(
            "More than {MAX_FILE_BYTES} bytes, the most for one file here: {}. Choose others with `files`.",
            too_large.join(", ")
        )));
    }
    Ok(chosen)
}

fn is_relative(path: &str) -> bool {
    path.split('/')
        .all(|part| !matches!(part, "" | "." | "..") && !part.contains(char::is_control))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(paths: &[&str]) -> Vec<ArtifactFile> {
        let file = |path: &&str| ArtifactFile {
            path: (*path).to_owned(),
            size: 1,
        };
        paths.iter().map(file).collect()
    }

    fn chosen(all: &[ArtifactFile], names: &[&str]) -> Option<Vec<String>> {
        let names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
        let chosen = choose(all, &names).ok()?;
        Some(chosen.iter().map(|file| file.path.clone()).collect())
    }

    #[test]
    fn files_are_chosen_by_name_or_directory() {
        let all = files(&["data/a.csv", "data/b.csv", "data.csv"]);
        for (names, expected) in [
            (vec![], vec!["data/a.csv", "data/b.csv", "data.csv"]),
            (vec!["data"], vec!["data/a.csv", "data/b.csv"]),
            (vec!["./data/"], vec!["data/a.csv", "data/b.csv"]),
            (
                vec!["data/b.csv", "data.csv"],
                vec!["data/b.csv", "data.csv"],
            ),
        ] {
            let got = chosen(&all, &names).expect("files");
            assert_eq!(got, expected, "{names:?}");
        }
        assert_eq!(chosen(&all, &["dat"]), None);
        assert_eq!(chosen(&[], &[]), None);
    }

    #[test]
    fn nothing_is_written_outside_of_the_directory() {
        for bad in [
            "../a",
            "a/../../b",
            "/etc/passwd",
            "a//b",
            "./a",
            "",
            "a\nb",
        ] {
            assert_eq!(chosen(&files(&["ok", bad]), &[]), None, "{bad:?}");
        }
        assert!(chosen(&files(&["Übersicht (1).pdf", "..a/b..c"]), &[]).is_some());
    }

    #[test]
    fn a_file_that_is_too_large_is_named() {
        let mut all = files(&["small", "large"]);
        all[1].size = MAX_FILE_BYTES as u64 + 1;
        let Err(ToolError::Refused(why)) = choose(&all, &[]) else {
            panic!("a refusal");
        };
        assert!(why.contains("\"large\""), "{why}");
        assert_eq!(chosen(&all, &["small"]), Some(vec!["small".to_owned()]));
    }
}
