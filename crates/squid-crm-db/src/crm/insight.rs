//! Dashboard figures and reports. Every number is counted from records.
//! Amounts are never added up across currencies.

use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use uuid::Uuid;

use super::activity::TimelineQuery;
use super::field::ENGAGEMENT;
use super::{invalid, title_sql};
use crate::Db;

#[derive(Debug, Clone, Default)]
pub struct ReportQuery {
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    pub pipeline_id: Option<Uuid>,
    pub owner_id: Option<Uuid>,
    pub time_zone: Option<String>,
}

pub const REPORTS: &[&str] = &[
    "funnel",
    "revenue",
    "forecast",
    "owners",
    "stages",
    "leads",
    "activities",
];

/// `[{currencyCode, amountMicros, weightedMicros, count}]` over `deals`, a
/// subquery of opportunities `o` joined to their stage `s`.
fn totals(deals: &str) -> String {
    format!(
        "(SELECT COALESCE(jsonb_agg(jsonb_build_object('currencyCode', c, 'amountMicros', m, 'weightedMicros', w, 'count', n)
                 ORDER BY m DESC), '[]'::jsonb)
            FROM (SELECT o.amount->>'currencyCode' AS c, sum((o.amount->>'amountMicros')::numeric) AS m,
                         round(sum((o.amount->>'amountMicros')::numeric * s.probability / 100.0)) AS w, count(*) AS n
                    FROM {deals} AND o.amount->>'amountMicros' IS NOT NULL GROUP BY 1) t)"
    )
}

