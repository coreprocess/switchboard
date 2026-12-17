//! The `status` command: binding, deployments, job, active conversations, read access, known limitations.

use switchboard_core::text::clip;

use super::admin::{ChannelAdmin, NOT_SET_UP};
use crate::{
    access::ReadAccess,
    error::Result,
    moment::local,
    platform::ChannelRef,
    schedule::Schedule,
    store::{
        bindings::Binding,
        jobs::{Job, RunStatus},
    },
};

impl ChannelAdmin {
    pub async fn status(&self, channel: &ChannelRef) -> Result<String> {
        let store = &self.sb.store;
        let Some(binding) = store.binding(channel).await? else {
            return Ok(NOT_SET_UP.to_owned());
        };
        let mut lines = vec![
            format!("**Switchboard in {}**", binding.channel_name),
            format!(
                "- Conversation deployment: {}",
                self.describe(&binding.deployment_id).await
            ),
        ];
        match store.channel_job(&binding.channel_id).await? {
            Some(job) => {
                lines.push(format!(
                    "- Job deployment: {}",
                    self.describe(&job.deployment_id).await
                ));
                lines.push(self.job_line(&job).await?);
            }
            None => lines.push("- Job: none".to_owned()),
        }
        let active = store.active_conversations(&binding.channel_id).await?;
        lines.push(format!("- Conversations with an active session: {active}"));
        lines.push(format!("- {}", self.read_access_line(&binding).await?));
        if let Some(note) = &binding.channel_note {
            lines.push(format!("- Limitation: {note}"));
        }
        Ok(lines.join("\n"))
    }

    async fn describe(&self, deployment_id: &str) -> String {
        match self.sb.deployment_info(deployment_id).await {
            Ok(Some(info)) => info.description(),
            Ok(None) => format!("{deployment_id} (could not be read)"),
            Err(error) => {
                tracing::warn!(%error, deployment_id, "deployment not read");
                format!("{deployment_id} (could not be read)")
            }
        }
    }

    async fn job_line(&self, job: &Job) -> Result<String> {
        let zone = &self.sb.config.default_timezone;
        let last = match self.sb.store.latest_run(&job.job_id).await? {
            None => "none".to_owned(),
            Some(run) => {
                let started = local(run.started_at, zone);
                if run.status == RunStatus::Running {
                    format!("running since {started}")
                } else {
                    let reason = run
                        .reason
                        .map(|reason| format!(" ({})", clip(&reason, 120)))
                        .unwrap_or_default();
                    format!("{}{reason}, started {started}", run.status.as_str())
                }
            }
        };
        let next = Schedule::parse(&job.cron, &job.timezone)
            .filter(|_| job.enabled)
            .and_then(|schedule| schedule.next_after(self.sb.now()))
            .map_or_else(|| "–".to_owned(), |next| local(next, zone));
        Ok(format!(
            "- Job: `{}` ({}), {}; last run: {last}; next run: {next}",
            job.cron,
            job.timezone,
            if job.enabled { "on" } else { "paused" }
        ))
    }

    /// The channel's read access, checked on the spot like the regular check: a restored access gets its note at
    /// once. When the check fails, the last known state shows.
    async fn read_access_line(&self, binding: &Binding) -> Result<String> {
        let zone = &self.sb.config.default_timezone;
        let outcome = self.sb.check_access(binding).await?;
        let Some(access) = self.sb.store.access(&binding.channel()).await? else {
            return Ok("Read access: unknown (the check failed just now)".to_owned());
        };
        let checked = if outcome == ReadAccess::Unknown {
            let at = local(access.checked_at, zone);
            format!("last checked {at}; the check failed just now")
        } else {
            "checked just now".to_owned()
        };
        if access.readable {
            return Ok(format!("Read access: ✅ ({checked})"));
        }
        let since = access
            .denied_since
            .map(|since| format!(" since {}", local(since, zone)))
            .unwrap_or_default();
        Ok(format!(
            "⚠️ Read access: denied{since} ({checked}); messages without @Switchboard do not reach the agents"
        ))
    }
}
