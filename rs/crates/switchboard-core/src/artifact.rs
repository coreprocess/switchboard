//! The port to the service that keeps artifacts: files with an address of their own, which people, groups and crews can
//! be allowed to read or edit. Rights are that service's business; Switchboard says who acts.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::{Timestamp, space::Person};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Right {
    Read,
    Edit,
}

impl Right {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Edit => "edit",
        }
    }
}

/// A crew as the service knows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CrewActor {
    pub id: String,
    /// The name of its lead.
    pub name: String,
    /// The person who looks after its artifacts when it names nobody else.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_by: Option<Person>,
}

/// For whom Switchboard asks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Actor {
    Person(Person),
    Crew(CrewActor),
}

/// An artifact's address in a text. The address for editing asks for more than the other one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Address {
    pub id: String,
    pub right: Right,
}

/// Somebody an artifact can be shared with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Recipient {
    Person {
        id: String,
    },
    Group {
        id: String,
    },
    /// Everyone in it.
    Organisation,
    Crew {
        id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Grant {
    #[serde(flatten)]
    pub to: Recipient,
    #[serde(default)]
    pub name: String,
    pub right: Right,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Version {
    pub number: u32,
    /// How many files, and their size together.
    pub files: u32,
    pub bytes: u64,
}

/// An artifact as whoever asked may see it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Artifact {
    pub id: String,
    pub title: String,
    pub address: String,
    pub expires_at: Timestamp,
    pub is_open_to_people: bool,
    /// Absent until something was uploaded.
    #[serde(default)]
    pub current: Option<Version>,
    /// What whoever asked may do.
    pub right: Right,
    /// Who can open it; who may only read sees only what reaches themselves.
    pub grants: Vec<Grant>,
    /// The files of the current version; lists leave them out.
    #[serde(default)]
    pub files: Vec<ArtifactFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ArtifactFile {
    /// Relative, with `/` between folders.
    pub path: String,
    pub size: u64,
}

/// What a link for a program is good for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "direction", rename_all = "snake_case")]
pub enum LinkFor {
    Read {
        /// The current one when absent.
        #[serde(skip_serializing_if = "Option::is_none")]
        version: Option<u32>,
    },
    /// Fills one new version.
    Upload {
        /// The version the caller worked from; refused when there is another one now, or when it is left out although
        /// there is one.
        #[serde(skip_serializing_if = "Option::is_none")]
        based_on: Option<u32>,
        /// Starts with the files of the current version instead of none.
        keep_files: bool,
    },
}

/// An address that opens one artifact for a program for a while. It is a secret.
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct Link {
    pub url: String,
    pub expires_at: Timestamp,
}

impl std::fmt::Debug for Link {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "Link(until {:?})", self.expires_at)
    }
}

/// What a link opens, or what an upload has so far.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Manifest {
    /// Absent for an upload.
    #[serde(default)]
    pub version: Option<u32>,
    pub files: Vec<ArtifactFile>,
}

/// What someone can open, as far as it was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    pub artifacts: Vec<Artifact>,
    /// Others match, too.
    pub has_more: bool,
    /// The service could not check everything now, so something may be missing.
    pub is_incomplete: bool,
}

/// Who can be found to share with.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct Found {
    pub people: Vec<FoundPerson>,
    pub groups: Vec<FoundGroup>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FoundPerson {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub mail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FoundGroup {
    pub id: String,
    pub name: String,
}

/// What came of an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Given,
    /// Whoever wrote the address cannot open it.
    NoAccess,
    /// It has expired or was deleted.
    Ended,
    Unknown,
    /// Nothing could be found out; it may work later.
    Unavailable,
}

/// An artifact whose address came with a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Passed {
    pub address: Address,
    pub outcome: Outcome,
    /// What the crew may do now, and the artifact as the sender sees it.
    pub given: Option<(Right, Artifact)>,
}

/// Who cannot open an artifact.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Reach {
    pub id: String,
    /// `Given` when it could be found out.
    pub outcome: Outcome,
    #[serde(default)]
    pub title: Option<String>,
    pub people_without_access: Vec<String>,
    /// Groups it is not shared with as a whole.
    pub groups_without_access: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ArtifactError {
    /// The service does not do this, and says why. The text comes from outside.
    #[error("{0}")]
    Refused(String),
    /// The same because the artifact has expired or was deleted.
    #[error("{0}")]
    Ended(String),
    /// The service did not answer, or could not. Whether something changed is unknown.
    #[error("{0}")]
    Unavailable(String),
}

pub type ArtifactResult<T> = Result<T, ArtifactError>;

#[async_trait]
pub trait Artifacts: Send + Sync {
    /// The artifacts whose addresses are in the text, each once.
    fn addresses(&self, text: &str) -> Vec<Address>;

    /// What the actor can open, the ones changed last first; `text` is part of the title.
    async fn list(&self, by: &Actor, text: &str) -> ArtifactResult<Listing>;

    /// One artifact with its files.
    async fn get(&self, by: &Actor, id: &str) -> ArtifactResult<Artifact>;

    /// Creates an empty one. A repeated call with the same key finds the first one's.
    async fn create(
        &self,
        by: &Actor,
        title: &str,
        keep_hours: Option<u32>,
        key: &str,
    ) -> ArtifactResult<Artifact>;

    async fn rename(&self, by: &Actor, id: &str, title: &str) -> ArtifactResult<()>;

    /// Moves the end to so many hours from now, or as far as possible.
    async fn extend(&self, by: &Actor, id: &str, hours: Option<u32>) -> ArtifactResult<Timestamp>;

    /// Nothing happens when it is gone already.
    async fn delete(&self, by: &Actor, id: &str) -> ArtifactResult<()>;

    /// Gives a right, or takes it away (`None`). A crew's name is only needed for one that has no right yet.
    async fn share(
        &self,
        by: &Actor,
        id: &str,
        with: &Recipient,
        right: Option<Right>,
        crew_name: Option<&str>,
    ) -> ArtifactResult<()>;

    /// People and groups of the organisation.
    async fn find(&self, by: &Actor, text: &str) -> ArtifactResult<Found>;

    async fn link(&self, by: &Actor, id: &str, link_for: &LinkFor) -> ArtifactResult<Link>;

    async fn manifest(&self, link: &Link) -> ArtifactResult<Manifest>;

    /// A file of at most `limit` bytes.
    async fn read_file(&self, link: &Link, path: &str, limit: usize) -> ArtifactResult<Vec<u8>>;

    async fn write_file(&self, link: &Link, path: &str, content: Vec<u8>) -> ArtifactResult<()>;

    /// Makes what was uploaded the current version, if that has so many files with so many bytes; those it began with
    /// count, too. Returns its number.
    async fn complete(&self, link: &Link, files: usize, bytes: u64) -> ArtifactResult<u32>;

    /// Lets a crew use artifacts as far as the sender of a message can. Doing it again changes nothing.
    async fn pass(
        &self,
        sender: &Person,
        crew_id: &str,
        crew_name: &str,
        addresses: &[Address],
    ) -> ArtifactResult<Vec<Passed>>;

    /// Which of these people and groups cannot open the artifacts.
    async fn reach(
        &self,
        by: &Actor,
        ids: &[String],
        people: &[String],
        groups: &[String],
    ) -> ArtifactResult<Vec<Reach>>;

    /// The crew is gone: what only it could open is deleted. Doing it again changes nothing.
    async fn forget_crew(&self, crew_id: &str) -> ArtifactResult<()>;
}
