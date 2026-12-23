//! Crews: starting them, and the lists people find their agents in.

use std::{collections::HashMap, sync::Arc};

use axum::{Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use switchboard_core::{
    Timestamp,
    agent::{Agent, Source},
    crew::{BudgetOverride, Crew},
    message::{NewMessage, Sender},
    service::{AgentService, NewLead},
    setup::Deviations,
    space::Right,
};
use switchboard_db::crews::CrewFilter;
use utoipa::{IntoParams, ToSchema};

use super::files::check_uploads;
use crate::{
    AppState,
    access::{Access, CONFIGURE, START},
    error::{ApiError, ApiResult, Body, ErrorKind, Failures, Ids, Params},
};

const PAGE: i64 = 30;
/// The database gives at most 200 crews at once, one of which tells whether there are more.
const MAX_PAGE: i64 = 100;

/// A crew with all its agents; each one's `caller_id` says whom it was started by.
#[derive(Debug, Serialize, ToSchema)]
pub struct CrewView {
    pub crew: Crew,
    pub agents: Vec<Agent>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CrewPage {
    pub data: Vec<CrewView>,
    /// What to pass as `before` for the next page; absent on the last one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CrewQuery {
    /// Only the crews of this workspace.
    pub space_id: Option<String>,
    /// Only crews with an agent of this profession.
    pub profession_id: Option<String>,
    /// Only crews with an agent whose name contains this, in upper or lower case, or whose ID it is.
    pub name: Option<String>,
    /// Only crews the person started.
    #[serde(default)]
    pub mine: bool,
    /// Only crews where somebody works, is blocked, waits for a decision, or has a loop or a channel.
    #[serde(default)]
    pub active: bool,
    /// `next` of the page before.
    pub before: Option<String>,
    /// At most 100; 30 when absent.
    pub limit: Option<i64>,
}

/// A text, files or both.
#[derive(Debug, Deserialize, ToSchema)]
pub struct MessageInput {
    #[serde(default)]
    pub text: String,
    /// Files the person uploaded before (`POST /v1/files`).
    #[serde(default)]
    pub file_ids: Vec<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CrewStart {
    pub space_id: String,
    /// The lead's name; the profession's when absent. An agent without a profession needs one.
    #[serde(default)]
    pub name: Option<String>,
    /// A profession or nothing (`own`): a lead has no caller.
    pub source: Source,
    /// Without `configure`: at most another model and effort.
    #[serde(default)]
    pub deviations: Deviations,
    /// Instead of the profession's budget; only with `configure`.
    #[serde(default)]
    pub budget: Option<BudgetOverride>,
    pub message: MessageInput,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CrewBudget {
    /// `null`: the budget of the lead's profession counts again.
    // without the attribute a forgotten field would count as `null`
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    pub budget: Option<BudgetOverride>,
}

/// The crews the person may read, newest first: all of the workspaces they have `read_all` in, and their own.
#[utoipa::path(get, path = "/v1/crews", tag = "agents", operation_id = "list_crews", params(CrewQuery),
    responses((status = 200, body = CrewPage), Failures))]
pub async fn list(
    State(state): State<Arc<AppState>>,
    access: Access,
    Params(query): Params<CrewQuery>,
) -> ApiResult<Json<CrewPage>> {
    Ok(Json(page(&state, &access, query).await?))
}

/// One page of the crews the person may read.
pub async fn page(state: &AppState, access: &Access, query: CrewQuery) -> ApiResult<CrewPage> {
    let limit = query.limit.unwrap_or(PAGE).clamp(1, MAX_PAGE);
    let filter = CrewFilter {
        space_id: query.space_id,
        visible: access.visible(),
        profession_id: query.profession_id,
        name: query.name,
        started_by_id: query.mine.then(|| access.person().id),
        only_active: query.active,
        before: query.before.as_deref().map(read_cursor).transpose()?,
        limit: limit + 1,
    };
    let mut crews = state.db.crews(&filter).await?;
    let wanted = usize::try_from(limit).unwrap_or(usize::MAX);
    let has_more = crews.len() > wanted;
    crews.truncate(wanted);
    let next = crews
        .last()
        .filter(|_| has_more)
        .map(|last| format!("{}_{}", last.created_at, last.id));
    let data = with_agents(state, access, crews).await?;
    Ok(CrewPage { data, next })
}

/// Reads `<time>_<crew ID>`; IDs contain `_` themselves, times do not.
fn read_cursor(cursor: &str) -> ApiResult<(Timestamp, String)> {
    cursor
        .split_once('_')
        .and_then(|(time, id)| Some((Timestamp::parse(time)?, id.to_owned())))
        .ok_or_else(|| ApiError::invalid("before: not from an earlier answer"))
}

async fn with_agents(
    state: &AppState,
    access: &Access,
    crews: Vec<Crew>,
) -> ApiResult<Vec<CrewView>> {
    let ids: Vec<String> = crews.iter().map(|crew| crew.id.clone()).collect();
    let mut by_crew: HashMap<String, Vec<Agent>> = HashMap::new();
    for agent in state.db.agents_of_crews(&ids).await? {
        by_crew
            .entry(agent.crew_id.clone())
            .or_default()
            .push(access.shown(agent));
    }
    let views = crews.into_iter().map(|crew| CrewView {
        agents: by_crew.remove(&crew.id).unwrap_or_default(),
        crew,
    });
    Ok(views.collect())
}

/// Starts a crew with one agent, the lead, which begins to work at once. With `run`, from a profession, choosing name,
/// model and effort; everything else needs `configure`.
#[utoipa::path(post, path = "/v1/crews", tag = "agents", operation_id = "start_crew", request_body = CrewStart,
    responses((status = 201, body = Agent), Failures))]
