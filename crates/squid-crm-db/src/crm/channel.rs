//! Calls and messages reported by a phone or messaging provider.
//!
//! A connection says where each value is in the provider's report. The report
//! is logged on the people and leads with that number. Providers report one
//! call several times (ringing, answered, recorded); the provider's id keeps
//! those in one timeline entry. Reports nobody matches are counted, not kept.

use std::collections::BTreeMap;

use chrono::{DateTime, NaiveDateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sqlx::Row;
use uuid::Uuid;

use super::record::{assignments, write};
use super::{invalid, not_found};
use crate::{actor, Db, ErasedSubject};

/// Values a connection can read from a report.
pub const CHANNEL_FIELDS: &[&str] = &[
    "externalId",
    "direction",
    "from",
    "to",
    "startedAt",
    "duration",
    "status",
    "recordingUrl",
    "body",
    "agentEmail",
];
const MAX_CONNECTIONS: i64 = 50;
/// Records one number can belong to before it is just a shared line.
const MAX_MATCHES: i64 = 5;
/// Digits compared from the end, so that a country code may be missing.
const SAME_DIGITS: usize = 10;
const MIN_DIGITS: usize = 7;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChannelInput {
    pub name: String,
    /// `CALL` or `MESSAGE`.
    pub kind: String,
    /// Name of a value, or a JSON pointer such as `/call/from`, by field.
    pub mapping: BTreeMap<String, String>,
    /// Make a lead of an unknown number that called or wrote.
    #[serde(default)]
    pub create_leads: bool,
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone)]
pub struct Channel {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub name: String,
    pub token_hash: String,
    kind: String,
    mapping: BTreeMap<String, String>,
    create_leads: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reported {
    /// People and leads it was logged on.
    pub matched: usize,
    pub lead_created: Option<Uuid>,
    /// The timeline entry, if this was the first report about it.
    pub logged: Option<Uuid>,
}

#[derive(Debug, PartialEq)]
struct Report {
    external_id: String,
    inbound: bool,
    /// The number of the person, not ours.
    number: String,
    started_at: Option<DateTime<Utc>>,
    body: Option<String>,
    agent_email: Option<String>,
    properties: Map<String, Value>,
}

const CHANNEL: &str = "jsonb_build_object('id', c.id, 'name', c.name, 'kind', c.kind, 'mapping', c.mapping,
        'createLeads', c.create_leads, 'enabled', c.enabled, 'received', c.received, 'unmatched', c.unmatched,
        'lastEventAt', c.last_event_at, 'lastError', c.last_error, 'createdAt', c.created_at)";

fn digits(text: &str) -> String {
    text.chars().filter(char::is_ascii_digit).collect()
}

pub(super) fn time(text: &str) -> Option<DateTime<Utc>> {
    let text = text.trim();
    if let Ok(number) = text.parse::<i64>() {
        return if number > 100_000_000_000 {
            DateTime::from_timestamp_millis(number)
        } else {
            DateTime::from_timestamp(number, 0)
        };
    }
    DateTime::parse_from_rfc3339(text)
        .or_else(|_| DateTime::parse_from_rfc2822(text))
        .map(|t| t.with_timezone(&Utc))
        .ok()
        // Without a zone it is taken as UTC.
        .or_else(|| {
            NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S")
                .ok()
                .map(|t| t.and_utc())
        })
}

/// Statuses after which nothing more happens to a call or message.
fn is_final(status: &str) -> bool {
    matches!(
        status.to_lowercase().as_str(),
        "completed"
            | "busy"
            | "failed"
            | "no-answer"
            | "canceled"
            | "cancelled"
            | "missed"
            | "delivered"
            | "read"
            | "undelivered"
            | "received"
    )
}

