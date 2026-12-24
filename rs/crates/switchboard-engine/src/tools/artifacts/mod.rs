//! The tools for artifacts. The service that keeps them decides who may do what; an agent acts there as its crew.

mod files;
mod specs;

use std::fmt::Write as _;

use serde::Deserialize;
use switchboard_core::{
    artifact::{
        Actor, Artifact, ArtifactError, ArtifactFile, Artifacts, CrewActor, LinkFor, Recipient,
        Right,
    },
    message::who,
    text::{neutralise, quoted},
};
use switchboard_db::calls::ToolCall;

use super::{ToolError, ToolResult, input, parse, refused};
use crate::{
    calls::CallEnd,
    crew::Member,
    flow::{Flow, Halt},
    workspace::Desk,
};
pub(super) use specs::spec;

const LISTED_FILES: usize = 200;

/// One of the crew's artifacts, by its ID or its address.
#[derive(Deserialize)]
struct Which {
    artifact: String,
}

#[derive(Deserialize)]
struct GetInput {
    artifact: String,
    #[serde(default, deserialize_with = "input::number")]
    skip_files: Option<u64>,
}

#[derive(Deserialize)]
struct ListInput {
    #[serde(default)]
    search: String,
}

#[derive(Deserialize)]
struct CreateInput {
    title: String,
    #[serde(default, deserialize_with = "input::number")]
    keep_hours: Option<u64>,
}

#[derive(Deserialize)]
struct UpdateInput {
    artifact: String,
    title: Option<String>,
    #[serde(default, deserialize_with = "input::number")]
    keep_hours: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Direction {
    Read,
    Upload,
}

#[derive(Deserialize)]
struct LinkInput {
    artifact: String,
    #[serde(rename = "for")]
    direction: Direction,
    #[serde(default, deserialize_with = "input::number")]
    version: Option<u64>,
    #[serde(default, deserialize_with = "input::number")]
    based_on: Option<u64>,
    #[serde(default, deserialize_with = "input::flag")]
    keep_files: bool,
}

#[derive(Deserialize)]
struct SearchInput {
    search: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum GivenRight {
    Read,
    Edit,
    None,
}

#[derive(Deserialize)]
struct ShareInput {
    artifact: String,
    with: Vec<Recipient>,
    right: GivenRight,
}

/// What the service says goes to the model. Every request can be made again.
impl From<ArtifactError> for ToolError {
    fn from(error: ArtifactError) -> Self {
        match error {
            ArtifactError::Refused(why) | ArtifactError::Ended(why) => refused(neutralise(&why)),
            ArtifactError::Unavailable(why) => refused(format!(
                "That did not work now: {}. Try again later.",
                neutralise(&why)
            )),
        }
    }
}

/// Numbers beyond what the service takes are its business to refuse; none is that large.
fn small(number: Option<u64>) -> Option<u32> {
    number.map(|number| u32::try_from(number).unwrap_or(u32::MAX))
}

/// The version a new one is to follow. An artifact without files is at version 0, which is none.
fn followed(number: Option<u64>) -> Option<u32> {
    small(number).filter(|number| *number > 0)
}

impl Member {
    fn artifacts(&self) -> Result<&dyn Artifacts, ToolError> {
        let artifacts = self.engine().artifacts.as_deref();
        artifacts.ok_or_else(|| refused("There is no artifact service any more."))
    }

    async fn as_crew(&self) -> Flow<Actor> {
        let db = &self.engine().db;
        let agent = db.agent(&self.id).await?.ok_or(Halt::Gone)?;
        let crew = db.crew(&agent.crew_id).await?.ok_or(Halt::Gone)?;
        let lead = db.agent(&crew.lead_id).await?.ok_or(Halt::Gone)?;
        Ok(Actor::Crew(CrewActor {
            id: crew.id,
            name: lead.name,
            started_by: crew.started_by,
        }))
    }

