//! What an agent works with, and where it has it from. An agent stores only its source and what differs from it;
//! everything else is read from the source each time, so a change there reaches every agent that inherits.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::{Error, Result, memory::MemoryAccess};

const MAX_SYSTEM_CHARS: usize = 400_000;

/// How much a model thinks before it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Effort {
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ModelChoice {
    /// The name of a deployed model (see `GET /v1/models`).
    pub id: String,
    /// The model's own default when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<Effort>,
}

/// A memory store as an agent uses it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MemoryRef {
    pub memory_store_id: String,
    #[serde(default)]
    pub access: MemoryAccess,
    /// What the agent is told about the store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
}

/// Everything an agent works with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Setup {
    pub environment_id: String,
    pub model: ModelChoice,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    #[serde(default)]
    pub skill_ids: Vec<String>,
    #[serde(default)]
    pub memory: Vec<MemoryRef>,
    /// The professions the agent may start subagents from.
    #[serde(default)]
    pub profession_ids: Vec<String>,
    /// Whether MCP clients may talk to the agent. What it answers there goes on to the client's model.
    #[serde(default)]
    pub reachable_over_mcp: bool,
    /// Whether the agent may read what other agents of its crew did: their messages, tool calls and results.
    #[serde(default)]
    pub reads_histories: bool,
}

/// How a text differs from the inherited one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TextChange {
    /// Follows the inherited text.
    Extend {
        text: String,
    },
    Override {
        text: String,
    },
}

/// How a list differs from the inherited one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ListChange<T> {
    /// Added to the inherited entries; for something that is inherited, too, this entry counts.
    Extend {
        items: Vec<T>,
    },
    Override {
        items: Vec<T>,
    },
}

impl<T> ListChange<T> {
    const fn items_mut(&mut self) -> &mut Vec<T> {
        match self {
            Self::Extend { items } | Self::Override { items } => items,
        }
    }
}

/// What an agent has other than its source. A field that is absent is inherited.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
pub struct Deviations {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_id: Option<String>,
    /// Another model; it works at its own default effort unless `effort` says otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<Effort>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<TextChange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_ids: Option<ListChange<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<ListChange<MemoryRef>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profession_ids: Option<ListChange<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reachable_over_mcp: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reads_histories: Option<bool>,
}

