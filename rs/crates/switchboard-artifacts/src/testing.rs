//! A service in memory that keeps the rules Switchboard relies on: who has a right, and that a pass works as long as
//! its giver has one.

use std::{
    collections::BTreeMap,
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use switchboard_core::{
    Timestamp,
    artifact::{
        Actor, Address, Artifact, ArtifactError, ArtifactFile, ArtifactResult, Artifacts,
        CrewActor, Found, FoundGroup, FoundPerson, Grant, Link, LinkFor, Listing, Manifest,
        Outcome, Passed, Reach, Recipient, Right, Version,
    },
    space::Person,
};
use url::Url;

use crate::address::Addresses;

pub const URL: &str = "https://lighttable.example.com";
const HOUR: Duration = Duration::from_secs(60 * 60);

type Files = BTreeMap<String, Vec<u8>>;

struct Kept {
    title: String,
    /// All versions; the last one is the current one.
    versions: Vec<Files>,
    grants: Vec<Grant>,
    /// Which crew got it from whom, and for what.
    passes: Vec<(String, Actor, Right)>,
    expires_at: Timestamp,
    key: String,
}

struct Upload {
    artifact: String,
    based_on: usize,
    files: Files,
}

#[derive(Default)]
struct State {
    kept: BTreeMap<String, Kept>,
    uploads: BTreeMap<String, Upload>,
    reads: BTreeMap<String, (String, u32)>,
    forgotten: Vec<String>,
    count: usize,
}

pub struct Shelf {
    addresses: Addresses,
    state: Mutex<State>,
    /// Nothing answers.
    pub is_down: AtomicBool,
    /// How many files may still be uploaded before the service is down.
    pub uploads_left: AtomicUsize,
    /// Somebody else replaces an artifact as soon as an upload into it is complete.
    pub is_contested: AtomicBool,
    /// Lists may lack something.
    pub is_incomplete: AtomicBool,
}

impl Default for Shelf {
    fn default() -> Self {
        Self {
            addresses: Addresses::new(&Url::parse(URL).expect("an address")),
            state: Mutex::default(),
            is_down: AtomicBool::new(false),
            uploads_left: AtomicUsize::new(usize::MAX),
            is_contested: AtomicBool::new(false),
            is_incomplete: AtomicBool::new(false),
        }
    }
}

fn recipient_of(actor: &Actor) -> Recipient {
    match actor {
        Actor::Person(person) => Recipient::Person {
            id: person.id.clone(),
        },
        Actor::Crew(crew) => Recipient::Crew {
            id: crew.id.clone(),
        },
    }
}

impl Kept {
    fn right_of(&self, actor: &Actor) -> Option<Right> {
        let who = recipient_of(actor);
        let is_person = matches!(actor, Actor::Person(_));
        let granted = self
            .grants
            .iter()
            .filter(|grant| grant.to == who || (is_person && grant.to == Recipient::Organisation))
            .map(|grant| grant.right);
        let passed = self.passes.iter().filter_map(|(crew, giver, right)| {
            let is_theirs = matches!(actor, Actor::Crew(CrewActor { id, .. }) if id == crew);
            is_theirs
                .then(|| self.right_of(giver).map(|of_giver| of_giver.min(*right)))
                .flatten()
        });
        granted.chain(passed).max()
    }

    fn files(&self, version: usize) -> Vec<ArtifactFile> {
        let files = version
            .checked_sub(1)
            .and_then(|index| self.versions.get(index));
        files.into_iter().flatten().map(shown).collect()
    }

    fn show(&self, id: &str, right: Right) -> Artifact {
        let number = self.versions.len();
        let files = self.files(number);
        Artifact {
            id: id.to_owned(),
            title: self.title.clone(),
            address: format!("{URL}/a/{id}"),
            expires_at: self.expires_at,
            is_open_to_people: self
                .grants
                .iter()
                .any(|grant| !matches!(grant.to, Recipient::Crew { .. })),
            current: (number > 0).then(|| Version {
                number: u32::try_from(number).expect("few versions"),
                files: u32::try_from(files.len()).expect("few files"),
                bytes: files.iter().map(|file| file.size).sum(),
            }),
            right,
            grants: self.grants.clone(),
            files,
        }
    }

    fn set(&mut self, to: Recipient, name: &str, right: Option<Right>) {
        self.grants.retain(|grant| grant.to != to);
        self.grants.extend(right.map(|right| Grant {
            to,
            name: name.to_owned(),
            right,
        }));
    }
}

fn shown((path, content): (&String, &Vec<u8>)) -> ArtifactFile {
    ArtifactFile {
        path: path.clone(),
        size: content.len() as u64,
    }
}

fn refused(why: impl Into<String>) -> ArtifactError {
    ArtifactError::Refused(why.into())
}

impl State {
    /// The artifact, if the actor has this right.
    fn open(&mut self, by: &Actor, id: &str, needed: Right) -> ArtifactResult<(&mut Kept, Right)> {
        let kept = self.kept.get_mut(id);
        let kept = kept.ok_or_else(|| refused("The artifact does not exist."))?;
        let right = kept.right_of(by).filter(|right| *right >= needed);
        let right = right.ok_or_else(|| refused("You have no access to this artifact."))?;
        Ok((kept, right))
    }

    fn next(&mut self, prefix: &str) -> String {
        self.count += 1;
        format!("{prefix}{:0>12}", self.count)
    }
}

impl Shelf {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("no poison")
    }

    fn reached(&self) -> ArtifactResult<MutexGuard<'_, State>> {
        if self.is_down.load(Ordering::SeqCst) {
            return Err(ArtifactError::Unavailable(
                "the artifact service cannot be reached".to_owned(),
            ));
        }
        Ok(self.state())
    }

    /// An artifact of a person with these files. Returns its ID.
    pub fn put(&self, owner: &Person, title: &str, files: &[(&str, &[u8])]) -> String {
        let mut state = self.state();
        let id = state.next("art_");
        let files = files
            .iter()
            .map(|(path, content)| ((*path).to_owned(), content.to_vec()));
        let mut kept = Kept {
            title: title.to_owned(),
            versions: vec![files.collect()],
            grants: Vec::new(),
            passes: Vec::new(),
            expires_at: Timestamp::now() + 24 * HOUR,
            key: String::new(),
        };
        let owner_id = owner.id.clone();
        kept.set(
            Recipient::Person { id: owner_id },
            &owner.name,
            Some(Right::Edit),
        );
        state.kept.insert(id.clone(), kept);
        id
    }

    /// Changes a right without asking anybody.
    pub fn set_right(&self, id: &str, to: Recipient, right: Option<Right>) {
        let mut state = self.state();
        let kept = state.kept.get_mut(id).expect("the artifact");
        kept.set(to, "", right);
    }

    /// The files of the current version, and which one it is.
    pub fn files(&self, id: &str) -> (usize, BTreeMap<String, Vec<u8>>) {
        let state = self.state();
        let kept = &state.kept[id];
        let last = kept.versions.last().cloned().unwrap_or_default();
        (kept.versions.len(), last)
    }

    pub fn crew_can(&self, crew_id: &str, id: &str) -> Option<Right> {
        let crew = Actor::Crew(CrewActor {
            id: crew_id.to_owned(),
            name: String::new(),
            started_by: None,
        });
        self.state()
            .kept
            .get(id)
            .and_then(|kept| kept.right_of(&crew))
    }

    pub fn exists(&self, id: &str) -> bool {
        self.state().kept.contains_key(id)
    }

    /// The crews that are gone, each time it was said.
    pub fn forgotten(&self) -> Vec<String> {
        self.state().forgotten.clone()
    }
}

