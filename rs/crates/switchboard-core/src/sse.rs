//! Server-sent events, as far as model APIs and MCP servers use them: the `data` of each event. The events' names are
//! left out, since the data repeats them.

/// Takes the bytes of a stream in pieces of any size and returns the data of the events they complete.
#[derive(Default)]
pub struct Parser {
    line: Vec<u8>,
    data: Option<String>,
}

impl Parser {
    pub fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        let mut events = Vec::new();
        for piece in bytes.split_inclusive(|byte| *byte == b'\n') {
            self.line.extend_from_slice(piece);
            if piece.ends_with(b"\n") {
                let line = std::mem::take(&mut self.line);
                events.extend(self.end_line(&line));
            }
        }
        events
    }

    fn end_line(&mut self, line: &[u8]) -> Option<String> {
        let line = String::from_utf8_lossy(line);
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            return self.data.take();
        }
        let value = line.strip_prefix("data:")?;
        let value = value.strip_prefix(' ').unwrap_or(value);
        match &mut self.data {
            Some(data) => {
                data.push('\n');
                data.push_str(value);
            }
            None => self.data = Some(value.to_owned()),
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STREAM: &str = "event: a\r\ndata: {\"text\":\"größer\"}\r\n\r\n: comment\n\nevent: b\ndata: one\ndata:two\n\ndata: open";

    #[test]
    fn events_do_not_depend_on_how_the_bytes_arrive() {
        for size in [1, 2, 3, 7, STREAM.len()] {
            let mut parser = Parser::default();
            let events: Vec<String> = STREAM
                .as_bytes()
                .chunks(size)
                .flat_map(|chunk| parser.push(chunk))
                .collect();
            assert_eq!(events, ["{\"text\":\"größer\"}", "one\ntwo"], "{size}");
        }
    }
}
