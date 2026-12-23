//! Where things are in a sandbox.

pub(crate) const WORKSPACE: &str = "/workspace";
pub(crate) const SKILLS_ROOT: &str = "/workspace/skills";
pub(crate) const MEMORY_ROOT: &str = "/mnt/memory";
/// Files that came with messages.
pub(crate) const FILES_ROOT: &str = "/mnt/files";
/// Switchboard's own notes.
pub(super) const STATE_ROOT: &str = "/var/lib/switchboard";

/// The working directory of an agent in the sandbox of `owner_id`.
pub(crate) fn home_of(owner_id: &str, agent_id: &str) -> String {
    if owner_id == agent_id {
        WORKSPACE.to_owned()
    } else {
        format!("{WORKSPACE}/agents/{agent_id}")
    }
}

pub(crate) fn skill_dir(name: &str) -> String {
    format!("{SKILLS_ROOT}/{name}")
}

/// Where a file of a message is found. Each file has a directory of its own: two may have the same name.
pub(crate) fn file_path(id: &str, name: &str) -> String {
    format!("{FILES_ROOT}/{id}/{}", plain_name(name))
}

/// The last part of a path without characters that mean something to a shell or to a reader of header lines: people and
/// agents use it in commands and messages.
pub(crate) fn plain_name(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or_default();
    let plain: String = name
        .chars()
        .map(|c| match c {
            ' ' | '.' | '-' | '_' | ',' | '+' | '(' | ')' => c,
            c if c.is_alphanumeric() => c,
            _ => '_',
        })
        .collect();
    match plain.trim() {
        "" | "." | ".." => "file".to_owned(),
        name => name.to_owned(),
    }
}

/// A text as one word of a shell command.
pub(crate) fn shell_word(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_stay_in_their_directory() {
        assert_eq!(
            file_path("file_1", "report 1.pdf"),
            "/mnt/files/file_1/report 1.pdf"
        );
        for bad in ["../../etc/passwd", "/etc/passwd", "a/..", "..", "", "/"] {
            let path = file_path("file_1", bad);
            assert!(path.starts_with("/mnt/files/file_1/"), "{path}");
            assert!(!path.contains(".."), "{path}");
        }
    }

    #[test]
    fn names_carry_no_commands_and_no_headers() {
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
    fn words_carry_no_commands() {
        assert_eq!(shell_word("a'; rm -rf / #"), r"'a'\''; rm -rf / #'");
    }
}