#[async_trait]
impl Artifacts for Shelf {
    fn addresses(&self, text: &str) -> Vec<Address> {
        self.addresses.find(text)
    }

    async fn list(&self, by: &Actor, text: &str) -> ArtifactResult<Listing> {
        let state = self.reached()?;
        let theirs = state.kept.iter().filter(|(_, kept)| {
            let title = kept.title.to_lowercase();
            title.contains(&text.to_lowercase())
        });
        let shown = theirs.filter_map(|(id, kept)| Some(kept.show(id, kept.right_of(by)?)));
        Ok(Listing {
            artifacts: shown.collect(),
            has_more: false,
            is_incomplete: self.is_incomplete.load(Ordering::SeqCst),
        })
    }

    async fn get(&self, by: &Actor, id: &str) -> ArtifactResult<Artifact> {
        let mut state = self.reached()?;
        let (kept, right) = state.open(by, id, Right::Read)?;
        Ok(kept.show(id, right))
    }

    async fn create(
        &self,
        by: &Actor,
        title: &str,
        keep_hours: Option<u32>,
        key: &str,
    ) -> ArtifactResult<Artifact> {
        let mut state = self.reached()?;
        let known = state.kept.iter().find(|(_, kept)| kept.key == key);
        if let Some((id, kept)) = known {
            return Ok(kept.show(id, Right::Edit));
        }
        let id = state.next("art_");
        let mut kept = Kept {
            title: title.to_owned(),
            versions: Vec::new(),
            grants: Vec::new(),
            passes: Vec::new(),
            expires_at: Timestamp::now() + HOUR * keep_hours.unwrap_or(24),
            key: key.to_owned(),
        };
        kept.set(recipient_of(by), "", Some(Right::Edit));
        let shown = kept.show(&id, Right::Edit);
        state.kept.insert(id, kept);
        Ok(shown)
    }

