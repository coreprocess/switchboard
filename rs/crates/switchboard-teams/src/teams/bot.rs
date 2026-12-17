//! Handles activities from Teams: messages and commands in channels, and card clicks. A command never reaches an
//! agent; every other message in a bound channel does, so a thread becomes a conversation with its first message
//! that is not a command.

use std::{sync::Arc, time::Duration};

use serde::Deserialize;
use serde_json::{Map, Value, json};
use switchboard_core::text::clip;

use super::{
    activity::{ADAPTIVE_CARD, Activity, Attachment, Origin},
    admin::{Actor, ChannelAdmin, ChannelContext, NOT_SET_UP, ONLY_ADMINS},
    platform::TeamsPlatform,
    settings_card::{SETTINGS_DATA_KEY, SettingsInput, VERB_DISCONNECT, VERB_SAVE},
};
use crate::{
    attachments::IncomingAttachment,
    cards::{
        CardClick, ClickAnswer,
        render::{CARD_DATA_KEY, CONFIRMATION_DATA_KEY},
    },
    conversations::PersonMessage,
    error::Result,
    moment,
    platform::{Outbound, PlatformError},
    store::{bindings::Team, seen::Once},
    switchboard::Switchboard,
    text::Person,
};

const ONLY_IN_CHANNELS: &str =
    "Switchboard works in team channels. Mention it there, for example `@Switchboard status`.";
const MESSAGE: &str = "message";
const INVOKE: &str = "invoke";
const MAX_VERB_CHARS: usize = 200;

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
    verb: String,
    #[serde(default)]
    data: Map<String, Value>,
}

/// Whether text from a card's data can be the ID of a card.
fn card_id(data: &Map<String, Value>, key: &str) -> Option<String> {
    let id = data.get(key)?.as_str()?;
    let valid = (1..=200).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'));
    valid.then(|| id.to_owned())
}

/// The body of an invoke's response: what the clicker sees.
fn invoke_body(answer: ClickAnswer) -> Value {
    let (kind, value) = match answer {
        ClickAnswer::Card(card) => (ADAPTIVE_CARD, Value::Object(card)),
        ClickAnswer::Message(text) => ("application/vnd.microsoft.activity.message", text.into()),
    };
    json!({ "statusCode": 200, "type": kind, "value": value })
}

pub struct TeamsBot {
    sb: Arc<Switchboard>,
    teams: Arc<TeamsPlatform>,
    admin: ChannelAdmin,
}

impl TeamsBot {
    pub fn new(sb: Arc<Switchboard>, teams: Arc<TeamsPlatform>) -> Self {
        let admin = ChannelAdmin::new(Arc::clone(&sb), Arc::clone(&teams));
        Self { sb, teams, admin }
    }

    /// Handles a verified activity; for a card action, returns the response's body.
    pub async fn handle(&self, activity: Activity) -> Result<Option<Value>> {
        if activity.from.role.as_deref() == Some("bot") {
            return Ok(None);
        }
        let origin = activity.origin();
        let Some(tenant_id) = origin
            .tenant_id
            .clone()
            .filter(|tenant| self.sb.config.tenants.contains(tenant))
        else {
            return Ok(None);
        };
        match activity.kind.as_deref().unwrap_or_default() {
            // nothing is repeated here: Teams waits only briefly for the answer, and people can click again
            INVOKE => {
                self.remember_team(&activity, &origin, &tenant_id).await?;
                if !self.is_new(&activity, &origin, INVOKE).await? {
                    return Ok(None);
                }
                return self.invoked(&activity, &origin, tenant_id).await;
            }
            MESSAGE => {
                let handled = self.posted(&activity, &origin, tenant_id).await;
                self.tell_if_failed(&activity, handled).await?;
            }
            "messageUpdate" => self.edited(&activity, &origin, tenant_id).await?,
            kind => {
                tracing::debug!(kind, "activity ignored");
                self.remember_team(&activity, &origin, &tenant_id).await?;
            }
        }
        Ok(None)
    }

    /// A new message, handled once however often Teams delivers it.
    async fn posted(&self, activity: &Activity, origin: &Origin, tenant_id: String) -> Result<()> {
        self.sb
            .persistently(|| self.remember_team(activity, origin, &tenant_id))
            .await?;
        let is_new = self
            .sb
            .persistently(|| self.is_new(activity, origin, MESSAGE))
            .await?;
        if !is_new {
            return Ok(());
        }
        self.message(activity, origin, tenant_id).await
    }

    /// Whoever wrote a message that could not be handled learns of it. The answer needs nothing but Teams, since the
    /// database may be what does not work.
    async fn tell_if_failed(&self, activity: &Activity, handled: Result<()>) -> Result<()> {
        if let Err(error) = &handled {
            let text = format!(
                "⚠️ Switchboard had a problem with this message: {}. If nothing came of it, please send it again.",
                error.reason()
            );
            if let Err(error) = self.teams.answer(activity, &Outbound::text(text)).await {
                tracing::warn!(%error, activity_id = activity.id, "a lost message was not reported");
            }
        }
        handled
    }

