//! Calls Voxora-Studio made, on the timelines of the people it called.
//!
//! Voxora-Studio takes its contacts from Squid-CRM, so it names them by id and
//! no phone number is needed. One entry stands for one call; sending a call
//! again updates it. Practice calls are never kept: they would look like
//! contact with somebody nobody called.

use serde::Deserialize;
use serde_json::{json, Map};
use uuid::Uuid;

use super::channel::time;
use super::invalid;
use super::outreach::Ingested;
use crate::Db;

/// A finished call. Unknown keys are ignored, so nothing else is stored.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoxoraCall {
    pub call_id: String,
    #[serde(default)]
    pub person_id: Option<Uuid>,
    #[serde(default)]
    pub lead_id: Option<Uuid>,
    /// `completed`, `busy`, `no_answer`, `canceled` or `failed`.
    pub status: String,
    /// `answered`, `escalated`, `carrier_failure`, ...
    #[serde(default)]
    pub disposition: Option<String>,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub ended_at: Option<String>,
    #[serde(default)]
    pub duration_ms: Option<f64>,
    #[serde(default)]
    pub direction: Option<String>,
    #[serde(default)]
    pub campaign_id: Option<String>,
    #[serde(default)]
    pub simulated: bool,
}

impl Db {
    /// Also returns the timeline entry, if it is new.
    pub async fn ingest_voxora_call(
        &self,
        workspace_id: Uuid,
        call: &VoxoraCall,
    ) -> anyhow::Result<(Ingested, Option<Uuid>)> {
        if call.simulated {
            return Ok((Ingested::Ignored, None));
        }
        let short = |text: &str| !text.trim().is_empty() && text.len() <= 200;
        if !short(&call.call_id) || !short(&call.status) {
            return Err(invalid("callId and status must be 1-200 characters"));
        }
        let (object, record_id) = match (call.person_id, call.lead_id) {
            (Some(id), None) => ("person", id),
            (None, Some(id)) => ("lead", id),
            _ => return Err(invalid("Give either personId or leadId")),
        };
        let at = |name: &str, text: &Option<String>| match text.as_deref() {
            None => Ok(None),
            Some(text) => time(text)
                .map(Some)
                .ok_or_else(|| invalid(format!("{name} is not a time"))),
        };
        let (started, ended) = (
            at("startedAt", &call.started_at)?,
            at("endedAt", &call.ended_at)?,
        );
        let inbound = match call.direction.as_deref() {
            None | Some("outbound") => false,
            Some("inbound") => true,
            Some(_) => return Err(invalid("direction must be inbound or outbound")),
        };
        let mut properties = Map::new();
        properties.insert("callId".into(), json!(call.call_id));
        properties.insert(
            "direction".into(),
            json!(if inbound { "inbound" } else { "outbound" }),
        );
        properties.insert("status".into(), json!(call.status));
        properties.insert("answered".into(), json!(call.status == "completed"));
        for (key, value) in [
            ("disposition", &call.disposition),
            ("campaignId", &call.campaign_id),
        ] {
            if let Some(value) = value.as_deref().filter(|v| short(v)) {
                properties.insert(key.into(), json!(value));
            }
        }
        if let Some(ms) = call
            .duration_ms
            .filter(|ms| (0.0..=864_000_000.0).contains(ms))
        {
            properties.insert(
                "durationSeconds".into(),
                json!((ms / 1000.0).round() as i64),
            );
        }

        let schema = Self::schema(workspace_id)?;
        let has_leads = self.has_leads(workspace_id).await?;
        let mut tx = self.pool.begin().await?;
        // A converted lead is a person now.
        let target: Option<(String, Uuid)> = if object == "person" {
            sqlx::query_as(&format!(
                "SELECT 'person', id FROM {schema}.person WHERE id = $1 AND deleted_at IS NULL"
            ))
            .bind(record_id)
            .fetch_optional(&mut *tx)
            .await?
        } else if has_leads {
            sqlx::query_as(&format!(
                "SELECT CASE WHEN converted_person_id IS NULL THEN 'lead' ELSE 'person' END,
                        COALESCE(converted_person_id, id)
                   FROM {schema}.lead WHERE id = $1 AND deleted_at IS NULL"
            ))
            .bind(record_id)
            .fetch_optional(&mut *tx)
            .await?
        } else {
            None
        };
        // Deleted or erased since: nothing about them is kept.
        let Some((object, record_id)) = target else {
            return Ok((Ingested::Unmatched, None));
        };
        let (id, new): (Uuid, bool) = sqlx::query_as(&format!(
            "INSERT INTO {schema}.\"crm$activity\"
                (kind, title, occurred_at, ends_at, source, external_id, actor, properties)
             VALUES ('CALL', $1, COALESCE($2, $3, now()), CASE WHEN $3 >= $2 THEN $3 END, 'VOXORA', $4,
                     '{{\"type\":\"SYSTEM\",\"id\":null,\"name\":\"Voxora-Studio\"}}', $5)
             ON CONFLICT (source, external_id) WHERE external_id IS NOT NULL DO UPDATE SET
                title = EXCLUDED.title, ends_at = EXCLUDED.ends_at,
                properties = EXCLUDED.properties, updated_at = now()
             RETURNING id, xmax = 0"
        ))
        .bind(if inbound {
            "Incoming call"
        } else {
            "Outgoing call"
        })
        .bind(started)
        .bind(ended)
        .bind(&call.call_id)
        .bind(json!(properties))
        .fetch_one(&mut *tx)
        .await?;
        if new {
            sqlx::query(&format!(
                "INSERT INTO {schema}.\"crm$activity_target\" (activity_id, object_name, record_id, is_subject)
                 VALUES ($1, $2, $3, true)"
            ))
            .bind(id)
            .bind(object)
            .bind(record_id)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(if new {
            (Ingested::Applied, Some(id))
        } else {
            (Ingested::Duplicate, None)
        })
    }
}
