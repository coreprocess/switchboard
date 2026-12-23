//! Crews: an agent (the lead) and every agent started below it. The crew has the budget, not its agents.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::{Error, Result, Timestamp, money::Usd, space::Person, usage::Usage};

/// The time a budget is meant for. Days, weeks (from Monday) and months begin at midnight in the installation's time
/// zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BudgetPeriod {
    /// Once, for as long as the crew exists.
    #[default]
    Total,
    Day,
    Week,
    Month,
}

/// The most a crew may cost at list prices: all its agents together.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Budget {
    pub max_list_cost_usd: Usd,
    #[serde(default)]
    pub period: BudgetPeriod,
}

impl Budget {
    pub fn validate(&self) -> Result<()> {
        if self.max_list_cost_usd.micros() > 0 {
            Ok(())
        } else {
            Err(Error::invalid("budget: more than 0 dollars"))
        }
    }
}

/// A crew's own budget, instead of that of its lead's profession.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BudgetOverride {
    Unlimited,
    Limited {
        #[serde(flatten)]
        budget: Budget,
    },
}

impl BudgetOverride {
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::Unlimited => Ok(()),
            Self::Limited { budget } => budget.validate(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Crew {
    pub id: String,
    /// The workspace it belongs to.
    pub space_id: String,
    pub lead_id: String,
    /// The person who started it; absent when an integration did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_by: Option<Person>,
    /// What counts now: the crew's own budget, or the one of its lead's profession. Without one there is no limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<Budget>,
    /// Set when the crew does not follow the profession.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_override: Option<BudgetOverride>,
    /// What was spent since the budget's current period began; everything without a budget.
    pub spent_usd: Usd,
    /// Everything since the crew began, agents that were deleted included.
    pub usage: Usage,
    pub created_at: Timestamp,
}

impl Crew {
    pub fn is_spent(&self) -> bool {
        self.budget
            .as_ref()
            .is_some_and(|budget| self.spent_usd >= budget.max_list_cost_usd)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_budget_is_overridden_by_another_one_or_by_none() {
        let read = |value| serde_json::from_value::<BudgetOverride>(value).expect("an override");
        assert_eq!(
            read(json!({"type": "unlimited"})),
            BudgetOverride::Unlimited
        );
        let limited = read(json!({"type": "limited", "max_list_cost_usd": 5, "period": "week"}));
        limited.validate().expect("valid");
        assert!(
            read(json!({"type": "limited", "max_list_cost_usd": 0}))
                .validate()
                .is_err()
        );
    }
}