    /// Whether this is the first time any pod handles the activity: Teams may deliver one twice.
    async fn is_new(&self, activity: &Activity, origin: &Origin, kind: &str) -> Result<bool> {
        let Some(id) = &activity.id else {
            return Ok(true);
        };
        let key = format!("{}|{kind}|{id}", origin.conversation_id);
        Ok(self
            .sb
            .store
            .first_time(Once::Activity, &key, self.sb.now())
            .await?)
    }

    /// Keeps where the team is reached, so Switchboard can post into its channels on its own.
    async fn remember_team(
        &self,
        activity: &Activity,
        origin: &Origin,
        tenant_id: &str,
    ) -> Result<()> {
        let (Some(team_id), Some(service_url), Some(bot_id)) = (
            &origin.team_id,
            &activity.service_url,
            &activity.recipient.id,
        ) else {
            return Ok(());
        };
        let team = Team {
            team_id: team_id.clone(),
            tenant_id: tenant_id.to_owned(),
            service_url: service_url.clone(),
            bot_id: bot_id.clone(),
            group_id: origin.group_id.clone(),
            name: origin.team_name.clone(),
        };
        Ok(self.sb.store.remember_team(&team, self.sb.now()).await?)
    }

    /// An edited message. If Switchboard received the message before, the edit is ignored: sessions are not told
    /// about edits. If it never did (Teams lost the message, or someone added the @mention afterwards), the edited
    /// message is handled as the message itself, once. Whether it did is not known any more for old messages.
    async fn edited(&self, activity: &Activity, origin: &Origin, tenant_id: String) -> Result<()> {
        self.sb
            .persistently(|| self.remember_team(activity, origin, &tenant_id))
            .await?;
        let is_edit = origin.event_type.as_deref() == Some("editMessage");
        let Some(message_id) = activity.id.clone().filter(|_| is_edit) else {
            tracing::debug!(event_type = origin.event_type, "message update ignored");
            return Ok(());
        };
        let sent_at = moment::of_message_id(&message_id);
        if sent_at.is_some_and(|sent_at| sent_at + EDITS_COUNT_FOR < self.sb.now()) {
            tracing::info!(message_id, "edit ignored: the message is old");
            return Ok(());
        }
        let is_new = self
            .sb
            .persistently(|| self.is_new(activity, origin, MESSAGE))
            .await?;
        if !is_new {
            tracing::info!(message_id, "edit ignored: the message was received before");
            return Ok(());
        }
        tracing::info!(
            message_id,
            "edited message handled: the message was not received before"
        );
        let handled = self.message(activity, origin, tenant_id).await;
        self.tell_if_failed(activity, handled).await
    }

    async fn message(&self, activity: &Activity, origin: &Origin, tenant_id: String) -> Result<()> {
        let mentioned = activity.mentions_bot();
        let answer_mention = async |text: &str| {
            if mentioned {
                self.teams.answer(activity, &Outbound::text(text)).await?;
            }
            Ok(())
        };
        let Some(channel) = origin.channel() else {
            return answer_mention(ONLY_IN_CHANNELS).await;
        };
        if let Some(command) = activity.command() {
            let context = ChannelContext {
                channel,
                tenant_id: tenant_id.clone(),
                team_name: origin.team_name.clone(),
            };
            let actor = actor(activity, tenant_id);
            let answer = self.admin.command(command, &context, &actor).await?;
            return Ok(self.teams.answer(activity, &answer).await?);
        }
        let binding = self
            .sb
            .persistently(async || Ok(self.sb.store.binding(&channel).await?))
            .await?;
        let Some(binding) = binding else {
            return answer_mention(NOT_SET_UP).await;
        };
        let (Some(aad_object_id), Some(message_id)) =
            (activity.from.aad_object_id.clone(), activity.id.clone())
        else {
            return Ok(());
        };
        self.sb
            .deliver_from_person(PersonMessage {
                binding,
                root_id: origin.root_id.clone().unwrap_or_else(|| message_id.clone()),
                message_id,
                from: Person {
                    name: activity.from.name.clone(),
                    aad_object_id,
                },
                at: activity.sent_at().unwrap_or_else(|| self.sb.now()),
                text: activity.message_text(),
                attachments: self.attachments(&activity.attachments).await,
            })
            .await
    }

    /// Images Teams attached (inline pictures); files and other types are passed on as "not supported".
    async fn attachments(&self, attachments: &[Attachment]) -> Vec<IncomingAttachment> {
        let mut incoming = Vec::new();
        for attachment in attachments {
            let declared = attachment.content_type.as_deref().unwrap_or_default();
            if declared.starts_with("text/html") || declared == ADAPTIVE_CARD {
                continue;
            }
            let name = attachment
                .name
                .clone()
                .unwrap_or_else(|| "attachment".to_owned());
            let url = attachment
                .content_url
                .as_ref()
                .filter(|_| declared.starts_with("image/"));
            incoming.push(match url {
                Some(url) => self.image(name, declared, url).await,
                None => IncomingAttachment {
                    name,
                    media_type: match declared {
                        "reference" => "file".to_owned(),
                        "" => "unknown".to_owned(),
                        declared => declared.to_owned(),
                    },
                    content: Err("type not supported"),
                },
            });
        }
        incoming
    }

