//! Handles activities from Teams: messages and commands in channels, card clicks, and news about teams and channels. A
//! command never reaches an agent; every other message in a channel does, with or without a mention, when the channel
//! has an agent.
//!
//! An activity is kept in the database from its arrival until it is handled. When a pod dies or cannot finish it, any pod
//! goes on with it later. So handling one may begin again at any point, and what it causes for agents happens once: the
//! activity's key names the message to the agent, and a card knows which activity locked it.

use std::{sync::Arc, time::Duration};

use serde::Deserialize;
use serde_json::{Map, Value, json};
use switchboard_core::{id::random_token, space::Person, text::clip};

use super::{
    activity::{ADAPTIVE_CARD, Activity, Command, Origin},
    incoming, limits,
    platform::TeamsPlatform,
};
use crate::{
    attachments::IncomingAttachment,
    cards::{CardClick, ClickAnswer, render::ButtonId},
    error::{Error, Result},
    platform::{ChannelRef, Outbound, PlatformError},
    store::{teams::Team, threads::ThreadKey},
    sweep::jittered,
    switchboard::Switchboard,
    text::one_line,
    threads::{Delivered, PersonMessage},
};

const ONLY_IN_CHANNELS: &str =
    "Switchboard works in team channels. Mention it there, for example `@Switchboard status`.";
const NOT_TAKEN: &str = "Switchboard could not take this click; please try again.";
const MESSAGE: &str = "message";
const MESSAGE_UPDATE: &str = "messageUpdate";
const MAX_VERB_CHARS: usize = 200;
const MAX_NAME_CHARS: usize = 100;
const KEY_CHARS: usize = 24;

/// How often an activity is tried, by whichever pods, before the person learns that it failed. The pause grows with every
/// attempt.
const ATTEMPTS: i32 = 5;

/// Edits of older messages are ignored: what tells whether a message was received before is kept only a little longer
/// than this.
const EDITS_COUNT_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The value of an `adaptiveCard/action` invoke.
#[derive(Debug, Deserialize)]
struct CardAction {
    action: Action,
    /// `automatic` for invokes Teams sends by itself (card refresh); only clicks count.
    trigger: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Action {
    #[serde(default)]
    verb: String,
    #[serde(default)]
    data: Map<String, Value>,
}

/// Who acted, as Teams vouches for it.
fn person(activity: &Activity) -> Option<Person> {
    let name = activity.from.name.as_deref().unwrap_or_default();
    let name = one_line(name, MAX_NAME_CHARS);
    Some(Person {
        id: activity.from.aad_object_id.clone()?,
        name: if name.is_empty() {
            "Someone".to_owned()
        } else {
            name
        },
    })
}

/// The body of an invoke's response: what the clicker sees.
fn invoke_body(answer: ClickAnswer) -> Value {
    let (kind, value) = match answer {
        ClickAnswer::Card(card) => (ADAPTIVE_CARD, Value::Object(card)),
        ClickAnswer::Message(text) => ("application/vnd.microsoft.activity.message", text.into()),
    };
    json!({ "statusCode": 200, "type": kind, "value": value })
}

fn is_click(activity: &Activity) -> bool {
    activity.is_invoke() && activity.name.as_deref() == Some("adaptiveCard/action")
}

fn is_edit(activity: &Activity, origin: &Origin) -> bool {
    activity.kind.as_deref() == Some(MESSAGE_UPDATE)
        && origin.event_type.as_deref() == Some("editMessage")
}

/// Names what the activity is about, the same however often Teams delivers it. An edit is about the message itself: only
/// one of the two is handled.
fn key(activity: &Activity, origin: &Origin) -> String {
    let id = activity
        .id
        .clone()
        .unwrap_or_else(|| random_token(KEY_CHARS));
    let kind = match activity.kind.as_deref().unwrap_or_default() {
        _ if is_edit(activity, origin) => MESSAGE,
        kind => kind,
    };
    let event = origin.event_type.as_deref().filter(|_| kind != MESSAGE);
    let event = event.unwrap_or_default();
    format!("teams|{}|{kind}|{event}|{id}", origin.conversation_id)
}

/// The click an activity brought, or what the clicker is told instead.
fn click_of(
    activity: &Activity,
    origin: &Origin,
    key: &str,
) -> std::result::Result<CardClick, ClickAnswer> {
    let parsed = CardAction::deserialize(&activity.value)
        .ok()
        .filter(|value| value.action.verb.chars().count() <= MAX_VERB_CHARS);
    let Some(CardAction { action, trigger }) = parsed else {
        return Err(ClickAnswer::message("Unknown action."));
    };
    if trigger.as_deref() == Some("automatic") {
        return Err(ClickAnswer::message("Only a click counts."));
    }
    let Some(channel) = origin.channel() else {
        return Err(ClickAnswer::message(ONLY_IN_CHANNELS));
    };
    let Some(by) = person(activity) else {
        return Err(ClickAnswer::message("Your identity could not be verified."));
    };
    let Action { verb, data } = action;
    let Some(button) = ButtonId::of_click(&data) else {
        let text = format!("Unknown card ({}).", clip(&verb, 60));
        return Err(ClickAnswer::message(text));
    };
    Ok(CardClick {
        button,
        verb,
        data,
        by,
        channel,
        root_id: origin.root_id.clone(),
        activity: key.to_owned(),
    })
}

pub struct TeamsBot {
    sb: Arc<Switchboard>,
    teams: Arc<TeamsPlatform>,
}

impl TeamsBot {
    pub const fn new(sb: Arc<Switchboard>, teams: Arc<TeamsPlatform>) -> Self {
        Self { sb, teams }
    }

