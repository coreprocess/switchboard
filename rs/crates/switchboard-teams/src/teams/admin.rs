//! Bindings, jobs and the commands that manage them.

use std::sync::Arc;

use switchboard_core::{
    id::{Kind, is_id, random_token},
    text::clip,
};

use super::{
    activity::Command,
    platform::{ChannelInfo, TeamsPlatform},
    settings_card::{self, SettingsInput, SettingsView},
};
use crate::{
    cards::ClickAnswer,
    error::Result,
    jobs::Started,
    moment::local,
    platform::{CardJson, ChannelRef, Outbound},
    schedule::{Schedule, time_zone},
    store::{bindings::Binding, jobs::Job, sessions::SessionKind},
    switchboard::Switchboard,
};

pub const ONLY_ADMINS: &str = "Only Switchboard admins can change this.";
pub const NOT_SET_UP: &str = "Switchboard is not set up in this channel. An admin can set it up with `@Switchboard settings`.";
const NO_JOB: &str = "This channel has no job.";
const PRIVATE_CHANNEL_NOTE: &str = "This channel is not in the team’s list of standard channels (private or \
    shared?). Teams may not deliver messages without an @mention from such channels to apps yet; mention \
    Switchboard to be sure.";

/// Who acts, as verified by the Bot Framework.
#[derive(Debug, Clone)]
pub struct Actor {
    pub tenant_id: String,
    pub aad_object_id: Option<String>,
    pub name: Option<String>,
}

impl Actor {
    fn id(&self) -> &str {
        self.aad_object_id.as_deref().unwrap_or("unknown")
    }
}

#[derive(Debug, Clone)]
pub struct ChannelContext {
    pub channel: ChannelRef,
    pub tenant_id: String,
    pub team_name: Option<String>,
}

pub struct ChannelAdmin {
    pub(super) sb: Arc<Switchboard>,
    teams: Arc<TeamsPlatform>,
}

/// What the settings card asks for, once it makes sense.
struct Choice {
    conversation: String,
    job: Option<JobChoice>,
}

struct JobChoice {
    deployment_id: String,
    cron: String,
    timezone: String,
    enabled: bool,
}

impl ChannelAdmin {
    pub const fn new(sb: Arc<Switchboard>, teams: Arc<TeamsPlatform>) -> Self {
        Self { sb, teams }
    }

    pub fn is_admin(&self, actor: &Actor) -> bool {
        let Some(id) = &actor.aad_object_id else {
            return false;
        };
        self.sb.config.admins.iter().any(|admin| {
            admin.tenant.eq_ignore_ascii_case(&actor.tenant_id)
                && admin.object_id.eq_ignore_ascii_case(id)
        })
    }

    /// Carries out a command and returns the answer.
    pub async fn command(
        &self,
        command: Command,
        context: &ChannelContext,
        actor: &Actor,
    ) -> Result<Outbound> {
        if command == Command::Status {
            return Ok(Outbound::text(self.status(&context.channel).await?));
        }
        if !self.is_admin(actor) {
            return Ok(Outbound::text(ONLY_ADMINS));
        }
        if command == Command::Settings {
            return Ok(Outbound::Card(self.settings(context, None, &[]).await?));
        }
        let Some(binding) = self.sb.store.binding(&context.channel).await? else {
            return Ok(Outbound::text(NOT_SET_UP));
        };
        if command == Command::Disconnect {
            self.disconnect(&binding, actor).await?;
            return Ok(Outbound::text(
                "🔌 Switchboard is disconnected from this channel.",
            ));
        }
        let Some(job) = self.sb.store.channel_job(&binding.channel_id).await? else {
            return Ok(Outbound::text(NO_JOB));
        };
        Ok(Outbound::text(match command {
            Command::Run => self.run(&job).await?,
            Command::Pause => self.enable(&job, false, actor).await?,
            _ => self.enable(&job, true, actor).await?,
        }))
    }