    async fn image(&self, name: String, declared: &str, url: &str) -> IncomingAttachment {
        let max_bytes = self.sb.config.attachment_max_bytes;
        // `image/*` is what Teams declares for pasted pictures
        let declared = if declared == "image/*" {
            "image/png"
        } else {
            declared
        };
        let (media_type, content) = match self.teams.connector().download(url, max_bytes).await {
            Ok(fetched) => (
                fetched.media_type.filter(|kind| kind.starts_with("image/")),
                Ok(fetched.data),
            ),
            Err(PlatformError::TooLarge) => (None, Err("too large")),
            Err(error) => {
                tracing::warn!(%error, "attachment not downloaded");
                (None, Err("could not be fetched"))
            }
        };
        IncomingAttachment {
            name,
            media_type: media_type.unwrap_or_else(|| declared.to_owned()),
            content,
        }
    }

    async fn invoked(
        &self,
        activity: &Activity,
        origin: &Origin,
        tenant_id: String,
    ) -> Result<Option<Value>> {
        if activity.name.as_deref() != Some("adaptiveCard/action") {
            return Ok(None);
        }
        let answer = self.clicked(activity, origin, tenant_id).await?;
        Ok(Some(invoke_body(answer)))
    }

    async fn clicked(
        &self,
        activity: &Activity,
        origin: &Origin,
        tenant_id: String,
    ) -> Result<ClickAnswer> {
        let parsed = CardAction::deserialize(&activity.value)
            .ok()
            .filter(|value| value.action.verb.chars().count() <= MAX_VERB_CHARS);
        let Some(CardAction { action, trigger }) = parsed else {
            return Ok(ClickAnswer::message("Unknown action."));
        };
        if trigger.as_deref() == Some("automatic") {
            return Ok(ClickAnswer::message("Only a click counts."));
        }
        let Some(channel) = origin.channel() else {
            return Ok(ClickAnswer::message(ONLY_IN_CHANNELS));
        };
        let Some(aad_object_id) = activity.from.aad_object_id.clone() else {
            return Ok(ClickAnswer::message("Your identity could not be verified."));
        };
        let Action { verb, data } = action;
        if let Some(settings_of) = data.get(SETTINGS_DATA_KEY) {
            if settings_of.as_str() != Some(&channel.channel_id) {
                return Ok(ClickAnswer::message(
                    "This card belongs to another channel.",
                ));
            }
            let context = ChannelContext {
                channel,
                tenant_id: tenant_id.clone(),
                team_name: origin.team_name.clone(),
            };
            let actor = actor(activity, tenant_id);
            return self.settings_clicked(&context, &actor, &verb, data).await;
        }
        let confirmation = card_id(&data, CONFIRMATION_DATA_KEY);
        let is_confirmation = confirmation.is_some();
        let Some(card_id) = confirmation.or_else(|| card_id(&data, CARD_DATA_KEY)) else {
            return Ok(ClickAnswer::message(format!(
                "Unknown card ({}).",
                clip(&verb, 60)
            )));
        };
        let click = CardClick {
            card_id,
            verb,
            data,
            by: Person {
                name: activity.from.name.clone(),
                aad_object_id,
            },
            channel,
            root_id: origin.root_id.clone(),
        };
        if is_confirmation {
            return self.sb.click_confirmation(click).await;
        }
        self.sb.click_card(click).await
    }

    async fn settings_clicked(
        &self,
        context: &ChannelContext,
        actor: &Actor,
        verb: &str,
        data: Map<String, Value>,
    ) -> Result<ClickAnswer> {
        match verb {
            VERB_SAVE => {
                let Some(input) = SettingsInput::read(data) else {
                    return Ok(ClickAnswer::message("Unknown action."));
                };
                self.admin.save(context, actor, input).await
            }
            VERB_DISCONNECT if !self.admin.is_admin(actor) => Ok(ClickAnswer::message(ONLY_ADMINS)),
            VERB_DISCONNECT => {
                if let Some(binding) = self.sb.store.binding(&context.channel).await? {
                    self.admin.disconnect(&binding, actor).await?;
                }
                let card = self
                    .admin
                    .settings(context, Some("🔌 Disconnected."), &[])
                    .await?;
                Ok(ClickAnswer::Card(card))
            }
            _ => Ok(ClickAnswer::message("Unknown action.")),
        }
    }
}

fn actor(activity: &Activity, tenant_id: String) -> Actor {
    Actor {
        tenant_id,
        aad_object_id: activity.from.aad_object_id.clone(),
        name: activity.from.name.clone(),
    }
}
