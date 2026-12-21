//! Skills: folders with instructions an agent reads when a task calls for them.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::{Error, Result, Timestamp, memory::validate_memory_path};

pub const MAX_SKILL_BYTES: usize = 10 * 1024 * 1024;
const MAX_SKILL_FILES: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Skill {
    pub id: String,
    /// The workspace it belongs to.
    pub space_id: String,
    /// The name in `SKILL.md`; also the directory name in the sandbox.
    pub name: String,
    pub description: String,
    pub latest_version: i32,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillFile {
    pub path: String,
    pub content: Vec<u8>,
}

/// Name and description from the front matter of `SKILL.md`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillHeader {
    pub name: String,
    pub description: String,
}

/// Checks the files of a skill and reads its header.
pub fn read_skill(files: &[SkillFile]) -> Result<SkillHeader> {
    if files.len() > MAX_SKILL_FILES {
        return Err(Error::invalid(format!(
            "a skill has at most {MAX_SKILL_FILES} files"
        )));
    }
    let bytes: usize = files.iter().map(|file| file.content.len()).sum();
    if bytes > MAX_SKILL_BYTES {
        return Err(Error::invalid(format!(
            "a skill has at most {} MB",
            MAX_SKILL_BYTES >> 20
        )));
    }
    for file in files {
        validate_memory_path(&file.path)?;
    }
    let main = files
        .iter()
        .find(|file| file.path == "SKILL.md")
        .ok_or_else(|| Error::invalid("the skill has no SKILL.md at its top"))?;
    let text = std::str::from_utf8(&main.content)
        .map_err(|_| Error::invalid("SKILL.md is not UTF-8 text"))?;
    let header = parse_header(text).ok_or_else(|| {
        Error::invalid("SKILL.md must start with front matter that has a name and a description")
    })?;
    let name_ok = (1..=64).contains(&header.name.len())
        && header
            .name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    if !name_ok {
        return Err(Error::invalid(
            "SKILL.md: the name takes 1 to 64 letters, digits, '-' and '_'",
        ));
    }
    Ok(header)
}

/// Reads `name` and `description` of the front matter: plain, quoted and folded (`>`, `|`) values.
fn parse_header(text: &str) -> Option<SkillHeader> {
    let body = text.trim_start_matches('\u{feff}').strip_prefix("---")?;
    let (header, _) = body.split_once("\n---")?;
    let mut name = None;
    let mut description = None;
    let mut lines = header.lines().peekable();
    while let Some(line) = lines.next() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let target = match key {
            "name" => &mut name,
            "description" => &mut description,
            _ => continue,
        };
        let first = value.trim();
        let folded = first.starts_with('>') || first.starts_with('|');
        let mut parts = if folded { Vec::new() } else { vec![first] };
        while let Some(next) = lines.next_if(|next| next.starts_with([' ', '\t'])) {
            parts.push(next.trim());
        }
        let joined = parts.join(" ");
        *target = Some(unquote(joined.trim()));
    }
    Some(SkillHeader {
        name: name?,
        description: description?,
    })
}

fn unquote(value: &str) -> String {
    if let Some(inner) = value
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
    {
        return inner.replace("\\\"", "\"").replace("\\\\", "\\");
    }
    if let Some(inner) = value
        .strip_prefix('\'')
        .and_then(|rest| rest.strip_suffix('\''))
    {
        return inner.replace("''", "'");
    }
    value.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(text: &str) -> Result<SkillHeader> {
        read_skill(&[SkillFile {
            path: "SKILL.md".into(),
            content: text.as_bytes().to_vec(),
        }])
    }

    #[test]
    fn reads_plain_quoted_and_folded_headers() {
        let plain =
            skill("---\nname: ops\ndescription: Looks at: logs\n---\n# Ops").expect("plain");
        assert_eq!(plain.description, "Looks at: logs");
        let quoted =
            skill("---\nname: 'ops'\ndescription: \"Says \\\"hi\\\"\"\n---\n").expect("quoted");
        assert_eq!(
            (quoted.name.as_str(), quoted.description.as_str()),
            ("ops", "Says \"hi\"")
        );
        let folded = skill("---\nname: ops\ndescription: >-\n  one\n  two\nlicense: x\n---\n")
            .expect("folded");
        assert_eq!(folded.description, "one two");
    }

    #[test]
    fn refuses_skills_without_header_or_with_paths_outside() {
        assert!(skill("# Ops").is_err());
        assert!(skill("---\nname: ../ops\ndescription: x\n---\n").is_err());
        let outside = SkillFile {
            path: "../x".into(),
            content: Vec::new(),
        };
        assert!(read_skill(&[outside]).is_err());
    }
}
