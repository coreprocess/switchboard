//! What an agent says about how another one differs from its source.

use serde::Deserialize;
use serde_json::{Value, json};
use switchboard_core::{
    memory::MemoryAccess,
    setup::{Deviations, Effort, ListChange, MemoryRef, TextChange},
    text::{neutralise, quoted},
};

use crate::{
    crew::Member,
    tools::{ToolError, refused},
};

const INHERIT: &str = "inherit";

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Inherit,
    Extend,
    Override,
}

#[derive(Deserialize)]
struct TextInput {
    mode: Mode,
    #[serde(default)]
    text: String,
}

#[derive(Deserialize)]
struct ListInput<T> {
    mode: Mode,
    #[serde(default = "Vec::new")]
    items: Vec<T>,
}

#[derive(Deserialize)]
struct StoreInput {
    store: String,
    access: Option<MemoryAccess>,
    instructions: Option<String>,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Switch {
    On,
    Off,
    Inherit,
}

/// The fields that `start_agent` and `change_agent` have in common; one that is absent changes nothing.
#[derive(Deserialize)]
pub(super) struct Changes {
    model: Option<String>,
    effort: Option<String>,
    system: Option<TextInput>,
    skills: Option<ListInput<String>>,
    memory: Option<ListInput<StoreInput>>,
    professions: Option<ListInput<String>>,
    reads_histories: Option<Switch>,
    reachable_over_mcp: Option<Switch>,
}

/// How a model is told about these fields.
pub(super) fn properties() -> Value {
    let list = |what: &str, items: Value| {
        json!({
            "type": "object",
            "properties": {
                "mode": {"type": "string", "enum": ["inherit", "extend", "override"]},
                "items": {"type": "array", "items": items},
            },
            "required": ["mode"],
            "description": what,
        })
    };
    let switch = |what: &str| json!({"type": "string", "enum": ["on", "off", "inherit"], "description": what});
    json!({
        "model": {
            "type": "string",
            "description": "A deployed model from `list_models`, or `inherit`. With another model, the effort is the \
                            model's own unless you name one.",
        },
        "effort": {
            "type": "string",
            "enum": ["low", "medium", "high", "xhigh", "max", "inherit"],
            "description": "How much the model thinks before it answers.",
        },
        "system": {
            "type": "object",
            "properties": {
                "mode": {"type": "string", "enum": ["inherit", "extend", "override"]},
                "text": {"type": "string"},
            },
            "required": ["mode"],
            "description": "Its instructions: those of its source, with your text after them, or your text alone.",
        },
        "skills": list(
            "Its skills, by ID or name. You can only pass on what you have yourself or what its profession has.",
            json!({"type": "string"}),
        ),
        "memory": list(
            "Its memory stores, by ID or name; only with a sandbox of its own, since everyone in a sandbox has the \
             same memory.",
            json!({
                "type": "object",
                "properties": {
                    "store": {"type": "string"},
                    "access": {"type": "string", "enum": ["read_write", "read_only"]},
                    "instructions": {"type": "string", "description": "What the agent is told about the store."},
                },
                "required": ["store"],
            }),
        ),
        "professions": list(
            "The professions it may start subagents from, by ID or name.",
            json!({"type": "string"}),
        ),
        "reads_histories": switch("Whether it may read what other agents of the crew did."),
        "reachable_over_mcp": switch("Whether programs of people may talk to it over MCP."),
    })
}

/// Something of the workspace that can be named.
struct Named {
    id: String,
    name: String,
}

fn find(all: &[Named], what: &str, who: &str) -> Result<String, ToolError> {
    let who = who.trim();
    all.iter()
        .find(|one| one.id == who)
        .or_else(|| all.iter().find(|one| one.name.eq_ignore_ascii_case(who)))
        .map(|one| one.id.clone())
        .ok_or_else(|| refused(format!("There is no {what} {}.", quoted(who))))
}

fn change_list<T>(mode: Mode, items: Vec<T>) -> Option<ListChange<T>> {
    match mode {
        Mode::Inherit => None,
        Mode::Extend => Some(ListChange::Extend { items }),
        Mode::Override => Some(ListChange::Override { items }),
    }
}

fn switch(switch: Switch) -> Option<bool> {
    match switch {
        Switch::On => Some(true),
        Switch::Off => Some(false),
        Switch::Inherit => None,
    }
}

impl Member {
    /// The deviations with these changes. Whether the agent may pass all of it on is checked where it is stored.
    pub(super) async fn apply(
        &self,
        space_id: &str,
        mut deviations: Deviations,
        changes: Changes,
    ) -> Result<Deviations, ToolError> {
        if let Some(model) = changes.model {
            deviations.model = self.model_named(model.trim()).await?;
        }
        if let Some(effort) = changes.effort {
            deviations.effort = effort_named(effort.trim())?;
        }
        if let Some(TextInput { mode, text }) = changes.system {
            // an agent writes it, maybe from what it read somewhere
            let text = neutralise(&text);
            deviations.system = match mode {
                Mode::Inherit => None,
                Mode::Extend => Some(TextChange::Extend { text }),
                Mode::Override => Some(TextChange::Override { text }),
            };
        }
        if let Some(ListInput { mode, items }) = changes.skills {
            let known = self.known_skills(space_id).await?;
            let ids: Result<Vec<_>, _> =
                items.iter().map(|who| find(&known, "skill", who)).collect();
            deviations.skill_ids = change_list(mode, ids?);
        }
        if let Some(ListInput { mode, items }) = changes.professions {
            let known = self.known_professions(space_id).await?;
            let ids: Result<Vec<_>, _> = items
                .iter()
                .map(|who| find(&known, "profession", who))
                .collect();
            deviations.profession_ids = change_list(mode, ids?);
        }
        if let Some(ListInput { mode, items }) = changes.memory {
            let known = self.known_stores(space_id).await?;
            let mut stores = Vec::with_capacity(items.len());
            for item in items {
                stores.push(MemoryRef {
                    memory_store_id: find(&known, "memory store", &item.store)?,
                    access: item.access.unwrap_or_default(),
                    instructions: item.instructions,
                });
            }
            deviations.memory = change_list(mode, stores);
        }
        if let Some(reads) = changes.reads_histories {
            deviations.reads_histories = switch(reads);
        }
        if let Some(reachable) = changes.reachable_over_mcp {
            deviations.reachable_over_mcp = switch(reachable);
        }
        Ok(deviations)
    }

