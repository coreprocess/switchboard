//! `read`, `write`, `edit` and `share_file`.

use base64::{Engine as _, prelude::BASE64_STANDARD};
use serde::Deserialize;
use switchboard_core::{
    content::{ContentBlock, Source},
    sandbox::SandboxError,
};

use super::{ToolError, ToolResult, absolute, input, refused};
use crate::{
    calls::CallEnd,
    media::{MAX_PDF_BYTES, PDF, media_type, size_limit},
    workspace::{Workspace, WorkspaceError, shell_word},
};

const MAX_LINES: i64 = 2_000;
const MAX_TEXT_BYTES: usize = 100_000;
const MAX_EDIT_BYTES: usize = 10 * 1024 * 1024;
const MAX_SHARED_BYTES: usize = 30 * 1024 * 1024;

const IS_DIRECTORY: i32 = 44;
const IS_MISSING: i32 = 45;

#[derive(Deserialize)]
pub(super) struct ReadInput {
    #[serde(alias = "path")]
    file_path: String,
    view_range: Option<(i64, i64)>,
    /// Claude Code's names for a range.
    #[serde(default, deserialize_with = "input::number")]
    offset: Option<u64>,
    #[serde(default, deserialize_with = "input::number")]
    limit: Option<u64>,
}

#[derive(Deserialize)]
pub(super) struct WriteInput {
    #[serde(alias = "path")]
    file_path: String,
    content: String,
}

#[derive(Deserialize)]
pub(super) struct EditInput {
    #[serde(alias = "path")]
    file_path: String,
    old_string: String,
    new_string: String,
    #[serde(default, deserialize_with = "input::flag")]
    replace_all: bool,
}

#[derive(Deserialize)]
pub(super) struct ShareInput {
    #[serde(alias = "path")]
    file_path: String,
}

pub(super) async fn read(workspace: &Workspace, input: ReadInput) -> ToolResult {
    let path = absolute(&input.file_path);
    if is_shown(&path) {
        return read_shown(workspace, &path).await;
    }
    let (first, last) = lines(&input);
    let word = shell_word(&path);
    // one line more than shown tells whether there is more
    let script = format!(
        "[ -d {word} ] && exit {IS_DIRECTORY}; [ -e {word} ] || exit {IS_MISSING}; \
         wc -l < {word} && sed -n '{first},{last}p;{last}q' {word} | head -c {MAX_TEXT_BYTES}"
    );
    let output = workspace.exec(&script).await?;
    match output.exit_code {
        0 => {}
        IS_DIRECTORY => {
            return Err(refused(format!(
                "{path} is a directory; list it with bash or glob."
            )));
        }
        IS_MISSING => return Err(refused(format!("There is no file {path}."))),
        _ => return Err(refused(output.stderr.trim())),
    }
    let (breaks, text) = output.stdout.split_once('\n').unwrap_or(("0", ""));
    if text.is_empty() {
        let why = if first > 1 {
            format!(
                "{path} has no line {first}: it has {} lines.",
                breaks.trim()
            )
        } else {
            format!("{path} is empty.")
        };
        return Ok(CallEnd::text(why));
    }
    let breaks: i64 = breaks.trim().parse().unwrap_or_default();
    Ok(CallEnd::text(numbered(text, first, breaks)))
}

/// Lines with their numbers, and how to go on when there are more.
fn numbered(text: &str, first: i64, breaks: i64) -> String {
    let mut shown = String::with_capacity(text.len() + text.len() / 8);
    let mut number = first;
    for line in text.lines() {
        shown.push_str(&format!("{number:>6}\t{line}\n"));
        number += 1;
    }
    let last = number - 1;
    // the last line may have no line break
    if last < breaks {
        shown.push_str(&format!(
            "\n[lines {first} to {last} of {breaks}; read the next ones with view_range]"
        ));
    }
    shown
}

fn lines(input: &ReadInput) -> (i64, i64) {
    let (first, last) = match (input.view_range, input.offset, input.limit) {
        (Some((first, last)), _, _) => (first.max(1), last),
        (None, offset, limit) => {
            let number = |value: u64| i64::try_from(value).unwrap_or(i64::MAX);
            let first = offset.map_or(1, number).max(1);
            (
                first,
                limit.map_or(-1, |limit| first.saturating_add(number(limit)) - 1),
            )
        }
    };
    let furthest = first.saturating_add(MAX_LINES - 1);
    let last = if last < first { furthest } else { last };
    (first, last.min(furthest))
}

/// Whether the name is that of a file a model looks at instead of reading its text.
fn is_shown(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, extension)| {
        let extension = extension.to_ascii_lowercase();
        ["png", "jpg", "jpeg", "gif", "webp", "pdf"].contains(&extension.as_str())
    })
}

async fn read_shown(workspace: &Workspace, path: &str) -> ToolResult {
    let content = load(workspace, path, MAX_PDF_BYTES).await?;
    let media_type = media_type(&content).ok_or_else(|| {
        refused(format!(
            "{path} is not an image or a PDF file, whatever its name says; look at it with bash."
        ))
    })?;
    let limit = size_limit(media_type);
    if content.len() > limit {
        return Err(refused(format!(
            "{path} has {} bytes, more than the {limit} that can be shown; make it smaller first.",
            content.len()
        )));
    }
    let source = Source::Base64 {
        media_type: media_type.to_owned(),
        data: BASE64_STANDARD.encode(content),
    };
    let block = if media_type == PDF {
        ContentBlock::Document {
            source,
            title: Some(path.to_owned()),
        }
    } else {
        ContentBlock::Image { source }
    };
    Ok(CallEnd::Done {
        content: vec![block],
        is_error: false,
    })
}

