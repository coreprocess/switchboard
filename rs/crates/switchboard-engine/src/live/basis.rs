//! What has to be right before an agent can work at all.

use switchboard_core::{
    Error, Result,
    agent::{Block, BlockKind},
    crew::Crew,
    environment::Environment,
    model::{ModelInfo, ModelNote},
    setup::Setup,
};
use switchboard_db::run::Worker;

use crate::Engine;

pub(crate) struct Basis {
    pub setup: Setup,
    pub environment: Environment,
    pub model: ModelInfo,
    pub note: ModelNote,
}

fn blocked<T>(kind: BlockKind, reason: impl Into<String>) -> Result<std::result::Result<T, Block>> {
    Ok(Err(Block {
        kind,
        reason: reason.into(),
    }))
}

/// Why the crew may ask no model any more.
fn spent(crew: &Crew) -> Option<Block> {
    crew.is_spent().then(|| Block {
        kind: BlockKind::BudgetReached,
        reason: "The crew's budget is used up.".to_owned(),
    })
}

impl Engine {
    async fn crew(&self, id: &str) -> Result<Crew> {
        let crew = self.db.crew(id).await?;
        crew.ok_or_else(|| Error::not_found("the crew"))
    }

    /// The same for one more request of an agent that works already.
    pub(crate) async fn check_budget(&self, crew_id: &str) -> Result<Option<Block>> {
        Ok(spent(&self.crew(crew_id).await?))
    }

    /// The agent's setup, its environment and its model, or why it cannot work with them.
    pub(crate) async fn basis(&self, worker: &Worker) -> Result<std::result::Result<Basis, Block>> {
        let crew = self.crew(&worker.crew_id).await?;
        if let Some(block) = spent(&crew) {
            return Ok(Err(block));
        }
        let setup = match self.db.setup(&worker.id).await {
            Ok(setup) => setup,
            Err(Error::Invalid(reason)) => return blocked(BlockKind::SetupInvalid, reason),
            Err(error) => return Err(error),
        };
        let Some(environment) = self.db.environment(&setup.environment_id).await? else {
            return blocked(
                BlockKind::SetupInvalid,
                "The agent's environment does not exist.",
            );
        };
        let model = match self.models.find(&setup.model.id).await {
            Ok(model) => model,
            Err(error) => {
                tracing::warn!(agent = %worker.id, %error, "the deployed models are not known");
                return blocked(
                    BlockKind::ModelsUnknown,
                    "Which models are deployed is not known at the moment.",
                );
            }
        };
        let Some(model) = model else {
            let reason = format!("The model '{}' is not deployed.", setup.model.id);
            return blocked(BlockKind::ModelMissing, reason);
        };
        if crew.budget.is_some() && model.price.is_none() {
            let reason = format!(
                "The crew has a budget, but the price of the model '{}' is not known.",
                model.id
            );
            return blocked(BlockKind::ModelMissing, reason);
        }
        let mut notes = self.db.model_notes().await?;
        let note = notes.remove(&model.id).unwrap_or(ModelNote {
            league: None,
            strengths: None,
        });
        Ok(Ok(Basis {
            setup,
            environment,
            model,
            note,
        }))
    }
}
