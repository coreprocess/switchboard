//! Identifiers: a prefix that names the kind, then 24 random characters.

const ALPHABET: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
const RANDOM_CHARS: usize = 24;

/// The kinds of things that have an identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Agent,
    Crew,
    Profession,
    Environment,
    Credential,
    MemoryStore,
    Memory,
    MemoryVersion,
    Skill,
    File,
    Event,
    Loop,
    Card,
    Channel,
    Space,
}

impl Kind {
    pub const fn prefix(self) -> &'static str {
        match self {
            Self::Agent => "agent_",
            Self::Crew => "crew_",
            Self::Profession => "prof_",
            Self::Environment => "env_",
            Self::Credential => "cred_",
            Self::MemoryStore => "store_",
            Self::Memory => "mem_",
            Self::MemoryVersion => "memver_",
            Self::Skill => "skill_",
            Self::File => "file_",
            Self::Event => "evt_",
            Self::Loop => "loop_",
            Self::Card => "card_",
            Self::Channel => "chan_",
            Self::Space => "space_",
        }
    }
}

/// A new identifier of the given kind.
pub fn new_id(kind: Kind) -> String {
    format!("{}{}", kind.prefix(), random_token(RANDOM_CHARS))
}

/// Whether the text can be an identifier of this kind: prefix, alphabet and a sensible length.
pub fn is_id(kind: Kind, text: &str) -> bool {
    text.strip_prefix(kind.prefix()).is_some_and(|rest| {
        (8..=64).contains(&rest.len()) && rest.bytes().all(|byte| byte.is_ascii_alphanumeric())
    })
}

/// Random letters and digits from the operating system's generator; 24 of them carry 142 bits.
pub fn random_token(length: usize) -> String {
    let mut token = String::with_capacity(length);
    while token.len() < length {
        let mut bytes = [0_u8; 32];
        getrandom::fill(&mut bytes).expect("the operating system provides random numbers");
        for byte in bytes {
            // 248 is the largest multiple of 62 below 256: larger values would favour some characters
            if byte < 248 && token.len() < length {
                token.push(char::from(ALPHABET[usize::from(byte % 62)]));
            }
        }
    }
    token
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_ids_are_recognised_by_their_kind() {
        let id = new_id(Kind::Crew);
        assert!(is_id(Kind::Crew, &id));
        assert!(!is_id(Kind::Agent, &id));
        assert_ne!(id, new_id(Kind::Crew));
    }

    #[test]
    fn ids_take_no_other_characters() {
        assert!(is_id(Kind::Agent, "agent_011WNxNNfHjTUCo43XJF4wuY"));
        assert!(!is_id(Kind::Agent, "agent_../../etc/passwd"));
        assert!(!is_id(Kind::Agent, "agent_"));
    }
}
