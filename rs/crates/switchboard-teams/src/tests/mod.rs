//! Behaviour of the whole crate: pods with a real PostgreSQL, and in-memory stand-ins for the platform and the
//! sessions.

mod access;
mod attachments;
mod cards;
mod channel_tools;
mod continuations;
mod conversations;
mod jobs;
mod lifecycle;
mod pods;
mod recovery;
mod store;
mod support;
mod teams;
mod waits;

use regex::Regex;

#[track_caller]
fn assert_matches(text: &str, pattern: &str) {
    let regex = Regex::new(pattern).expect("a valid pattern");
    assert!(regex.is_match(text), "no match for {pattern} in:\n{text}");
}