pub async fn start(
    State(state): State<Arc<AppState>>,
    access: Access,
    Body(new): Body<CrewStart>,
) -> ApiResult<(StatusCode, Json<Agent>)> {
    let sender = Sender::Person {
        person: access.person(),
    };
    let agent = start_as(&state, &access, new, sender).await?;
    Ok((StatusCode::CREATED, Json(access.shown(agent))))
}

/// Starts a crew for the person; `sender` says on which way they asked for it.
pub async fn start_as(
    state: &AppState,
    access: &Access,
    new: CrewStart,
    sender: Sender,
) -> ApiResult<Agent> {
    access.require(&new.space_id, START, "the workspace", "starting agents")?;
    if !access.has(&new.space_id, Right::Configure) {
        check_simple(&new)?;
    }
    check_uploads(state, access, &new.message.file_ids, None).await?;
    let agent = state
        .engine
        .start(NewLead {
            space_id: new.space_id,
            name: new.name.filter(|name| !name.trim().is_empty()),
            source: new.source,
            deviations: new.deviations,
            budget: new.budget,
            started_by: Some(access.person()),
            message: NewMessage {
                file_ids: new.message.file_ids,
                ..NewMessage::text(sender, new.message.text)
            },
        })
        .await?;
    Ok(agent)
}

/// What everyone who may start agents can choose. Everything else decides what an agent reaches or may cost.
fn check_simple(new: &CrewStart) -> ApiResult<()> {
    let refused = if !matches!(new.source, Source::Profession { .. }) {
        "starting an agent without a profession"
    } else if !new.deviations.only_choose_model() {
        "changing more than an agent's model and effort"
    } else if new.budget.is_some() {
        "setting a budget"
    } else {
        return Ok(());
    };
    Err(ApiError::new(
        ErrorKind::PermissionError,
        format!("Your rights in this workspace do not cover {refused}."),
    ))
}

#[utoipa::path(get, path = "/v1/crews/{id}", tag = "agents", operation_id = "get_crew",
    params(("id" = String, Path)), responses((status = 200, body = CrewView), Failures))]
pub async fn get(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<Json<CrewView>> {
    let crew = access.readable(state.db.crew(&id).await?)?;
    let agents = state.db.agents_of_crews(&[id]).await?;
    let agents = agents
        .into_iter()
        .map(|agent| access.shown(agent))
        .collect();
    Ok(Json(CrewView { crew, agents }))
}

/// Gives the crew a budget of its own, or takes it away. Agents that are blocked for the budget go on when something
/// is left.
#[utoipa::path(put, path = "/v1/crews/{id}/budget", tag = "agents", operation_id = "set_crew_budget",
    params(("id" = String, Path)), request_body = CrewBudget, responses((status = 200, body = Crew), Failures))]
pub async fn set_budget(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
    Body(CrewBudget { budget }): Body<CrewBudget>,
) -> ApiResult<Json<Crew>> {
    let found = state.db.crew(&id).await?;
    access.check(found, CONFIGURE, "the crew", "changing budgets")?;
    let crew = state.db.set_crew_budget(&id, budget.as_ref()).await?;
    Ok(Json(crew))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn cursors_survive_the_way_back() {
        let now = Timestamp::now();
        let (time, id) = read_cursor(&format!("{now}_crew_abc")).expect("a cursor");
        assert_eq!((time, id.as_str()), (now, "crew_abc"));
        assert!(read_cursor("crew_abc").is_err());
    }

    #[test]
    fn who_may_only_start_agents_chooses_name_and_model() {
        let may = |change: serde_json::Value| {
            let mut start = json!({
                "space_id": "space_ops", "name": "Night watch", "message": {"text": "go"},
                "source": {"type": "profession", "profession_id": "prof_1"},
            });
            for (field, value) in change.as_object().expect("an object") {
                start[field] = value.clone();
            }
            check_simple(&serde_json::from_value(start).expect("a start")).is_ok()
        };
        assert!(may(json!({})));
        assert!(may(
            json!({"deviations": {"model": "sol", "effort": "low"}})
        ));
        assert!(!may(json!({"deviations": {"reads_histories": true}})));
        assert!(!may(json!({"source": {"type": "own"}})));
        assert!(!may(json!({"budget": {"type": "unlimited"}})));
    }

    #[test]
    fn a_forgotten_budget_is_not_none() {
        let read = |value| serde_json::from_value::<CrewBudget>(value);
        assert!(read(json!({})).is_err());
        assert_eq!(read(json!({"budget": null})).expect("none").budget, None);
    }
}