    async fn rename(&self, by: &Actor, id: &str, title: &str) -> ArtifactResult<()> {
        let mut state = self.reached()?;
        title.clone_into(&mut state.open(by, id, Right::Edit)?.0.title);
        Ok(())
    }

    async fn extend(&self, by: &Actor, id: &str, hours: Option<u32>) -> ArtifactResult<Timestamp> {
        let mut state = self.reached()?;
        let kept = state.open(by, id, Right::Edit)?.0;
        kept.expires_at = Timestamp::now() + HOUR * hours.unwrap_or(90 * 24);
        Ok(kept.expires_at)
    }

    async fn delete(&self, by: &Actor, id: &str) -> ArtifactResult<()> {
        let mut state = self.reached()?;
        if state.kept.contains_key(id) {
            state.open(by, id, Right::Edit)?;
            state.kept.remove(id);
        }
        Ok(())
    }

    async fn share(
        &self,
        by: &Actor,
        id: &str,
        with: &Recipient,
        right: Option<Right>,
        crew_name: Option<&str>,
    ) -> ArtifactResult<()> {
        let mut state = self.reached()?;
        let kept = state.open(by, id, Right::Edit)?.0;
        kept.set(with.clone(), crew_name.unwrap_or_default(), right);
        // somebody looks after what people can open
        let has_editor = kept.grants.iter().any(|grant| {
            matches!(grant.to, Recipient::Person { .. }) && grant.right == Right::Edit
        });
        if let Actor::Crew(CrewActor {
            started_by: Some(person),
            ..
        }) = by
            && !has_editor
            && !matches!(with, Recipient::Crew { .. })
        {
            let to = Recipient::Person {
                id: person.id.clone(),
            };
            kept.set(to, &person.name, Some(Right::Edit));
        }
        Ok(())
    }

    async fn find(&self, _by: &Actor, text: &str) -> ArtifactResult<Found> {
        drop(self.reached()?);
        Ok(Found {
            people: vec![FoundPerson {
                id: "grace".to_owned(),
                name: format!("Grace {text}"),
                mail: Some("grace@example.com".to_owned()),
            }],
            groups: vec![FoundGroup {
                id: "ops".to_owned(),
                name: "Ops".to_owned(),
            }],
        })
    }

    async fn link(&self, by: &Actor, id: &str, link_for: &LinkFor) -> ArtifactResult<Link> {
        let mut state = self.reached()?;
        let needed = match link_for {
            LinkFor::Read { .. } => Right::Read,
            LinkFor::Upload { .. } => Right::Edit,
        };
        let kept = state.open(by, id, needed)?.0;
        let current = u32::try_from(kept.versions.len()).expect("few versions");
        let last = kept.versions.last().cloned();
        let token = state.next("");
        match link_for {
            LinkFor::Read { version } => {
                let version = version.unwrap_or(current);
                state.reads.insert(token.clone(), (id.to_owned(), version));
            }
            LinkFor::Upload {
                based_on,
                keep_files,
            } => {
                if *based_on != (current > 0).then_some(current) {
                    return Err(refused(format!("The current version is {current}.")));
                }
                let upload = Upload {
                    artifact: id.to_owned(),
                    based_on: current as usize,
                    files: last.filter(|_| *keep_files).unwrap_or_default(),
                };
                state.uploads.insert(token.clone(), upload);
            }
        }
        Ok(Link {
            url: format!("{URL}/l/{token}"),
            expires_at: Timestamp::now() + HOUR,
        })
    }

    async fn manifest(&self, link: &Link) -> ArtifactResult<Manifest> {
        let state = self.reached()?;
        if let Some(upload) = state.uploads.get(token_of(link)) {
            return Ok(Manifest {
                version: None,
                files: upload.files.iter().map(shown).collect(),
            });
        }
        let read = state.reads.get(token_of(link));
        let (id, version) = read.ok_or_else(|| refused("The link is unknown."))?;
        Ok(Manifest {
            version: Some(*version),
            files: state.kept[id].files(*version as usize),
        })
    }

    async fn read_file(&self, link: &Link, path: &str, limit: usize) -> ArtifactResult<Vec<u8>> {
        let state = self.reached()?;
        let read = state.reads.get(token_of(link));
        let (id, version) = read.ok_or_else(|| refused("The link is unknown."))?;
        let files = &state.kept[id].versions[*version as usize - 1];
        let content = files.get(path).filter(|content| content.len() <= limit);
        content
            .cloned()
            .ok_or_else(|| refused("The file does not exist or is too large."))
    }

