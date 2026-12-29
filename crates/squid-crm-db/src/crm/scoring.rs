//! Lead score: the points of every rule a lead matches, kept within 0 to 100.
//!
//! The score is stored, with the rules that counted, so that it can be sorted
//! on and explained. It is worked out again when a lead changes, when an
//! activity is logged on it, when the rules change, and every hour for rules
//! that depend on time.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{Postgres, QueryBuilder, Row};
use uuid::Uuid;

use super::field::Field;
use super::query::{push_filter, Filter, Viewer};
use super::{invalid, not_found};
use crate::{actor, Db};

const MAX_RULES: usize = 50;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScoreRule {
    pub name: String,
    pub points: i32,
    pub filter: Filter,
}

fn viewer() -> Viewer {
    Viewer {
        member_id: None,
        time_zone: "UTC".into(),
    }
}

fn uses_score(filter: &Filter) -> bool {
    match filter {
        Filter::Group { conditions, .. } => conditions.iter().any(uses_score),
        Filter::Rule { field, .. } => field == "score",
    }
}

fn works(fields: &[Field], filter: &Filter) -> anyhow::Result<()> {
    let mut scratch: QueryBuilder<'_, Postgres> = QueryBuilder::new("");
    push_filter(&mut scratch, fields, filter, &viewer(), 0, &mut 0)
}

impl Db {
    pub async fn lead_scoring(&self, workspace_id: Uuid) -> anyhow::Result<Vec<ScoreRule>> {
        sqlx::query(
            "SELECT name, points, filter FROM core.lead_score_rules WHERE workspace_id = $1 ORDER BY position",
        )
        .bind(workspace_id)
        .fetch_all(&self.pool)
        .await?
        .iter()
        .map(|row| {
            Ok(ScoreRule {
                name: row.get("name"),
                points: row.get("points"),
                filter: serde_json::from_value(row.get("filter"))?,
            })
        })
        .collect()
    }