    /// Takes a verified activity: keeps it as it arrived, and handles it. For a card action, returns the response's body.
    /// An error means that the activity was not kept.
    pub async fn take(&self, activity: &Activity, body: &str) -> Result<Option<Value>> {
        let origin = activity.origin();
        let tenants = &self.sb.config.tenants;
        let is_ours = origin
            .tenant_id
            .as_ref()
            .is_some_and(|tenant| tenants.contains(tenant));
        let is_click = is_click(activity);
        let is_bot = activity.from.role.as_deref() == Some("bot");
        if is_bot || !is_ours || (activity.is_invoke() && !is_click) {
            return Ok(None);
        }
        let key = key(activity, &origin);
        let keep = async || {
            let (store, now) = (&self.sb.store, self.sb.now());
            Ok(store.keep_activity(&key, body, self.lease(), now).await?)
        };
        // Teams waits only briefly for the answer to a click, and people can click again
        let kept = if is_click {
            keep().await
        } else {
            self.sb.persistently(keep).await
        };
        let is_new = match kept {
            Ok(is_new) => is_new,
            Err(error) if is_click => {
                tracing::warn!(%error, "a click was not kept");
                return Ok(Some(invoke_body(ClickAnswer::message(NOT_TAKEN))));
            }
            Err(error) => {
                if let Err(error) = self.tell_of_failure(activity, &error).await {
                    tracing::warn!(%error, activity_id = activity.id, "a lost message was not reported");
                }
                return Err(error);
            }
        };
        let answer = if is_new {
            self.attempt(activity, &key, 1).await
        } else {
            tracing::info!(
                activity_id = activity.id,
                "activity ignored: it was received before"
            );
            None
        };
        if !is_click {
            return Ok(None);
        }
        let answer = match answer {
            Some(answer) => answer,
            None => self.card_as_it_is(activity, &origin, &key).await,
        };
        Ok(Some(invoke_body(answer)))
    }

    /// Longer than an attempt may take, so that two pods do not handle an activity at the same time.
    fn lease(&self) -> Duration {
        self.sb.timing.activity * 5 / 4
    }

    /// Goes on with activities whose pod died or could not finish them, until the pod stops.
    pub async fn handle_left_regularly(self: Arc<Self>) {
        loop {
            if let Err(error) = self.handle_left().await {
                tracing::warn!(%error, "activities that were left behind were not read");
            }
            if !self.sb.pause(jittered(self.sb.timing.sweep)).await {
                return;
            }
        }
    }

    pub async fn handle_left(&self) -> Result<()> {
        while !self.sb.stopping.is_cancelled() {
            let Some(left) = self.sb.store.take_left_activity(self.lease()).await? else {
                break;
            };
            let activity: Activity =
                serde_json::from_str(&left.body).map_err(switchboard_core::Error::internal)?;
            tracing::info!(
                activity_id = activity.id,
                attempt = left.attempts,
                "going on with an activity"
            );
            self.attempt(&activity, &left.key, left.attempts).await;
        }
        Ok(())
    }

