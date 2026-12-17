//! What the scripts report, and how the output is shown.

use base64::{Engine, engine::general_purpose::STANDARD};
use switchboard_core::sandbox::SandboxError;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum End {
    /// The command ended by itself.
    Done { exit_code: i32 },
    /// It was ended from outside.
    Killed,
    /// Its processes vanished without an exit code.
    Lost,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Report {
    pub end: End,
    size: u64,
    head: Vec<u8>,
    /// Empty when the head is everything.
    tail: Vec<u8>,
}

impl Report {
    /// The report of a script, or nothing while the command runs.
    pub fn parse(text: &str) -> Result<Option<Self>, SandboxError> {
        if text.trim_end() == "running" {
            return Ok(None);
        }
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
        let mut part = || {
            STANDARD
                .decode(lines.next().unwrap_or_default())
                .map_err(|_| unexpected())
        };
        Ok(Some(Self {
            end,
            size,
            head: part()?,
            tail: part()?,
        }))
    }

    pub fn truncated(&self) -> bool {
        !self.tail.is_empty()
    }

    /// The output as text; what is left out is named together with the file that has it.
    pub fn text(&self, path: &str) -> String {
        let mut text = if self.truncated() {
            let (head, tail) = (whole_end(&self.head), whole_start(&self.tail));
            let shown = u64::try_from(head.len() + tail.len()).unwrap_or(u64::MAX);
            format!(
                "{}\n\n[{} bytes left out here; the full output is in {path}]\n\n{}",
                String::from_utf8_lossy(head),
                self.size.saturating_sub(shown),
                String::from_utf8_lossy(tail)
            )
        } else {
            String::from_utf8_lossy(&self.head).into_owned()
        };
        if self.end == End::Lost {
            text.push_str(
                "\n[the command vanished without an exit code: its processes were killed or the sandbox restarted]",
            );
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
            size,
            head: head.to_vec(),
            tail: tail.to_vec(),
        }
    }

    #[test]
    fn reports_are_read() {
        assert_eq!(Report::parse("running\n"), Ok(None));
        assert_eq!(
            Report::parse("done 3 4\nAP9oaQ==\n\n"),
            Ok(Some(Report {
                end: End::Done { exit_code: 3 },
                size: 4,
                head: b"\x00\xffhi".to_vec(),
                tail: Vec::new(),
            }))
        );
        let killed = Report::parse("killed - 0\n\n\n").ok().flatten();
        assert_eq!(killed.map(|report| report.end), Some(End::Killed));
        for bad in [
            "",
            "done x 3\n",
            "done 0\n",
            "what 0 0\n",
            "done 0 3\n!!!\n\n",
        ] {
            assert!(Report::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn short_output_is_shown_as_it_is() {
        let report = report("grün\0\n".as_bytes(), b"", 7);
        assert!(!report.truncated());
        assert_eq!(report.text("/tmp/output"), "grün\u{fffd}\n");
    }

    #[test]
    fn the_cut_splits_no_character() {
        let text = "aüb".as_bytes();
        let report = report(&text[..2], &text[2..], 100);
        assert!(report.truncated());
        assert_eq!(
            report.text("/tmp/output"),
            "a\n\n[98 bytes left out here; the full output is in /tmp/output]\n\nb"
        );
    }

    #[test]
    fn bytes_that_are_no_text_stay_visible() {
        assert_eq!(whole_end(b"\xffab\xc3"), b"\xffab");
        assert_eq!(whole_end(b"\xff\xfe"), b"\xff\xfe");
    }
}
