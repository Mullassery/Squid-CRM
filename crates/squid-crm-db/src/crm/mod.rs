//! CRM workspace: record timeline, associations, pipelines, saved views and
//! reports. Tables are created by `migrations/workspace/0009_crm_workspace.sql`
//! and, for leads, `0010_lead.sql`; automation, scoring, forms and channel
//! connections add `0011_automation.sql` and `0012_lead_qualification.sql`.

pub mod activity;
pub mod association;
pub mod automation;
pub mod channel;
pub mod field;
pub mod form;
pub mod insight;
pub mod lead;
pub mod outreach;
pub mod pipeline;
pub mod quality;
pub mod query;
pub mod record;
pub mod scoring;
pub mod view;
pub mod voxora;

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::{assert_valid_identifier, assert_valid_schema, quote_identifier, Db};

/// Built-in objects with a record page: singular and plural API names.
pub const STANDARD_OBJECTS: &[(&str, &str)] = &[
    ("person", "people"),
    ("company", "companies"),
    ("opportunity", "opportunities"),
    ("task", "tasks"),
    ("note", "notes"),
    ("lead", "leads"),
];

/// A problem with the caller's input, reported as 400 (or 404/409).
#[derive(Debug, thiserror::Error)]
pub enum CrmError {
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    Forbidden(String),
    /// Too much at once; reported as 429.
    #[error("{0}")]
    Busy(String),
    /// Fields the target stage needs and the opportunity does not have.
    /// as (key, label).
    #[error("This stage needs: {}", .0.iter().map(|f| f.1.as_str()).collect::<Vec<_>>().join(", "))]
    MissingFields(Vec<(String, String)>),
}

pub(crate) fn invalid(message: impl Into<String>) -> anyhow::Error {
    CrmError::Invalid(message.into()).into()
}

pub(crate) fn not_found(message: impl Into<String>) -> anyhow::Error {
    CrmError::NotFound(message.into()).into()
}

/// SQL condition that nobody restricted, or objected to, the use of a person
/// or lead. Rules, scores and AI leave the others alone.
pub(crate) fn unrestricted_sql(alias: &str) -> String {
    format!(
        "NOT EXISTS (SELECT 1 FROM core.processing_restrictions x WHERE x.person_id = {alias}.id)"
    )
}

/// SQL for a record's display name; `alias` is the table alias.
pub(crate) fn title_sql(object: &str, alias: &str) -> String {
    match object {
        "person" | "lead" => format!(
            "COALESCE(NULLIF(btrim({alias}.name_first || ' ' || {alias}.name_last), ''), \
             NULLIF({alias}.primary_email, ''), {}'Untitled {object}')",
            if object == "lead" {
                format!("{alias}.company_name, ")
            } else {
                String::new()
            }
        ),
        "task" | "note" => format!("COALESCE(NULLIF({alias}.title, ''), 'Untitled {object}')"),
        _ => format!("COALESCE(NULLIF({alias}.name, ''), 'Untitled')"),
    }
}

impl Db {
    pub(crate) fn schema(workspace_id: Uuid) -> anyhow::Result<String> {
        let schema = Self::workspace_schema_name(workspace_id);
        assert_valid_schema(&schema)?;
        Ok(schema)
    }

    /// Canonical singular name of a standard or custom object, given either
    /// its singular or plural name. Only names this returns are used in SQL.
    pub async fn crm_object(&self, workspace_id: Uuid, name: &str) -> anyhow::Result<String> {
        if let Some((singular, _)) = STANDARD_OBJECTS
            .iter()
            .find(|(singular, plural)| *singular == name || *plural == name)
        {
            if *singular == "lead" && !self.has_leads(workspace_id).await? {
                return Err(not_found("This workspace uses its own object named lead"));
            }
            return Ok((*singular).to_string());
        }
        let found: Option<String> = sqlx::query_scalar(
            "SELECT name_singular FROM core.object_metadata
              WHERE workspace_id = $1 AND NOT is_system AND (name_singular = $2 OR name_plural = $2)",
        )
        .bind(workspace_id)
        .bind(name)
        .fetch_optional(&self.pool)
        .await?;
        let found = found.ok_or_else(|| not_found("Object not found"))?;
        assert_valid_identifier(&found)?;
        Ok(found)
    }

