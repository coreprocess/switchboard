//! Crews: their budgets and what they spent.

use sqlx::{FromRow, types::Json};
use switchboard_core::{
    Error, Result, Timestamp,
    crew::{Budget, BudgetOverride, BudgetPeriod, Crew},
    money::Usd,
    profession::ProfessionSpec,
    service::Signal,
    space::Person,
    usage::Usage,
};
use time::OffsetDateTime;

use crate::{
    Db,
    agents::{Visible, activate},
    commit,
    wake::notify,
};

/// Which crews a list shows.
#[derive(Debug, Clone, Default)]
pub struct CrewFilter {
    pub space_id: Option<String>,
    /// Everything when absent.
    pub visible: Option<Visible>,
    /// Only crews with an agent of this profession.
    pub profession_id: Option<String>,
    /// Only crews with an agent whose name contains this, in any case, or whose ID it is.
    pub name: Option<String>,
    /// Only crews this person started.
    pub started_by_id: Option<String>,
    /// Only crews where somebody works, is blocked, waits for a decision, or has a loop or a channel.
    pub only_active: bool,
    /// Only crews older than this one: the next page.
    pub before: Option<(Timestamp, String)>,
    pub limit: i64,
}

#[derive(FromRow)]
struct Row {
    id: String,
    space_id: String,
    lead_id: String,
    started_by: Option<Json<Person>>,
    budget_override: Option<Json<BudgetOverride>>,
    spec: Option<Json<ProfessionSpec>>,
    input_tokens: i64,
    cache_read_input_tokens: i64,
    cache_creation_input_tokens: i64,
    output_tokens: i64,
    list_cost_micros: i64,
    /// The cost since the beginning of the day, the week and the month.
    day_micros: i64,
    week_micros: i64,
    month_micros: i64,
    created_at: OffsetDateTime,
}

impl From<Row> for Crew {
    fn from(row: Row) -> Self {
        let own = row.budget_override.map(|own| own.0);
        let budget: Option<Budget> = match &own {
            Some(BudgetOverride::Unlimited) => None,
            Some(BudgetOverride::Limited { budget }) => Some(budget.clone()),
            None => row.spec.and_then(|spec| spec.0.budget),
        };
        let spent = match budget.as_ref().map(|budget| budget.period) {
            None | Some(BudgetPeriod::Total) => row.list_cost_micros,
            Some(BudgetPeriod::Day) => row.day_micros,
            Some(BudgetPeriod::Week) => row.week_micros,
            Some(BudgetPeriod::Month) => row.month_micros,
        };
        Self {
            id: row.id,
            space_id: row.space_id,
            lead_id: row.lead_id,
            started_by: row.started_by.map(|person| person.0),
            budget,
            budget_override: own,
            spent_usd: Usd::from_micros(spent),
            usage: Usage {
                input_tokens: row.input_tokens,
                cache_read_input_tokens: row.cache_read_input_tokens,
                cache_creation_input_tokens: row.cache_creation_input_tokens,
                output_tokens: row.output_tokens,
                list_cost_usd: Usd::from_micros(row.list_cost_micros),
            },
            created_at: row.created_at.into(),
        }
    }
}

/// `$1` is the installation's time zone.
const SELECT: &str = "select c.id, c.space_id, lead.id as lead_id, c.started_by, c.budget_override, v.spec,
        used.*, c.created_at
    from crews c
    join agents lead on lead.crew_id = c.id and lead.caller_id is null
    left join professions p on p.id = lead.profession_id
    left join profession_versions v on v.profession_id = p.id and v.version = p.latest_version
    cross join lateral (
        select coalesce(sum(r.input_tokens), 0)::bigint as input_tokens,
               coalesce(sum(r.cache_read_input_tokens), 0)::bigint as cache_read_input_tokens,
               coalesce(sum(r.cache_creation_input_tokens), 0)::bigint as cache_creation_input_tokens,
               coalesce(sum(r.output_tokens), 0)::bigint as output_tokens,
               coalesce(sum(r.list_cost_micros), 0)::bigint as list_cost_micros,
               coalesce(sum(r.list_cost_micros) filter
                   (where r.created_at >= date_trunc('day', now(), $1)), 0)::bigint as day_micros,
               coalesce(sum(r.list_cost_micros) filter
                   (where r.created_at >= date_trunc('week', now(), $1)), 0)::bigint as week_micros,
               coalesce(sum(r.list_cost_micros) filter
                   (where r.created_at >= date_trunc('month', now(), $1)), 0)::bigint as month_micros
        from model_requests r where r.crew_id = c.id) used";