impl Db {
    /// Everything the dashboard shows. With `mine`, deals, tasks, leads and
    /// meetings of the member only.
    pub async fn dashboard(
        &self,
        workspace_id: Uuid,
        user_id: Option<Uuid>,
        time_zone: Option<&str>,
        mine: bool,
    ) -> anyhow::Result<Value> {
        let schema = Self::schema(workspace_id)?;
        let viewer = self.viewer(workspace_id, user_id, time_zone).await?;
        // A caller who is no member owns nothing.
        let owner = mine.then(|| viewer.member_id.unwrap_or_default());
        let has_leads = self.has_leads(workspace_id).await?;
        let deals = |condition: &str| {
            format!(
                "{schema}.opportunity o JOIN {schema}.\"crm$pipeline_stage\" s ON s.id = o.pipeline_stage_id
                  WHERE o.deleted_at IS NULL AND ($2::uuid IS NULL OR o.owner_id = $2) AND {condition}"
            )
        };
        let month = "date_trunc('month', now() AT TIME ZONE $1)";
        let this_month = |column: &str| {
            format!(
                "{column} >= {month} AT TIME ZONE $1 AND {column} < ({month} + interval '1 month') AT TIME ZONE $1"
            )
        };
        let closing = deals(&format!(
            "s.kind = 'OPEN' AND {}",
            this_month("o.close_date")
        ));
        let won = deals(&format!("s.kind = 'WON' AND {}", this_month("o.closed_at")));
        let open = deals("s.kind = 'OPEN'");
        let task = "r.deleted_at IS NULL AND r.status IS DISTINCT FROM 'DONE' AND ($2::uuid IS NULL OR r.assignee_id = $2)";
        let end_of_day =
            "(date_trunc('day', now() AT TIME ZONE $1) + interval '1 day') AT TIME ZONE $1";
        let mut out: Value = sqlx::query_scalar(&format!(
            "SELECT jsonb_build_object(
                'openDeals', (SELECT count(*) FROM {open}), 'openTotals', {open_totals},
                'wonThisMonth', (SELECT count(*) FROM {won}), 'wonTotals', {won_totals},
                'lostThisMonth', (SELECT count(*) FROM {lost}),
                'closingThisMonth', (SELECT COALESCE(jsonb_agg(x ORDER BY d, i), '[]'::jsonb) FROM (
                    SELECT o.close_date AS d, o.id AS i, jsonb_build_object('id', o.id, 'title', {title}, 'amount', o.amount,
                           'closeDate', o.close_date, 'stage', s.name) AS x FROM {closing} ORDER BY 1, 2 LIMIT 10) c),
                'overdueCloseDates', (SELECT count(*) FROM {open} AND o.close_date < now()),
                'openTasks', (SELECT count(*) FROM {schema}.task r WHERE {task}),
                'overdueTasks', (SELECT count(*) FROM {schema}.task r WHERE {task} AND r.due_at < now()),
                'dueToday', (SELECT count(*) FROM {schema}.task r WHERE {task} AND r.due_at >= now() AND r.due_at < {end_of_day}),
                'nextTasks', (SELECT COALESCE(jsonb_agg(x ORDER BY d, i), '[]'::jsonb) FROM (
                    SELECT r.due_at AS d, r.id AS i, jsonb_build_object('id', r.id, 'title', {task_title}, 'dueAt', r.due_at,
                           'priority', r.priority, 'status', r.status) AS x
                      FROM {schema}.task r WHERE {task} AND r.due_at IS NOT NULL ORDER BY 1, 2 LIMIT 10) c),
                'people', (SELECT count(*) FROM {schema}.person WHERE deleted_at IS NULL),
                'companies', (SELECT count(*) FROM {schema}.company WHERE deleted_at IS NULL),
                'newPeople', (SELECT count(*) FROM {schema}.person WHERE deleted_at IS NULL AND {new_people}),
                'stages', (SELECT COALESCE(jsonb_agg(jsonb_build_object('id', s.id, 'name', s.name, 'kind', s.kind,
                        'count', (SELECT count(*) FROM {schema}.opportunity o WHERE o.deleted_at IS NULL
                                   AND o.pipeline_stage_id = s.id AND ($2::uuid IS NULL OR o.owner_id = $2)))
                        ORDER BY s.position), '[]'::jsonb)
                    FROM {schema}.\"crm$pipeline_stage\" s JOIN {schema}.\"crm$pipeline\" p ON p.id = s.pipeline_id AND p.is_default))",
            lost = deals(&format!("s.kind = 'LOST' AND {}", this_month("o.closed_at"))),
            open_totals = totals(&open),
            won_totals = totals(&won),
            title = title_sql("opportunity", "o"),
            task_title = title_sql("task", "r"),
            new_people = this_month("created_at"),
        ))
        .bind(&viewer.time_zone)
        .bind(owner)
        .fetch_one(&self.pool)
        .await?;
        out["leads"] = if has_leads {
            sqlx::query_scalar(&format!(
                "SELECT jsonb_build_object('new', count(*) FILTER (WHERE {new}), 'open', count(*) FILTER (WHERE status IN ('NEW', 'CONTACTED', 'QUALIFIED')),
                        'converted', count(*) FILTER (WHERE {converted}), 'statuses', jsonb_build_object(
                            'NEW', count(*) FILTER (WHERE status = 'NEW'), 'CONTACTED', count(*) FILTER (WHERE status = 'CONTACTED'),
                            'QUALIFIED', count(*) FILTER (WHERE status = 'QUALIFIED')))
                   FROM {schema}.lead WHERE deleted_at IS NULL AND ($2::uuid IS NULL OR owner_id = $2)",
                new = this_month("created_at"),
                converted = this_month("converted_at"),
            ))
            .bind(&viewer.time_zone)
            .bind(owner)
            .fetch_one(&self.pool)
            .await?
        } else {
            Value::Null
        };
        let base = TimelineQuery {
            limit: 10,
            ..Default::default()
        };
        out["upcomingMeetings"] = json!(
            self.timeline(
                workspace_id,
                &TimelineQuery {
                    kinds: vec!["MEETING".into()],
                    from: Some(Utc::now()),
                    ascending: true,
                    ..base.clone()
                }
            )
            .await?
        );
        out["recentActivity"] = json!(
            self.timeline(
                workspace_id,
                &TimelineQuery {
                    to: Some(Utc::now()),
                    limit: 15,
                    ..base
                }
            )
            .await?
        );
        Ok(out)
    }

