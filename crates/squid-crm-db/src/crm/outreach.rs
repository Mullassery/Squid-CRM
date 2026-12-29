//! Messages PyOutreach sent to people, on their timelines.
//!
//! PyReverseETL reads PyOutreach's `analytics_events` and posts each
//! `message.*` row here (docs/pyoutreach-activity.md). Rows may arrive out of
//! order and more than once. One timeline entry stands for one message; its
//! `properties.events` keeps what happened to it.
//!
//! `customer_id` is a Squid-CRM person id when Squid-CRM sends people to
//! PyOutreach directly, and a PyCustomerHub profile id otherwise. The Hub says
//! which person a profile is (`link_external_people`). A message that arrives
//! first is kept without a person and linked when the Hub's answer comes.

use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use super::invalid;
use crate::Db;

const VERBS: &[&str] = &[
    "sent",
    "failed",
    "delivered",
    "displayed",
    "opened",
    "clicked",
    "replied",
    "bounced",
    "complained",
    "unsubscribed",
];
/// Events kept per message. Opens can repeat without end.
const MAX_EVENTS: usize = 200;

#[derive(Debug, Clone, Deserialize)]
pub struct MessageEvent {
    pub event_id: String,
    /// `message.sent`, `message.opened`, ...
    pub event_name: String,
    pub occurred_at: DateTime<Utc>,
    pub customer_id: String,
    pub message_id: Uuid,
    #[serde(default)]
    pub channel: Option<String>,
    #[serde(default)]
    pub journey_id: Option<String>,
    #[serde(default)]
    pub journey_name: Option<String>,
    #[serde(default)]
    pub template: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExternalPerson {
    /// The other system's id (a PyCustomerHub profile id).
    pub profile_id: String,
    /// The Squid-CRM person id.
    pub crm_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ingested {
    Applied,
    Duplicate,
    /// Kept, but no person is known for it yet.
    Unmatched,
    /// Not a message event.
    Ignored,
}

/// The most telling thing that happened, for a one-word status.
fn status(events: &[Value]) -> &'static str {
    let has = |verb: &str| events.iter().any(|e| e["verb"] == verb);
    [
        "complained",
        "unsubscribed",
        "bounced",
        "replied",
        "clicked",
        "opened",
        "displayed",
        "delivered",
        "failed",
        "sent",
    ]
    .into_iter()
    .find(|verb| has(verb))
    .unwrap_or("sent")
}

impl Db {
    /// Also returns the timeline entry, if a person is known for it now and was
    /// not before.
    pub async fn ingest_message_event(
        &self,
        workspace_id: Uuid,
        event: &MessageEvent,
    ) -> anyhow::Result<(Ingested, Option<Uuid>)> {
        let Some(verb) = event
            .event_name
            .strip_prefix("message.")
            .filter(|verb| VERBS.contains(verb))
        else {
            return Ok((Ingested::Ignored, None));
        };
        if event.event_id.is_empty() || event.event_id.len() > 255 || event.customer_id.len() > 255
        {
            return Err(invalid("event_id and customer_id must be 1-255 characters"));
        }
        let schema = Self::schema(workspace_id)?;
        let channel = event.channel.as_deref().unwrap_or("email");
        let external_id = event.message_id.to_string();
        let mut tx = self.pool.begin().await?;
        // Events of one message arrive in parallel.
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(format!("{schema}:{external_id}"))
            .execute(&mut *tx)
            .await?;
        let current: Option<(Uuid, Value)> = sqlx::query_as(&format!(
            "SELECT id, properties FROM {schema}.\"crm$activity\"
              WHERE source = 'PYOUTREACH' AND external_id = $1"
        ))
        .bind(&external_id)
        .fetch_optional(&mut *tx)
        .await?;

        let mut properties = current.as_ref().map_or_else(|| json!({}), |c| c.1.clone());
        let mut events: Vec<Value> = properties["events"].as_array().cloned().unwrap_or_default();
        if events.iter().any(|e| e["id"] == event.event_id.as_str()) {
            return Ok((Ingested::Duplicate, None));
        }
        if events.len() >= MAX_EVENTS {
            // Keep the first of each kind; only a repeat may be dropped.
            if events.iter().any(|e| e["verb"] == verb) {
                return Ok((Ingested::Duplicate, None));
            }
            events.pop();
        }
        let mut entry = json!({"id": event.event_id, "verb": verb, "at": event.occurred_at});
        if let Some(url) = &event.url {
            entry["url"] = json!(url.chars().take(2000).collect::<String>());
        }
        events.push(entry);
        let time = |e: &Value| {
            e["at"]
                .as_str()
                .and_then(|t| t.parse::<DateTime<Utc>>().ok())
        };
        events.sort_by_key(time);
        let when = |wanted: &[&str]| {
            events
                .iter()
                .filter(|e| e["verb"].as_str().is_some_and(|v| wanted.contains(&v)))
                .filter_map(time)
                .collect::<Vec<_>>()
        };
        let occurred_at = when(&["sent"])
            .into_iter()
            .next()
            .or_else(|| events.first().and_then(time))
            .unwrap_or(event.occurred_at);
        properties["customerId"] = json!(event.customer_id);
        properties["channel"] = json!(channel);
        properties["messageId"] = json!(external_id);
        properties["status"] = json!(status(&events));
        properties["engagedAt"] = json!(when(&["opened", "clicked", "replied"]).last());
        for (key, value) in [
            ("journeyId", &event.journey_id),
            ("journeyName", &event.journey_name),
            ("template", &event.template),
        ] {
            if let Some(value) = value {
                properties[key] = json!(value);
            }
        }
        properties["events"] = json!(events);
        let title = properties["template"]
            .as_str()
            .or(properties["journeyName"].as_str())
            .map(str::to_string);
        let kind = if channel == "email" {
            "EMAIL"
        } else {
            "MESSAGE"
        };
        let id: Uuid = sqlx::query_scalar(&format!(
            "INSERT INTO {schema}.\"crm$activity\"
                (kind, title, occurred_at, source, external_id, actor, properties)
             VALUES ($1, $2, $3, 'PYOUTREACH', $4, '{{\"type\":\"SYSTEM\",\"id\":null,\"name\":\"PyOutreach\"}}', $5)
             ON CONFLICT (source, external_id) WHERE external_id IS NOT NULL DO UPDATE SET
                title = EXCLUDED.title, occurred_at = EXCLUDED.occurred_at,
                properties = EXCLUDED.properties, updated_at = now()
             RETURNING id"
        ))
        .bind(kind)
        .bind(title)
        .bind(occurred_at)
        .bind(&external_id)
        .bind(&properties)
        .fetch_one(&mut *tx)
        .await?;
        let waiting: bool = sqlx::query_scalar(&format!(
            "SELECT NOT EXISTS (SELECT 1 FROM {schema}.\"crm$activity_target\" WHERE activity_id = $1)"
        ))
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        // A person id used directly, or the person the Hub named.
        let linked = sqlx::query(&format!(
            "INSERT INTO {schema}.\"crm$activity_target\" (activity_id, object_name, record_id, is_subject)
             SELECT $1, 'person', p.id, true FROM {schema}.person p
              WHERE p.id::text = $2 OR p.id = (SELECT person_id FROM {schema}.\"crm$external_person\"
                                                WHERE system = 'pycustomerhub' AND external_id = $2)
             ON CONFLICT (activity_id, object_name, record_id) DO UPDATE SET is_subject = true"
        ))
        .bind(id)
        .bind(&event.customer_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        tx.commit().await?;
        Ok(if linked > 0 {
            (Ingested::Applied, waiting.then_some(id))
        } else {
            (Ingested::Unmatched, None)
        })
    }

    /// Store which person a PyCustomerHub profile is, and link the messages
    /// that were waiting for it. Returns those, or None if there is no such person.
    pub async fn link_external_person(
        &self,
        workspace_id: Uuid,
        link: &ExternalPerson,
    ) -> anyhow::Result<Option<Vec<Uuid>>> {
        let Ok(person_id) = link.crm_id.parse::<Uuid>() else {
            return Err(invalid("crm_id must be a person id"));
        };
        if link.profile_id.is_empty() || link.profile_id.len() > 255 {
            return Err(invalid("profile_id must be 1-255 characters"));
        }
        let schema = Self::schema(workspace_id)?;
        let mut tx = self.pool.begin().await?;
        let stored = sqlx::query(&format!(
            "INSERT INTO {schema}.\"crm$external_person\" (system, external_id, person_id)
             SELECT 'pycustomerhub', $1, id FROM {schema}.person WHERE id = $2
             ON CONFLICT (system, external_id) DO UPDATE SET person_id = EXCLUDED.person_id, updated_at = now()"
        ))
        .bind(&link.profile_id)
        .bind(person_id)
        .execute(&mut *tx)
        .await?;
        if stored.rows_affected() == 0 {
            return Ok(None);
        }
        let linked: Vec<Uuid> = sqlx::query_scalar(&format!(
            "INSERT INTO {schema}.\"crm$activity_target\" (activity_id, object_name, record_id, is_subject)
             SELECT a.id, 'person', $2, true FROM {schema}.\"crm$activity\" a
              WHERE a.source = 'PYOUTREACH' AND a.properties->>'customerId' = $1
                AND NOT EXISTS (SELECT 1 FROM {schema}.\"crm$activity_target\" t WHERE t.activity_id = a.id)
             ON CONFLICT DO NOTHING RETURNING activity_id"
        ))
        .bind(&link.profile_id)
        .bind(person_id)
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Some(linked))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_is_the_most_telling_event() {
        let events = |verbs: &[&str]| verbs.iter().map(|v| json!({"verb": v})).collect::<Vec<_>>();
        assert_eq!(status(&events(&["sent", "opened", "delivered"])), "opened");
        assert_eq!(
            status(&events(&["clicked", "unsubscribed"])),
            "unsubscribed"
        );
        assert_eq!(status(&events(&["sent"])), "sent");
    }
}