    /// Handles an activity this pod has. What fails for a passing reason is put back for another attempt. What fails for
    /// good is over only when the person knows. Returns what a clicker sees.
    async fn attempt(&self, activity: &Activity, key: &str, attempt: i32) -> Option<ClickAnswer> {
        let handled = if attempt > ATTEMPTS {
            // pods died of it, or the person could not be told
            Err(Error::refused("it did not work after several attempts"))
        } else {
            tokio::time::timeout(self.sb.timing.activity, self.handle(activity, key))
                .await
                .unwrap_or_else(|_| Err(PlatformError::failed("it took too long").into()))
        };
        let over = match &handled {
            // whoever clicked does not wait for the answer any more
            Ok(Some(ClickAnswer::Message(text))) if attempt > 1 => {
                self.tell(activity, format!("⚠️ {text}")).await
            }
            Ok(_) => Ok(()),
            Err(error) => {
                tracing::warn!(%error, activity_id = activity.id, attempt, "activity not handled");
                if error.is_passing() && attempt < ATTEMPTS {
                    Err(PlatformError::failed("another attempt follows").into())
                } else {
                    self.give_up(activity, key, error).await
                }
            }
        };
        let store = &self.sb.store;
        let noted = match over {
            Ok(()) => store.finish_activity(key).await,
            Err(error) => {
                tracing::info!(%error, activity_id = activity.id, "activity put back");
                let pause = self.sb.timing.sweep * attempt.unsigned_abs();
                store.put_back_activity(key, attempt, pause).await
            }
        };
        if let Err(error) = noted {
            // it is handled once more when its time with this pod is over
            tracing::warn!(%error, activity_id = activity.id, "the state of an activity was not noted");
        }
        handled.ok().flatten()
    }

    /// The activity fails for good: a card takes a click again, and the person learns of it.
    async fn give_up(&self, activity: &Activity, key: &str, error: &Error) -> Result<()> {
        // the agent has it; only what comes afterwards failed
        if self.sb.store.is_delivered(key).await? {
            return Ok(());
        }
        if let Ok(click) = click_of(activity, &activity.origin(), key) {
            self.sb.take_back_click(&click).await?;
        }
        self.tell_of_failure(activity, error).await
    }

    /// This needs nothing but Teams, since the database may be what does not work. News of a team have nobody who waits.
    async fn tell_of_failure(&self, activity: &Activity, error: &Error) -> Result<()> {
        let reason = error.reason();
        let text = if is_click(activity) {
            let by = person(activity).map_or_else(|| "someone".to_owned(), |by| by.name);
            format!(
                "⚠️ Switchboard had a problem with the click of {by}: {reason}. Please click again."
            )
        } else if activity.kind.as_deref() == Some(MESSAGE) || is_edit(activity, &activity.origin())
        {
            format!(
                "⚠️ Switchboard had a problem with this message: {reason}. If nothing came of it, please send it again."
            )
        } else {
            return Ok(());
        };
        self.tell(activity, text).await
    }

    async fn tell(&self, activity: &Activity, text: String) -> Result<()> {
        match self.teams.answer(activity, &Outbound::text(text)).await {
            // there is no place to tell it any more
            Err(PlatformError::MessageGone | PlatformError::Rejected(_)) => Ok(()),
            told => Ok(told?),
        }
    }

    async fn card_as_it_is(&self, activity: &Activity, origin: &Origin, key: &str) -> ClickAnswer {
        let shown = match click_of(activity, origin, key) {
            Ok(click) => self.sb.card_as_it_is(&click).await,
            Err(answer) => return answer,
        };
        shown.unwrap_or_else(|error| {
            tracing::warn!(%error, activity_id = activity.id, "a clicked card was not read");
            ClickAnswer::message("Switchboard has your click and passes it on as soon as it can.")
        })
    }

    /// May be done again at any time.
    async fn handle(&self, activity: &Activity, key: &str) -> Result<Option<ClickAnswer>> {
        let origin = activity.origin();
        if is_click(activity) {
            // nothing is repeated here: Teams waits only briefly for the answer
            self.remember_team(activity, &origin).await?;
            let answer = match click_of(activity, &origin, key) {
                Ok(click) => self.sb.click_card(&click).await?,
                Err(answer) => answer,
            };
            return Ok(Some(answer));
        }
        self.sb
            .persistently(async || {
                self.remember_team(activity, &origin).await?;
                match activity.kind.as_deref().unwrap_or_default() {
                    MESSAGE => self.message(activity, &origin, key).await,
                    MESSAGE_UPDATE => self.edited(activity, &origin, key).await,
                    kind => self.team_changed(kind, activity, &origin).await,
                }
            })
            .await?;
        Ok(None)
    }

    /// Keeps where the team is reached, so Switchboard can post into its channels on its own.
    async fn remember_team(&self, activity: &Activity, origin: &Origin) -> Result<()> {
        let (Some(tenant_id), Some(team_id), Some(service_url), Some(bot_id)) = (
            &origin.tenant_id,
            &origin.team_id,
            &activity.service_url,
            &activity.recipient.id,
        ) else {
            return Ok(());
        };
        let team = Team {
            team_id: team_id.clone(),
            tenant_id: tenant_id.clone(),
            service_url: service_url.clone(),
            bot_id: bot_id.clone(),
            group_id: origin.group_id.clone(),
            name: origin.team_name.clone(),
        };
        self.sb.heard_from(&team).await
    }

