//! Messages PyOutreach sent to people, and their answers, on their timelines.
//!
//! PyReverseETL reads PyOutreach's `/v1/message-outcomes` and posts each event
//! here (docs/pyoutreach-activity.md), as `engagement.event.v1` of
//! schemas/shared or as a row of the older view `crm_messages`. Events may
//! arrive out of order and more than once. One timeline entry stands for one message; its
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
    "received",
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
    /// `in` for what the person wrote, `out` for the rest.
    #[serde(default)]
    pub direction: Option<String>,
    /// `text`, `image`, `template`, ...
    #[serde(default)]
    pub kind: Option<String>,
    /// Who on the team answered.
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub campaign: Option<String>,
    /// Why it was not sent or did not arrive.
    #[serde(default)]
    pub reason: Option<String>,
}

/// `engagement.event.v1`.
#[derive(Debug, Clone, Deserialize)]
pub struct Engagement {
    pub event_id: String,
    pub event_type: String,
    pub occurred_at: DateTime<Utc>,
    pub customer_id: String,
    pub channel: String,
    #[serde(default)]
    pub message_id: Option<Uuid>,
    #[serde(default)]
    pub conversation_id: Option<String>,
    #[serde(default)]
    pub journey_id: Option<String>,
    #[serde(default)]
    pub data: EngagementData,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct EngagementData {
    #[serde(default)]
    pub journey_name: Option<String>,
    #[serde(default)]
    pub template: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub direction: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub campaign: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    /// Why somebody should follow up.
    #[serde(default)]
    pub note: Option<String>,
}

/// What PyOutreach says.
#[derive(Debug, Clone)]
pub enum Told {
    Message(Box<MessageEvent>),
    /// Somebody should talk to this person.
    Handover(Box<Engagement>),
}

impl Told {
    pub fn parse(row: Value) -> Result<Self, String> {
        let wrong = |e: serde_json::Error| e.to_string();
        if row.get("event_type").is_none() {
            return Ok(Told::Message(serde_json::from_value(row).map_err(wrong)?));
        }
        let e: Engagement = serde_json::from_value(row).map_err(wrong)?;
        if e.event_type == "engagement.conversation.handed_over" {
            return Ok(Told::Handover(Box::new(e)));
        }
        // An event of another kind keeps its name, and is ignored later.
        let event_name = match e.event_type.strip_prefix("engagement.") {
            Some("conversation.received") => "message.received".to_string(),
            Some(name) => name.to_string(),
            None => e.event_type,
        };
        let conversation = || e.conversation_id.as_deref()?.parse().ok();
        Ok(Told::Message(Box::new(MessageEvent {
            message_id: match e.message_id.or_else(conversation) {
                Some(id) => id,
                None if event_name.starts_with("message.") => {
                    return Err("message_id is missing".into())
                }
                None => Uuid::nil(),
            },
            event_id: e.event_id,
            event_name,
            occurred_at: e.occurred_at,
            customer_id: e.customer_id,
            channel: Some(e.channel),
            journey_id: e.journey_id,
            journey_name: e.data.journey_name,
            template: e.data.template,
            url: e.data.url,
            direction: e.data.direction,
            kind: e.data.kind,
            author: e.data.author,
            campaign: e.data.campaign,
            reason: e.data.reason,
        })))
    }
}

/// `customer.identity.v1`, or the two ids alone.
#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "Value")]
pub struct ExternalPerson {
    /// The other system's id (a PyCustomerHub profile id).
    pub profile_id: String,
    /// The Squid-CRM person id.
    pub crm_id: String,
}

impl TryFrom<Value> for ExternalPerson {
    type Error = String;

    fn try_from(row: Value) -> Result<Self, String> {
        let text = |v: &Value| v.as_str().map(str::to_string);
        let (profile, crm) = if row["contract"] == "customer.identity" {
            let ours = row["external_references"]
                .as_array()
                .and_then(|all| all.iter().find(|r| r["system"] == "squid-crm"));
            let ours = ours.map(|r| &r["record_id"]).unwrap_or(&Value::Null);
            (text(&row["global_customer_id"]), text(ours))
        } else {
            (text(&row["profile_id"]), text(&row["crm_id"]))
        };
        Ok(Self {
            profile_id: profile.ok_or("profile_id is missing")?,
            crm_id: crm.ok_or("crm_id is missing")?,
        })
    }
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
        "received",
    ]
    .into_iter()
    .find(|verb| has(verb))
    .unwrap_or("sent")
}