    /// Replace all scoring rules and score every lead again. Returns how many
    /// scores changed.
    pub async fn set_lead_scoring(
        &self,
        workspace_id: Uuid,
        rules: &[ScoreRule],
    ) -> anyhow::Result<u64> {
        if !self.has_leads(workspace_id).await? {
            return Err(not_found("This workspace has no leads"));
        }
        if rules.len() > MAX_RULES {
            return Err(invalid(format!("At most {MAX_RULES} rules")));
        }
        let fields = self.crm_fields(workspace_id, "lead").await?;
        for rule in rules {
            let name = rule.name.trim();
            if name.is_empty() || name.chars().count() > 120 {
                return Err(invalid("Give each rule a name of up to 120 characters"));
            }
            if rule.points == 0 || !(-100..=100).contains(&rule.points) {
                return Err(invalid(format!(
                    "{name}: points must be -100 to 100, not 0"
                )));
            }
            if uses_score(&rule.filter) {
                return Err(invalid(format!("{name}: a score cannot depend on itself")));
            }
            works(&fields, &rule.filter)?;
        }
        let mut tx = self.pool.begin().await?;
        // Two people saving at once must not leave a mix of both.
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 21))")
            .bind(workspace_id.to_string())
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM core.lead_score_rules WHERE workspace_id = $1")
            .bind(workspace_id)
            .execute(&mut *tx)
            .await?;
        for (position, rule) in rules.iter().enumerate() {
            sqlx::query(
                "INSERT INTO core.lead_score_rules (workspace_id, name, points, filter, position)
                 VALUES ($1, $2, $3, $4, $5)",
            )
            .bind(workspace_id)
            .bind(rule.name.trim())
            .bind(rule.points)
            .bind(serde_json::to_value(&rule.filter)?)
            .bind(position as i32)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        actor::automation(None, &[], self.rescore_leads(workspace_id, None)).await
    }

    /// Work out scores again; of all leads without `ids`. Converted leads keep
    /// the score they were converted with. Returns how many changed; those with
    /// another score wait for `take_score_changes`.
    pub(crate) async fn rescore_leads(
        &self,
        workspace_id: Uuid,
        ids: Option<&[Uuid]>,
    ) -> anyhow::Result<u64> {
        let rules = self.lead_scoring(workspace_id).await?;
        let schema = Self::schema(workspace_id)?;
        let fields = if rules.is_empty() {
            Vec::new()
        } else {
            self.crm_fields(workspace_id, "lead").await?
        };
        // A rule on a field that was removed since counts for nothing.
        let rules: Vec<&ScoreRule> = rules
            .iter()
            .filter(|rule| works(&fields, &rule.filter).is_ok())
            .collect();
        // Somebody who objected to it is not scored.
        let allowed = super::unrestricted_sql("t");
        let mut sql: QueryBuilder<'_, Postgres> = QueryBuilder::new(format!(
            "WITH changed AS (UPDATE {schema}.lead l SET score = s.score, score_reasons = s.reasons
               FROM (SELECT t.id, t.score AS before, "
        ));
        if rules.is_empty() {
            sql.push(format!(
                "NULL::int AS score, '[]'::jsonb AS reasons FROM {schema}.lead t WHERE t.converted_at IS NULL"
            ));
        } else {
            sql.push(format!(
                "CASE WHEN {allowed} THEN LEAST(100, GREATEST(0, COALESCE(sum(r.points), 0)))::int END AS score,
                 COALESCE(jsonb_agg(jsonb_build_object('name', r.name, 'points', r.points) ORDER BY r.n)
                          FILTER (WHERE r.n IS NOT NULL), '[]'::jsonb) AS reasons
                   FROM {schema}.lead t LEFT JOIN LATERAL (VALUES "
            ));
            for (index, rule) in rules.iter().enumerate() {
                sql.push(if index > 0 { ", (" } else { "(" })
                    .push(index)
                    .push(", ")
                    .push_bind(rule.name.clone())
                    .push(", ")
                    .push_bind(rule.points)
                    .push(", ");
                push_filter(&mut sql, &fields, &rule.filter, &viewer(), 0, &mut 0)?;
                sql.push(")");
            }
            sql.push(") AS r(n, name, points, hit) ON r.hit AND ")
                .push(allowed.as_str())
                .push(" WHERE t.converted_at IS NULL");
        }
        if let Some(ids) = ids {
            sql.push(" AND t.id = ANY(")
                .push_bind(ids.to_vec())
                .push(")");
        }
        if !rules.is_empty() {
            sql.push(" GROUP BY t.id");
        }
        // An archived lead is not announced: receivers would take it for a live
        // one. Its score goes with `lead.restored`.
        sql.push(
            ") s WHERE l.id = s.id AND (l.score, l.score_reasons) IS DISTINCT FROM (s.score, s.reasons)
               RETURNING l.id, l.deleted_at IS NULL AND s.before IS DISTINCT FROM s.score AS announce),
             queued AS (INSERT INTO core.lead_score_changes (workspace_id, record_id)
               SELECT w.workspace_id, c.id FROM changed c, (SELECT ",
        )
        .push_bind(workspace_id)
        .push(
            "::uuid AS workspace_id) w
                WHERE c.announce AND EXISTS (SELECT 1 FROM core.webhooks h
                       WHERE h.workspace_id = w.workspace_id AND h.deleted_at IS NULL
                         AND 'lead.updated' = ANY(h.operations))
                ORDER BY c.id
               ON CONFLICT DO NOTHING)
             SELECT count(*) FROM changed",
        );
        let changed: i64 = sql.build_query_scalar().fetch_one(&self.pool).await?;
        Ok(changed as u64)
    }

    /// Up to `limit` leads whose new score has not been announced, oldest first.
    /// They count as announced from then on.
    pub async fn take_score_changes(
        &self,
        workspace: Option<Uuid>,
        limit: i64,
    ) -> anyhow::Result<Vec<(Uuid, Uuid)>> {
        Ok(sqlx::query_as(
            "DELETE FROM core.lead_score_changes c USING (
                 SELECT workspace_id, record_id FROM core.lead_score_changes
                  WHERE $1::uuid IS NULL OR workspace_id = $1
                  ORDER BY changed_at LIMIT $2 FOR UPDATE SKIP LOCKED) d
              WHERE c.workspace_id = d.workspace_id AND c.record_id = d.record_id
             RETURNING c.workspace_id, c.record_id",
        )
        .bind(workspace)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?)
    }

    /// For rules that depend on time: "no contact for 14 days" comes true
    /// without anything happening.
    pub async fn rescore_all_workspaces(&self) -> anyhow::Result<()> {
        let workspaces: Vec<Uuid> =
            sqlx::query_scalar("SELECT DISTINCT workspace_id FROM core.lead_score_rules")
                .fetch_all(&self.pool)
                .await?;
        for workspace_id in workspaces {
            let scored = async {
                if self.has_leads(workspace_id).await? {
                    actor::automation(None, &[], self.rescore_leads(workspace_id, None)).await?;
                }
                anyhow::Ok(())
            };
            if let Err(error) = scored.await {
                tracing::error!(%error, %workspace_id, "leads could not be scored");
            }
        }
        Ok(())
    }

    /// `{score, reasons}` of a lead.
    pub async fn lead_score(&self, workspace_id: Uuid, id: Uuid) -> anyhow::Result<Value> {
        if !self.has_leads(workspace_id).await? {
            return Err(not_found("This workspace has no leads"));
        }
        let schema = Self::schema(workspace_id)?;
        let row: Option<(Option<i32>, Value)> = sqlx::query_as(&format!(
            "SELECT score, score_reasons FROM {schema}.lead WHERE id = $1"
        ))
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        let (score, reasons) = row.ok_or_else(|| not_found("Lead not found"))?;
        Ok(json!({"score": score, "reasons": reasons}))
    }
}
