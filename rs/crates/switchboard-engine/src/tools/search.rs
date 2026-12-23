//! `glob` and `grep`, both with ripgrep.

use serde::Deserialize;

use super::{ToolResult, input, refused};
use crate::{
    calls::CallEnd,
    workspace::{Desk, shell_word},
};

const MAX_FILES: usize = 500;
const DEFAULT_LINES: u64 = 250;
const MAX_LINES: u64 = 2_000;
const MAX_BYTES: usize = 50_000;

/// Comes after the globs of the model: the last one that matches decides.
const NO_GIT: &str = "--glob '!.git'";

/// ripgrep's way of saying that it found nothing.
const NOTHING_FOUND: i32 = 1;

#[derive(Deserialize)]
pub(super) struct GlobInput {
    pattern: String,
    path: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct GrepInput {
    pattern: String,
    path: Option<String>,
    glob: Option<String>,
    r#type: Option<String>,
    output_mode: OutputMode,
    #[serde(rename = "-i", deserialize_with = "input::flag")]
    ignore_case: bool,
    #[serde(rename = "-A", deserialize_with = "input::number")]
    after: Option<u64>,
    #[serde(rename = "-B", deserialize_with = "input::number")]
    before: Option<u64>,
    #[serde(rename = "-C", alias = "context", deserialize_with = "input::number")]
    around: Option<u64>,
    #[serde(deserialize_with = "input::flag")]
    multiline: bool,
    #[serde(deserialize_with = "input::number")]
    head_limit: Option<u64>,
}

#[derive(Deserialize, Default, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum OutputMode {
    #[default]
    Content,
    FilesWithMatches,
    Count,
}

pub(super) async fn glob(desk: &Desk, input: GlobInput) -> ToolResult {
    if input.pattern.trim().is_empty() {
        return Err(refused("The pattern is empty."));
    }
    let (directory, pattern) = place(&input, |path| desk.absolute(path));
    let script = format!(
        "cd {} && rg --files --hidden --no-ignore --glob {} {NO_GIT} --sortr modified | head -n {}",
        shell_word(&directory),
        shell_word(&pattern),
        MAX_FILES + 1,
    );
    let output = desk.exec(&script).await?;
    let directory = directory.trim_end_matches('/');
    let files: Vec<String> = output
        .stdout
        .lines()
        .map(|file| format!("{directory}/{file}"))
        .collect();
    if files.is_empty() {
        let error = output.stderr.trim();
        return if error.is_empty() {
            Ok(CallEnd::text("No files match."))
        } else {
            Err(refused(error))
        };
    }
    let mut text = files[..files.len().min(MAX_FILES)].join("\n");
    if files.len() > MAX_FILES {
        text.push_str(&format!(
            "\n\n[only the first {MAX_FILES}; use a narrower pattern]"
        ));
    }
    Ok(CallEnd::text(text))
}

/// Where to look and for what: an absolute pattern is split at its first part with a wildcard.
fn place(input: &GlobInput, absolute: impl Fn(&str) -> String) -> (String, String) {
    let Some(inner) = input.pattern.strip_prefix('/') else {
        let directory = input.path.as_deref().unwrap_or(".");
        return (absolute(directory), input.pattern.clone());
    };
    let parts: Vec<&str> = inner.split('/').collect();
    let fixed = parts
        .iter()
        .position(|part| part.contains(['*', '?', '[', '{']))
        .unwrap_or(parts.len() - 1);
    (
        absolute(&format!("/{}", parts[..fixed].join("/"))),
        // a leading slash ties the pattern to the directory
        format!("/{}", parts[fixed..].join("/")),
    )
}

