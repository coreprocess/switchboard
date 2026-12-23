//! What Teams takes: versions and sizes of cards, messages and pictures, and what its message IDs look like.

use serde_json::Value;
use time::OffsetDateTime;

use crate::platform::{CardJson, ImageLimits};

/// Adaptive Card versions Teams renders.
const CARD_VERSIONS: [&str; 6] = ["1.0", "1.1", "1.2", "1.3", "1.4", "1.5"];
/// Teams accepts about 28 KB per message; the card has to fit with its envelope.
const MAX_CARD_BYTES: usize = 25_000;
/// Teams allows about 28 KB per message including markup; this leaves room for formatting. Teams counts UTF-16 units.
const MAX_MESSAGE_UNITS: usize = 12_000;

/// What Teams shows within a message of a bot.
pub const PICTURES: ImageLimits = ImageLimits {
    types: &["image/jpeg", "image/png", "image/gif"],
    bytes: 1024 * 1024,
    side: 1_024,
    scaled_side: 1_024,
};

/// An error says what the agent has to change.
pub fn check_card(card: &CardJson) -> Result<(), String> {
    let version = card.get("version").and_then(Value::as_str);
    if !version.is_some_and(|version| CARD_VERSIONS.contains(&version)) {
        return Err(format!(
            "card \"version\" must be one of {}",
            CARD_VERSIONS.join(", ")
        ));
    }
    let bytes = Value::Object(card.clone()).to_string().len();
    if bytes > MAX_CARD_BYTES {
        return Err(format!(
            "card is {bytes} bytes; Teams allows at most {MAX_CARD_BYTES}"
        ));
    }
    Ok(())
}

/// Splits text into the messages it takes.
pub fn split_text(text: &str) -> Vec<&str> {
    split_at(text, MAX_MESSAGE_UNITS)
}

/// Parts of at most `max` UTF-16 units, preferring paragraph, then line, then word breaks.
fn split_at(text: &str, max: usize) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut rest = text.trim();
    while let Some(window) = first_units(rest, max) {
        let at = ["\n\n", "\n", " "]
            .iter()
            .filter_map(|border| window.rfind(border))
            .find(|index| *index > window.len() / 2)
            .unwrap_or(window.len());
        parts.push(rest[..at].trim_end());
        rest = rest[at..].trim_start();
    }
    if !rest.is_empty() {
        parts.push(rest);
    }
    parts
}

/// The longest start of `text` with at most `max` UTF-16 units; `None` when all of it fits.
fn first_units(text: &str, max: usize) -> Option<&str> {
    let mut units = 0;
    for (index, character) in text.char_indices() {
        units += character.len_utf16();
        if units > max {
            return Some(&text[..index]);
        }
    }
    None
}

/// Message IDs are numbers that grow; anything else (IDs of other platforms, dot segments) is no message here.
pub fn message_number(message_id: &str) -> Option<u64> {
    let is_number = message_id.len() <= 19 && message_id.bytes().all(|byte| byte.is_ascii_digit());
    is_number.then(|| message_id.parse().ok()).flatten()
}

/// The number is the message's time in milliseconds; `None` for one that cannot be a time.
pub fn sent_at(message_id: &str) -> Option<OffsetDateTime> {
    let millis = message_number(message_id).filter(|_| (12..=14).contains(&message_id.len()))?;
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(millis) * 1_000_000).ok()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::moment::iso;

    #[test]
    fn cards_teams_cannot_show_are_refused() {
        let check = |card: Value| check_card(card.as_object().expect("an object"));
        assert!(check(json!({ "type": "AdaptiveCard", "version": "1.5" })).is_ok());
        let refused = |card: Value| check(card).expect_err("refused");
        assert!(refused(json!({ "type": "AdaptiveCard", "version": "2.0" })).contains("version"));
        let long = json!({ "type": "TextBlock", "text": "x".repeat(25_000) });
        let long = json!({ "type": "AdaptiveCard", "version": "1.5", "body": [long] });
        assert!(refused(long).contains("bytes; Teams allows at most 25000"));
    }

    #[test]
    fn long_text_is_split_at_breaks() {
        assert_eq!(split_at("short", 100), ["short"]);
        assert!(split_at("   ", 100).is_empty());
        let words: Vec<String> = (0..50).map(|index| format!("word{index}")).collect();
        let text = words.join(" ");
        let parts = split_at(&text, 60);
        assert!(parts.iter().all(|part| part.len() <= 60));
        assert_eq!(parts.join(" "), text);
        assert_eq!(split_at("🙂🙂🙂", 4), ["🙂🙂", "🙂"]);
    }

    #[test]
    fn message_ids_are_numbers_that_tell_the_time() {
        let posted = sent_at("1793400000000").expect("a time");
        assert_eq!(iso(posted), "2026-10-30T22:40:00.000Z");
        assert_eq!(message_number("5000"), Some(5_000));
        assert!(sent_at("5000").is_none());
        for wrong in ["", "..", "17934000000x0", "+5", "12345678901234567890"] {
            assert!(message_number(wrong).is_none(), "{wrong}");
        }
    }
}
