//! The record timeline: logged calls, meetings, emails and external events,
//! record changes written by triggers, and linked notes and tasks.

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use super::{invalid, not_found};
use crate::Db;

/// Kinds a client may write. Other kinds come from triggers.
pub const WRITABLE_KINDS: &[&str] = &["CALL", "MEETING", "EMAIL", "MESSAGE", "EVENT"];
const MAX_TEXT: usize = 100_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecordRef {
    pub object: String,
    pub id: Uuid,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActivityInput {
    pub kind: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub occurred_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub ends_at: Option<DateTime<Utc>>,
    /// Name of the system an API client reports for. Ignored for users.
    #[serde(default)]
    pub source: Option<String>,
    /// The event's id there: sending it again updates the same entry.
    #[serde(default)]
    pub external_id: Option<String>,
    #[serde(default)]
    pub properties: Option<Map<String, Value>>,
    pub targets: Vec<RecordRef>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActivityPatch {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub occurred_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub ends_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Default, Clone)]
pub struct TimelineQuery {
    pub target: Option<RecordRef>,
    /// Empty means every kind.
    pub kinds: Vec<String>,
    pub source: Option<String>,
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    /// Entries after this one, in descending order.
    pub cursor: Option<(DateTime<Utc>, Uuid)>,
    pub ascending: bool,
    pub limit: i64,
}

fn check(title: Option<&str>, body: Option<&str>) -> anyhow::Result<()> {
    if title.is_some_and(|t| t.chars().count() > 500) {
        return Err(invalid("title must be at most 500 characters"));
    }
    if body.is_some_and(|b| b.len() > MAX_TEXT) {
        return Err(invalid("body is too long"));
    }
    Ok(())
}

fn check_span(start: DateTime<Utc>, end: Option<DateTime<Utc>>) -> anyhow::Result<()> {
    if end.is_some_and(|end| end < start) {
        return Err(invalid("endsAt is before occurredAt"));
    }
    Ok(())
}

impl Db {
    /// Entries newest first (or oldest first with `ascending`). Each has its
    /// source, time, actor, kind and the records it is linked to.
    pub async fn timeline(
        &self,
        workspace_id: Uuid,
        query: &TimelineQuery,
    ) -> anyhow::Result<Vec<Value>> {
        let schema = Self::schema(workspace_id)?;
        let (object, id) = match &query.target {
            Some(target) => (Some(target.object.as_str()), Some(target.id)),
            None => (None, None),
        };
        // Notes and tasks are records of their own, linked to this one.
        let link = |item: &str| match object {
            Some(object) => format!(
                "AND {}",
                super::field::linked(&schema, item, object, "$2").replace("r.id", "t.id")
            ),
            None => String::new(),
        };
        let targets = |item: &str| {
            format!(
                "(SELECT COALESCE(jsonb_agg(DISTINCT jsonb_build_object('object', v.o, 'id', v.r)), '[]'::jsonb)
                    FROM {schema}.{item}_target x CROSS JOIN LATERAL (VALUES
                        ('person', x.target_person_id), ('company', x.target_company_id),
                        ('opportunity', x.target_opportunity_id)) AS v(o, r)
                   WHERE x.{item}_id = t.id AND x.deleted_at IS NULL AND v.r IS NOT NULL)"
            )
        };
        let (compare, direction) = if query.ascending {
            (">", "ASC")
        } else {
            ("<", "DESC")
        };
        let creator = "CASE WHEN t.created_by->>'source' = 'MANUAL'
                 THEN jsonb_build_object('type', 'USER', 'name', t.created_by->>'name')
                 WHEN t.created_by->>'source' = 'WORKFLOW'
                 THEN jsonb_build_object('type', 'AUTOMATION', 'name', t.created_by->>'name')
                 ELSE jsonb_build_object('type', 'API_KEY', 'name', COALESCE(t.created_by->>'name', 'API')) END";
        let source = "CASE t.created_by->>'source' WHEN 'MANUAL' THEN 'APP' WHEN 'WORKFLOW' THEN 'AUTOMATION' ELSE 'API' END";
        let sql = format!(
            "WITH items AS (
                SELECT a.id, a.occurred_at AS at, a.kind, jsonb_build_object(
                        'title', a.title, 'body', a.body, 'endsAt', a.ends_at, 'source', a.source,
                        'externalId', a.external_id, 'actor', a.actor, 'properties', a.properties,
                        'createdAt', a.created_at,
                        'targets', (SELECT COALESCE(jsonb_agg(jsonb_build_object('object', x.object_name,
                                        'id', x.record_id, 'subject', x.is_subject)), '[]'::jsonb)
                                      FROM {schema}.\"crm$activity_target\" x WHERE x.activity_id = a.id)) AS item
                  FROM {schema}.\"crm$activity\" a
                 WHERE a.deleted_at IS NULL
                   AND EXISTS (SELECT 1 FROM {schema}.\"crm$activity_target\" x WHERE x.activity_id = a.id
                                AND ($1::text IS NULL OR (x.object_name = $1 AND x.record_id = $2)))
                UNION ALL
                SELECT t.id, t.created_at, 'NOTE', jsonb_build_object(
                        'title', t.title, 'body', t.body_v2->>'markdown', 'source', {source},
                        'actor', {creator}, 'properties', '{{}}'::jsonb, 'createdAt', t.created_at,
                        'targets', {note_targets})
                  FROM {schema}.note t WHERE t.deleted_at IS NULL {note_link}
                UNION ALL
                SELECT t.id, t.created_at, 'TASK', jsonb_build_object(
                        'title', t.title, 'body', t.body_v2->>'markdown', 'source', {source},
                        'actor', {creator}, 'createdAt', t.created_at,
                        'properties', jsonb_build_object('status', t.status, 'dueAt', t.due_at,
                                        'priority', t.priority, 'assigneeId', t.assignee_id),
                        'targets', {task_targets})
                  FROM {schema}.task t WHERE t.deleted_at IS NULL {task_link}
             )
             SELECT item || jsonb_build_object('id', id, 'kind', kind, 'occurredAt', at) FROM items
              WHERE (cardinality($3::text[]) = 0 OR kind = ANY($3))
                AND ($4::timestamptz IS NULL OR at >= $4) AND ($5::timestamptz IS NULL OR at < $5)
                AND ($6::timestamptz IS NULL OR (at, id) {compare} ($6, $7))
                AND ($8::text IS NULL OR item->>'source' = $8)
              ORDER BY at {direction}, id {direction} LIMIT $9",
            note_targets = targets("note"),
            task_targets = targets("task"),
            note_link = link("note"),
            task_link = link("task"),
        );
        let mut items: Vec<Value> = sqlx::query_scalar(&sql)
            .bind(object)
            .bind(id)
            .bind(&query.kinds)
            .bind(query.from)
            .bind(query.to)
            .bind(query.cursor.map(|c| c.0))
            .bind(query.cursor.map(|c| c.1))
            .bind(&query.source)
            .bind(query.limit)
            .fetch_all(&self.pool)
            .await?;
        self.name_actors(workspace_id, &mut items).await?;
        self.name_targets(workspace_id, &mut items).await?;
        Ok(items)
    }

    /// Add display names to `targets`, dropping records that are gone.
    async fn name_targets(&self, workspace_id: Uuid, items: &mut [Value]) -> anyhow::Result<()> {
        let reference = |target: &Value| -> Option<(String, Uuid)> {
            Some((
                target.get("object")?.as_str()?.to_string(),
                target.get("id")?.as_str()?.parse().ok()?,
            ))
        };
        let wanted: BTreeSet<(String, Uuid)> = items
            .iter()
            .filter_map(|item| item.get("targets")?.as_array())
            .flatten()
            .filter_map(reference)
            .collect();
        let titles = self.record_titles(workspace_id, &wanted, true).await?;
        for item in items {
            if let Some(targets) = item.get_mut("targets").and_then(Value::as_array_mut) {
                targets.retain_mut(|target| {
                    match reference(target).and_then(|key| titles.get(&key)) {
                        Some(title) => {
                            target["title"] = json!(title);
                            true
                        }
                        None => false,
                    }
                });
            }
        }
        Ok(())
    }

    /// Log an activity. With an `externalId`, repeating it updates the entry
    /// instead of adding another. Returns the id and whether it is new.
    pub async fn create_activity(
        &self,
        workspace_id: Uuid,
        input: &ActivityInput,
        actor: &Value,
        source: &str,
    ) -> anyhow::Result<(Uuid, bool)> {
        if !WRITABLE_KINDS.contains(&input.kind.as_str()) {
            return Err(invalid(format!(
                "kind must be one of {}",
                WRITABLE_KINDS.join(", ")
            )));
        }
        check(input.title.as_deref(), input.body.as_deref())?;
        if input
            .external_id
            .as_deref()
            .is_some_and(|id| id.is_empty() || id.len() > 255)
        {
            return Err(invalid("externalId must be 1-255 characters"));
        }
        if input.targets.is_empty() || input.targets.len() > 50 {
            return Err(invalid("link the activity to 1-50 records"));
        }
        let mut targets = BTreeSet::new();
        for target in &input.targets {
            let object = self.crm_object(workspace_id, &target.object).await?;
            targets.insert((object, target.id));
        }
        if self
            .record_titles(workspace_id, &targets, false)
            .await?
            .len()
            != targets.len()
        {
            return Err(not_found("A linked record does not exist"));
        }
        let occurred_at = input.occurred_at.unwrap_or_else(Utc::now);
        check_span(occurred_at, input.ends_at)?;

        let schema = Self::schema(workspace_id)?;
        let mut tx = self.pool.begin().await?;
        let (id, created): (Uuid, bool) = sqlx::query_as(&format!(
            "INSERT INTO {schema}.\"crm$activity\"
                (kind, title, body, occurred_at, ends_at, source, external_id, actor, properties)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
             ON CONFLICT (source, external_id) WHERE external_id IS NOT NULL DO UPDATE SET
                kind = EXCLUDED.kind, title = EXCLUDED.title, body = EXCLUDED.body,
                occurred_at = EXCLUDED.occurred_at, ends_at = EXCLUDED.ends_at,
                properties = EXCLUDED.properties, updated_at = now()
             RETURNING id, xmax = 0"
        ))
        .bind(&input.kind)
        .bind(&input.title)
        .bind(&input.body)
        .bind(occurred_at)
        .bind(input.ends_at)
        .bind(source)
        .bind(&input.external_id)
        .bind(actor)
        .bind(Value::Object(input.properties.clone().unwrap_or_default()))
        .fetch_one(&mut *tx)
        .await?;
        for (object, record_id) in &targets {
            sqlx::query(&format!(
                "INSERT INTO {schema}.\"crm$activity_target\" (activity_id, object_name, record_id, is_subject)
                 VALUES ($1, $2, $3, true) ON CONFLICT DO NOTHING"
            ))
            .bind(id)
            .bind(object)
            .bind(record_id)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok((id, created))
    }

    /// An activity as `activity.created` carries it. `text`: with its body.
    pub async fn activity_event(
        &self,
        workspace_id: Uuid,
        id: Uuid,
        text: bool,
    ) -> anyhow::Result<Option<Value>> {
        let schema = Self::schema(workspace_id)?;
        type Row = (
            String,
            Option<String>,
            Option<String>,
            String,
            DateTime<Utc>,
            Option<DateTime<Utc>>,
            Option<String>,
            Value,
        );
        let row: Option<Row> = sqlx::query_as(&format!(
            "SELECT a.kind, a.title, CASE WHEN $2 THEN a.body END, a.source, a.occurred_at, a.ends_at,
                    a.properties->>'status',
                    (SELECT COALESCE(jsonb_agg(jsonb_build_object('object', t.object_name, 'id', t.record_id)
                                               ORDER BY t.object_name, t.record_id), '[]'::jsonb)
                       FROM {schema}.\"crm$activity_target\" t WHERE t.activity_id = a.id AND t.is_subject)
               FROM {schema}.\"crm$activity\" a WHERE a.id = $1 AND a.deleted_at IS NULL"
        ))
        .bind(id)
        .bind(text)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(
            |(kind, title, body, source, occurred_at, ends_at, status, targets)| {
                json!({
                    "id": id, "kind": kind, "title": title, "body": body, "source": source,
                    "occurredAt": occurred_at, "endsAt": ends_at, "status": status, "targets": targets,
                })
            },
        ))
    }

    /// Edit a logged activity. Entries written by the system, and entries of
    /// another system, are a record of what happened and cannot be edited.
    pub async fn update_activity(
        &self,
        workspace_id: Uuid,
        id: Uuid,
        patch: &ActivityPatch,
    ) -> anyhow::Result<()> {
        check(patch.title.as_deref(), patch.body.as_deref())?;
        let schema = Self::schema(workspace_id)?;
        let current: Option<(DateTime<Utc>, Option<DateTime<Utc>>)> = sqlx::query_as(&format!(
            "SELECT occurred_at, ends_at FROM {schema}.\"crm$activity\"
              WHERE id = $1 AND deleted_at IS NULL AND kind = ANY($2) AND external_id IS NULL"
        ))
        .bind(id)
        .bind(WRITABLE_KINDS)
        .fetch_optional(&self.pool)
        .await?;
        let (occurred_at, ends_at) = current.ok_or_else(|| not_found("Activity not found"))?;
        let occurred_at = patch.occurred_at.unwrap_or(occurred_at);
        let ends_at = patch.ends_at.or(ends_at);
        check_span(occurred_at, ends_at)?;
        sqlx::query(&format!(
            "UPDATE {schema}.\"crm$activity\" SET title = COALESCE($2, title), body = COALESCE($3, body),
                    occurred_at = $4, ends_at = $5, updated_at = now() WHERE id = $1"
        ))
        .bind(id)
        .bind(&patch.title)
        .bind(&patch.body)
        .bind(occurred_at)
        .bind(ends_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn delete_activity(&self, workspace_id: Uuid, id: Uuid) -> anyhow::Result<()> {
        let schema = Self::schema(workspace_id)?;
        let done = sqlx::query(&format!(
            "UPDATE {schema}.\"crm$activity\" SET deleted_at = now(), updated_at = now()
              WHERE id = $1 AND deleted_at IS NULL AND kind = ANY($2) AND external_id IS NULL"
        ))
        .bind(id)
        .bind(WRITABLE_KINDS)
        .execute(&self.pool)
        .await?;
        if done.rows_affected() == 0 {
            return Err(not_found("Activity not found"));
        }
        Ok(())
    }
}
