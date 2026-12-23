//! What admins say about the deployed models.

use std::collections::HashMap;

use switchboard_core::{Error, Result, model::ModelNote, space::Person};

use crate::Db;

impl Db {
    /// The notes by the name of the model.
    pub async fn model_notes(&self) -> Result<HashMap<String, ModelNote>> {
        let rows: Vec<(String, Option<i32>, Option<String>)> =
            sqlx::query_as("select model_id, league, strengths from model_notes")
                .fetch_all(&self.pool)
                .await
                .map_err(Error::internal)?;
        Ok(rows
            .into_iter()
            .map(|(id, league, strengths)| (id, ModelNote { league, strengths }))
            .collect())
    }

    pub async fn set_model_note(
        &self,
        model_id: &str,
        note: &ModelNote,
        by: &Person,
    ) -> Result<()> {
        note.validate()?;
        sqlx::query(
            "insert into model_notes (model_id, league, strengths, updated_by) values ($1, $2, $3, $4)
             on conflict (model_id) do update set league = excluded.league, strengths = excluded.strengths,
                 updated_by = excluded.updated_by, updated_at = now()",
        )
        .bind(model_id)
        .bind(note.league)
        .bind(note.strengths.as_deref().map(str::trim).filter(|text| !text.is_empty()))
        .bind(&by.id)
        .execute(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(())
    }
}