    /// Those that work without the sandbox.
    pub(super) async fn artifact_tool(&self, call: &ToolCall) -> ToolResult {
        let artifacts = self.artifacts()?;
        let by = self.as_crew().await?;
        let input = &call.input;
        let said = match call.name.as_str() {
            "artifact_list" => self.list(artifacts, &by, parse(input)?).await?,
            "artifact_get" => {
                let which: GetInput = parse(input)?;
                let id = id_of(artifacts, &which.artifact)?;
                let artifact = artifacts.get(&by, &id).await?;
                let skipped = small(which.skip_files).unwrap_or_default() as usize;
                let files = artifact.files.get(skipped..).unwrap_or_default();
                let shown = self.describe_shortly(&artifact)?;
                format!("{shown}{}", list_files(files, LISTED_FILES))
            }
            "artifact_create" => {
                let new: CreateInput = parse(input)?;
                let hours = small(new.keep_hours);
                let made = artifacts.create(&by, &new.title, hours, &call.id).await?;
                let shown = self.describe_shortly(&made)?;
                format!("Created, without files yet. {shown}")
            }
            "artifact_link" => self.link(artifacts, &by, parse(input)?).await?,
            "artifact_recipients" => find(artifacts, &by, parse(input)?).await?,
            "artifact_share" => self.share(artifacts, &by, parse(input)?).await?,
            "artifact_update" => self.update(artifacts, &by, parse(input)?).await?,
            "artifact_delete" => {
                let which: Which = parse(input)?;
                let id = id_of(artifacts, &which.artifact)?;
                artifacts.delete(&by, &id).await?;
                format!("{id} is deleted. Its address leads nowhere now.")
            }
            other => return Err(refused(format!("There is no tool '{other}'."))),
        };
        Ok(CallEnd::text(said))
    }

    /// Those that move files.
    pub(super) async fn artifact_files(&self, desk: &Desk, call: &ToolCall) -> ToolResult {
        let artifacts = self.artifacts()?;
        let by = self.as_crew().await?;
        if call.name == "artifact_download" {
            files::download(desk, artifacts, &by, parse(&call.input)?).await
        } else {
            files::upload(desk, artifacts, &by, parse(&call.input)?, &call.id).await
        }
    }

    async fn list(
        &self,
        artifacts: &dyn Artifacts,
        by: &Actor,
        input: ListInput,
    ) -> Result<String, ToolError> {
        let found = artifacts.list(by, input.search.trim()).await?;
        if found.artifacts.is_empty() && !found.has_more && !found.is_incomplete {
            return Ok("Your crew can open no such artifact.".to_owned());
        }
        let lines: Result<Vec<String>, ToolError> = found
            .artifacts
            .iter()
            .map(|artifact| Ok(format!("- {}", self.describe_shortly(artifact)?)))
            .collect();
        let mut lines = lines?;
        if found.has_more {
            lines.push(
                "These are not all; search for a part of the title to find others.".to_owned(),
            );
        }
        if found.is_incomplete {
            lines.push(
                "Something may be missing, since the service could not check every right now. Try again later."
                    .to_owned(),
            );
        }
        Ok(lines.join("\n"))
    }

    async fn link(
        &self,
        artifacts: &dyn Artifacts,
        by: &Actor,
        input: LinkInput,
    ) -> Result<String, ToolError> {
        let id = id_of(artifacts, &input.artifact)?;
        let link_for = match input.direction {
            Direction::Read => LinkFor::Read {
                version: small(input.version),
            },
            Direction::Upload => LinkFor::Upload {
                based_on: followed(input.based_on),
                keep_files: input.keep_files,
            },
        };
        let link = artifacts.link(by, &id, &link_for).await?;
        let use_for = match input.direction {
            Direction::Read => "opens the files of",
            Direction::Upload => "takes one new version of",
        };
        Ok(format!(
            "{}\nIt {use_for} {id} until {}. Whoever has it can use it: give it only to the tool it is for.",
            link.url,
            self.time(link.expires_at)?
        ))
    }

    async fn update(
        &self,
        artifacts: &dyn Artifacts,
        by: &Actor,
        input: UpdateInput,
    ) -> Result<String, ToolError> {
        let id = id_of(artifacts, &input.artifact)?;
        if input.title.is_none() && input.keep_hours.is_none() {
            return Err(refused("Give a title, or for how long to keep it."));
        }
        let mut done = Vec::new();
        if let Some(title) = &input.title {
            artifacts.rename(by, &id, title).await?;
            done.push(format!("{id} is called {} now.", quoted(title)));
        }
        if let Some(hours) = small(input.keep_hours) {
            match artifacts.extend(by, &id, Some(hours)).await {
                Ok(end) => done.push(format!("{id} is kept until {}.", self.time(end)?)),
                Err(error) if done.is_empty() => return Err(error.into()),
                Err(error) => done.push(format!("How long it is kept did not change: {error}")),
            }
        }
        Ok(done.join(" "))
    }