impl Db {
    pub async fn crew(&self, id: &str) -> Result<Option<Crew>> {
        let query = format!("{SELECT} where c.id = $2");
        let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(&*self.timezone)
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(row.map(Crew::from))
    }

    /// Crews, newest first.
    pub async fn crews(&self, filter: &CrewFilter) -> Result<Vec<Crew>> {
        let (before_time, before_id) = filter
            .before
            .as_ref()
            .map(|(time, id)| (OffsetDateTime::from(*time), id.as_str()))
            .unzip();
        let visible = filter.visible.as_ref();
        let query = format!(
            "{SELECT}
             where ($2::text is null or c.space_id = $2)
               and ($3::text is null or c.space_id = any($4)
                    or (c.space_id = any($5) and c.started_by ->> 'id' = $3))
               and ($6::text is null or exists (select 1 from agents a where a.crew_id = c.id and a.profession_id = $6))
               and ($7::text is null or c.started_by ->> 'id' = $7)
               and (not $8 or exists (
                    select 1 from agents a where a.crew_id = c.id and (a.status in ('working', 'blocked')
                        or exists (select 1 from tool_calls t
                                   where t.agent_id = a.id and not t.delivered and t.status <> 'done')
                        or exists (select 1 from loops l where l.agent_id = a.id)
                        or exists (select 1 from channels h where h.agent_id = a.id))))
               and ($9::timestamptz is null or (c.created_at, c.id) < ($9, $10))
               and ($12::text is null or exists (
                    select 1 from agents a where a.crew_id = c.id
                        and (position(lower($12) in lower(a.name)) > 0 or a.id = $12)))
             order by c.created_at desc, c.id desc limit $11"
        );
        let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(&*self.timezone)
            .bind(&filter.space_id)
            .bind(visible.map(|visible| &visible.person_id))
            .bind(visible.map(|visible| &visible.read_all))
            .bind(visible.map(|visible| &visible.run))
            .bind(&filter.profession_id)
            .bind(&filter.started_by_id)
            .bind(filter.only_active)
            .bind(before_time)
            .bind(before_id)
            .bind(filter.limit.clamp(1, 200))
            .bind(&filter.name)
            .fetch_all(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(rows.into_iter().map(Crew::from).collect())
    }

    /// Gives the crew a budget of its own, or (`None`) the one of its lead's profession again. Agents that are blocked
    /// for the budget go on when there is something left.
    pub async fn set_crew_budget(&self, id: &str, own: Option<&BudgetOverride>) -> Result<Crew> {
        if let Some(own) = own {
            own.validate()?;
        }
        let mut tx = self.begin().await?;
        let done = sqlx::query("update crews set budget_override = $2 where id = $1")
            .bind(id)
            .bind(own.map(Json))
            .execute(&mut *tx)
            .await
            .map_err(Error::internal)?;
        if done.rows_affected() == 0 {
            return Err(Error::not_found("the crew"));
        }
        activate(&mut tx, id).await?;
        let lead_id: String =
            sqlx::query_scalar("select id from agents where crew_id = $1 and caller_id is null")
                .bind(id)
                .fetch_one(&mut *tx)
                .await
                .map_err(Error::internal)?;
        let signal = Signal {
            crew_id: id.to_owned(),
            agent_id: lead_id,
        };
        notify(&mut tx, &signal).await?;
        commit(tx).await?;
        self.crew(id)
            .await?
            .ok_or_else(|| Error::not_found("the crew"))
    }
}