    /// Display names of records, keyed by (object, id). Records that do not
    /// exist (or are archived, unless `archived`) are absent.
    pub async fn record_titles(
        &self,
        workspace_id: Uuid,
        records: &BTreeSet<(String, Uuid)>,
        archived: bool,
    ) -> anyhow::Result<BTreeMap<(String, Uuid), String>> {
        let schema = Self::schema(workspace_id)?;
        let mut by_object: BTreeMap<&str, Vec<Uuid>> = BTreeMap::new();
        for (object, id) in records {
            by_object.entry(object).or_default().push(*id);
        }
        let mut out = BTreeMap::new();
        for (object, ids) in by_object {
            let Ok(object) = self.crm_object(workspace_id, object).await else {
                continue;
            };
            let rows: Vec<(Uuid, String)> = sqlx::query_as(&format!(
                "SELECT t.id, {} FROM {schema}.{} t
                  WHERE t.id = ANY($1) AND ($2 OR t.deleted_at IS NULL)",
                title_sql(&object, "t"),
                quote_identifier(&object)
            ))
            .bind(&ids)
            .bind(archived)
            .fetch_all(&self.pool)
            .await?;
            for (id, title) in rows {
                out.insert((object.clone(), id), title);
            }
        }
        Ok(out)
    }

    /// Emails of workspace members and names of API keys, for showing who did
    /// something. Returns JSON actors with a `name`.
    pub(crate) async fn name_actors(
        &self,
        workspace_id: Uuid,
        items: &mut [Value],
    ) -> anyhow::Result<()> {
        let ids: Vec<Uuid> = items
            .iter()
            .filter_map(|item| item.pointer("/actor/id")?.as_str()?.parse().ok())
            .collect();
        if ids.is_empty() {
            return Ok(());
        }
        let names: BTreeMap<String, String> = sqlx::query_as::<_, (Uuid, String)>(
            "SELECT u.id, u.email FROM core.users u JOIN core.workspace_members m ON m.user_id = u.id
              WHERE m.workspace_id = $1 AND u.id = ANY($2)
             UNION ALL SELECT id, name FROM core.api_keys WHERE workspace_id = $1 AND id = ANY($2)",
        )
        .bind(workspace_id)
        .bind(&ids)
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .map(|(id, name)| (id.to_string(), name))
        .collect();
        for item in items {
            let Some(actor) = item.get_mut("actor").and_then(Value::as_object_mut) else {
                continue;
            };
            if actor.get("name").is_some_and(Value::is_string) {
                continue;
            }
            let name = actor
                .get("id")
                .and_then(Value::as_str)
                .and_then(|id| names.get(id))
                .cloned()
                .unwrap_or_else(|| "Former member".to_string());
            actor.insert("name".into(), Value::String(name));
        }
        Ok(())
    }

