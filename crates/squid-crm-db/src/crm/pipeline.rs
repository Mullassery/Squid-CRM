//! Sales pipelines: configurable stages, the board, and moving deals.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::field::Field;
use super::record::{assignments, write};
use super::{invalid, not_found, title_sql, CrmError};
use crate::{escape_like, Db};

/// Fields a stage may require, by key.
pub const REQUIRABLE: &[&str] = &[
    "amount",
    "closeDate",
    "companyId",
    "pointOfContactId",
    "ownerId",
    "lostReason",
];

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "UPPERCASE")]
pub enum StageKind {
    Open,
    Won,
    Lost,
}

impl StageKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Open => "OPEN",
            Self::Won => "WON",
            Self::Lost => "LOST",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StageInput {
    pub name: String,
    #[serde(default)]
    pub probability: Option<i32>,
    #[serde(default)]
    pub kind: Option<StageKind>,
    #[serde(default)]
    pub required_fields: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct StagePatch {
    pub name: Option<String>,
    pub probability: Option<i32>,
    pub kind: Option<StageKind>,
    pub required_fields: Option<Vec<String>>,
    /// New place in the pipeline, from 0.
    pub position: Option<i32>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PipelineInput {
    pub name: String,
    #[serde(default)]
    pub stages: Vec<StageInput>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct PipelinePatch {
    pub name: Option<String>,
    pub is_default: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MoveInput {
    pub stage_id: Uuid,
    /// Place the deal above this one; at the end without it.
    #[serde(default)]
    pub before_id: Option<Uuid>,
    /// Values for fields the stage requires.
    #[serde(default)]
    pub fields: Map<String, Value>,
}

#[derive(Debug, Clone, Default)]
pub struct BoardQuery {
    pub owner_id: Option<Uuid>,
    pub search: Option<String>,
    /// Cards per stage.
    pub limit: i64,
}

fn name(value: &str) -> anyhow::Result<&str> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > 100 {
        return Err(invalid("The name must be 1-100 characters"));
    }
    Ok(value)
}

fn check_stage(probability: i32, required: &[String]) -> anyhow::Result<()> {
    if !(0..=100).contains(&probability) {
        return Err(invalid("Probability must be 0 to 100"));
    }
    if let Some(unknown) = required.iter().find(|f| !REQUIRABLE.contains(&f.as_str())) {
        return Err(invalid(format!("{unknown} cannot be required")));
    }
    Ok(())
}

/// Fail with the fields `stage` requires and a deal coming `from` another
/// stage lacks. Holds the stage until the transaction ends.
pub(crate) async fn check_required(
    tx: &mut Transaction<'_, Postgres>,
    schema: &str,
    deal: Uuid,
    from: Option<Uuid>,
    stage: Uuid,
    fields: Option<&[Field]>,
) -> anyhow::Result<()> {
    // One move per stage at a time, so positions stay consistent.
    let required: Option<Vec<String>> = sqlx::query_scalar(&format!(
        "SELECT required_fields FROM {schema}.\"crm$pipeline_stage\" WHERE id = $1 FOR UPDATE"
    ))
    .bind(stage)
    .fetch_optional(&mut **tx)
    .await?;
    let required = required.ok_or_else(|| not_found("No such stage"))?;
    if from == Some(stage) || required.is_empty() {
        return Ok(());
    }
    let empty: Vec<String> = sqlx::query_scalar(&format!(
        "SELECT k FROM {schema}.opportunity t CROSS JOIN LATERAL (VALUES
            ('amount', t.amount->>'amountMicros'), ('closeDate', t.close_date::text),
            ('companyId', t.company_id::text), ('pointOfContactId', t.point_of_contact_id::text),
            ('ownerId', t.owner_id::text), ('lostReason', NULLIF(btrim(t.lost_reason), ''))) AS v(k, v)
          WHERE t.id = $1 AND v IS NULL AND k = ANY($2)"
    ))
    .bind(deal)
    .bind(&required)
    .fetch_all(&mut **tx)
    .await?;
    if !empty.is_empty() {
        let label = |key: &String| {
            fields
                .and_then(|f| f.iter().find(|f| &f.key == key))
                .map_or_else(|| key.clone(), |f| f.label.clone())
        };
        return Err(
            CrmError::MissingFields(empty.iter().map(|k| (k.clone(), label(k))).collect()).into(),
        );
    }
    Ok(())
}

/// Put a deal into a stage, above `before` or at the end, and renumber the
/// stage. Fails with the fields the stage requires and the deal lacks.
pub(crate) async fn place(
    tx: &mut Transaction<'_, Postgres>,
    schema: &str,
    deal: Uuid,
    stage: Uuid,
    before: Option<Uuid>,
    fields: Option<&[Field]>,
) -> anyhow::Result<()> {
    let from: Option<Uuid> = sqlx::query_scalar(&format!(
        "SELECT pipeline_stage_id FROM {schema}.opportunity WHERE id = $1"
    ))
    .bind(deal)
    .fetch_optional(&mut **tx)
    .await?
    .flatten();
    check_required(tx, schema, deal, from, stage, fields).await?;
    sqlx::query(&format!(
        "UPDATE {schema}.opportunity SET pipeline_stage_id = $2, updated_at = now()
          WHERE id = $1 AND pipeline_stage_id IS DISTINCT FROM $2"
    ))
    .bind(deal)
    .bind(stage)
    .execute(&mut **tx)
    .await?;
    sqlx::query(&format!(
        "WITH others AS (
            SELECT id, row_number() OVER (ORDER BY position, created_at, id) * 2 AS n
              FROM {schema}.opportunity WHERE pipeline_stage_id = $2 AND deleted_at IS NULL AND id <> $1
         ), placed AS (
            SELECT id, n FROM others
            UNION ALL SELECT $1, COALESCE((SELECT n - 1 FROM others WHERE id = $3), 2147483647)
         ), numbered AS (SELECT id, row_number() OVER (ORDER BY n) AS n FROM placed)
         UPDATE {schema}.opportunity o SET position = numbered.n FROM numbered
          WHERE o.id = numbered.id AND o.position IS DISTINCT FROM numbered.n"
    ))
    .bind(deal)
    .bind(stage)
    .bind(before)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

impl Db {
    pub async fn list_pipelines(&self, workspace_id: Uuid) -> anyhow::Result<Vec<Value>> {
        let schema = Self::schema(workspace_id)?;
        Ok(sqlx::query_scalar(&format!(
            "SELECT jsonb_build_object('id', p.id, 'name', p.name, 'isDefault', p.is_default, 'stages',
                    (SELECT COALESCE(jsonb_agg(jsonb_build_object('id', s.id, 'name', s.name, 'position', s.position,
                            'probability', s.probability, 'kind', s.kind, 'requiredFields', s.required_fields)
                            ORDER BY s.position, s.created_at), '[]'::jsonb)
                       FROM {schema}.\"crm$pipeline_stage\" s WHERE s.pipeline_id = p.id))
               FROM {schema}.\"crm$pipeline\" p ORDER BY p.is_default DESC, p.position, p.created_at"
        ))
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn create_pipeline(
        &self,
        workspace_id: Uuid,
        input: &PipelineInput,
    ) -> anyhow::Result<Uuid> {
        let schema = Self::schema(workspace_id)?;
        let stage = |name: &str, probability, kind| StageInput {
            name: name.into(),
            probability: Some(probability),
            kind: Some(kind),
            required_fields: Vec::new(),
        };
        let stages = if input.stages.is_empty() {
            vec![
                stage("New", 10, StageKind::Open),
                stage("Won", 100, StageKind::Won),
                stage("Lost", 0, StageKind::Lost),
            ]
        } else {
            input.stages.clone()
        };
        if stages.len() > 30 {
            return Err(invalid("A pipeline can have at most 30 stages"));
        }
        if !stages
            .iter()
            .any(|s| s.kind.unwrap_or(StageKind::Open) == StageKind::Open)
        {
            return Err(invalid("A pipeline needs an open stage"));
        }
        let mut tx = self.pool.begin().await?;
        let id: Uuid = sqlx::query_scalar(&format!(
            "INSERT INTO {schema}.\"crm$pipeline\" (name, position)
             SELECT $1, COALESCE(max(position) + 1, 0) FROM {schema}.\"crm$pipeline\" RETURNING id"
        ))
        .bind(name(&input.name)?)
        .fetch_one(&mut *tx)
        .await?;
        for stage in &stages {
            insert_stage(&mut tx, &schema, id, stage).await?;
        }
        tx.commit().await?;
        Ok(id)
    }

    pub async fn update_pipeline(
        &self,
        workspace_id: Uuid,
        id: Uuid,
        patch: &PipelinePatch,
    ) -> anyhow::Result<()> {
        let schema = Self::schema(workspace_id)?;
        let mut tx = self.pool.begin().await?;
        if patch.is_default == Some(false) {
            return Err(invalid("Make another pipeline the default instead"));
        }
        if patch.is_default == Some(true) {
            sqlx::query(&format!("UPDATE {schema}.\"crm$pipeline\" SET is_default = false WHERE is_default AND id <> $1"))
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        let done = sqlx::query(&format!(
            "UPDATE {schema}.\"crm$pipeline\" SET name = COALESCE($2, name),
                    is_default = is_default OR $3, updated_at = now() WHERE id = $1"
        ))
        .bind(id)
        .bind(patch.name.as_deref().map(name).transpose()?)
        .bind(patch.is_default == Some(true))
        .execute(&mut *tx)
        .await?;
        if done.rows_affected() == 0 {
            return Err(not_found("No such pipeline"));
        }
        tx.commit().await?;
        Ok(())
    }

    /// Only an empty pipeline that is not the default can go.
    pub async fn delete_pipeline(&self, workspace_id: Uuid, id: Uuid) -> anyhow::Result<()> {
        let schema = Self::schema(workspace_id)?;
        let state: Option<(bool, i64)> = sqlx::query_as(&format!(
            "SELECT is_default, (SELECT count(*) FROM {schema}.opportunity o WHERE o.pipeline_id = p.id)
               FROM {schema}.\"crm$pipeline\" p WHERE id = $1"
        ))
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        match state {
            None => return Err(not_found("No such pipeline")),
            Some((true, _)) => {
                return Err(
                    CrmError::Conflict("The default pipeline cannot be deleted".into()).into(),
                )
            }
            Some((_, deals)) if deals > 0 => {
                return Err(CrmError::Conflict(format!(
                "Move its {deals} opportunities (archived ones included) to another pipeline first"
            ))
                .into())
            }
            _ => {}
        }
        sqlx::query(&format!(
            "DELETE FROM {schema}.\"crm$pipeline\" WHERE id = $1"
        ))
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn create_stage(
        &self,
        workspace_id: Uuid,
        pipeline: Uuid,
        input: &StageInput,
    ) -> anyhow::Result<Uuid> {
        let schema = Self::schema(workspace_id)?;
        let mut tx = self.pool.begin().await?;
        let stages: Option<i64> = sqlx::query_scalar(&format!(
            "SELECT (SELECT count(*) FROM {schema}.\"crm$pipeline_stage\" s WHERE s.pipeline_id = p.id)
               FROM {schema}.\"crm$pipeline\" p WHERE id = $1 FOR UPDATE"
        ))
        .bind(pipeline)
        .fetch_optional(&mut *tx)
        .await?;
        if stages.ok_or_else(|| not_found("No such pipeline"))? >= 30 {
            return Err(invalid("A pipeline can have at most 30 stages"));
        }
        let id = insert_stage(&mut tx, &schema, pipeline, input).await?;
        tx.commit().await?;
        Ok(id)
    }

    pub async fn update_stage(
        &self,
        workspace_id: Uuid,
        id: Uuid,
        patch: &StagePatch,
    ) -> anyhow::Result<()> {
        let schema = Self::schema(workspace_id)?;
        let mut tx = self.pool.begin().await?;
        let current: Option<(Uuid, i32, String)> = sqlx::query_as(&format!(
            "SELECT pipeline_id, probability, kind FROM {schema}.\"crm$pipeline_stage\" WHERE id = $1 FOR UPDATE"
        ))
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        let (pipeline, probability, kind) = current.ok_or_else(|| not_found("No such stage"))?;
        check_stage(
            patch.probability.unwrap_or(probability),
            patch.required_fields.as_deref().unwrap_or_default(),
        )?;
        let new_kind = patch.kind.map_or(kind.clone(), |k| k.as_str().to_string());
        if new_kind != kind {
            let (deals, open): (i64, i64) = sqlx::query_as(&format!(
                "SELECT (SELECT count(*) FROM {schema}.opportunity WHERE pipeline_stage_id = $1),
                        (SELECT count(*) FROM {schema}.\"crm$pipeline_stage\" WHERE pipeline_id = $2 AND kind = 'OPEN' AND id <> $1)"
            ))
            .bind(id)
            .bind(pipeline)
            .fetch_one(&mut *tx)
            .await?;
            // Deals in it would silently become won or lost, and webhooks
            // would never say so.
            if deals > 0 {
                return Err(CrmError::Conflict(
                    "Move its opportunities first: open, won and lost cannot change under them"
                        .into(),
                )
                .into());
            }
            if kind == "OPEN" && open == 0 {
                return Err(CrmError::Conflict("A pipeline needs an open stage".into()).into());
            }
        }
        sqlx::query(&format!(
            "UPDATE {schema}.\"crm$pipeline_stage\" SET name = COALESCE($2, name), probability = COALESCE($3, probability),
                    kind = $4, required_fields = COALESCE($5, required_fields),
                    legacy_stage = CASE WHEN $4 = 'WON' THEN 'CUSTOMER' WHEN legacy_stage = 'CUSTOMER' THEN NULL ELSE legacy_stage END,
                    updated_at = now() WHERE id = $1"
        ))
        .bind(id)
        .bind(patch.name.as_deref().map(name).transpose()?)
        .bind(patch.probability)
        .bind(&new_kind)
        .bind(&patch.required_fields)
        .execute(&mut *tx)
        .await?;
        if let Some(position) = patch.position {
            let mut order: Vec<Uuid> = sqlx::query_scalar(&format!(
                "SELECT id FROM {schema}.\"crm$pipeline_stage\" WHERE pipeline_id = $1 AND id <> $2 ORDER BY position, created_at"
            ))
            .bind(pipeline)
            .bind(id)
            .fetch_all(&mut *tx)
            .await?;
            order.insert(usize::try_from(position).unwrap_or(0).min(order.len()), id);
            sqlx::query(&format!(
                "UPDATE {schema}.\"crm$pipeline_stage\" s SET position = o.n - 1
                   FROM unnest($1::uuid[]) WITH ORDINALITY AS o(id, n) WHERE s.id = o.id"
            ))
            .bind(&order)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Delete a stage, first moving its deals to another. Returns the moved
    /// deals.
    pub async fn delete_stage(
        &self,
        workspace_id: Uuid,
        id: Uuid,
        move_to: Option<Uuid>,
    ) -> anyhow::Result<Vec<Uuid>> {
        let schema = Self::schema(workspace_id)?;
        let mut tx = self.pool.begin().await?;
        let stage: Option<(Uuid, String)> = sqlx::query_as(&format!(
            "SELECT pipeline_id, kind FROM {schema}.\"crm$pipeline_stage\" WHERE id = $1 FOR UPDATE"
        ))
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        let (pipeline, kind) = stage.ok_or_else(|| not_found("No such stage"))?;
        if kind == "OPEN" {
            let open: i64 = sqlx::query_scalar(&format!(
                "SELECT count(*) FROM {schema}.\"crm$pipeline_stage\" WHERE pipeline_id = $1 AND kind = 'OPEN'"
            ))
            .bind(pipeline)
            .fetch_one(&mut *tx)
            .await?;
            if open == 1 {
                return Err(CrmError::Conflict("A pipeline needs an open stage".into()).into());
            }
        }
        let deals: i64 = sqlx::query_scalar(&format!(
            "SELECT count(*) FROM {schema}.opportunity WHERE pipeline_stage_id = $1"
        ))
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        let mut moved = Vec::new();
        if deals > 0 {
            let target = move_to.filter(|target| *target != id).ok_or_else(|| {
                CrmError::Conflict(format!("Choose a stage for its {deals} opportunities"))
            })?;
            let known: bool = sqlx::query_scalar(&format!(
                "SELECT EXISTS (SELECT 1 FROM {schema}.\"crm$pipeline_stage\" WHERE id = $1 AND pipeline_id = $2)"
            ))
            .bind(target)
            .bind(pipeline)
            .fetch_one(&mut *tx)
            .await?;
            if !known {
                return Err(invalid("Choose a stage of the same pipeline"));
            }
            moved = sqlx::query_scalar::<_, Option<Uuid>>(&format!(
                "UPDATE {schema}.opportunity SET pipeline_stage_id = $2, updated_at = now()
                  WHERE pipeline_stage_id = $1 RETURNING CASE WHEN deleted_at IS NULL THEN id END"
            ))
            .bind(id)
            .bind(target)
            .fetch_all(&mut *tx)
            .await?
            .into_iter()
            .flatten()
            .collect::<Vec<Uuid>>();
        }
        sqlx::query(&format!(
            "DELETE FROM {schema}.\"crm$pipeline_stage\" WHERE id = $1"
        ))
        .bind(id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(moved)
    }

    /// Stages with counts, totals per currency and their first cards.
    pub async fn pipeline_board(
        &self,
        workspace_id: Uuid,
        id: Uuid,
        query: &BoardQuery,
    ) -> anyhow::Result<Value> {
        let schema = Self::schema(workspace_id)?;
        let filter = "o.deleted_at IS NULL AND ($2::uuid IS NULL OR o.owner_id = $2)
                      AND ($3::text IS NULL OR o.name ILIKE $3
                           OR EXISTS (SELECT 1 FROM {s}.company c WHERE c.id = o.company_id AND c.name ILIKE $3))"
            .replace("{s}", &schema);
        let overdue = super::field::linked(&schema, "task", "opportunity", "o.id");
        let stages: Vec<Value> = sqlx::query_scalar(&format!(
            "SELECT jsonb_build_object('id', s.id, 'name', s.name, 'kind', s.kind, 'probability', s.probability,
                    'requiredFields', s.required_fields,
                    'count', (SELECT count(*) FROM {schema}.opportunity o WHERE o.pipeline_stage_id = s.id AND {filter}),
                    'totals', (SELECT COALESCE(jsonb_agg(jsonb_build_object('currencyCode', c, 'amountMicros', m,
                                        'weightedMicros', round(m * s.probability / 100.0)) ORDER BY m DESC), '[]'::jsonb)
                                 FROM (SELECT o.amount->>'currencyCode' AS c, sum((o.amount->>'amountMicros')::numeric) AS m
                                         FROM {schema}.opportunity o
                                        WHERE o.pipeline_stage_id = s.id AND o.amount->>'amountMicros' IS NOT NULL AND {filter}
                                        GROUP BY 1) t),
                    'cards', (SELECT COALESCE(jsonb_agg(card ORDER BY position, created_at, id), '[]'::jsonb) FROM (
                        SELECT o.position, o.created_at, o.id, jsonb_build_object(
                                'id', o.id, 'title', {title}, 'amount', o.amount, 'closeDate', o.close_date,
                                'ownerId', o.owner_id, 'companyId', o.company_id,
                                'ownerName', (SELECT u.email FROM core.workspace_members m JOIN core.users u ON u.id = m.user_id WHERE m.id = o.owner_id),
                                'companyName', (SELECT c.name FROM {schema}.company c WHERE c.id = o.company_id AND c.deleted_at IS NULL),
                                'stageEnteredAt', o.stage_entered_at,
                                'overdueTasks', (SELECT count(*) FROM {schema}.task r WHERE r.deleted_at IS NULL
                                                  AND r.status IS DISTINCT FROM 'DONE' AND r.due_at < now() AND {overdue})) AS card
                          FROM {schema}.opportunity o WHERE o.pipeline_stage_id = s.id AND {filter}
                         ORDER BY o.position, o.created_at, o.id LIMIT $4) cards))
               FROM {schema}.\"crm$pipeline_stage\" s WHERE s.pipeline_id = $1 ORDER BY s.position, s.created_at",
            title = title_sql("opportunity", "o"),
        ))
        .bind(id)
        .bind(query.owner_id)
        .bind(query.search.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(|s| format!("%{}%", escape_like(s))))
        .bind(query.limit.clamp(1, 500))
        .fetch_all(&self.pool)
        .await?;
        if stages.is_empty() {
            return Err(not_found("No such pipeline"));
        }
        Ok(json!({"stages": stages}))
    }

    /// Move a deal, setting fields on the way. Returns whether its stage
    /// changed, and the name of the stage it left.
    pub async fn move_opportunity(
        &self,
        workspace_id: Uuid,
        id: Uuid,
        input: &MoveInput,
    ) -> anyhow::Result<(bool, Option<String>)> {
        let schema = Self::schema(workspace_id)?;
        let fields = self.crm_fields(workspace_id, "opportunity").await?;
        let values = assignments(&fields, &input.fields, false)?;
        self.check_assignments(workspace_id, &values).await?;
        let mut tx = self.pool.begin().await?;
        let before: Option<(Option<Uuid>, Option<String>)> = sqlx::query_as(&format!(
            "SELECT o.pipeline_stage_id, (SELECT name FROM {schema}.\"crm$pipeline_stage\" s WHERE s.id = o.pipeline_stage_id)
               FROM {schema}.opportunity o WHERE o.id = $1 AND o.deleted_at IS NULL FOR UPDATE"
        ))
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        let (old, old_name) = before.ok_or_else(|| not_found("Opportunity not found"))?;
        if !input.fields.is_empty() {
            write(&mut tx, &schema, "opportunity", Some(id), &values).await?;
        }
        place(
            &mut tx,
            &schema,
            id,
            input.stage_id,
            input.before_id,
            Some(&fields),
        )
        .await?;
        tx.commit().await?;
        Ok((old != Some(input.stage_id), old_name))
    }

    pub async fn stage_history(&self, workspace_id: Uuid, id: Uuid) -> anyhow::Result<Vec<Value>> {
        let schema = Self::schema(workspace_id)?;
        let mut items: Vec<Value> = sqlx::query_scalar(&format!(
            "SELECT jsonb_build_object('id', id, 'from', from_name, 'to', to_name, 'fromStageId', from_stage_id,
                    'toStageId', to_stage_id, 'amount', amount, 'secondsInPrevious', seconds_in_previous,
                    'actor', actor, 'changedAt', changed_at)
               FROM {schema}.\"crm$stage_history\" WHERE opportunity_id = $1 ORDER BY changed_at DESC, id LIMIT 200"
        ))
        .bind(id)
        .fetch_all(&self.pool)
        .await?;
        self.name_actors(workspace_id, &mut items).await?;
        Ok(items)
    }
}

async fn insert_stage(
    tx: &mut Transaction<'_, Postgres>,
    schema: &str,
    pipeline: Uuid,
    input: &StageInput,
) -> anyhow::Result<Uuid> {
    let kind = input.kind.unwrap_or(StageKind::Open);
    let probability = input.probability.unwrap_or(match kind {
        StageKind::Open => 10,
        StageKind::Won => 100,
        StageKind::Lost => 0,
    });
    check_stage(probability, &input.required_fields)?;
    Ok(sqlx::query_scalar(&format!(
        "INSERT INTO {schema}.\"crm$pipeline_stage\" (pipeline_id, name, position, probability, kind, legacy_stage, required_fields)
         SELECT $1, $2, COALESCE(max(position) + 1, 0), $3, $4, CASE WHEN $4 = 'WON' THEN 'CUSTOMER' END, $5
           FROM {schema}.\"crm$pipeline_stage\" WHERE pipeline_id = $1 RETURNING id"
    ))
    .bind(pipeline)
    .bind(name(&input.name)?)
    .bind(probability)
    .bind(kind.as_str())
    .bind(&input.required_fields)
    .fetch_one(&mut **tx)
    .await?)
}