    async fn enable(&self, job: &Job, enabled: bool, actor: &Actor) -> Result<String> {
        self.sb
            .store
            .enable_job(&job.job_id, enabled, actor.id(), self.sb.now())
            .await?;
        let answer = if enabled {
            "▶️ The job is on."
        } else {
            "⏸️ The job is paused."
        };
        Ok(answer.to_owned())
    }

    async fn run(&self, job: &Job) -> Result<String> {
        Ok(match self.sb.run_now(job).await? {
            Started::Claimed => "A run was started just now.".to_owned(),
            Started::Skipped => "The previous run is still active; nothing was started.".to_owned(),
            Started::Failed(reason) => format!("The run could not start: {reason}"),
            Started::Running(session_id) => format!("▶️ Job run started (session `{session_id}`)."),
        })
    }

    /// The settings card, with what the last action did or what was wrong with it.
    pub async fn settings(
        &self,
        context: &ChannelContext,
        status: Option<&str>,
        problems: &[String],
    ) -> Result<CardJson> {
        let store = &self.sb.store;
        let binding = store.binding(&context.channel).await?;
        let job = store.channel_job(&context.channel.channel_id).await?;
        let options = self.sb.selectable_deployments().await?;
        let channel_name = match &binding {
            Some(binding) => binding.channel_name.clone(),
            None => shown_name(self.channel_info(&context.channel).await.name),
        };
        Ok(settings_card::render(&SettingsView {
            channel_id: &context.channel.channel_id,
            channel_name: &channel_name,
            binding: binding.as_ref(),
            job: job.as_ref(),
            options: &options,
            default_timezone: &self.sb.config.default_timezone_name,
            status,
            problems,
        }))
    }

    /// When Teams does not tell, the channel counts as a normal one without a known name.
    async fn channel_info(&self, channel: &ChannelRef) -> ChannelInfo {
        self.teams
            .channel_info(channel)
            .await
            .unwrap_or_else(|error| {
                tracing::warn!(%error, channel_id = channel.channel_id, "channel details not read");
                ChannelInfo {
                    name: None,
                    listed: true,
                }
            })
    }

    /// Save on the settings card: checks the deployments and the schedule, then stores binding and job.
    pub async fn save(
        &self,
        context: &ChannelContext,
        actor: &Actor,
        input: SettingsInput,
    ) -> Result<ClickAnswer> {
        if !self.is_admin(actor) {
            return Ok(ClickAnswer::message(ONLY_ADMINS));
        }
        let problems = match self.choice(input) {
            Err(problems) => problems,
            Ok(choice) => {
                let problems = self.deployment_problems(&choice).await?;
                if problems.is_empty() {
                    return self.store_choice(context, actor, choice).await;
                }
                problems
            }
        };
        let card = self.settings(context, None, &problems).await?;
        Ok(ClickAnswer::Card(card))
    }

    fn choice(&self, input: SettingsInput) -> std::result::Result<Choice, Vec<String>> {
        let mut problems = Vec::new();
        let conversation = input
            .conversation_deployment
            .filter(|id| is_id(Kind::Deployment, id));
        if conversation.is_none() {
            problems.push("Choose a conversation deployment.".to_owned());
        }
        let job = input
            .job_deployment
            .filter(|id| !id.is_empty())
            .map(|deployment_id| {
                let timezone = input.job_timezone.unwrap_or_default().trim().to_owned();
                JobChoice {
                    deployment_id,
                    cron: input.job_cron.unwrap_or_default().trim().to_owned(),
                    timezone: if timezone.is_empty() {
                        self.sb.config.default_timezone_name.clone()
                    } else {
                        timezone
                    },
                    enabled: input.job_enabled.as_deref() != Some("false"),
                }
            });
        if let Some(job) = &job {
            if !is_id(Kind::Deployment, &job.deployment_id) {
                problems.push("The job deployment is not valid.".to_owned());
            }
            if time_zone(&job.timezone).is_none() {
                problems.push(format!(
                    "Unknown time zone \"{}\".",
                    clip(&job.timezone, 60)
                ));
            } else if Schedule::parse(&job.cron, &job.timezone).is_none() {
                problems
                    .push("The schedule must be a cron expression with five fields.".to_owned());
            }
        }
        match conversation {
            Some(conversation) if problems.is_empty() => Ok(Choice { conversation, job }),
            _ => Err(problems),
        }
    }