fn read_report(mapping: &BTreeMap<String, String>, report: &Value) -> anyhow::Result<Report> {
    let get = |field: &str| -> Option<String> {
        let path = mapping.get(field)?;
        let value = if path.starts_with('/') {
            report.pointer(path)?
        } else {
            report.get(path)?
        };
        let text = match value {
            Value::String(text) => text.trim().to_string(),
            Value::Number(number) => number.to_string(),
            _ => return None,
        };
        (!text.is_empty()).then_some(text)
    };
    let need =
        |field: &str| get(field).ok_or_else(|| invalid(format!("The report has no {field}")));
    let external_id = need("externalId")?;
    if external_id.len() > 200 {
        return Err(invalid("externalId is too long"));
    }
    let inbound = match get("direction") {
        None => true,
        Some(text) => {
            let text = text.to_lowercase();
            if text.starts_with("in") {
                true
            } else if text.starts_with("out") {
                false
            } else {
                return Err(invalid("direction must start with \"in\" or \"out\""));
            }
        }
    };
    let number = need(if inbound { "from" } else { "to" })?;
    if digits(&number).len() < MIN_DIGITS || number.len() > 60 {
        return Err(invalid("The number is hidden or not a phone number"));
    }
    let mut properties = Map::new();
    properties.insert(
        "direction".into(),
        json!(if inbound { "inbound" } else { "outbound" }),
    );
    for field in ["from", "to", "status"] {
        if let Some(text) = get(field) {
            properties.insert(
                field.into(),
                json!(text.chars().take(200).collect::<String>()),
            );
        }
    }
    if let Some(seconds) = get("duration").and_then(|d| d.parse::<f64>().ok()) {
        if (0.0..=864_000.0).contains(&seconds) {
            properties.insert("durationSeconds".into(), json!(seconds as i64));
        }
    }
    // It becomes a link somebody clicks.
    if let Some(url) = get("recordingUrl").filter(|url| {
        url.len() <= 2000 && (url.starts_with("https://") || url.starts_with("http://"))
    }) {
        properties.insert("recordingUrl".into(), json!(url));
    }
    Ok(Report {
        external_id,
        inbound,
        number,
        started_at: get("startedAt").as_deref().and_then(time),
        body: get("body").map(|b| b.chars().take(20_000).collect()),
        agent_email: get("agentEmail"),
        properties,
    })
}

fn check(input: &ChannelInput) -> anyhow::Result<()> {
    let name = input.name.trim();
    if name.is_empty() || name.chars().count() > 120 {
        return Err(invalid(
            "Give the connection a name of up to 120 characters",
        ));
    }
    if !matches!(input.kind.as_str(), "CALL" | "MESSAGE") {
        return Err(invalid("kind must be CALL or MESSAGE"));
    }
    for (field, path) in &input.mapping {
        if !CHANNEL_FIELDS.contains(&field.as_str()) {
            return Err(invalid(format!("Unknown value: {field}")));
        }
        if path.trim().is_empty() || path.len() > 200 {
            return Err(invalid(format!("Say where {field} is in the report")));
        }
    }
    for field in ["externalId", "from", "to"] {
        if !input.mapping.contains_key(field) {
            return Err(invalid(format!("Say where {field} is in the report")));
        }
    }
    Ok(())
}

