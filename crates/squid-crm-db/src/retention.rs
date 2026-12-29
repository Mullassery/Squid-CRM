//! Apply a PyPrivacyCore `retention-plan.v1` to Squid-CRM's own data.
//!
//! The deployment decides the periods; `privacy/retention-targets.yaml`
//! lists what Squid-CRM can clean up. Each `DELETE` item removes rows at or
//! before its cutoff across every workspace; `REVIEW` items change nothing.
//! Applied items are logged in `core.retention_runs` with counts only.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    assert_valid_schema,
    dsr::{purge_leads, purge_people},
    Db,
};

pub const PLAN_SCHEMA: &str = "retention-plan.v1";

/// Targets Squid-CRM implements; must match `privacy/retention-targets.yaml`.
pub const TARGETS: &[&str] = &[
    "audience_exports",
    "webhook_deliveries",
    "deleted_people",
    "stale_leads",
    "reported_calls_and_messages",
];

#[derive(Debug, Deserialize)]
pub struct Plan {
    pub schema: String,
    #[serde(default)]
    pub repository: Option<String>,
    #[serde(default)]
    pub items: Vec<PlanItem>,
}

#[derive(Debug, Deserialize)]
pub struct PlanItem {
    pub target: String,
    pub action: String,
    #[serde(default)]
    pub rule_id: Option<String>,
    #[serde(default)]
    pub cutoff: Option<DateTime<Utc>>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ItemResult {
    pub target: String,
    pub action: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cutoff: Option<DateTime<Utc>>,
    pub rows: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Check the plan before touching anything: schema, repository, targets
/// and actions. Errors name the first problem.
pub fn validate(plan: &Plan) -> Result<(), String> {
    if plan.schema != PLAN_SCHEMA {
        return Err(format!("expected a {PLAN_SCHEMA} document"));
    }
    if let Some(repo) = &plan.repository {
        if repo != "Squid-CRM" {
            return Err(format!("plan is for {repo:?}, not Squid-CRM"));
        }
    }
    for item in &plan.items {
        if !TARGETS.contains(&item.target.as_str()) {
            return Err(format!("unknown retention target {:?}", item.target));
        }
        match item.action.as_str() {
            "REVIEW" => {}
            "DELETE" if item.cutoff.is_some() => {}
            "DELETE" => return Err(format!("target {}: DELETE needs a cutoff", item.target)),
            other => return Err(format!("target {} does not support {other}", item.target)),
        }
    }
    Ok(())
}

impl Db {
    /// Apply a validated plan. With `dry_run` rows are counted, nothing is
    /// changed and nothing is logged.
    pub async fn apply_retention_plan(
        &self,
        plan: &Plan,
        dry_run: bool,
    ) -> anyhow::Result<Vec<ItemResult>> {
        validate(plan).map_err(anyhow::Error::msg)?;
        let mut results = Vec::new();
        for item in &plan.items {
            let Some(cutoff) = item.cutoff.filter(|_| item.action == "DELETE") else {
                results.push(ItemResult {
                    target: item.target.clone(),
                    action: item.action.clone(),
                    rule_id: None,
                    cutoff: None,
                    rows: 0,
                    reason: item.reason.clone(),
                });
                continue;
            };
            let rows: i64 = match item.target.as_str() {
                "audience_exports" => {
                    self.retention_delete(
                        "DELETE FROM core.audience_exports WHERE created_at <= $1",
                        cutoff,
                        dry_run,
                    )
                    .await?
                }
                // Pending deliveries are still being worked on.
                "webhook_deliveries" => {
                    self.retention_delete(
                        "DELETE FROM core.webhook_deliveries WHERE created_at <= $1 AND state <> 'pending'",
                        cutoff,
                        dry_run,
                    )
                    .await?
                }
                "stale_leads" | "reported_calls_and_messages" => {
                    self.purge_lead_data(&item.target, cutoff, dry_run).await?
                }
                "deleted_people" => self.purge_deleted_people(cutoff, dry_run).await?,
                _ => unreachable!("validated"),
            };
            if !dry_run {
                sqlx::query(
                    "INSERT INTO core.retention_runs (target, action, rule_id, cutoff, rows_affected)
                     VALUES ($1, $2, $3, $4, $5)",
                )
                .bind(&item.target)
                .bind(&item.action)
                .bind(&item.rule_id)
                .bind(cutoff)
                .bind(rows)
                .execute(&self.pool)
                .await?;
            }
            results.push(ItemResult {
                target: item.target.clone(),
                action: item.action.clone(),
                rule_id: item.rule_id.clone(),
                cutoff: Some(cutoff),
                rows,
                reason: None,
            });
        }
        Ok(results)
    }

    async fn retention_delete(
        &self,
        sql: &str,
        cutoff: DateTime<Utc>,
        dry_run: bool,
    ) -> anyhow::Result<i64> {
        let mut tx = self.pool.begin().await?;
        let rows = sqlx::query(sql)
            .bind(cutoff)
            .execute(&mut *tx)
            .await?
            .rows_affected() as i64;
        if dry_run {
            tx.rollback().await?;
        } else {
            tx.commit().await?;
        }
        Ok(rows)
    }

    /// Leads that came to nothing, or calls and messages a provider reported,
    /// of every workspace.
    async fn purge_lead_data(
        &self,
        target: &str,
        cutoff: DateTime<Utc>,
        dry_run: bool,
    ) -> anyhow::Result<i64> {
        let workspaces: Vec<Uuid> = sqlx::query_scalar(
            "SELECT workspace_id FROM core.workspace_migrations WHERE version = $1",
        )
        .bind(crate::WORKSPACE_AUTOMATION_VERSION)
        .fetch_all(&self.pool)
        .await?;
        let mut total = 0i64;
        for workspace_id in workspaces {
            let schema = Self::workspace_schema_name(workspace_id);
            assert_valid_schema(&schema)?;
            let mut tx = self.pool.begin().await?;
            if target == "stale_leads" {
                if !self.has_leads(workspace_id).await? {
                    continue;
                }
                // Not merely old: nothing was changed or logged since either.
                let leads: Vec<Uuid> = sqlx::query_scalar(&format!(
                    "SELECT l.id FROM {schema}.lead l
                      WHERE l.converted_at IS NULL AND l.created_at <= $1 AND l.updated_at <= $1
                        AND NOT EXISTS (SELECT 1 FROM {schema}.\"crm$activity_target\" t
                              JOIN {schema}.\"crm$activity\" a ON a.id = t.activity_id
                             WHERE t.object_name = 'lead' AND t.record_id = l.id AND a.occurred_at > $1)"
                ))
                .bind(cutoff)
                .fetch_all(&mut *tx)
                .await?;
                total += leads.len() as i64;
                if !leads.is_empty() {
                    purge_leads(&mut tx, &schema, &leads).await?;
                }
            } else {
                total += sqlx::query(&format!(
                    "DELETE FROM {schema}.\"crm$activity\" WHERE (source LIKE 'CHANNEL:%' OR source = 'VOXORA') AND occurred_at <= $1"
                ))
                .bind(cutoff)
                .execute(&mut *tx)
                .await?
                .rows_affected() as i64;
            }
            if dry_run {
                tx.rollback().await?;
            } else {
                tx.commit().await?;
            }
        }
        Ok(total)
    }

    /// Hard-delete people soft-deleted at or before `cutoff`, one workspace
    /// per transaction (a single transaction over every workspace schema
    /// would exhaust Postgres's lock table).
    async fn purge_deleted_people(
        &self,
        cutoff: DateTime<Utc>,
        dry_run: bool,
    ) -> anyhow::Result<i64> {
        let workspaces: Vec<Uuid> = sqlx::query_scalar(
            "SELECT w.id FROM core.workspaces w
               JOIN information_schema.tables t
                 ON t.table_schema = 'workspace_' || replace(w.id::text, '-', '')
                AND t.table_name = 'person'",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut total = 0i64;
        for workspace_id in workspaces {
            let schema = Self::workspace_schema_name(workspace_id);
            assert_valid_schema(&schema)?;
            let people: Vec<Uuid> = sqlx::query_scalar(&format!(
                "SELECT id FROM {schema}.person WHERE deleted_at IS NOT NULL AND deleted_at <= $1"
            ))
            .bind(cutoff)
            .fetch_all(&self.pool)
            .await?;
            // A lead is a person too.
            let leads: Vec<Uuid> = if self.has_leads(workspace_id).await? {
                sqlx::query_scalar(&format!(
                    "SELECT id FROM {schema}.lead WHERE deleted_at IS NOT NULL AND deleted_at <= $1"
                ))
                .bind(cutoff)
                .fetch_all(&self.pool)
                .await?
            } else {
                Vec::new()
            };
            if people.is_empty() && leads.is_empty() {
                continue;
            }
            total += (people.len() + leads.len()) as i64;
            if !dry_run {
                let mut tx = self.pool.begin().await?;
                purge_people(&mut tx, &schema, workspace_id, &people).await?;
                purge_leads(&mut tx, &schema, &leads).await?;
                tx.commit().await?;
            }
        }
        Ok(total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(json: &str) -> Plan {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn validate_refuses_bad_plans() {
        assert!(validate(&plan(r#"{"schema":"x"}"#)).is_err());
        assert!(validate(&plan(
            r#"{"schema":"retention-plan.v1","repository":"PyReverseETL"}"#
        ))
        .is_err());
        let bad = [
            r#"{"target":"people","action":"DELETE","cutoff":"2026-01-01T00:00:00Z"}"#,
            r#"{"target":"audience_exports","action":"ANONYMIZE","cutoff":"2026-01-01T00:00:00Z"}"#,
            r#"{"target":"audience_exports","action":"DELETE"}"#,
        ];
        for item in bad {
            let p = plan(&format!(
                r#"{{"schema":"retention-plan.v1","items":[{item}]}}"#
            ));
            assert!(validate(&p).is_err(), "{item}");
        }
        let ok = plan(
            r#"{"schema":"retention-plan.v1","repository":"Squid-CRM","items":[
                {"target":"deleted_people","action":"DELETE","cutoff":"2026-01-01T00:00:00.5Z"},
                {"target":"webhook_deliveries","action":"REVIEW","reason":"no_matching_rule"}]}"#,
        );
        assert_eq!(validate(&ok), Ok(()));
    }

    #[test]
    fn targets_file_matches() {
        let text = include_str!("../../../privacy/retention-targets.yaml");
        let ids: Vec<&str> = text
            .lines()
            .filter_map(|l| l.trim().strip_prefix("- id: "))
            .collect();
        assert_eq!(ids, TARGETS);
    }
}