/// Something a setup refers to that can be deleted while it is in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reference<'a> {
    Skill(&'a str),
    MemoryStore(&'a str),
    Profession(&'a str),
}

impl Setup {
    /// Checks everything that can be told without looking anything up.
    pub fn validate(&self) -> Result<()> {
        if self.environment_id.trim().is_empty() {
            return Err(Error::invalid(
                "environment_id: an agent needs an environment",
            ));
        }
        if self.model.id.trim().is_empty() {
            return Err(Error::invalid("model: choose a deployed model"));
        }
        let system_chars = self.system.as_deref().unwrap_or_default().chars().count();
        if system_chars > MAX_SYSTEM_CHARS {
            return Err(Error::invalid(format!(
                "system: at most {MAX_SYSTEM_CHARS} characters"
            )));
        }
        let stores = self.memory.iter().map(|memory| &memory.memory_store_id);
        check_once("skill_ids", self.skill_ids.iter())?;
        check_once("memory", stores)?;
        check_once("profession_ids", self.profession_ids.iter())
    }

    /// This setup with the deviations of an agent that has it as its source.
    #[must_use]
    pub fn with(&self, deviations: &Deviations) -> Self {
        let effort = match (&deviations.model, deviations.effort) {
            (_, Some(effort)) => Some(effort),
            (Some(_), None) => None,
            (None, None) => self.model.effort,
        };
        let id = |own: &Option<String>, inherited: &String| {
            own.clone().unwrap_or_else(|| inherited.clone())
        };
        Self {
            environment_id: id(&deviations.environment_id, &self.environment_id),
            model: ModelChoice {
                id: id(&deviations.model, &self.model.id),
                effort,
            },
            system: change_text(self.system.as_deref(), deviations.system.as_ref()),
            skill_ids: change_list(&self.skill_ids, deviations.skill_ids.as_ref(), |id| id),
            memory: change_list(&self.memory, deviations.memory.as_ref(), |memory| {
                &memory.memory_store_id
            }),
            profession_ids: change_list(
                &self.profession_ids,
                deviations.profession_ids.as_ref(),
                |id| id,
            ),
            reachable_over_mcp: deviations
                .reachable_over_mcp
                .unwrap_or(self.reachable_over_mcp),
            reads_histories: deviations.reads_histories.unwrap_or(self.reads_histories),
        }
    }

    /// Whether an agent with this setup may give the child's setup to an agent below it. `source`: what the child has
    /// from its profession or its caller. `before`: what it has already, which it may keep.
    /// Reading histories is the exception: a caller may let others read what it may not read.
    pub fn check_passed_on(
        &self,
        source: Option<&Self>,
        before: Option<&Self>,
        child: &Self,
    ) -> Result<()> {
        let is_known = std::iter::once(source.unwrap_or(self))
            .chain(before)
            .any(|known| known.environment_id == child.environment_id);
        if !is_known {
            return Err(Error::invalid(
                "environment_id: a subagent works in the environment of its caller or of its profession",
            ));
        }
        let sources = || std::iter::once(self).chain(source).chain(before);
        let has_not = |what: &str, id: &str| {
            Error::invalid(format!("{what}: the caller does not have {id} itself"))
        };
        let is_known = |list: fn(&Self) -> &Vec<String>, id: &String| {
            sources().any(|source| list(source).contains(id))
        };
        if let Some(id) = child
            .skill_ids
            .iter()
            .find(|id| !is_known(|setup| &setup.skill_ids, id))
        {
            return Err(has_not("skill_ids", id));
        }
        if let Some(id) = child
            .profession_ids
            .iter()
            .find(|id| !is_known(|setup| &setup.profession_ids, id))
        {
            return Err(has_not("profession_ids", id));
        }
        for memory in &child.memory {
            let id = &memory.memory_store_id;
            let mut known = sources()
                .flat_map(|source| &source.memory)
                .filter(|own| own.memory_store_id == *id)
                .peekable();
            if known.peek().is_none() {
                return Err(has_not("memory", id));
            }
            if memory.access == MemoryAccess::ReadWrite
                && known.all(|own| own.access == MemoryAccess::ReadOnly)
            {
                return Err(Error::invalid(format!(
                    "memory: the caller may only read {id}"
                )));
            }
        }
        if child.reachable_over_mcp && !sources().any(|source| source.reachable_over_mcp) {
            return Err(Error::invalid(
                "reachable_over_mcp: the caller is not reachable over MCP itself",
            ));
        }
        Ok(())
    }

    /// Takes something out that was deleted; says whether it was there.
    pub fn forget(&mut self, reference: Reference<'_>) -> bool {
        match reference {
            Reference::Skill(id) => remove(&mut self.skill_ids, |skill| skill == id),
            Reference::MemoryStore(id) => {
                remove(&mut self.memory, |memory| memory.memory_store_id == id)
            }
            Reference::Profession(id) => {
                remove(&mut self.profession_ids, |profession| profession == id)
            }
        }
    }
}

impl Deviations {
    /// A complete setup of one's own: for agents without a source, and for those whose source was deleted.
    pub fn complete(setup: Setup) -> Self {
        Self {
            environment_id: Some(setup.environment_id),
            model: Some(setup.model.id),
            effort: setup.model.effort,
            system: setup.system.map(|text| TextChange::Override { text }),
            skill_ids: Some(ListChange::Override {
                items: setup.skill_ids,
            }),
            memory: Some(ListChange::Override {
                items: setup.memory,
            }),
            profession_ids: Some(ListChange::Override {
                items: setup.profession_ids,
            }),
            reachable_over_mcp: Some(setup.reachable_over_mcp),
            reads_histories: Some(setup.reads_histories),
        }
    }

    /// The setup of an agent without a source.
    pub fn alone(&self) -> Result<Setup> {
        let setup = self.merged();
        setup.validate()?;
        Ok(setup)
    }

    /// The same as it is, whether anyone can work with it or not.
    pub(crate) fn merged(&self) -> Setup {
        let nothing = Setup {
            environment_id: String::new(),
            model: ModelChoice {
                id: String::new(),
                effort: None,
            },
            system: None,
            skill_ids: Vec::new(),
            memory: Vec::new(),
            profession_ids: Vec::new(),
            reachable_over_mcp: false,
            reads_histories: false,
        };
        nothing.with(self)
    }

    /// Whether only the model and its effort differ: what a person may choose who may start agents but not
    /// configure the workspace.
    pub fn only_choose_model(&self) -> bool {
        let rest = Self {
            model: None,
            effort: None,
            ..self.clone()
        };
        rest == Self::default()
    }

    /// Takes something out that was deleted; says whether it was there.
    pub fn forget(&mut self, reference: Reference<'_>) -> bool {
        match reference {
            Reference::Skill(id) => self
                .skill_ids
                .as_mut()
                .is_some_and(|change| remove(change.items_mut(), |skill| skill == id)),
            Reference::MemoryStore(id) => self.memory.as_mut().is_some_and(|change| {
                remove(change.items_mut(), |memory| memory.memory_store_id == id)
            }),
            Reference::Profession(id) => self
                .profession_ids
                .as_mut()
                .is_some_and(|change| remove(change.items_mut(), |profession| profession == id)),
        }
    }
}

fn check_once<'a>(what: &str, ids: impl Iterator<Item = &'a String>) -> Result<()> {
    let mut seen = HashSet::new();
    for id in ids {
        if !seen.insert(id) {
            return Err(Error::invalid(format!("{what}: {id} is listed twice")));
        }
    }
    Ok(())
}

fn remove<T>(list: &mut Vec<T>, is_gone: impl Fn(&T) -> bool) -> bool {
    let before = list.len();
    list.retain(|item| !is_gone(item));
    list.len() < before
}

fn change_text(inherited: Option<&str>, change: Option<&TextChange>) -> Option<String> {
    let text = match change {
        None => inherited.unwrap_or_default().to_owned(),
        Some(TextChange::Override { text }) => text.clone(),
        Some(TextChange::Extend { text }) => match inherited {
            Some(inherited) if !inherited.trim().is_empty() => format!("{inherited}\n\n{text}"),
            _ => text.clone(),
        },
    };
    (!text.trim().is_empty()).then_some(text)
}

fn change_list<T: Clone>(
    inherited: &[T],
    change: Option<&ListChange<T>>,
    key: impl Fn(&T) -> &String,
) -> Vec<T> {
    let (kept, own): (&[T], &[T]) = match change {
        None => (inherited, &[]),
        Some(ListChange::Extend { items }) => (inherited, items),
        Some(ListChange::Override { items }) => (&[], items),
    };
    let mut list: Vec<T> = Vec::with_capacity(kept.len() + own.len());
    for item in kept.iter().chain(own) {
        match list.iter_mut().find(|known| key(known) == key(item)) {
            Some(known) => *known = item.clone(),
            None => list.push(item.clone()),
        }
    }
    list
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn profession() -> Setup {
        serde_json::from_value(json!({
            "environment_id": "env_ops", "model": {"id": "sol", "effort": "high"}, "system": "Watch.",
            "skill_ids": ["skill_a"], "memory": [{"memory_store_id": "store_a", "access": "read_only"}],
            "profession_ids": ["prof_reviewer"],
        }))
        .expect("a setup")
    }

    fn deviations(value: Value) -> Deviations {
        serde_json::from_value(value).expect("deviations")
    }

    #[test]
    fn what_is_not_changed_is_inherited() {
        let mut source = profession();
        let agent = deviations(json!({"system": {"type": "extend", "text": "Report."}}));
        assert_eq!(source.with(&Deviations::default()), source);
        source.system = Some("Watch closely.".to_owned());
        source.skill_ids.push("skill_b".to_owned());
        let now = source.with(&agent);
        assert_eq!(now.system.as_deref(), Some("Watch closely.\n\nReport."));
        assert_eq!(now.skill_ids, ["skill_a", "skill_b"]);
    }

    #[test]
    fn lists_are_extended_or_replaced() {
        let extended = deviations(json!({
            "skill_ids": {"type": "extend", "items": ["skill_b", "skill_a"]},
            "memory": {"type": "extend", "items": [{"memory_store_id": "store_a", "access": "read_write"}]},
        }));
        let setup = profession().with(&extended);
        assert_eq!(setup.skill_ids, ["skill_a", "skill_b"]);
        assert_eq!(setup.memory.len(), 1, "the agent's own entry counts");
        assert_eq!(setup.memory[0].access, MemoryAccess::ReadWrite);
        let replaced = deviations(json!({"skill_ids": {"type": "override", "items": []}}));
        assert!(profession().with(&replaced).skill_ids.is_empty());
    }

    #[test]
    fn another_model_brings_its_own_effort() {
        let effort = |value| profession().with(&deviations(value)).model.effort;
        assert_eq!(effort(json!({})), Some(Effort::High));
        assert_eq!(effort(json!({"model": "astra"})), None);
        assert_eq!(effort(json!({"effort": "low"})), Some(Effort::Low));
        let both = json!({"model": "astra", "effort": "max"});
        assert_eq!(effort(both), Some(Effort::Max));
    }

    #[test]
    fn an_agent_passes_on_only_what_it_has() {
        let caller = profession();
        let check = |value| caller.check_passed_on(None, None, &caller.with(&deviations(value)));
        for fine in [
            json!({}),
            json!({"model": "astra", "system": {"type": "override", "text": "Review."}}),
            json!({"skill_ids": {"type": "override", "items": []}, "memory": {"type": "override", "items": []}}),
            json!({"reads_histories": true}),
        ] {
            check(fine.clone()).unwrap_or_else(|error| panic!("{fine}: {error}"));
        }
        for more in [
            json!({"environment_id": "env_other"}),
            json!({"skill_ids": {"type": "extend", "items": ["skill_b"]}}),
            json!({"profession_ids": {"type": "extend", "items": ["prof_other"]}}),
            json!({"memory": {"type": "extend", "items": [{"memory_store_id": "store_b"}]}}),
            json!({"memory": {"type": "override", "items": [{"memory_store_id": "store_a"}]}}),
            json!({"reachable_over_mcp": true}),
        ] {
            assert!(check(more.clone()).is_err(), "{more}");
        }
    }

    #[test]
    fn a_profession_brings_what_the_caller_lacks() {
        let caller = profession();
        let reviewer = Setup {
            environment_id: "env_review".to_owned(),
            skill_ids: vec!["skill_review".to_owned()],
            ..profession()
        };
        let child = reviewer.with(&deviations(json!({
            "skill_ids": {"type": "extend", "items": ["skill_a"]},
        })));
        assert!(
            caller
                .check_passed_on(Some(&reviewer), None, &child)
                .is_ok()
        );
        assert!(caller.check_passed_on(None, None, &child).is_err());
        let elsewhere = reviewer.with(&deviations(json!({"environment_id": "env_ops"})));
        assert!(
            caller
                .check_passed_on(Some(&reviewer), None, &elsewhere)
                .is_err()
        );
    }

    #[test]
    fn an_agent_can_stand_alone() {
        let own = Deviations::complete(profession());
        assert_eq!(own.alone().expect("a setup"), profession());
        assert!(deviations(json!({"model": "sol"})).alone().is_err());
        assert!(
            deviations(json!({"environment_id": "env_ops"}))
                .alone()
                .is_err()
        );
    }

    #[test]
    fn choosing_a_model_is_no_configuration() {
        assert!(deviations(json!({"model": "astra", "effort": "low"})).only_choose_model());
        assert!(!deviations(json!({"reads_histories": false})).only_choose_model());
    }

    #[test]
    fn what_was_deleted_is_forgotten() {
        let mut setup = profession();
        assert!(setup.forget(Reference::Skill("skill_a")));
        assert!(!setup.forget(Reference::Skill("skill_a")));
        assert!(setup.forget(Reference::MemoryStore("store_a")));
        let mut own = deviations(json!({"profession_ids": {"type": "extend", "items": ["p"]}}));
        assert!(own.forget(Reference::Profession("p")));
        assert!(!own.forget(Reference::Skill("skill_a")));
    }

    #[test]
    fn nothing_is_listed_twice() {
        let mut setup = profession();
        setup.validate().expect("valid");
        setup.skill_ids.push("skill_a".to_owned());
        assert!(setup.validate().is_err());
    }
}