impl Db {
    pub async fn list_channels(&self, workspace_id: Uuid) -> anyhow::Result<Vec<Value>> {
        Ok(sqlx::query_scalar(&format!(
            "SELECT {CHANNEL} FROM core.channel_connections c WHERE c.workspace_id = $1 ORDER BY c.created_at"
        ))
        .bind(workspace_id)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn create_channel(
        &self,
        workspace_id: Uuid,
        input: &ChannelInput,
        token_hash: &str,
    ) -> anyhow::Result<Value> {
        check(input)?;
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM core.channel_connections WHERE workspace_id = $1",
        )
        .bind(workspace_id)
        .fetch_one(&self.pool)
        .await?;
        if count >= MAX_CONNECTIONS {
            return Err(invalid(format!(
                "A workspace can have {MAX_CONNECTIONS} connections"
            )));
        }
        Ok(sqlx::query_scalar(&format!(
            "INSERT INTO core.channel_connections AS c
                (workspace_id, name, kind, mapping, create_leads, enabled, token_hash)
             VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING {CHANNEL}"
        ))
        .bind(workspace_id)
        .bind(input.name.trim())
        .bind(&input.kind)
        .bind(serde_json::to_value(&input.mapping)?)
        .bind(input.create_leads)
        .bind(input.enabled)
        .bind(token_hash)
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn update_channel(
        &self,
        workspace_id: Uuid,
        id: Uuid,
        input: &ChannelInput,
    ) -> anyhow::Result<Value> {
        check(input)?;
        sqlx::query_scalar(&format!(
            "UPDATE core.channel_connections AS c SET name = $3, kind = $4, mapping = $5, create_leads = $6,
                    enabled = $7, last_error = NULL, updated_at = now()
              WHERE c.workspace_id = $1 AND c.id = $2 RETURNING {CHANNEL}"
        ))
        .bind(workspace_id)
        .bind(id)
        .bind(input.name.trim())
        .bind(&input.kind)
        .bind(serde_json::to_value(&input.mapping)?)
        .bind(input.create_leads)
        .bind(input.enabled)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| not_found("Connection not found"))
    }

    /// Replace the secret; the old one stops working at once.
    pub async fn rotate_channel(
        &self,
        workspace_id: Uuid,
        id: Uuid,
        token_hash: &str,
    ) -> anyhow::Result<()> {
        let done = sqlx::query(
            "UPDATE core.channel_connections SET token_hash = $3, updated_at = now()
              WHERE workspace_id = $1 AND id = $2",
        )
        .bind(workspace_id)
        .bind(id)
        .bind(token_hash)
        .execute(&self.pool)
        .await?;
        if done.rows_affected() == 0 {
            return Err(not_found("Connection not found"));
        }
        Ok(())
    }

    /// Calls and messages already logged stay.
    pub async fn delete_channel(&self, workspace_id: Uuid, id: Uuid) -> anyhow::Result<()> {
        let done =
            sqlx::query("DELETE FROM core.channel_connections WHERE workspace_id = $1 AND id = $2")
                .bind(workspace_id)
                .bind(id)
                .execute(&self.pool)
                .await?;
        if done.rows_affected() == 0 {
            return Err(not_found("Connection not found"));
        }
        Ok(())
    }

    /// A connection that is turned on, to check its token.
    pub async fn channel(&self, id: Uuid) -> anyhow::Result<Option<Channel>> {
        let row = sqlx::query(
            "SELECT id, workspace_id, name, kind, mapping, create_leads, token_hash
               FROM core.channel_connections WHERE id = $1 AND enabled",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        row.map(|row| {
            Ok(Channel {
                id: row.get("id"),
                workspace_id: row.get("workspace_id"),
                name: row.get("name"),
                kind: row.get("kind"),
                mapping: serde_json::from_value(row.get("mapping"))?,
                create_leads: row.get("create_leads"),
                token_hash: row.get("token_hash"),
            })
        })
        .transpose()
    }

    /// Log a report, and keep count of how reports of this connection went.
    pub async fn report_channel_event(
        &self,
        channel: &Channel,
        report: &Value,
    ) -> anyhow::Result<Reported> {
        let result = actor::automation(None, &[], self.log_report(channel, report)).await;
        let error = match &result {
            Ok(_) => None,
            Err(error) if error.downcast_ref::<super::CrmError>().is_some() => {
                Some(error.to_string())
            }
            Err(_) => Some("Internal error; see the server log".to_string()),
        };
        let unmatched = matches!(&result, Ok(done) if done.matched == 0);
        sqlx::query(
            "UPDATE core.channel_connections SET received = received + 1, unmatched = unmatched + $2::int,
                    last_event_at = now(), last_error = $3 WHERE id = $1",
        )
        .bind(channel.id)
        .bind(i32::from(unmatched))
        .bind(error)
        .execute(&self.pool)
        .await?;
        result
    }

    async fn log_report(&self, channel: &Channel, report: &Value) -> anyhow::Result<Reported> {
        let report = read_report(&channel.mapping, report)?;
        let workspace_id = channel.workspace_id;
        let schema = Self::schema(workspace_id)?;
        let has_leads = self.has_leads(workspace_id).await?;
        let source = format!("CHANNEL:{}", channel.id);
        let agent: Option<Uuid> = match &report.agent_email {
            Some(email) => sqlx::query_scalar(
                "SELECT u.id FROM core.users u JOIN core.workspace_members m ON m.user_id = u.id
                      WHERE m.workspace_id = $1 AND lower(u.email) = lower($2)",
            )
            .bind(workspace_id)
            .bind(email)
            .fetch_optional(&self.pool)
            .await?,
            None => None,
        };
        let by = match agent {
            Some(id) => json!({"type": "USER", "id": id}),
            None => json!({"type": "SYSTEM", "id": null, "name": channel.name}),
        };
        let all = digits(&report.number);
        let tail = all[all.len().saturating_sub(SAME_DIGITS)..].to_string();

        let mut tx = self.pool.begin().await?;
        // Reports of one call arrive in parallel, and so do two calls from
        // one unknown number.
        for key in [
            format!("{schema}:number:{tail}"),
            format!("{source}:{}", report.external_id),
        ] {
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 23))")
                .bind(key)
                .execute(&mut *tx)
                .await?;
        }
        let same = |column: &str| {
            format!("right(regexp_replace(COALESCE({column}, ''), '[^0-9]', '', 'g'), 10) = $1")
        };
        let mut sql = format!(
            "SELECT 'person', id FROM {schema}.person WHERE deleted_at IS NULL AND {}",
            same("phones->>'primaryPhoneNumber'")
        );
        if has_leads {
            // A converted lead is a person now.
            sql.push_str(&format!(
                " UNION ALL SELECT 'lead', id FROM {schema}.lead
                   WHERE deleted_at IS NULL AND converted_at IS NULL AND {}",
                same("phone")
            ));
        }
        let mut targets: Vec<(String, Uuid)> = sqlx::query_as(&format!(
            "SELECT * FROM ({sql}) m(o, id) ORDER BY o, id LIMIT $2"
        ))
        .bind(&tail)
        .bind(MAX_MATCHES + 1)
        .fetch_all(&mut *tx)
        .await?;
        if targets.len() as i64 > MAX_MATCHES {
            return Err(invalid(format!(
                "More than {MAX_MATCHES} records have this number"
            )));
        }
        let mut lead_created = None;
        if targets.is_empty() && has_leads && channel.create_leads && report.inbound {
            let number = report.number.rsplit(':').next().unwrap_or(&report.number);
            let mut values = Map::new();
            values.insert("lastName".into(), json!(number));
            values.insert("phone".into(), json!(number));
            values.insert("leadSource".into(), json!(channel.name));
            let fields = self.crm_fields(workspace_id, "lead").await?;
            let assigned = assignments(&fields, &values, true)?;
            match self.check_assignments(workspace_id, &assigned).await {
                Ok(()) => {
                    lead_created = write(&mut tx, &schema, "lead", None, &assigned).await?;
                    targets.extend(lead_created.map(|id| ("lead".to_string(), id)));
                }
                // Somebody who was erased is not brought back by calling.
                Err(error) if error.downcast_ref::<ErasedSubject>().is_some() => {}
                Err(error) => return Err(error),
            }
        }
        if targets.is_empty() {
            return Ok(Reported::default());
        }
        let current: Option<Value> = sqlx::query_scalar(&format!(
            "SELECT properties FROM {schema}.\"crm$activity\" WHERE source = $1 AND external_id = $2"
        ))
        .bind(&source)
        .bind(&report.external_id)
        .fetch_optional(&mut *tx)
        .await?;
        let mut properties = current
            .and_then(|c| c.as_object().cloned())
            .unwrap_or_default();
        let was_final = properties
            .get("status")
            .and_then(Value::as_str)
            .is_some_and(is_final);
        for (key, value) in report.properties {
            // A late "ringing" does not undo "completed".
            if key == "status" && was_final && !value.as_str().is_some_and(is_final) {
                continue;
            }
            properties.insert(key, value);
        }
        properties.insert("channel".into(), json!(channel.name));
        let title = match (channel.kind.as_str(), report.inbound) {
            ("CALL", true) => "Incoming call",
            ("CALL", false) => "Outgoing call",
            (_, true) => "Message received",
            (_, false) => "Message sent",
        };
        let (id, new): (Uuid, bool) = sqlx::query_as(&format!(
            "INSERT INTO {schema}.\"crm$activity\"
                (kind, title, body, occurred_at, source, external_id, actor, properties)
             VALUES ($1, $2, $3, COALESCE($4, now()), $5, $6, $7, $8)
             ON CONFLICT (source, external_id) WHERE external_id IS NOT NULL DO UPDATE SET
                body = COALESCE(EXCLUDED.body, \"crm$activity\".body),
                occurred_at = LEAST(EXCLUDED.occurred_at, \"crm$activity\".occurred_at),
                actor = CASE WHEN EXCLUDED.actor->>'type' = 'USER' THEN EXCLUDED.actor
                             ELSE \"crm$activity\".actor END,
                properties = EXCLUDED.properties, updated_at = now()
             RETURNING id, xmax = 0"
        ))
        .bind(&channel.kind)
        .bind(title)
        .bind(&report.body)
        .bind(report.started_at)
        .bind(&source)
        .bind(&report.external_id)
        .bind(&by)
        .bind(Value::Object(properties))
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
        Ok(Reported {
            matched: targets.len(),
            lead_created,
            logged: new.then_some(id),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn twilio() -> BTreeMap<String, String> {
        [
            ("externalId", "CallSid"),
            ("direction", "Direction"),
            ("from", "From"),
            ("to", "To"),
            ("startedAt", "Timestamp"),
            ("duration", "CallDuration"),
            ("status", "CallStatus"),
            ("recordingUrl", "RecordingUrl"),
        ]
        .into_iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
    }

    #[test]
    fn reads_an_outgoing_call() {
        let report = read_report(
            &twilio(),
            &json!({"CallSid": "CA1", "Direction": "outbound-dial", "From": "+14155550100", "To": "+919812345678",
                    "Timestamp": "Tue, 01 Jul 2025 10:00:00 +0000", "CallDuration": "42", "CallStatus": "completed",
                    "RecordingUrl": "javascript:alert(1)"}),
        )
        .unwrap();
        assert!(!report.inbound);
        assert_eq!(report.number, "+919812345678");
        assert_eq!(report.properties["durationSeconds"], 42);
        assert!(!report.properties.contains_key("recordingUrl"));
        assert_eq!(
            report.started_at.unwrap().to_rfc3339(),
            "2025-07-01T10:00:00+00:00"
        );
    }

    #[test]
    fn reads_nested_reports_and_numbers() {
        let mapping = BTreeMap::from([
            ("externalId".to_string(), "/call/id".to_string()),
            ("from".to_string(), "/call/from".to_string()),
            ("to".to_string(), "/call/to".to_string()),
        ]);
        let report = read_report(
            &mapping,
            &json!({"call": {"id": 7, "from": "whatsapp:+44 20 7946 0958", "to": "x"}}),
        )
        .unwrap();
        assert!(report.inbound);
        assert_eq!(report.external_id, "7");
        assert_eq!(digits(&report.number), "442079460958");
    }

    #[test]
    fn hidden_numbers_and_missing_ids_are_refused() {
        for bad in [
            json!({"From": "+14155550100", "To": "+14155550101"}),
            json!({"CallSid": "CA1", "From": "anonymous", "To": "+14155550101"}),
            json!({"CallSid": "CA1", "From": "+14155550100", "Direction": "sideways"}),
        ] {
            assert!(read_report(&twilio(), &bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn times_in_the_usual_forms() {
        let wanted = "2025-07-01T10:00:00+00:00";
        for text in [
            "2025-07-01T10:00:00Z",
            "2025-07-01T15:30:00+05:30",
            "2025-07-01 10:00:00",
            "1751364000",
            "1751364000000",
        ] {
            assert_eq!(time(text).unwrap().to_rfc3339(), wanted, "{text}");
        }
        assert!(time("yesterday").is_none());
    }
}