    /// CRM properties added to `created`, `updated` and `restored` webhook payloads. The
    /// typed records those are built from do not have them.
    pub async fn webhook_fields(
        &self,
        workspace_id: Uuid,
        object: &str,
        id: Uuid,
    ) -> anyhow::Result<Option<Value>> {
        let schema = Self::schema(workspace_id)?;
        let sql = match object {
            "person" => format!(
                "SELECT jsonb_build_object('leadSource', lead_source, 'lifecycleStage', lifecycle_stage)
                   FROM {schema}.person WHERE id = $1"
            ),
            "company" => {
                format!("SELECT jsonb_build_object('industry', industry) FROM {schema}.company WHERE id = $1")
            }
            "task" => {
                format!("SELECT jsonb_build_object('priority', priority) FROM {schema}.task WHERE id = $1")
            }
            "opportunity" => format!(
                "SELECT jsonb_build_object('pipelineId', o.pipeline_id, 'pipelineName', p.name,
                        'pipelineStageId', o.pipeline_stage_id, 'stageName', s.name, 'stageKind', s.kind,
                        'probability', s.probability, 'stageEnteredAt', o.stage_entered_at, 'closedAt', o.closed_at,
                        'lostReason', o.lost_reason, 'previousStageName',
                        (SELECT h.from_name FROM {schema}.\"crm$stage_history\" h WHERE h.opportunity_id = o.id
                          ORDER BY h.changed_at DESC LIMIT 1))
                   FROM {schema}.opportunity o LEFT JOIN {schema}.\"crm$pipeline\" p ON p.id = o.pipeline_id
                   LEFT JOIN {schema}.\"crm$pipeline_stage\" s ON s.id = o.pipeline_stage_id WHERE o.id = $1"
            ),
            _ => return Ok(None),
        };
        Ok(sqlx::query_scalar(&sql)
            .bind(id)
            .fetch_optional(&self.pool)
            .await?)
    }

    /// Drop timeline entries and associations of a deleted custom object.
    pub(crate) async fn forget_object(
        &self,
        workspace_id: Uuid,
        object: &str,
    ) -> anyhow::Result<()> {
        let schema = Self::schema(workspace_id)?;
        let mut tx = self.pool.begin().await?;
        for sql in [
            format!(
                "DELETE FROM {schema}.\"crm$activity\" a
                  WHERE EXISTS (SELECT 1 FROM {schema}.\"crm$activity_target\" t
                                 WHERE t.activity_id = a.id AND t.object_name = $1)
                    AND NOT EXISTS (SELECT 1 FROM {schema}.\"crm$activity_target\" t
                                 WHERE t.activity_id = a.id AND t.object_name <> $1)"
            ),
            format!("DELETE FROM {schema}.\"crm$activity_target\" WHERE object_name = $1"),
            format!(
                "DELETE FROM {schema}.\"crm$association\" WHERE from_object = $1 OR to_object = $1"
            ),
        ] {
            sqlx::query(&sql).bind(object).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

/// Move timeline entries and associations from a merged record to the one
/// that is kept.
pub(crate) async fn repoint_record(
    tx: &mut Transaction<'_, Postgres>,
    schema: &str,
    object: &str,
    from: Uuid,
    to: Uuid,
) -> anyhow::Result<()> {
    let mut statements = vec![
        format!(
            "INSERT INTO {schema}.\"crm$activity_target\" (activity_id, object_name, record_id, is_subject)
             SELECT activity_id, object_name, $3, is_subject FROM {schema}.\"crm$activity_target\"
              WHERE object_name = $1 AND record_id = $2 ON CONFLICT DO NOTHING"
        ),
        format!(
            "DELETE FROM {schema}.\"crm$activity_target\"
              WHERE object_name = $1 AND record_id = $2 AND $3::uuid IS NOT NULL"
        ),
        format!(
            "INSERT INTO {schema}.\"crm$association\" (from_object, from_id, to_object, to_id, label, actor, created_at)
             SELECT from_object, f, to_object, t, label, actor, created_at FROM (
                SELECT a.*, CASE WHEN from_object = $1 AND from_id = $2 THEN $3 ELSE from_id END AS f,
                       CASE WHEN to_object = $1 AND to_id = $2 THEN $3 ELSE to_id END AS t
                  FROM {schema}.\"crm$association\" a
                 WHERE (from_object = $1 AND from_id = $2) OR (to_object = $1 AND to_id = $2)) m
              WHERE (from_object, f) IS DISTINCT FROM (to_object, t)
             ON CONFLICT DO NOTHING"
        ),
        format!(
            "DELETE FROM {schema}.\"crm$association\"
              WHERE ((from_object = $1 AND from_id = $2) OR (to_object = $1 AND to_id = $2))
                AND $3::uuid IS NOT NULL"
        ),
    ];
    if object == "person" {
        // Merging must not lift a restriction or objection.
        statements.push(
            "INSERT INTO core.processing_restrictions (workspace_id, person_id, scope, request_id, created_at)
             SELECT workspace_id, $3, scope, request_id, created_at FROM core.processing_restrictions
              WHERE person_id = $2 AND $1::text IS NOT NULL ON CONFLICT DO NOTHING"
                .into(),
        );
        statements.push(format!(
            "UPDATE {schema}.\"crm$external_person\" SET person_id = $3
              WHERE person_id = $2 AND $1::text IS NOT NULL"
        ));
    }
    for sql in statements {
        sqlx::query(&sql)
            .bind(object)
            .bind(from)
            .bind(to)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}