    async fn deployment_problems(&self, choice: &Choice) -> Result<Vec<String>> {
        let mut problems = self
            .sb
            .deployment_problems(&choice.conversation, SessionKind::Conversation)
            .await?;
        if let Some(job) = &choice.job {
            problems.extend(
                self.sb
                    .deployment_problems(&job.deployment_id, SessionKind::Job)
                    .await?,
            );
        }
        Ok(problems)
    }

    async fn store_choice(
        &self,
        context: &ChannelContext,
        actor: &Actor,
        choice: Choice,
    ) -> Result<ClickAnswer> {
        let store = &self.sb.store;
        let ChannelRef {
            team_id,
            channel_id,
        } = context.channel.clone();
        let now = self.sb.now();
        let by = actor.id().to_owned();
        let existing = store.binding(&context.channel).await?;
        let info = self.channel_info(&context.channel).await;
        let known_name = existing.map(|binding| binding.channel_name);
        let binding = Binding {
            team_id: team_id.clone(),
            channel_id: channel_id.clone(),
            tenant_id: context.tenant_id.clone(),
            deployment_id: choice.conversation,
            team_name: context.team_name.clone(),
            channel_name: shown_name(info.name.or(known_name)),
            channel_note: (!info.listed).then(|| PRIVATE_CHANNEL_NOTE.to_owned()),
            created_by: by.clone(),
            created_at: now,
            updated_by: by.clone(),
            updated_at: now,
        };
        store.save_binding(&binding).await?;
        let has_job = choice.job.is_some();
        match choice.job {
            Some(job) => {
                let job = Job {
                    job_id: format!("job_{}", random_token(12)),
                    team_id,
                    channel_id: channel_id.clone(),
                    deployment_id: job.deployment_id,
                    cron: job.cron,
                    timezone: job.timezone,
                    enabled: job.enabled,
                    active_run: None,
                    updated_by: by.clone(),
                    updated_at: now,
                };
                store.save_job(&job).await?;
            }
            None => self.sb.remove_job(&channel_id).await?,
        }
        tracing::info!(channel_id, by, has_job, "binding saved");
        let status = format!(
            "✅ Saved by {} at {}.",
            clip(actor.name.as_deref().unwrap_or("an admin"), 80),
            local(now, &self.sb.config.default_timezone)
        );
        let card = self.settings(context, Some(&status), &[]).await?;
        Ok(ClickAnswer::Card(card))
    }

    /// Removes the binding: the job is cancelled and deleted, sessions are archived (running ones are interrupted
    /// first and archived once idle), their cards close. The augmentation of the channel's threads stays until
    /// retention.
    pub async fn disconnect(&self, binding: &Binding, actor: &Actor) -> Result<()> {
        let sb = &self.sb;
        let channel = binding.channel();
        sb.remove_job(&channel.channel_id).await?;
        sb.store.delete_binding(&channel).await?;
        for entry in sb.store.active_sessions_of(&channel.channel_id).await? {
            if let Err(error) = sb.archive_session(&entry, "disconnected").await {
                tracing::warn!(%error, session_id = entry.session_id, "session not archived on disconnect");
            }
        }
        tracing::info!(
            channel_id = channel.channel_id,
            by = actor.id(),
            "binding removed"
        );
        let farewell = Outbound::text(
            "🔌 Switchboard was disconnected from this channel. Messages here no longer reach an agent.",
        );
        if let Err(error) = sb.platform.post_thread(&channel, &farewell).await {
            tracing::warn!(%error, channel_id = channel.channel_id, "disconnect not announced");
        }
        Ok(())
    }
}

fn shown_name(name: Option<String>) -> String {
    name.unwrap_or_else(|| "channel".to_owned())
}