impl Db {
    pub async fn ingest_message_event(
        &self,
        workspace_id: Uuid,
        event: &MessageEvent,
    ) -> anyhow::Result<Ingested> {
        let Some(verb) = event
            .event_name
            .strip_prefix("message.")
            .filter(|verb| VERBS.contains(verb))
        else {
            return Ok(Ingested::Ignored);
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
            return Ok(Ingested::Duplicate);
        }
        if events.len() >= MAX_EVENTS {
            // Keep the first of each kind; only a repeat may be dropped.
            if events.iter().any(|e| e["verb"] == verb) {
                return Ok(Ingested::Duplicate);
            }
            events.pop();
        }
        let mut entry = json!({"id": event.event_id, "verb": verb, "at": event.occurred_at});
        if let Some(url) = &event.url {
            entry["url"] = json!(url.chars().take(2000).collect::<String>());
        }
        if let Some(reason) = &event.reason {
            entry["reason"] = json!(reason.chars().take(500).collect::<String>());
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
        let occurred_at = when(&["sent", "received"])
            .into_iter()
            .next()
            .or_else(|| events.first().and_then(time))
            .unwrap_or(event.occurred_at);
        properties["customerId"] = json!(event.customer_id);
        properties["channel"] = json!(channel);
        properties["messageId"] = json!(external_id);
        properties["status"] = json!(status(&events));
        properties["engagedAt"] = json!(when(&["opened", "clicked", "replied", "received"]).last());
        properties["repliedAt"] = json!(when(&["replied", "received"]).last());
        for (key, value) in [
            ("journeyId", &event.journey_id),
            ("journeyName", &event.journey_name),
            ("template", &event.template),
            ("direction", &event.direction),
            ("messageKind", &event.kind),
            ("author", &event.author),
            ("campaign", &event.campaign),
        ] {
            if let Some(value) = value {
                properties[key] = json!(value.chars().take(500).collect::<String>());
            }
        }
        properties["events"] = json!(events);
        let title = properties["template"]
            .as_str()
            .or(properties["campaign"].as_str())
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
            Ingested::Applied
        } else {
            Ingested::Unmatched
        })
    }

    /// A task for whoever should follow up. One conversation has one open
    /// task: asked again, its note and time are brought up to date, and only
    /// after it is done a new one is made.
    pub async fn ingest_handover(
        &self,
        workspace_id: Uuid,
        event: &Engagement,
    ) -> anyhow::Result<Ingested> {
        let conversation = event.conversation_id.as_deref().unwrap_or_default();
        if [&event.event_id, &event.customer_id, conversation]
            .iter()
            .any(|id| id.is_empty() || id.len() > 255)
        {
            return Err(invalid(
                "event_id, customer_id and conversation_id must be 1-255 characters",
            ));
        }
        self.ensure_workspace_task_table(workspace_id).await?;
        self.ensure_workspace_task_target_table(workspace_id)
            .await?;
        let schema = Self::schema(workspace_id)?;
        let external_id = format!("handover:{conversation}");
        let note: String = event
            .data
            .note
            .as_deref()
            .unwrap_or("Asked to speak to someone")
            .chars()
            .take(500)
            .collect();
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(format!("{schema}:{external_id}"))
            .execute(&mut *tx)
            .await?;
        let mut properties: Value = sqlx::query_scalar(&format!(
            "SELECT properties FROM {schema}.\"crm$activity\" WHERE source = 'PYOUTREACH' AND external_id = $1"
        ))
        .bind(&external_id)
        .fetch_optional(&mut *tx)
        .await?
        .unwrap_or_else(|| json!({"events": []}));
        let events = properties["events"].as_array().cloned().unwrap_or_default();
        if events.iter().any(|e| e["id"] == event.event_id.as_str()) {
            return Ok(Ingested::Duplicate);
        }
        // One that is late says nothing new.
        let newest = events
            .iter()
            .filter_map(|e| e["at"].as_str()?.parse::<DateTime<Utc>>().ok())
            .max();
        let late = newest.is_some_and(|at| at > event.occurred_at);
        let task: Option<Uuid> = properties["taskId"].as_str().and_then(|id| id.parse().ok());
        let actor = r#"{"source":"API","workspaceMemberId":null,"name":"PyOutreach","context":{}}"#;
        let title = format!("Follow up: {note}");
        let due = event.occurred_at + chrono::Duration::days(1);
        let open: Option<Uuid> = sqlx::query_scalar(&format!(
            "UPDATE {schema}.task SET title = CASE WHEN $4 THEN title ELSE $2 END,
                    due_at = CASE WHEN $4 THEN due_at ELSE LEAST(due_at, $3) END, updated_at = now()
              WHERE id = $1 AND deleted_at IS NULL AND status IS DISTINCT FROM 'DONE' RETURNING id"
        ))
        .bind(task)
        .bind(&title)
        .bind(due)
        .bind(late)
        .fetch_optional(&mut *tx)
        .await?;
        let task: Uuid = match open {
            Some(id) => id,
            None => {
                sqlx::query_scalar(&format!(
                    "INSERT INTO {schema}.task (position, title, body_v2, due_at, status, created_by, updated_by, search_vector)
                     VALUES (0, $1, '{{\"markdown\":null,\"blocknote\":null}}', $2, 'TODO', $3::jsonb, $3::jsonb, lower($1)) RETURNING id"
                ))
                .bind(&title)
                .bind(due)
                .bind(actor)
                .fetch_one(&mut *tx)
                .await?
            }
        };
        let mut events = events;
        events.push(json!({"id": event.event_id, "verb": "handed_over", "at": event.occurred_at, "reason": note}));
        if events.len() > MAX_EVENTS {
            events.remove(0);
        }
        properties["events"] = json!(events);
        properties["status"] = json!("handed_over");
        properties["channel"] = json!(event.channel);
        properties["customerId"] = json!(event.customer_id);
        properties["conversationId"] = json!(conversation);
        properties["taskId"] = json!(task);
        let id: Uuid = sqlx::query_scalar(&format!(
            "INSERT INTO {schema}.\"crm$activity\"
                (kind, title, occurred_at, source, external_id, actor, properties)
             VALUES ('MESSAGE', $1, $2, 'PYOUTREACH', $3, '{{\"type\":\"SYSTEM\",\"id\":null,\"name\":\"PyOutreach\"}}', $4)
             ON CONFLICT (source, external_id) WHERE external_id IS NOT NULL DO UPDATE SET
                title = CASE WHEN $5 THEN \"crm$activity\".title ELSE EXCLUDED.title END,
                occurred_at = GREATEST(\"crm$activity\".occurred_at, EXCLUDED.occurred_at),
                properties = EXCLUDED.properties, updated_at = now()
             RETURNING id"
        ))
        .bind(&title)
        .bind(event.occurred_at)
        .bind(&external_id)
        .bind(&properties)
        .bind(late)
        .fetch_one(&mut *tx)
        .await?;
        let person: Option<Uuid> = sqlx::query_scalar(&format!(
            "SELECT p.id FROM {schema}.person p
              WHERE p.id::text = $1 OR p.id = (SELECT person_id FROM {schema}.\"crm$external_person\"
                                                WHERE system = 'pycustomerhub' AND external_id = $1) LIMIT 1"
        ))
        .bind(&event.customer_id)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(person) = person {
            sqlx::query(&format!(
                "INSERT INTO {schema}.\"crm$activity_target\" (activity_id, object_name, record_id, is_subject)
                 VALUES ($1, 'person', $2, true) ON CONFLICT DO NOTHING"
            ))
            .bind(id)
            .bind(person)
            .execute(&mut *tx)
            .await?;
            follow_up_is_about(&mut tx, &schema, &event.customer_id, person).await?;
        }
        tx.commit().await?;
        Ok(match person {
            Some(_) => Ingested::Applied,
            None => Ingested::Unmatched,
        })
    }

    /// Store which person a PyCustomerHub profile is, and link the messages
    /// that were waiting for it. Returns false if there is no such person.
    pub async fn link_external_person(
        &self,
        workspace_id: Uuid,
        link: &ExternalPerson,
    ) -> anyhow::Result<bool> {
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
            return Ok(false);
        }
        sqlx::query(&format!(
            "INSERT INTO {schema}.\"crm$activity_target\" (activity_id, object_name, record_id, is_subject)
             SELECT a.id, 'person', $2, true FROM {schema}.\"crm$activity\" a
              WHERE a.source = 'PYOUTREACH' AND a.properties->>'customerId' = $1
                AND NOT EXISTS (SELECT 1 FROM {schema}.\"crm$activity_target\" t WHERE t.activity_id = a.id)
             ON CONFLICT DO NOTHING"
        ))
        .bind(&link.profile_id)
        .bind(person_id)
        .execute(&mut *tx)
        .await?;
        follow_up_is_about(&mut tx, &schema, &link.profile_id, person_id).await?;
        tx.commit().await?;
        Ok(true)
    }
}

/// Puts the tasks made for this customer on the person's page.
async fn follow_up_is_about(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    schema: &str,
    customer: &str,
    person: Uuid,
) -> Result<(), sqlx::Error> {
    let actor = r#"{"source":"API","workspaceMemberId":null,"name":"PyOutreach","context":{}}"#;
    sqlx::query(&format!(
        "INSERT INTO {schema}.task_target (created_by, updated_by, task_id, target_person_id)
         SELECT $3::jsonb, $3::jsonb, t.id, $2 FROM {schema}.\"crm$activity\" a
           JOIN {schema}.task t ON t.id::text = a.properties->>'taskId' AND t.deleted_at IS NULL
          WHERE a.source = 'PYOUTREACH' AND a.properties->>'customerId' = $1
            AND NOT EXISTS (SELECT 1 FROM {schema}.task_target x
                             WHERE x.task_id = t.id AND x.target_person_id = $2 AND x.deleted_at IS NULL)"
    ))
    .bind(customer)
    .bind(person)
    .bind(actor)
    .execute(&mut **tx)
    .await?;
    Ok(())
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
        assert_eq!(status(&events(&["received"])), "received");
    }
}