    /// Channels and teams come, go and change their names; so does the app in a team.
    async fn team_changed(&self, kind: &str, activity: &Activity, origin: &Origin) -> Result<()> {
        let Some(team_id) = &origin.team_id else {
            return Ok(());
        };
        let is_removal = kind == "installationUpdate"
            && activity
                .action
                .as_deref()
                .is_some_and(|action| action.starts_with("remove"));
        if is_removal || activity.removes_bot() {
            return self.sb.left_team(team_id).await;
        }
        let event = origin.event_type.as_deref().unwrap_or_default();
        let address = origin.channel_id.clone().map(|channel_id| ChannelRef {
            team_id: team_id.clone(),
            channel_id,
        });
        match (kind, event, address) {
            ("conversationUpdate", "teamDeleted" | "teamHardDeleted", _) => {
                self.sb.forget_team(team_id).await
            }
            ("conversationUpdate", "channelDeleted", Some(address)) => {
                self.sb.channel_deleted(&address).await
            }
            ("conversationUpdate", "teamRenamed" | "teamRestored", _) => {
                self.sb.look_at_team_quietly(team_id).await;
                Ok(())
            }
            ("conversationUpdate", event, Some(address)) if event.starts_with("channel") => {
                let name = origin.channel_name.as_deref();
                self.sb.channel_changed(&address, name).await
            }
            _ => {
                tracing::debug!(kind, event, "activity ignored");
                Ok(())
            }
        }
    }

    /// An edited message Switchboard never received (Teams lost the message, or someone added the @mention afterwards):
    /// it is handled as the message itself. An edit of a message that was received does not come here, since both have the
    /// same key. Whether an old message was received is not known any more.
    async fn edited(&self, activity: &Activity, origin: &Origin, key: &str) -> Result<()> {
        if !is_edit(activity, origin) {
            tracing::debug!(event_type = origin.event_type, "message update ignored");
            return Ok(());
        }
        let sent_at = activity.id.as_deref().and_then(limits::sent_at);
        if sent_at.is_some_and(|sent_at| sent_at + EDITS_COUNT_FOR < self.sb.now()) {
            tracing::info!(
                activity_id = activity.id,
                "edit ignored: the message is old"
            );
            return Ok(());
        }
        self.message(activity, origin, key).await
    }

    async fn message(&self, activity: &Activity, origin: &Origin, key: &str) -> Result<()> {
        let Some(address) = origin.channel() else {
            self.answer_mention(activity, ONLY_IN_CHANNELS).await;
            return Ok(());
        };
        let name = origin.channel_name.as_deref();
        if let Some(Command::Status | Command::Help) = activity.command() {
            let status = self.sb.status(&address, name).await?;
            self.answer_mention(activity, &status).await;
            return Ok(());
        }
        let (Some(from), Some(message_id)) = (person(activity), activity.id.clone()) else {
            return Ok(());
        };
        let root_id = origin.root_id.clone().unwrap_or_else(|| message_id.clone());
        let attachments = self
            .attachments(activity, &address, &root_id, &message_id)
            .await;
        let channel = self.sb.channel_of(&address, name).await?;
        let delivered = self
            .sb
            .deliver(PersonMessage {
                thread: ThreadKey::new(&channel.id, root_id),
                channel,
                message_id,
                from,
                at: activity.sent_at().unwrap_or_else(|| self.sb.now()),
                text: activity.message_text(),
                attachments,
                activity: key.to_owned(),
            })
            .await?;
        if delivered == Delivered::ToNobody {
            self.answer_mention(activity, &self.sb.nobody_assigned())
                .await;
        }
        Ok(())
    }

    /// Whoever mentions Switchboard gets an answer. One that fails is not repeated, because it may have been posted.
    async fn answer_mention(&self, activity: &Activity, text: &str) {
        if !activity.mentions_bot() {
            return;
        }
        if let Err(error) = self.teams.answer(activity, &Outbound::text(text)).await {
            tracing::warn!(%error, activity_id = activity.id, "a mention was not answered");
        }
    }

    /// The pictures of a message and the names of its files. A message whose files cannot be read is delivered
    /// without their names: it counts more than they do.
    async fn attachments(
        &self,
        activity: &Activity,
        channel: &ChannelRef,
        root_id: &str,
        message_id: &str,
    ) -> Vec<IncomingAttachment> {
        let max_bytes = self.sb.config.attachment_max_bytes;
        let mut attachments =
            incoming::read(self.teams.connector(), &activity.attachments, max_bytes).await;
        match self.teams.files_of(channel, root_id, message_id).await {
            Ok(files) => incoming::name_files(&mut attachments, files),
            Err(error) => {
                tracing::warn!(%error, activity_id = message_id, "the files of a message were not read");
            }
        }
        attachments
    }
}