    async fn model_named(&self, name: &str) -> Result<Option<String>, ToolError> {
        if name == INHERIT {
            return Ok(None);
        }
        let found = self.engine().models.find(name).await;
        match found.map_err(|error| refused(format!("The models cannot be looked up: {error}.")))? {
            Some(model) => Ok(Some(model.id)),
            None => Err(refused(format!(
                "The model {} is not deployed; `list_models` shows those that are.",
                quoted(name)
            ))),
        }
    }

    async fn known_skills(&self, space_id: &str) -> Result<Vec<Named>, ToolError> {
        let skills = self.engine().db.skills().await?;
        Ok(skills
            .into_iter()
            .filter(|skill| skill.space_id == space_id)
            .map(|skill| Named {
                id: skill.id,
                name: skill.name,
            })
            .collect())
    }

    async fn known_stores(&self, space_id: &str) -> Result<Vec<Named>, ToolError> {
        let stores = self.engine().db.memory_stores().await?;
        Ok(stores
            .into_iter()
            .filter(|store| store.space_id == space_id)
            .map(|store| Named {
                id: store.id,
                name: store.name,
            })
            .collect())
    }

    async fn known_professions(&self, space_id: &str) -> Result<Vec<Named>, ToolError> {
        let professions = self.engine().db.professions().await?;
        Ok(professions
            .into_iter()
            .filter(|profession| profession.space_id == space_id)
            .map(|profession| Named {
                id: profession.id,
                name: profession.spec.name,
            })
            .collect())
    }

    /// The profession a subagent starts from, by ID or name; only those the agent has are known to it.
    pub(super) async fn own_profession(&self, who: &str) -> Result<String, ToolError> {
        let db = &self.engine().db;
        let mut own = Vec::new();
        for id in db.setup(&self.id).await?.profession_ids {
            own.extend(db.profession(&id).await?.map(|profession| Named {
                id: profession.id,
                name: profession.spec.name,
            }));
        }
        find(&own, "profession you may start,", who)
    }
}

fn effort_named(name: &str) -> Result<Option<Effort>, ToolError> {
    if name == INHERIT {
        return Ok(None);
    }
    serde_json::from_value(name.into())
        .map(Some)
        .map_err(|_| refused(format!("There is no effort {}.", quoted(name))))
}
