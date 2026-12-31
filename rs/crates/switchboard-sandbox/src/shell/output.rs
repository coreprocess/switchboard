//! What the scripts report, and how the output is shown.

use base64::{Engine, engine::general_purpose::STANDARD};
use switchboard_core::sandbox::SandboxError;

use super::disk::Disk;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum End {
    /// The command ended by itself.
    Done { exit_code: i32 },
    /// It was ended from outside.
    Killed,
    /// Its processes vanished without an exit code, or the disk had no room for the code.
    Lost,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Report {
    pub end: End,
    /// Absent when the sandbox could not say.
    pub disk: Option<Disk>,
    size: u64,
    head: Vec<u8>,
    /// Empty when the head is everything, or when the rest was not kept.
    tail: Vec<u8>,
}

/// What a script says about a command.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Answer {
    Running,
    /// Nothing was started: the disk has no room for the command's files.
    Full,
    Ended(Report),
}

impl Answer {
    pub fn parse(text: &str) -> Result<Self, SandboxError> {
        match text.trim_end() {
            "running" => Ok(Self::Running),
            "full" => Ok(Self::Full),
            _ => Report::parse(text).map(Self::Ended),
        }
    }
}

impl Report {
    /// About a command nobody waited for: nothing is known of its end or its output.
    pub fn unfinished() -> Self {
        Self {
            end: End::Killed,
            disk: None,
            size: 0,
            head: Vec::new(),
            tail: Vec::new(),
        }
    }

    /// The report of a script about a command that ended.
    pub fn parse(text: &str) -> Result<Self, SandboxError> {
        let unexpected = || SandboxError::Failed("the shell gave an unexpected answer".to_owned());
        let mut lines = text.lines();
        let mut words = lines.next().unwrap_or_default().split(' ');
        let (state, code, size) = (words.next(), words.next(), words.next());
        let end = match state {
            Some("done") => End::Done {
                exit_code: code
                    .and_then(|code| code.parse().ok())
                    .ok_or_else(unexpected)?,
            },
            Some("killed") => End::Killed,
            Some("lost") => End::Lost,
            _ => return Err(unexpected()),
        };
        let size = size
            .and_then(|size| size.parse().ok())
            .ok_or_else(unexpected)?;
        let disk = Disk::parse(words);
        let mut part = || {
            STANDARD
                .decode(lines.next().unwrap_or_default())
                .map_err(|_| unexpected())
        };
        Ok(Self {
            end,
            disk,
            size,
            head: part()?,
            tail: part()?,
        })
    }

    pub fn truncated(&self) -> bool {
        self.left_out() > 0
    }

    /// How many bytes of the output are not in the report.
    fn left_out(&self) -> u64 {
        let shown = u64::try_from(self.head.len() + self.tail.len()).unwrap_or(u64::MAX);
        self.size.saturating_sub(shown)
    }

    /// The output as text; what is left out is named together with the file that has it, if one has.
    pub fn text(&self, path: Option<&str>) -> String {
        let mut text = if self.truncated() {
            let (head, tail) = (whole_end(&self.head), whole_start(&self.tail));
            let shown = u64::try_from(head.len() + tail.len()).unwrap_or(u64::MAX);
            let left_out = self.size.saturating_sub(shown);
            let (head, tail) = (String::from_utf8_lossy(head), String::from_utf8_lossy(tail));
            match path {
                Some(path) => format!(
                    "{head}\n\n[{left_out} bytes left out here; the full output is in {path}]\n\n{tail}"
                ),
                None => format!("{head}\n\n[{left_out} bytes after this were not kept]{tail}"),
            }
        } else {
            String::from_utf8_lossy(&self.head).into_owned()
        };
        if self.end == End::Lost {
            text.push_str(if self.disk.is_some_and(|disk| disk.is_full()) {
                "\n[the command left no exit code, and maybe not all of its output: the disk is full]"
            } else {
                "\n[the command vanished without an exit code: its processes were killed or the sandbox restarted]"
            });
        }
        // JSON documents in PostgreSQL cannot hold this character
        text.replace('\0', "\u{fffd}")
    }
}

