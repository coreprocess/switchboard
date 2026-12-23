//! Professions: stored setups that any number of agents work with. A profession never runs itself.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::{Error, Result, Timestamp, crew::Budget, setup::Setup, space::Person};

const MAX_NAME_CHARS: usize = 128;

/// What a person configures; every change is kept in the profession's history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ProfessionSpec {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(flatten)]
    pub setup: Setup,
    /// What a crew gets whose lead has this profession; without it there is no limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<Budget>,
}

impl ProfessionSpec {
    pub fn validate(&self) -> Result<()> {
        check_name(&self.name)?;
        if let Some(budget) = &self.budget {
            budget.validate()?;
        }
        self.setup.validate()
    }
}

/// Names of professions and agents: something to read, not empty and not endless.
pub fn check_name(name: &str) -> Result<()> {
    let chars = name.trim().chars().count();
    if (1..=MAX_NAME_CHARS).contains(&chars) && !name.chars().any(char::is_control) {
        return Ok(());
    }
    Err(Error::invalid(format!(
        "name: 1 to {MAX_NAME_CHARS} characters on one line"
    )))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Profession {
    pub id: String,
    /// The workspace it belongs to.
    pub space_id: String,
    /// Counts the changes; a change names the version it is based on.
    pub version: i32,
    #[serde(flatten)]
    pub spec: ProfessionSpec,
    pub created_at: Timestamp,
    /// When this version was saved.
    pub updated_at: Timestamp,
    /// Who saved this version; absent when Switchboard did, because something it named was deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_by: Option<Person>,
}

/// What of a profession people see who may start agents but not configure the workspace: enough to choose it, not how
/// its agents are instructed or what they reach.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ProfessionSummary {
    pub id: String,
    pub space_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub model: crate::setup::ModelChoice,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<Budget>,
    pub reachable_over_mcp: bool,
}

impl From<Profession> for ProfessionSummary {
    fn from(profession: Profession) -> Self {
        let ProfessionSpec {
            name,
            description,
            setup,
            budget,
        } = profession.spec;
        Self {
            id: profession.id,
            space_id: profession.space_id,
            name,
            description,
            model: setup.model,
            budget,
            reachable_over_mcp: setup.reachable_over_mcp,
        }
    }
}

/// Who works with something that is about to be changed or deleted.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
pub struct Affected {
    /// How many agents have it in their setup now.
    pub agents: i64,
    /// The names of the professions that name it.
    pub professions: Vec<String>,
}

impl Affected {
    pub const fn is_nobody(&self) -> bool {
        self.agents == 0 && self.professions.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::crew::BudgetPeriod;

    #[test]
    fn a_profession_reads_as_one_flat_object() {
        let value = json!({
            "name": "Ops Engineer", "environment_id": "env_ops", "model": {"id": "sol"},
            "budget": {"max_list_cost_usd": 20, "period": "day"},
        });
        let spec: ProfessionSpec = serde_json::from_value(value).expect("a profession");
        spec.validate().expect("valid");
        assert_eq!(spec.setup.environment_id, "env_ops");
        let budget = spec.budget.as_ref().expect("a budget");
        assert_eq!(budget.period, BudgetPeriod::Day);
        for name in [" ", "two\nlines"] {
            let bad = ProfessionSpec {
                name: name.to_owned(),
                ..spec.clone()
            };
            assert!(bad.validate().is_err(), "{name:?}");
        }
    }
}