    async fn write_file(&self, link: &Link, path: &str, content: Vec<u8>) -> ArtifactResult<()> {
        let left = self.uploads_left.load(Ordering::SeqCst);
        self.uploads_left
            .store(left.saturating_sub(1), Ordering::SeqCst);
        if left == 0 {
            self.is_down.store(true, Ordering::SeqCst);
        }
        let mut state = self.reached()?;
        let upload = state.uploads.get_mut(token_of(link));
        let upload = upload.ok_or_else(|| refused("The link is unknown."))?;
        upload.files.insert(path.to_owned(), content);
        Ok(())
    }

    async fn complete(&self, link: &Link, files: usize, bytes: u64) -> ArtifactResult<u32> {
        let mut state = self.reached()?;
        let upload = state.uploads.remove(token_of(link));
        let upload = upload.ok_or_else(|| refused("The link is unknown."))?;
        let kept = state.kept.get_mut(&upload.artifact);
        let kept = kept.ok_or_else(|| refused("The artifact does not exist."))?;
        let there: usize = upload.files.values().map(Vec::len).sum();
        if upload.files.len() != files || there as u64 != bytes {
            return Err(refused("The version does not hold what was announced."));
        }
        if kept.versions.len() != upload.based_on {
            let current = kept.versions.len();
            return Err(refused(format!("The current version is {current} now.")));
        }
        kept.versions.push(upload.files);
        let number = u32::try_from(kept.versions.len()).expect("few versions");
        if self.is_contested.load(Ordering::SeqCst) {
            let theirs = Files::from([("theirs.txt".to_owned(), b"theirs".to_vec())]);
            kept.versions.push(theirs);
        }
        Ok(number)
    }

    async fn pass(
        &self,
        sender: &Person,
        crew_id: &str,
        _crew_name: &str,
        addresses: &[Address],
    ) -> ArtifactResult<Vec<Passed>> {
        let by = Actor::Person(sender.clone());
        let mut state = self.reached()?;
        let mut passed = Vec::new();
        for address in addresses {
            let outcome = if state.kept.contains_key(&address.id) {
                Outcome::NoAccess
            } else {
                Outcome::Unknown
            };
            let given = state.open(&by, &address.id, Right::Read).ok();
            let given = given.map(|(kept, theirs)| {
                let right = theirs.min(address.right);
                kept.passes.push((crew_id.to_owned(), by.clone(), right));
                (right, kept.show(&address.id, theirs))
            });
            passed.push(Passed {
                address: address.clone(),
                outcome: given.as_ref().map_or(outcome, |_| Outcome::Given),
                given,
            });
        }
        Ok(passed)
    }

    async fn reach(
        &self,
        by: &Actor,
        ids: &[String],
        people: &[String],
        groups: &[String],
    ) -> ArtifactResult<Vec<Reach>> {
        let mut state = self.reached()?;
        let mut reached = Vec::new();
        for id in ids {
            let Ok((kept, _)) = state.open(by, id, Right::Read) else {
                reached.push(Reach {
                    id: id.clone(),
                    outcome: Outcome::NoAccess,
                    title: None,
                    people_without_access: Vec::new(),
                    groups_without_access: Vec::new(),
                });
                continue;
            };
            let has = |to: Recipient| {
                let is_theirs =
                    |grant: &&Grant| grant.to == to || grant.to == Recipient::Organisation;
                kept.grants.iter().any(|grant| is_theirs(&grant))
            };
            let person = |id: &&String| !has(Recipient::Person { id: (*id).clone() });
            let group = |id: &&String| !has(Recipient::Group { id: (*id).clone() });
            reached.push(Reach {
                id: id.clone(),
                outcome: Outcome::Given,
                title: Some(kept.title.clone()),
                people_without_access: people.iter().filter(person).cloned().collect(),
                groups_without_access: groups.iter().filter(group).cloned().collect(),
            });
        }
        Ok(reached)
    }

    async fn forget_crew(&self, crew_id: &str) -> ArtifactResult<()> {
        let mut state = self.reached()?;
        state.forgotten.push(crew_id.to_owned());
        let crew = Recipient::Crew {
            id: crew_id.to_owned(),
        };
        for kept in state.kept.values_mut() {
            kept.grants.retain(|grant| grant.to != crew);
            kept.passes.retain(|(crew, ..)| crew != crew_id);
        }
        state.kept.retain(|_, kept| !kept.grants.is_empty());
        Ok(())
    }
}

fn token_of(link: &Link) -> &str {
    link.url.rsplit('/').next().unwrap_or_default()
}