/// Without a character at the end that the cut split.
fn whole_end(bytes: &[u8]) -> &[u8] {
    match std::str::from_utf8(bytes) {
        Err(error) if error.error_len().is_none() => &bytes[..error.valid_up_to()],
        // Bytes that are no text at all come before the cut, if anywhere; the rest is looked at by itself
        Err(error) => {
            let checked = error.valid_up_to() + error.error_len().unwrap_or(1);
            &bytes[..checked + whole_end(&bytes[checked..]).len()]
        }
        Ok(_) => bytes,
    }
}

/// Without the rest of a character at the start that the cut split.
fn whole_start(bytes: &[u8]) -> &[u8] {
    let rest = bytes
        .iter()
        .take(3)
        .take_while(|byte| **byte & 0b1100_0000 == 0b1000_0000)
        .count();
    &bytes[rest..]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(head: &[u8], tail: &[u8], size: u64) -> Report {
        Report {
            end: End::Done { exit_code: 0 },
            disk: None,
            size,
            head: head.to_vec(),
            tail: tail.to_vec(),
        }
    }

    #[test]
    fn reports_are_read() {
        assert_eq!(Answer::parse("running\n"), Ok(Answer::Running));
        assert_eq!(Answer::parse("full\n"), Ok(Answer::Full));
        let done = Report {
            end: End::Done { exit_code: 3 },
            disk: None,
            size: 4,
            head: b"\x00\xffhi".to_vec(),
            tail: Vec::new(),
        };
        // a sandbox that cannot say how full its disk is leaves the numbers out
        for without_disk in ["done 3 4\nAP9oaQ==\n\n", "done 3 4 \nAP9oaQ==\n\n"] {
            assert_eq!(Report::parse(without_disk).as_ref(), Ok(&done));
        }
        let with_disk = Answer::parse("done 3 4 1000 400 50 20\nAP9oaQ==\n\n");
        let disk = Disk {
            bytes: 1000,
            free_bytes: 400,
            inodes: 50,
            free_inodes: 20,
        };
        assert_eq!(
            with_disk,
            Ok(Answer::Ended(Report {
                disk: Some(disk),
                ..done
            }))
        );
        let killed = Report::parse("killed - 0\n\n\n");
        assert_eq!(killed.map(|report| report.end), Ok(End::Killed));
        for bad in [
            "",
            "done x 3\n",
            "done 0\n",
            "what 0 0\n",
            "done 0 3\n!!!\n\n",
        ] {
            assert!(Answer::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn short_output_is_shown_as_it_is() {
        let report = report("grün\0\n".as_bytes(), b"", 7);
        assert!(!report.truncated());
        assert_eq!(report.text(Some("/tmp/output")), "grün\u{fffd}\n");
    }

    #[test]
    fn the_cut_splits_no_character() {
        let text = "aüb".as_bytes();
        let report = report(&text[..2], &text[2..], 100);
        assert!(report.truncated());
        assert_eq!(
            report.text(Some("/tmp/output")),
            "a\n\n[98 bytes left out here; the full output is in /tmp/output]\n\nb"
        );
    }

    #[test]
    fn output_without_a_file_names_what_was_not_kept() {
        let report = report(b"abc", b"", 10);
        assert!(report.truncated());
        assert_eq!(
            report.text(None),
            "abc\n\n[7 bytes after this were not kept]"
        );
    }

    #[test]
    fn a_command_without_an_exit_code_says_why_when_the_disk_is_full() {
        let lost = |disk: &str| {
            let answer = format!("lost - 3 {disk}\naGkK\n\n");
            Report::parse(&answer).expect("a report").text(None)
        };
        assert_eq!(
            lost("8388608 0 100 50"),
            "hi\n\n[the command left no exit code, and maybe not all of its output: the disk is full]"
        );
        for roomy in ["8388608 4194304 100 50", ""] {
            assert!(
                lost(roomy).ends_with("its processes were killed or the sandbox restarted]"),
                "{roomy}"
            );
        }
    }

    #[test]
    fn bytes_that_are_no_text_stay_visible() {
        assert_eq!(whole_end(b"\xffab\xc3"), b"\xffab");
        assert_eq!(whole_end(b"\xff\xfe"), b"\xff\xfe");
    }
}
