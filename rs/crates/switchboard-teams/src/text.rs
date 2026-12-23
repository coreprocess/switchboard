//! Names and titles on one line.

use switchboard_core::text::clip;

/// The text on one line without control characters, at most `max` characters long.
pub fn one_line(text: &str, max: usize) -> String {
    let line = text
        .split(|character: char| character.is_whitespace() || character.is_control())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    clip(&line, max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_stay_on_one_line() {
        assert_eq!(
            one_line(" The\n\tlogs\u{0}  stopped ", 100),
            "The logs stopped"
        );
        assert_eq!(one_line("abcdef", 4), "abc…");
    }
}