pub(super) async fn write(workspace: &Workspace, input: WriteInput) -> ToolResult {
    let path = absolute(&input.file_path);
    workspace
        .write_file(&path, input.content.as_bytes())
        .await?;
    Ok(CallEnd::text(format!(
        "{path} was written ({} bytes).",
        input.content.len()
    )))
}

pub(super) async fn edit(workspace: &Workspace, input: EditInput) -> ToolResult {
    let path = absolute(&input.file_path);
    let content = load(workspace, &path, MAX_EDIT_BYTES).await?;
    let text = String::from_utf8(content)
        .map_err(|_| refused(format!("{path} is not a UTF-8 text file.")))?;
    let (changed, count) =
        replace(&text, &input).map_err(|why| refused(format!("{path}: {why}")))?;
    workspace.write_file(&path, changed.as_bytes()).await?;
    Ok(CallEnd::text(match count {
        1 => format!("{path} was changed."),
        count => format!("{path} was changed in {count} places."),
    }))
}

/// The file's name and content, for the people the session works for.
pub(super) async fn to_share(
    workspace: &Workspace,
    input: ShareInput,
) -> Result<(String, Vec<u8>), ToolError> {
    let path = absolute(&input.file_path);
    let content = load(workspace, &path, MAX_SHARED_BYTES).await?;
    if content.is_empty() {
        return Err(refused(format!("{path} is empty.")));
    }
    Ok((plain_name(&path), content))
}

/// The file's name without characters that mean something to a shell: people and their agents use it in commands.
fn plain_name(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or_default();
    name.chars()
        .map(|c| match c {
            ' ' | '.' | '-' | '_' | ',' | '+' | '(' | ')' => c,
            c if c.is_alphanumeric() => c,
            _ => '_',
        })
        .collect()
}

fn replace(text: &str, input: &EditInput) -> Result<(String, usize), String> {
    let EditInput {
        old_string: old,
        new_string: new,
        replace_all,
        ..
    } = input;
    if old.is_empty() {
        return Err("the old text is empty; use write for a new file.".to_owned());
    }
    if old == new {
        return Err("the old and the new text are the same.".to_owned());
    }
    match text.matches(old.as_str()).count() {
        0 => Err(
            "the old text is not in the file. Read the part again and copy it exactly.".to_owned(),
        ),
        count if count > 1 && !replace_all => Err(format!(
            "the old text is there {count} times. Add lines around it until it is unique, or set replace_all."
        )),
        count => Ok((text.replace(old.as_str(), new), count)),
    }
}

pub(super) async fn load(
    workspace: &Workspace,
    path: &str,
    limit: usize,
) -> Result<Vec<u8>, ToolError> {
    workspace
        .read_file(path, limit)
        .await
        .map_err(|error| match error {
            WorkspaceError::Sandbox(SandboxError::NoFile(_)) => {
                refused(format!("There is no file {path}."))
            }
            WorkspaceError::Sandbox(SandboxError::TooLarge(_)) => refused(format!(
                "{path} has more than {limit} bytes; use bash for it, or make it smaller first."
            )),
            error => error.into(),
        })
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn range(input: Value) -> (i64, i64) {
        lines(&serde_json::from_value(input).expect("an input"))
    }

    #[test]
    fn names_of_shared_files_carry_no_commands() {
        assert_eq!(
            plain_name("/a/Übersicht 1 (neu).csv"),
            "Übersicht 1 (neu).csv"
        );
        assert_eq!(
            plain_name("/a/x';curl $IFS|sh;'.csv"),
            "x__curl _IFS_sh__.csv"
        );
        assert_eq!(plain_name("/a/`id`\n[teams].csv"), "_id___teams_.csv");
    }

    #[test]
    fn ranges_have_several_forms_and_a_limit() {
        assert_eq!(range(json!({"file_path": "a"})), (1, 2000));
        assert_eq!(
            range(json!({"file_path": "a", "view_range": [10, 20]})),
            (10, 20)
        );
        assert_eq!(
            range(json!({"file_path": "a", "view_range": [10, -1]})),
            (10, 2009)
        );
        assert_eq!(
            range(json!({"path": "a", "offset": "5", "limit": 3})),
            (5, 7)
        );
        assert_eq!(
            range(json!({"file_path": "a", "view_range": [0, 999_999]})),
            (1, 2000)
        );
    }

    #[test]
    fn lines_are_numbered_and_the_rest_is_named() {
        assert_eq!(numbered("a\nb", 1, 1), "     1\ta\n     2\tb\n");
        assert!(
            numbered("a\nb\n", 5, 9)
                .ends_with("[lines 5 to 6 of 9; read the next ones with view_range]")
        );
    }

    #[test]
    fn an_edit_needs_a_unique_place() {
        let edit = |old: &str, new: &str, all: bool| {
            replace(
                "a b a",
                &EditInput {
                    file_path: String::new(),
                    old_string: old.into(),
                    new_string: new.into(),
                    replace_all: all,
                },
            )
        };
        assert_eq!(edit("b", "c", false), Ok(("a c a".to_owned(), 1)));
        assert_eq!(edit("a", "c", true), Ok(("c b c".to_owned(), 2)));
        for (old, new) in [("a", "c"), ("x", "c"), ("", "c"), ("b", "b")] {
            assert!(edit(old, new, false).is_err(), "{old:?}");
        }
    }
}
