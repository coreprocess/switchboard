//! Addresses of artifacts in texts.

use regex::Regex;
use switchboard_core::artifact::{Address, Right};
use url::Url;

pub(crate) struct Addresses(Regex);

impl Addresses {
    /// Those of the service people reach at `public_url`.
    pub fn new(public_url: &Url) -> Self {
        let origin = regex::escape(&public_url.origin().ascii_serialization());
        // Markdown may have a backslash before the underscore
        let pattern = format!(r"(?i:{origin})/a/art\\?_([0-9A-Za-z]{{8,64}})\b(/edit\b)?");
        Self(Regex::new(&pattern).expect("a valid pattern"))
    }

    /// Each artifact once, in the order they appear. The address for editing counts when both are there.
    pub fn find(&self, text: &str) -> Vec<Address> {
        let mut found: Vec<Address> = Vec::new();
        for parts in self.0.captures_iter(text) {
            let right = match parts.get(2) {
                Some(_) => Right::Edit,
                None => Right::Read,
            };
            let id = format!("art_{}", &parts[1]);
            match found.iter_mut().find(|address| address.id == id) {
                Some(address) => address.right = address.right.max(right),
                None => found.push(Address { id, right }),
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> Vec<(String, Right)> {
        let url = Url::parse("https://lighttable.example.com").expect("an address");
        let addresses = Addresses::new(&url).find(text);
        let pairs = addresses.into_iter();
        pairs.map(|address| (address.id, address.right)).collect()
    }

    #[test]
    fn addresses_are_found_wherever_they_stand() {
        let id = "art_0123456789abcdefABCDEF01";
        for (text, right) in [
            ("https://lighttable.example.com/a/ID", Right::Read),
            ("See https://lighttable.example.com/a/ID.", Right::Read),
            (
                "[Post](https://lighttable.example.com/a/ID/edit), please",
                Right::Edit,
            ),
            ("HTTPS://Lighttable.Example.com/a/ID?x=1#files", Right::Read),
            ("https://lighttable.example.com/a/ID/editor", Right::Read),
            (
                r"https://lighttable.example.com/a/art\_0123456789abcdefABCDEF01/edit",
                Right::Edit,
            ),
            (
                "https://lighttable.example.com/a/ID and https://lighttable.example.com/a/ID/edit",
                Right::Edit,
            ),
        ] {
            let text = text.replace("ID", id);
            assert_eq!(found(&text), [(id.to_owned(), right)], "{text}");
        }
    }

    #[test]
    fn other_addresses_are_none() {
        for text in [
            "https://lighttable.example.com.evil.example/a/art_0123456789",
            "https://lighttable_example.com/a/art_0123456789",
            "http://lighttable.example.com/a/art_0123456789",
            "https://lighttable.example.com:8443/a/art_0123456789",
            "https://lighttable.example.com/l/0123456789",
            "https://lighttable.example.com/a/art_short",
            "https://lighttable.example.com/a/art_0123456789_x",
            "https://lighttable.example.com/a/../art_0123456789",
            "art_0123456789",
        ] {
            assert_eq!(found(text), [], "{text}");
        }
    }
}