    pub async fn report(
        &self,
        workspace_id: Uuid,
        name: &str,
        query: &ReportQuery,
    ) -> anyhow::Result<Value> {
        let schema = Self::schema(workspace_id)?;
        let time_zone = self
            .viewer(workspace_id, None, query.time_zone.as_deref())
            .await?
            .time_zone;
        let stage = format!("{schema}.\"crm$pipeline_stage\"");
        // $1 from, $2 to, $3 pipeline, $4 owner, $5 time zone; each used.
        let deal = format!(
            "{schema}.opportunity o JOIN {stage} s ON s.id = o.pipeline_stage_id
              WHERE o.deleted_at IS NULL AND ($3::uuid IS NULL OR o.pipeline_id = $3) AND ($4::uuid IS NULL OR o.owner_id = $4)
                AND $5::text IS NOT NULL"
        );
        let within = |column: &str| {
            format!("($1::timestamptz IS NULL OR {column} >= $1) AND ($2::timestamptz IS NULL OR {column} < $2)")
        };
        let month = |column: &str| format!("to_char({column} AT TIME ZONE $5, 'YYYY-MM')");
        let money = "jsonb_build_object('currencyCode', o.amount->>'currencyCode',
                'amountMicros', sum((o.amount->>'amountMicros')::numeric),
                'weightedMicros', round(sum((o.amount->>'amountMicros')::numeric * s.probability / 100.0)), 'count', count(*))";
        let sql = match name {
            // Deals created in the period, by the furthest stage they reached.
            "funnel" => format!(
                "WITH deal AS (SELECT o.id, o.pipeline_id, o.pipeline_stage_id, s.kind FROM {deal} AND {created}
                                  AND ($3 IS NOT NULL OR o.pipeline_id = (SELECT id FROM {schema}.\"crm$pipeline\" WHERE is_default))),
                      reached AS (SELECT d.id, max(s.position) AS position, bool_or(s.kind = 'WON' AND s.id = d.pipeline_stage_id) AS won
                                    FROM deal d JOIN {stage} s ON s.pipeline_id = d.pipeline_id AND s.kind <> 'LOST'
                                     AND (s.id = d.pipeline_stage_id OR EXISTS (SELECT 1 FROM {schema}.\"crm$stage_history\" h
                                           WHERE h.opportunity_id = d.id AND h.to_stage_id = s.id))
                                   WHERE s.kind = 'OPEN' OR s.id = d.pipeline_stage_id GROUP BY d.id)
                 SELECT jsonb_build_object('created', (SELECT count(*) FROM deal), 'won', (SELECT count(*) FROM deal WHERE kind = 'WON'),
                        'lost', (SELECT count(*) FROM deal WHERE kind = 'LOST'),
                        'stages', (SELECT COALESCE(jsonb_agg(jsonb_build_object('id', s.id, 'name', s.name, 'kind', s.kind, 'reached',
                                CASE WHEN s.kind = 'WON' THEN (SELECT count(*) FROM deal d WHERE d.pipeline_stage_id = s.id)
                                     ELSE (SELECT count(*) FROM reached r WHERE r.won OR r.position >= s.position) END)
                                ORDER BY s.position), '[]'::jsonb)
                            FROM {stage} s WHERE s.kind <> 'LOST' AND s.pipeline_id = COALESCE($3, (SELECT id FROM {schema}.\"crm$pipeline\" WHERE is_default))))",
                created = within("o.created_at"),
            ),
            "revenue" => format!(
                "SELECT jsonb_build_object('months', (SELECT COALESCE(jsonb_agg(jsonb_build_object('month', m) || x ORDER BY m), '[]'::jsonb)
                        FROM (SELECT {month} AS m, {money} AS x FROM {deal} AND s.kind = 'WON' AND o.closed_at IS NOT NULL AND {closed}
                               AND o.amount->>'amountMicros' IS NOT NULL GROUP BY 1, o.amount->>'currencyCode') t),
                    'withoutAmount', (SELECT count(*) FROM {deal} AND s.kind = 'WON' AND {closed} AND o.amount->>'amountMicros' IS NULL),
                    'withoutDate', (SELECT count(*) FROM {deal} AND s.kind = 'WON' AND o.closed_at IS NULL))",
                month = month("o.closed_at"),
                closed = within("o.closed_at"),
            ),
            "forecast" => format!(
                "SELECT jsonb_build_object('months', (SELECT COALESCE(jsonb_agg(jsonb_build_object('month', m) || x ORDER BY m), '[]'::jsonb)
                        FROM (SELECT {month} AS m, {money} AS x FROM {deal} AND s.kind = 'OPEN' AND o.close_date IS NOT NULL AND {close}
                               AND o.amount->>'amountMicros' IS NOT NULL GROUP BY 1, o.amount->>'currencyCode') t),
                    'withoutDate', {undated},
                    'overdue', (SELECT count(*) FROM {deal} AND s.kind = 'OPEN' AND o.close_date < now()),
                    'withoutAmount', (SELECT count(*) FROM {deal} AND s.kind = 'OPEN' AND o.amount->>'amountMicros' IS NULL))",
                month = month("o.close_date"),
                close = within("o.close_date"),
                undated = totals(&format!("{deal} AND s.kind = 'OPEN' AND o.close_date IS NULL")),
            ),
            "owners" => format!(
                "SELECT jsonb_build_object('owners', COALESCE(jsonb_agg(jsonb_build_object('ownerId', w.owner_id,
                        'name', (SELECT u.email FROM core.workspace_members m JOIN core.users u ON u.id = m.user_id WHERE m.id = w.owner_id),
                        'open', w.open, 'won', w.won, 'lost', w.lost,
                        'wonTotals', {won}, 'openTotals', {open}) ORDER BY w.won DESC, w.open DESC, w.owner_id), '[]'::jsonb))
                   FROM (SELECT o.owner_id, count(*) FILTER (WHERE s.kind = 'OPEN') AS open,
                                count(*) FILTER (WHERE s.kind = 'WON' AND {closed}) AS won,
                                count(*) FILTER (WHERE s.kind = 'LOST' AND {closed}) AS lost
                           FROM {deal} GROUP BY 1) w",
                closed = within("o.closed_at"),
                won = totals(&format!("{deal} AND o.owner_id IS NOT DISTINCT FROM w.owner_id AND s.kind = 'WON' AND {}", within("o.closed_at"))),
                open = totals(&format!("{deal} AND o.owner_id IS NOT DISTINCT FROM w.owner_id AND s.kind = 'OPEN'")),
            ),
            // Time deals spent in a stage before leaving it.
            "stages" => format!(
                "SELECT jsonb_build_object('stages', COALESCE(jsonb_agg(jsonb_build_object('id', st.id, 'name', st.name,
                        'averageSeconds', h.average, 'moves', COALESCE(h.moves, 0)) ORDER BY st.position), '[]'::jsonb))
                   FROM {stage} st LEFT JOIN (
                        SELECT x.from_stage_id, round(avg(x.seconds_in_previous)) AS average, count(*) AS moves
                          FROM {schema}.\"crm$stage_history\" x JOIN (SELECT o.id FROM {deal}) o ON o.id = x.opportunity_id
                         WHERE x.seconds_in_previous IS NOT NULL AND {changed} GROUP BY 1) h ON h.from_stage_id = st.id
                  WHERE st.kind = 'OPEN' AND st.pipeline_id = COALESCE($3, (SELECT id FROM {schema}.\"crm$pipeline\" WHERE is_default))",
                changed = within("x.changed_at"),
            ),
            "leads" => {
                if !self.has_leads(workspace_id).await? {
                    return Ok(json!({"statuses": [], "sources": []}));
                }
                let lead = format!(
                    "FROM {schema}.lead l WHERE l.deleted_at IS NULL AND ($4::uuid IS NULL OR l.owner_id = $4)
                        AND ($3::uuid IS NULL OR true) AND $5::text IS NOT NULL AND {}",
                    within("l.created_at")
                );
                format!(
                    "SELECT jsonb_build_object(
                        'statuses', (SELECT COALESCE(jsonb_agg(jsonb_build_object('status', k, 'count', n)), '[]'::jsonb)
                                       FROM (SELECT l.status AS k, count(*) AS n {lead} GROUP BY 1) t),
                        'sources', (SELECT COALESCE(jsonb_agg(jsonb_build_object('source', k, 'count', n, 'converted', c, 'won', w) ORDER BY n DESC, k), '[]'::jsonb)
                                      FROM (SELECT NULLIF(btrim(l.lead_source), '') AS k, count(*) AS n, count(l.converted_at) AS c,
                                                   count(*) FILTER (WHERE EXISTS (SELECT 1 FROM {schema}.opportunity o JOIN {stage} s ON s.id = o.pipeline_stage_id
                                                        WHERE o.id = l.converted_opportunity_id AND s.kind = 'WON')) AS w {lead} GROUP BY 1) t))"
                )
            }
            "activities" => format!(
                "SELECT jsonb_build_object('members', COALESCE(jsonb_agg(jsonb_build_object('name', who, 'kind', kind, 'count', n)
                        ORDER BY who, kind), '[]'::jsonb))
                   FROM (SELECT COALESCE((SELECT u.email FROM core.users u WHERE u.id::text = a.actor->>'id' AND a.actor->>'type' = 'USER'),
                                         a.actor->>'name', 'API') AS who, a.kind, count(*) AS n
                           FROM {schema}.\"crm$activity\" a WHERE a.deleted_at IS NULL AND a.kind IN ({ENGAGEMENT}) AND {at}
                            AND ($3::uuid IS NULL OR true) AND ($4::uuid IS NULL OR a.actor->>'id' =
                                (SELECT user_id::text FROM core.workspace_members WHERE id = $4)) AND $5::text IS NOT NULL
                          GROUP BY 1, 2) t",
                at = within("a.occurred_at"),
            ),
            _ => return Err(invalid(format!("Reports: {}", REPORTS.join(", ")))),
        };
        Ok(sqlx::query_scalar(&sql)
            .bind(query.from)
            .bind(query.to)
            .bind(query.pipeline_id)
            .bind(query.owner_id)
            .bind(time_zone)
            .fetch_one(&self.pool)
            .await?)
    }
}
