//! `read`, `write`, `edit` and `share_file`.

use base64::{Engine as _, prelude::BASE64_STANDARD};
use serde::Deserialize;
use switchboard_core::{
    content::{ContentBlock, Source},
    sandbox::SandboxError,
    text::cut_bytes,
};

use super::{ToolError, ToolResult, input, refused};
use crate::{
    calls::{CallEnd, MAX_RESULT_BYTES},
    media::{MAX_PDF_BYTES, PDF, media_type, size_limit},
    workspace::{Desk, WorkspaceError, shell_word},
};

const MAX_LINES: i64 = 2_000;
/// Numbers included, and less than a result may have: what `read` returns is not to be cut again.
const MAX_PAGE_BYTES: usize = MAX_RESULT_BYTES - 1_000;
const MAX_EDIT_BYTES: usize = 10 * 1024 * 1024;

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
pub(super) struct PathInput {
    #[serde(alias = "path")]
    pub file_path: String,
}

pub(super) async fn read(desk: &Desk, input: ReadInput) -> ToolResult {
    let path = desk.absolute(&input.file_path);
    if is_shown(&path) {
        return read_shown(desk, &path).await;
    }
    let (first, last) = lines(&input);
    let word = shell_word(&path);
    let script = format!(
        "[ -d {word} ] && exit {IS_DIRECTORY}; [ -e {word} ] || exit {IS_MISSING}; \
         wc -l < {word} && tail -c 1 {word} | wc -l && \
         sed -n '{first},{last}p;{last}q' {word} | head -c {MAX_RESULT_BYTES}"
    );
    let output = desk.exec(&script).await?;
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
    let mut parts = output.stdout.splitn(3, '\n');
    let mut next = || parts.next().unwrap_or_default();
    let number = |text: &str| text.trim().parse().unwrap_or(0_i64);
    let (breaks, ends_with_break, text) = (number(next()), number(next()), next());
    // the last line may have no line break
    let count = breaks + 1 - ends_with_break;
    if text.is_empty() {
        let why = if first > 1 {
            format!("{path} has no line {first}: it has {count} lines.")
        } else {
            format!("{path} is empty.")
        };
        return Ok(CallEnd::text(why));
    }
    Ok(CallEnd::text(numbered(text, first, count)))
}

/// As many whole lines as fit, with their numbers, and how to go on when there are more. `count` is the number of lines
/// in the file.
fn numbered(text: &str, first: i64, count: i64) -> String {
    let mut shown = String::with_capacity(text.len() + text.len() / 8);
    let mut last = first;
    for (number, line) in (first..).zip(text.lines()) {
        let line = format!("{number:>6}\t{line}\n");
        if shown.len() + line.len() <= MAX_PAGE_BYTES {
            shown.push_str(&line);
            last = number;
            continue;
        }
        if shown.is_empty() {
            shown.push_str(cut_bytes(&line, MAX_PAGE_BYTES));
            shown.push_str(&format!(
                "\n\n[line {number} is longer and cut here; read the rest of it with bash]"
            ));
        }
        break;
    }
    if last < count {
        shown.push_str(&format!(
            "\n[lines {first} to {last} of {count}; read the next ones with view_range]"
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

async fn read_shown(desk: &Desk, path: &str) -> ToolResult {
    let content = load(desk, path, MAX_PDF_BYTES).await?;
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
    Ok(CallEnd {
        content: vec![block],
        ..CallEnd::default()
    })
}

pub(super) async fn write(desk: &Desk, input: WriteInput) -> ToolResult {
    let path = desk.absolute(&input.file_path);
    desk.write_file(&path, input.content.as_bytes()).await?;
    Ok(CallEnd::text(format!(
        "{path} was written ({} bytes).",
        input.content.len()
    )))
}

pub(super) async fn edit(desk: &Desk, input: EditInput) -> ToolResult {
    let path = desk.absolute(&input.file_path);
    let content = load(desk, &path, MAX_EDIT_BYTES).await?;
    let text = String::from_utf8(content)
        .map_err(|_| refused(format!("{path} is not a UTF-8 text file.")))?;
    let (changed, count) =
        replace(&text, &input).map_err(|why| refused(format!("{path}: {why}")))?;
    desk.write_file(&path, changed.as_bytes()).await?;
    Ok(CallEnd::text(match count {
        1 => format!("{path} was changed."),
        count => format!("{path} was changed in {count} places."),
    }))
}

/// The media type a stored file gets: what a reader can look at, else plain text or bytes.
pub(super) fn kind_of(path: &str, content: &[u8]) -> &'static str {
    if let Some(known) = media_type(content) {
        return known;
    }
    let extension = path
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase());
    match extension.as_deref() {
        Some("csv") => "text/csv",
        Some("json") => "application/json",
        _ if std::str::from_utf8(content).is_ok() => "text/plain",
        _ => "application/octet-stream",
    }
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

pub(super) async fn load(desk: &Desk, path: &str, limit: usize) -> Result<Vec<u8>, ToolError> {
    desk.read_file(path, limit)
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
        assert_eq!(numbered("a\nb", 1, 2), "     1\ta\n     2\tb\n");
        assert!(
            numbered("a\nb\n", 5, 9)
                .ends_with("[lines 5 to 6 of 9; read the next ones with view_range]")
        );
        assert!(numbered("a", 1, 2).contains("lines 1 to 1 of 2"));
    }

    #[test]
    fn a_page_ends_with_a_whole_line_and_a_line_too_long_is_cut() {
        let long = "x".repeat(MAX_PAGE_BYTES - 10);
        let page = numbered(&format!("{long}\nsecond\nthird"), 1, 3);
        assert!(page.starts_with(&format!("     1\t{long}\n\n[lines 1 to 1 of 3;")));
        let page = numbered(&format!("{}\nsecond", "ü".repeat(MAX_PAGE_BYTES)), 7, 8);
        assert!(page.contains("[line 7 is longer and cut here;"));
        assert!(page.contains("[lines 7 to 7 of 8;"));
        assert!(page.len() < MAX_RESULT_BYTES);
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