    async fn share(
        &self,
        artifacts: &dyn Artifacts,
        by: &Actor,
        input: ShareInput,
    ) -> Result<String, ToolError> {
        let id = id_of(artifacts, &input.artifact)?;
        if input.with.is_empty() {
            return Err(refused("Name at least one recipient."));
        }
        let right = match input.right {
            GivenRight::Read => Some(Right::Read),
            GivenRight::Edit => Some(Right::Edit),
            GivenRight::None => None,
        };
        let mut failed = Vec::new();
        for with in &input.with {
            let shared = async {
                let crew_name = match with {
                    Recipient::Crew { id } if right.is_some() => Some(self.crew_name(id).await?),
                    _ => None,
                };
                let name = crew_name.as_deref();
                Ok(artifacts.share(by, &id, with, right, name).await?)
            };
            match shared.await {
                Ok(()) => {}
                Err(ToolError::Refused(why)) => {
                    failed.push(format!("\n- {}: {why}", describe_recipient(with)));
                }
                Err(error) => return Err(error),
            }
        }
        // the service may have added someone who looks after it
        let now = match artifacts.get(by, &id).await {
            Ok(artifact) => self.describe_shortly(&artifact)?,
            Err(_) if failed.is_empty() => format!("The rights of {id} are changed."),
            Err(error) => return Err(error.into()),
        };
        if failed.is_empty() {
            return Ok(now);
        }
        Err(refused(format!(
            "This did not work, everything else did:{}\n\nAs it is now: {now}",
            failed.concat()
        )))
    }

    /// Only crews of the agent's workspace can be named.
    async fn crew_name(&self, id: &str) -> Result<String, ToolError> {
        let db = &self.engine().db;
        let own = db.agent(&self.id).await?.ok_or(Halt::Gone)?;
        let crew = db.crew(id).await?;
        let crew = crew.filter(|crew| crew.space_id == own.space_id);
        let crew = crew.ok_or_else(|| {
            refused(format!(
                "There is no crew {} in your workspace.",
                quoted(id)
            ))
        })?;
        let lead = db.agent(&crew.lead_id).await?;
        Ok(lead.map_or(crew.id, |lead| lead.name))
    }

    fn describe_shortly(&self, artifact: &Artifact) -> Result<String, ToolError> {
        let content = match &artifact.current {
            Some(version) => format!(
                "version {}, {} files, {} bytes",
                version.number, version.files, version.bytes
            ),
            None => "no files yet".to_owned(),
        };
        let open_to: Vec<String> = artifact.grants.iter().map(who).collect();
        let open_to = if open_to.is_empty() {
            "nobody else you may know of".to_owned()
        } else {
            neutralise(&open_to.join(", "))
        };
        Ok(format!(
            "{} ({}): {content}; your crew may {}; kept until {}; open to {open_to}. {}",
            quoted(&artifact.title),
            artifact.id,
            artifact.right.name(),
            self.time(artifact.expires_at)?,
            artifact.address,
        ))
    }
}

async fn find(
    artifacts: &dyn Artifacts,
    by: &Actor,
    input: SearchInput,
) -> Result<String, ToolError> {
    let found = artifacts.find(by, input.search.trim()).await?;
    let mut lines = Vec::new();
    for person in &found.people {
        let mail = person.mail.as_deref();
        let mail = mail.map_or_else(String::new, |mail| format!(", {}", quoted(mail)));
        lines.push(format!(
            "- person {}: {}{mail}",
            person.id,
            quoted(&person.name)
        ));
    }
    for group in &found.groups {
        lines.push(format!("- group {}: {}", group.id, quoted(&group.name)));
    }
    if lines.is_empty() {
        return Ok("Nobody was found.".to_owned());
    }
    Ok(lines.join("\n"))
}

fn describe_recipient(recipient: &Recipient) -> String {
    match recipient {
        Recipient::Person { id } => format!("person {}", quoted(id)),
        Recipient::Group { id } => format!("group {}", quoted(id)),
        Recipient::Crew { id } => format!("crew {}", quoted(id)),
        Recipient::Organisation => "the organisation".to_owned(),
    }
}

/// An artifact is named by its address or its ID.
fn id_of(artifacts: &dyn Artifacts, text: &str) -> Result<String, ToolError> {
    let text = text.trim();
    if let Some(address) = artifacts.addresses(text).into_iter().next() {
        return Ok(address.id);
    }
    let is_id = text.strip_prefix("art_").is_some_and(|rest| {
        !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_alphanumeric())
    });
    if is_id {
        return Ok(text.to_owned());
    }
    Err(refused(format!(
        "{} is neither the ID nor the address of an artifact.",
        quoted(text)
    )))
}

/// Paths in a form that can be copied into the next call.
fn list_files(files: &[ArtifactFile], most: usize) -> String {
    let mut text = String::new();
    for file in files.iter().take(most) {
        let _ = write!(text, "\n- {} ({} bytes)", shown(&file.path), file.size);
    }
    if files.len() > most {
        let _ = write!(text, "\n- … and {} more", files.len() - most);
    }
    text
}

/// A path on one line, whatever is in it.
fn shown(path: &str) -> String {
    let path = neutralise(path);
    serde_json::Value::from(path).to_string()
}