pub(super) async fn grep(desk: &Desk, input: GrepInput) -> ToolResult {
    if input.pattern.is_empty() {
        return Err(refused("The pattern is empty."));
    }
    let limit = input.head_limit.filter(|limit| *limit > 0);
    let limit = limit.unwrap_or(DEFAULT_LINES).min(MAX_LINES);
    let script = format!(
        "set -o pipefail; cd {} && {} | head -n {} | head -c {MAX_BYTES}",
        shell_word(&desk.absolute(".")),
        command(&input, &desk.absolute(input.path.as_deref().unwrap_or("."))),
        limit + 1
    );
    let output = desk.exec(&script).await?;
    if output.stdout.is_empty() {
        return if output.exit_code == NOTHING_FOUND || output.stderr.trim().is_empty() {
            Ok(CallEnd::text("Nothing matches."))
        } else {
            Err(refused(output.stderr.trim()))
        };
    }
    let shown = usize::try_from(limit).unwrap_or(usize::MAX);
    let lines: Vec<&str> = output.stdout.lines().collect();
    let mut text = lines[..lines.len().min(shown)].join("\n");
    if lines.len() > shown || output.stdout.len() >= MAX_BYTES {
        text.push_str("\n\n[there is more; narrow the search or raise head_limit]");
    }
    Ok(CallEnd::text(text))
}

fn command(input: &GrepInput, path: &str) -> String {
    let mut words = vec!["rg --color never --hidden --no-ignore".to_owned()];
    match input.output_mode {
        OutputMode::Content => {
            words.push(
                "--line-number --with-filename --max-columns 500 --max-columns-preview".to_owned(),
            );
            for (option, value) in [
                ("-A", input.after),
                ("-B", input.before),
                ("-C", input.around),
            ] {
                words.extend(value.map(|value| format!("{option} {value}")));
            }
        }
        OutputMode::FilesWithMatches => words.push("--files-with-matches".to_owned()),
        OutputMode::Count => words.push("--count --with-filename".to_owned()),
    }
    if input.ignore_case {
        words.push("--ignore-case".to_owned());
    }
    if input.multiline {
        words.push("--multiline --multiline-dotall".to_owned());
    }
    if let Some(glob) = input.glob.as_deref().filter(|glob| !glob.is_empty()) {
        words.push(format!("--glob {}", shell_word(glob)));
    }
    words.push(NO_GIT.to_owned());
    if let Some(kind) = input.r#type.as_deref().filter(|kind| !kind.is_empty()) {
        words.push(format!("--type {}", shell_word(kind)));
    }
    words.push(format!("--regexp {}", shell_word(&input.pattern)));
    words.push(format!("-- {}", shell_word(path)));
    words.join(" ")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn absolute_patterns_are_split() {
        let place = |pattern: &str, path: Option<&str>| {
            place(
                &GlobInput {
                    pattern: pattern.into(),
                    path: path.map(str::to_owned),
                },
                |path| match path {
                    "." => "/workspace".to_owned(),
                    path if path.starts_with('/') => path.to_owned(),
                    path => format!("/workspace/{path}"),
                },
            )
        };
        let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        assert_eq!(place("**/*.md", None), pair("/workspace", "**/*.md"));
        assert_eq!(place("*.md", Some("docs")), pair("/workspace/docs", "*.md"));
        assert_eq!(
            place("/mnt/memory/**/*.md", None),
            pair("/mnt/memory", "/**/*.md")
        );
        assert_eq!(place("/etc/hosts", None), pair("/etc", "/hosts"));
        assert_eq!(place("/*", None), pair("/", "/*"));
    }

    #[test]
    fn nothing_of_the_input_becomes_a_command() {
        let input: GrepInput = serde_json::from_value(json!({
            "pattern": "a'; rm -rf / #", "-i": "true", "-C": 2, "glob": "*.rs",
        }))
        .expect("an input");
        let command = command(&input, "/workspace/$(id)");
        assert!(command.contains("--ignore-case"));
        assert!(command.contains("-C 2"));
        assert!(command.contains(r"--regexp 'a'\''; rm -rf / #'"));
        assert!(command.ends_with("-- '/workspace/$(id)'"));
    }
}
