//! Memory stores: text files that outlive agents and are shared between them.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use utoipa::ToSchema;

use crate::{Error, Result, Timestamp};

pub const MAX_MEMORY_BYTES: usize = 100 * 1024;
const MAX_PATH_BYTES: usize = 512;
/// What file systems take as the name of a file or a directory.
const MAX_NAME_BYTES: usize = 255;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MemoryStore {
    pub id: String,
    /// The workspace it belongs to.
    pub space_id: String,
    /// Also the directory name in the sandbox: `/mnt/memory/<name>`.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// What an agent may do with a store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryAccess {
    #[default]
    ReadWrite,
    ReadOnly,
}

/// One file of a store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Memory {
    pub id: String,
    pub store_id: String,
    /// Relative to the store, with `/` between directories.
    pub path: String,
    pub content_sha256: String,
    pub size_bytes: i32,
    /// Only where the content was asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    pub updated_at: Timestamp,
}

/// Who changed a memory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MemoryActor {
    /// The name stays when the agent is deleted.
    Agent {
        agent_id: String,
        name: String,
    },
    Person {
        name: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryOperation {
    Written,
    Deleted,
}

/// One change of a memory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MemoryVersion {
    pub id: String,
    pub memory_id: String,
    pub path: String,
    pub operation: MemoryOperation,
    pub actor: MemoryActor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    pub created_at: Timestamp,
}

pub fn content_hash(content: &str) -> String {
    Sha256::digest(content.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A store's name is a directory name in the sandbox.
pub fn validate_store_name(name: &str) -> Result<()> {
    let valid = (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        && !name.starts_with('.');
    if valid {
        Ok(())
    } else {
        Err(Error::invalid(
            "name: 1 to 64 letters, digits, '-', '_' and '.', not starting with '.'",
        ))
    }
}

/// Memories become files in the sandbox: the path must stay inside its store.
pub fn validate_memory_path(path: &str) -> Result<()> {
    let inside = !path.is_empty()
        && path.len() <= MAX_PATH_BYTES
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|part| (1..=MAX_NAME_BYTES).contains(&part.len()) && part != "." && part != "..");
    if inside {
        Ok(())
    } else {
        Err(Error::invalid(format!(
            "'{path}' is not a relative path inside a memory store"
        )))
    }
}

pub fn validate_memory_content(content: &str) -> Result<()> {
    if content.len() > MAX_MEMORY_BYTES {
        return Err(Error::invalid(format!(
            "a memory holds at most {} kB; split it into several files",
            MAX_MEMORY_BYTES / 1024
        )));
    }
    if content.contains('\0') {
        return Err(Error::invalid("a memory is a text file"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_inside_the_store() {
        for good in ["state.md", "findings/2026/a b.md", ".hidden"] {
            validate_memory_path(good).expect(good);
        }
        let long = "x".repeat(256);
        for bad in [
            "",
            "/etc/passwd",
            "../x",
            "a/../../x",
            "a//b",
            "a/",
            "a\nb",
            &long,
        ] {
            assert!(validate_memory_path(bad).is_err(), "{bad:?}");
        }
    }
}
