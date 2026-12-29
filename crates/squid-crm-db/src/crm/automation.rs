//! Automation rules: when something happens to a record, and it matches a
//! filter, do something to it.
//!
//! Triggers queue events in the transaction of the change
//! (`core/0020_automation.sql`). `expand_automation_events` turns each into a
//! run per matching rule, `run_automations` carries runs out. Both claim rows
//! with SKIP LOCKED, so several servers can work the same queue. Every
//! finished action is recorded, and a retry goes on after it; a server that
//! dies between doing and recording one action does that action again.
//!
//! A rule's own changes can set off other rules. `chain` carries the rules
//! that led to a change: a rule never reacts to a change it caused, and a
//! chain ends after `MAX_CHAIN` rules.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sqlx::{Postgres, QueryBuilder, Row};
use uuid::Uuid;

use super::activity::RecordRef;
use super::field::{Field, Store};
use super::pipeline::MoveInput;
use super::query::{find, push_filter, Filter, Viewer};
use super::record::assignments;
use super::{invalid, not_found, CrmError};
use crate::{actor, quote_identifier, Db};

const MAX_RULES: i64 = 100;
const MAX_ACTIONS: usize = 10;
const MAX_CHAIN: usize = 5;
const MAX_ATTEMPTS: i32 = 4;
/// Records one scheduled run takes on; the rest follow at the next run.
const MAX_SCHEDULED: i64 = 1000;

/// Columns the CRM keeps by itself. A rule for "any change" ignores them.
const KEPT: &[&str] = &[
    "score",
    "score_reasons",
    "assigned_at",
    "respond_by",
    "first_response_at",
    "response_missed_at",
    "response_misses",
    "closed_at",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Every {
    Hour,
    Day,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Trigger {
    Created {},
    /// Any of `fields` changed; empty means any field.
    Updated {
        #[serde(default)]
        fields: Vec<String>,
    },
    StageChanged {
        #[serde(default)]
        stage_id: Option<Uuid>,
    },
    /// A call, meeting, email, message or event was logged.
    ActivityLogged {
        #[serde(default)]
        kinds: Vec<String>,
    },
    /// Nobody contacted a lead before its deadline.
    ResponseOverdue {},
    Schedule {
        every: Every,
        /// `HH:MM`, for `day`.
        #[serde(default)]
        at: Option<String>,
        #[serde(default)]
        time_zone: Option<String>,
        /// Days before the rule may take the same record again; never if absent.
        #[serde(default)]
        repeat_after_days: Option<i32>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Strategy {
    /// Whoever waited longest.
    RoundRobin,
    /// Whoever owns the fewest open records.
    LeastLoaded,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Action {
    UpdateFields {
        values: Map<String, Value>,
    },
    Assign {
        members: Vec<Uuid>,
        strategy: Strategy,
        /// Give it to somebody else even if it has an owner.
        #[serde(default)]
        reassign: bool,
        /// Leads only: when somebody must have been in touch.
        #[serde(default)]
        respond_within_minutes: Option<i32>,
    },
    CreateTask {
        /// `{record}` stands for the record's name.
        title: String,
        #[serde(default)]
        body: Option<String>,
        #[serde(default)]
        due_in_days: Option<i32>,
        #[serde(default)]
        priority: Option<String>,
        /// A member; the record's owner if absent.
        #[serde(default)]
        assignee_id: Option<Uuid>,
    },
    MoveStage {
        stage_id: Uuid,
    },
    /// Send the record to a webhook of this workspace, signed and logged like
    /// its other deliveries.
    SendWebhook {
        webhook_id: Uuid,
    },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuleInput {
    pub name: String,
    pub object: String,
    pub trigger: Trigger,
    #[serde(default)]
    pub filter: Option<Filter>,
    pub actions: Vec<Action>,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub stop_after: bool,
}

fn yes() -> bool {
    true
}

/// A record a rule changed, for webhooks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub workspace_id: Uuid,
    pub object: String,
    pub id: Uuid,
    /// `created` or `updated`.
    pub action: &'static str,
}

struct Rule {
    id: Uuid,
    name: String,
    trigger: Trigger,
    filter: Option<Filter>,
    actions: Vec<Action>,
    stop_after: bool,
}

struct Run {
    id: Uuid,
    workspace_id: Uuid,
    rule_id: Uuid,
    object: String,
    record_id: Uuid,
    chain: Vec<Uuid>,
    done: usize,
    attempts: i32,
}

/// Columns a field reads, to tell whether a change touched it.
fn column(field: &Field) -> Option<&str> {
    match field.key.as_str() {
        "stageId" => return Some("pipeline_stage_id"),
        "pipelineId" => return Some("pipeline_id"),
        "score" => return Some("score"),
        "firstResponseAt" => return Some("first_response_at"),
        _ => {}
    }
    match field.store.as_ref()? {
        Store::Column(column, _) => Some(column),
        Store::Required(column) | Store::Key(column, _, _) => Some(column),
    }
}

/// Field that holds the owner of a record.
fn owner_field(object: &str) -> Option<(&'static str, &'static str)> {
    match object {
        "lead" | "opportunity" => Some(("ownerId", "owner_id")),
        "company" => Some(("accountOwnerId", "account_owner_id")),
        _ => None,
    }
}

impl Trigger {
    fn fires(&self, fields: &[Field], event: &str, changed: &[String]) -> bool {
        let has = |column: &str| changed.iter().any(|c| c == column);
        match self {
            Trigger::Created {} => event == "created",
            Trigger::Updated { fields: keys } => {
                event == "updated"
                    && if keys.is_empty() {
                        changed.iter().any(|c| !KEPT.contains(&c.as_str()))
                    } else {
                        keys.iter()
                            .filter_map(|key| column(find(fields, key).ok()?))
                            .any(has)
                    }
            }
            Trigger::StageChanged { .. } => event == "updated" && has("pipeline_stage_id"),
            Trigger::ActivityLogged { kinds } => {
                event == "activity" && (kinds.is_empty() || kinds.iter().any(|k| has(k)))
            }
            // The count goes up only when a deadline passes.
            Trigger::ResponseOverdue {} => event == "updated" && has("response_misses"),
            Trigger::Schedule { .. } => false,
        }
    }

    fn time_zone(&self) -> &str {
        match self {
            Trigger::Schedule {
                time_zone: Some(zone),
                ..
            } => zone,
            _ => "UTC",
        }
    }
}

/// `09:30` as it is, anything else is refused.
fn clock(text: &str) -> anyhow::Result<&str> {
    let ok = text.len() == 5
        && text
            .split_once(':')
            .is_some_and(|(h, m)| match (h.parse::<u8>(), m.parse::<u8>()) {
                (Ok(h), Ok(m)) => {
                    h < 24 && m < 60 && text.bytes().filter(u8::is_ascii_digit).count() == 4
                }
                _ => false,
            });
    if ok {
        Ok(text)
    } else {
        Err(invalid("at must be a time like 09:30"))
    }
}

const RULE: &str = "jsonb_build_object('id', r.id, 'name', r.name, 'object', r.object_name, 'trigger', r.trigger,
        'filter', r.filter, 'actions', r.actions, 'enabled', r.enabled, 'stopAfter', r.stop_after,
        'position', r.position, 'nextRunAt', r.next_run_at, 'createdAt', r.created_at, 'updatedAt', r.updated_at,
        'succeeded', (SELECT count(*) FROM core.automation_runs x WHERE x.rule_id = r.id AND x.state = 'succeeded'),
        'failed', (SELECT count(*) FROM core.automation_runs x WHERE x.rule_id = r.id AND x.state = 'failed'),
        'lastRunAt', (SELECT max(x.completed_at) FROM core.automation_runs x WHERE x.rule_id = r.id))";

impl Db {
    // ----- rules -------------------------------------------------------------

    pub async fn list_automations(&self, workspace_id: Uuid) -> anyhow::Result<Vec<Value>> {
        Ok(sqlx::query_scalar(&format!(
            "SELECT {RULE} FROM core.automation_rules r WHERE r.workspace_id = $1
              ORDER BY r.object_name, r.position, r.created_at"
        ))
        .bind(workspace_id)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn get_automation(&self, workspace_id: Uuid, id: Uuid) -> anyhow::Result<Value> {
        sqlx::query_scalar(&format!(
            "SELECT {RULE} FROM core.automation_rules r WHERE r.workspace_id = $1 AND r.id = $2"
        ))
        .bind(workspace_id)
        .bind(id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| not_found("Rule not found"))
    }

    /// Create a rule (`id` None) or replace one.
    pub async fn save_automation(
        &self,
        workspace_id: Uuid,
        id: Option<Uuid>,
        input: &RuleInput,
    ) -> anyhow::Result<Value> {
        let object = self.check_rule(workspace_id, input).await?;
        let next = match (&input.trigger, input.enabled) {
            (Trigger::Schedule { .. }, true) => Some(self.next_run(&input.trigger).await?),
            _ => None,
        };
        let mut tx = self.pool.begin().await?;
        let id: Uuid = match id {
            Some(id) => sqlx::query_scalar(
                "UPDATE core.automation_rules SET name = $3, object_name = $4, trigger = $5, filter = $6,
                        actions = $7, enabled = $8, stop_after = $9, next_run_at = $10, updated_at = now()
                  WHERE workspace_id = $1 AND id = $2 RETURNING id",
            )
            .bind(workspace_id)
            .bind(id),
            None => {
                // Counting and inserting must not race.
                sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 20))")
                    .bind(workspace_id.to_string())
                    .execute(&mut *tx)
                    .await?;
                let count: i64 = sqlx::query_scalar(
                    "SELECT count(*) FROM core.automation_rules WHERE workspace_id = $1",
                )
                .bind(workspace_id)
                .fetch_one(&mut *tx)
                .await?;
                if count >= MAX_RULES {
                    return Err(invalid(format!("A workspace can have {MAX_RULES} rules")));
                }
                sqlx::query_scalar(
                    "INSERT INTO core.automation_rules
                        (workspace_id, id, name, object_name, trigger, filter, actions, enabled, stop_after,
                         next_run_at, position)
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10,
                             (SELECT COALESCE(max(position), -1) + 1 FROM core.automation_rules WHERE workspace_id = $1))
                     RETURNING id",
                )
                .bind(workspace_id)
                .bind(Uuid::new_v4())
            }
        }
        .bind(input.name.trim())
        .bind(&object)
        .bind(serde_json::to_value(&input.trigger)?)
        .bind(input.filter.as_ref().map(serde_json::to_value).transpose()?)
        .bind(serde_json::to_value(&input.actions)?)
        .bind(input.enabled)
        .bind(input.stop_after)
        .bind(next)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| not_found("Rule not found"))?;
        tx.commit().await?;
        self.get_automation(workspace_id, id).await
    }

    pub async fn delete_automation(&self, workspace_id: Uuid, id: Uuid) -> anyhow::Result<()> {
        let done =
            sqlx::query("DELETE FROM core.automation_rules WHERE workspace_id = $1 AND id = $2")
                .bind(workspace_id)
                .bind(id)
                .execute(&self.pool)
                .await?;
        if done.rows_affected() == 0 {
            return Err(not_found("Rule not found"));
        }
        Ok(())
    }

    /// Set the order rules are tried in. Rules not named keep their place
    /// after the named ones.
    pub async fn order_automations(&self, workspace_id: Uuid, ids: &[Uuid]) -> anyhow::Result<()> {
        sqlx::query(
            "UPDATE core.automation_rules r SET position = o.position FROM (
                SELECT x.id, row_number() OVER (ORDER BY array_position($2, x.id) NULLS LAST, x.position,
                                                x.created_at)::int - 1 AS position
                  FROM core.automation_rules x WHERE x.workspace_id = $1) o
              WHERE r.id = o.id",
        )
        .bind(workspace_id)
        .bind(ids)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Latest runs first, with the name of the rule and of the record.
    pub async fn automation_runs(
        &self,
        workspace_id: Uuid,
        rule_id: Option<Uuid>,
        state: Option<&str>,
        limit: i64,
    ) -> anyhow::Result<Vec<Value>> {
        let mut runs: Vec<Value> = sqlx::query_scalar(
            "SELECT jsonb_build_object('id', x.id, 'ruleId', x.rule_id, 'ruleName', r.name, 'object', x.object_name,
                    'recordId', x.record_id, 'event', x.event, 'state', x.state, 'results', x.results,
                    'attempts', x.attempts, 'lastError', x.last_error, 'createdAt', x.created_at,
                    'completedAt', x.completed_at)
               FROM core.automation_runs x JOIN core.automation_rules r ON r.id = x.rule_id
              WHERE x.workspace_id = $1 AND ($2::uuid IS NULL OR x.rule_id = $2) AND ($3::text IS NULL OR x.state = $3)
              ORDER BY x.seq DESC LIMIT $4",
        )
        .bind(workspace_id)
        .bind(rule_id)
        .bind(state)
        .bind(limit.clamp(1, 200))
        .fetch_all(&self.pool)
        .await?;
        let key = |run: &Value| -> Option<(String, Uuid)> {
            Some((
                run["object"].as_str()?.to_string(),
                run["recordId"].as_str()?.parse().ok()?,
            ))
        };
        let wanted: BTreeSet<(String, Uuid)> = runs.iter().filter_map(key).collect();
        let titles = self.record_titles(workspace_id, &wanted, true).await?;
        for run in &mut runs {
            let title = key(run).and_then(|key| titles.get(&key)).cloned();
            run["recordTitle"] = json!(title);
        }
        Ok(runs)
    }

    /// Refuse a rule that could not work, and return its object's name.
    async fn check_rule(&self, workspace_id: Uuid, input: &RuleInput) -> anyhow::Result<String> {
        let name = input.name.trim();
        if name.is_empty() || name.chars().count() > 120 {
            return Err(invalid("Give the rule a name of up to 120 characters"));
        }
        let object = self.crm_object(workspace_id, &input.object).await?;
        if matches!(object.as_str(), "task" | "note") {
            return Err(invalid("Rules work on records, not on tasks or notes"));
        }
        let fields = self.crm_fields(workspace_id, &object).await?;
        if let Some(filter) = &input.filter {
            self.matching(
                workspace_id,
                &object,
                &fields,
                Some(filter),
                input.trigger.time_zone(),
                Some(&[]),
                1,
            )
            .await?;
        }
        match &input.trigger {
            Trigger::Updated { fields: keys } => {
                for key in keys {
                    if column(find(&fields, key)?).is_none() {
                        return Err(invalid(format!(
                            "{key} is not a field a change can be seen on"
                        )));
                    }
                }
            }
            Trigger::StageChanged { stage_id } => {
                if object != "opportunity" {
                    return Err(invalid("Only opportunities have stages"));
                }
                if let Some(id) = stage_id {
                    self.check_stage(workspace_id, *id).await?;
                }
            }
            Trigger::ActivityLogged { kinds } => {
                if let Some(kind) = kinds
                    .iter()
                    .find(|k| !super::activity::WRITABLE_KINDS.contains(&k.as_str()))
                {
                    return Err(invalid(format!("{kind} is not a kind of activity")));
                }
            }
            Trigger::ResponseOverdue {} if object != "lead" => {
                return Err(invalid("Only leads have a response deadline"));
            }
            Trigger::Schedule {
                every,
                at,
                repeat_after_days,
                ..
            } => {
                // Without a filter it would take every record there is.
                if input.filter.is_none() {
                    return Err(invalid("A scheduled rule needs a filter"));
                }
                match (every, at) {
                    (Every::Day, Some(at)) => {
                        clock(at)?;
                    }
                    (Every::Day, None) => return Err(invalid("at is required for a daily rule")),
                    (Every::Hour, _) => {}
                }
                if repeat_after_days.is_some_and(|days| !(1..=3650).contains(&days)) {
                    return Err(invalid("repeatAfterDays must be 1 to 3650"));
                }
                // Checks the time zone.
                self.viewer(workspace_id, None, Some(input.trigger.time_zone()))
                    .await?;
            }
            _ => {}
        }
        if input.actions.is_empty() || input.actions.len() > MAX_ACTIONS {
            return Err(invalid(format!("Choose 1 to {MAX_ACTIONS} actions")));
        }
        for action in &input.actions {
            self.check_action(workspace_id, &object, &fields, action)
                .await?;
        }
        Ok(object)
    }

    async fn check_action(
        &self,
        workspace_id: Uuid,
        object: &str,
        fields: &[Field],
        action: &Action,
    ) -> anyhow::Result<()> {
        match action {
            Action::UpdateFields { values } => {
                if values.is_empty() {
                    return Err(invalid("Choose a field to update"));
                }
                if object == "lead" && values.get("status") == Some(&json!("CONVERTED")) {
                    return Err(invalid("A rule cannot convert a lead"));
                }
                let assigned = assignments(fields, values, false)?;
                self.check_assignments(workspace_id, &assigned).await?;
            }
            Action::Assign {
                members,
                respond_within_minutes,
                ..
            } => {
                if owner_field(object).is_none() {
                    return Err(invalid("Records of this kind have no owner"));
                }
                let unique: BTreeSet<&Uuid> = members.iter().collect();
                if members.is_empty() || members.len() > 200 || unique.len() != members.len() {
                    return Err(invalid("Choose 1 to 200 different members"));
                }
                if self.active_members(workspace_id, members).await?.len() != members.len() {
                    return Err(not_found("No such member"));
                }
                if let Some(minutes) = respond_within_minutes {
                    if object != "lead" {
                        return Err(invalid("Only leads have a response deadline"));
                    }
                    if !(1..=43_200).contains(minutes) {
                        return Err(invalid("respondWithinMinutes must be 1 to 43200 (30 days)"));
                    }
                }
            }
            Action::CreateTask {
                title,
                body,
                due_in_days,
                priority,
                assignee_id,
            } => {
                if title.trim().is_empty() || title.chars().count() > 300 {
                    return Err(invalid("Give the task a title of up to 300 characters"));
                }
                if due_in_days.is_some_and(|days| !(0..=3650).contains(&days)) {
                    return Err(invalid("dueInDays must be 0 to 3650"));
                }
                let task = self.crm_fields(workspace_id, "task").await?;
                let mut values = Map::new();
                values.insert("title".into(), json!(title));
                values.insert("body".into(), json!(body));
                values.insert("priority".into(), json!(priority));
                values.insert("assigneeId".into(), json!(assignee_id));
                let assigned = assignments(&task, &values, true)?;
                self.check_assignments(workspace_id, &assigned).await?;
            }
            Action::MoveStage { stage_id } => {
                if object != "opportunity" {
                    return Err(invalid("Only opportunities have stages"));
                }
                self.check_stage(workspace_id, *stage_id).await?;
            }
            Action::SendWebhook { webhook_id } => {
                if self.get_webhook(workspace_id, *webhook_id).await?.is_none() {
                    return Err(not_found("No such webhook"));
                }
            }
        }
        Ok(())
    }

    async fn check_stage(&self, workspace_id: Uuid, id: Uuid) -> anyhow::Result<()> {
        let schema = Self::schema(workspace_id)?;
        let found: bool = sqlx::query_scalar(&format!(
            "SELECT EXISTS (SELECT 1 FROM {schema}.\"crm$pipeline_stage\" WHERE id = $1)"
        ))
        .bind(id)
        .fetch_one(&self.pool)
        .await?;
        if found {
            Ok(())
        } else {
            Err(not_found("No such stage"))
        }
    }

    async fn active_members(
        &self,
        workspace_id: Uuid,
        members: &[Uuid],
    ) -> anyhow::Result<Vec<Uuid>> {
        Ok(sqlx::query_scalar(
            "SELECT id FROM core.workspace_members WHERE workspace_id = $1 AND id = ANY($2)",
        )
        .bind(workspace_id)
        .bind(members)
        .fetch_all(&self.pool)
        .await?)
    }

    async fn next_run(&self, trigger: &Trigger) -> anyhow::Result<chrono::DateTime<chrono::Utc>> {
        let Trigger::Schedule { every, at, .. } = trigger else {
            return Err(invalid("Not a scheduled rule"));
        };
        if *every == Every::Hour {
            return Ok(chrono::Utc::now() + chrono::Duration::hours(1));
        }
        Ok(sqlx::query_scalar(
            "SELECT min(t) FROM (SELECT ((now() AT TIME ZONE $1)::date + d + $2::text::time) AT TIME ZONE $1 AS t
                                   FROM generate_series(0, 2) AS d) times WHERE t > now()",
        )
        .bind(trigger.time_zone())
        .bind(clock(at.as_deref().unwrap_or("09:00"))?)
        .fetch_one(&self.pool)
        .await?)
    }

    /// Live records that match; only among `ids` if given.
    #[allow(clippy::too_many_arguments)]
    async fn matching(
        &self,
        workspace_id: Uuid,
        object: &str,
        fields: &[Field],
        filter: Option<&Filter>,
        time_zone: &str,
        ids: Option<&[Uuid]>,
        limit: i64,
    ) -> anyhow::Result<Vec<Uuid>> {
        let schema = Self::schema(workspace_id)?;
        let mut sql: QueryBuilder<'_, Postgres> = QueryBuilder::new(format!(
            "SELECT t.id FROM {schema}.{} t WHERE t.deleted_at IS NULL",
            quote_identifier(object)
        ));
        if object == "lead" {
            // A converted lead is history and cannot be edited.
            sql.push(" AND t.converted_at IS NULL");
        }
        if matches!(object, "person" | "lead") {
            sql.push(" AND ").push(super::unrestricted_sql("t"));
        }
        if let Some(ids) = ids {
            sql.push(" AND t.id = ANY(")
                .push_bind(ids.to_vec())
                .push(")");
        }
        if let Some(filter) = filter {
            let viewer = Viewer {
                member_id: None,
                time_zone: time_zone.to_string(),
            };
            sql.push(" AND ");
            push_filter(&mut sql, fields, filter, &viewer, 0, &mut 0)?;
        }
        sql.push(" ORDER BY t.created_at, t.id LIMIT ")
            .push_bind(limit);
        Ok(sql.build_query_scalar().fetch_all(&self.pool).await?)
    }

    // ----- queue -------------------------------------------------------------

    /// One round of everything due: missed deadlines, scheduled rules, queued
    /// events, runs. `workspace` limits it to one workspace. Returns the
    /// records rules changed, and whether more may be waiting.
    pub async fn run_automations(
        &self,
        workspace: Option<Uuid>,
    ) -> anyhow::Result<(Vec<Change>, bool)> {
        self.mark_missed_responses(workspace).await?;
        self.queue_scheduled(workspace).await?;
        let events = self.expand_automation_events(workspace, 100).await?;
        let runs = self.claim_runs(workspace, 50).await?;
        let more = events > 0 || !runs.is_empty();
        let mut changes = Vec::new();
        for run in runs {
            self.carry_out(run, &mut changes).await?;
        }
        Ok((changes, more))
    }

    async fn rules_for(&self, workspace_id: Uuid, object: &str) -> anyhow::Result<Vec<Rule>> {
        let rows = sqlx::query(
            "SELECT id, name, trigger, filter, actions, stop_after FROM core.automation_rules
              WHERE workspace_id = $1 AND object_name = $2 AND enabled ORDER BY position, created_at",
        )
        .bind(workspace_id)
        .bind(object)
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(rule).collect()
    }

    async fn expand_automation_events(
        &self,
        workspace: Option<Uuid>,
        limit: i64,
    ) -> anyhow::Result<usize> {
        let mut tx = self.pool.begin().await?;
        let events = sqlx::query(
            "SELECT id, workspace_id, object_name, record_id, event, changed, chain FROM core.automation_events
              WHERE $1::uuid IS NULL OR workspace_id = $1 ORDER BY id LIMIT $2 FOR UPDATE SKIP LOCKED",
        )
        .bind(workspace)
        .bind(limit)
        .fetch_all(&mut *tx)
        .await?;
        let mut done: Vec<i64> = Vec::new();
        for event in &events {
            let workspace_id: Uuid = event.get("workspace_id");
            let object: String = event.get("object_name");
            let record_id: Uuid = event.get("record_id");
            let kind: String = event.get("event");
            let changed: Vec<String> = event.get("changed");
            let chain: Vec<Uuid> = event.get("chain");
            done.push(event.get("id"));
            // One event that cannot be read must not hold up the others.
            let runs = match self
                .runs_for_event(workspace_id, &object, record_id, &kind, &changed, &chain)
                .await
            {
                Ok(runs) => runs,
                Err(error) if error.downcast_ref::<CrmError>().is_some() => {
                    tracing::warn!(%error, %workspace_id, object, "automation event dropped");
                    continue;
                }
                Err(error) => return Err(error),
            };
            for (rule_id, problem) in runs {
                let state = match &problem {
                    None => "pending",
                    Some((state, _)) => state,
                };
                sqlx::query(
                    "INSERT INTO core.automation_runs
                        (workspace_id, rule_id, object_name, record_id, event, chain, state, last_error, completed_at)
                     SELECT $1, id, $3, $4, $5, $6, $7, $8, CASE WHEN $7 <> 'pending' THEN now() END
                       FROM core.automation_rules WHERE id = $2",
                )
                .bind(workspace_id)
                .bind(rule_id)
                .bind(&object)
                .bind(record_id)
                .bind(&kind)
                .bind(&chain)
                .bind(state)
                .bind(problem.map(|(_, message)| message))
                .execute(&mut *tx)
                .await?;
            }
        }
        sqlx::query("DELETE FROM core.automation_events WHERE id = ANY($1)")
            .bind(&done)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(events.len())
    }

    /// Rules to run for an event, or why one that applies does not run.
    #[allow(clippy::type_complexity)]
    async fn runs_for_event(
        &self,
        workspace_id: Uuid,
        object: &str,
        record_id: Uuid,
        event: &str,
        changed: &[String],
        chain: &[Uuid],
    ) -> anyhow::Result<Vec<(Uuid, Option<(&'static str, String)>)>> {
        let object = self.crm_object(workspace_id, object).await?;
        if object == "lead" {
            // First, so that rules see the score the change leads to.
            actor::automation(
                None,
                chain,
                self.rescore_leads(workspace_id, Some(&[record_id])),
            )
            .await?;
        }
        let rules = self.rules_for(workspace_id, &object).await?;
        if rules.is_empty() {
            return Ok(Vec::new());
        }
        let fields = self.crm_fields(workspace_id, &object).await?;
        let mut out = Vec::new();
        for rule in rules {
            if chain.contains(&rule.id) || !rule.trigger.fires(&fields, event, changed) {
                continue;
            }
            let stage = match &rule.trigger {
                Trigger::StageChanged { stage_id: Some(id) } => Some(Filter::Rule {
                    field: "stageId".into(),
                    operator: "eq".into(),
                    value: json!(id),
                }),
                _ => None,
            };
            let mut applies = true;
            for filter in [stage.as_ref(), rule.filter.as_ref()] {
                match self
                    .matching(
                        workspace_id,
                        &object,
                        &fields,
                        filter,
                        "UTC",
                        Some(&[record_id]),
                        1,
                    )
                    .await
                {
                    Ok(found) => applies &= !found.is_empty(),
                    // A field the filter names may have been removed since.
                    Err(error) if error.downcast_ref::<CrmError>().is_some() => {
                        out.push((rule.id, Some(("failed", format!("Filter: {error}")))));
                        applies = false;
                    }
                    Err(error) => return Err(error),
                }
                if !applies {
                    break;
                }
            }
            if !applies {
                continue;
            }
            let problem = (chain.len() >= MAX_CHAIN).then(|| {
                (
                    "skipped",
                    format!("{MAX_CHAIN} rules already set each other off for this change"),
                )
            });
            out.push((rule.id, problem));
            if rule.stop_after {
                break;
            }
        }
        Ok(out)
    }

    /// Note deadlines that passed, where a rule is waiting for that.
    async fn mark_missed_responses(&self, workspace: Option<Uuid>) -> anyhow::Result<()> {
        let waiting: Vec<Uuid> = sqlx::query_scalar(
            "SELECT DISTINCT workspace_id FROM core.automation_rules
              WHERE enabled AND object_name = 'lead' AND trigger->>'type' = 'responseOverdue'
                AND ($1::uuid IS NULL OR workspace_id = $1)",
        )
        .bind(workspace)
        .fetch_all(&self.pool)
        .await?;
        for workspace_id in waiting {
            if !self.has_leads(workspace_id).await? {
                continue;
            }
            let schema = Self::schema(workspace_id)?;
            let sql = format!(
                "UPDATE {schema}.lead SET response_missed_at = now(), response_misses = response_misses + 1
                  WHERE respond_by < now() AND first_response_at IS NULL AND response_missed_at IS NULL
                    AND deleted_at IS NULL AND converted_at IS NULL AND {}",
                super::unrestricted_sql("lead")
            );
            actor::automation(None, &[], sqlx::query(&sql).execute(&self.pool)).await?;
        }
        Ok(())
    }

    async fn queue_scheduled(&self, workspace: Option<Uuid>) -> anyhow::Result<()> {
        let mut tx = self.pool.begin().await?;
        let rows = sqlx::query(
            "SELECT id, name, trigger, filter, actions, stop_after, workspace_id, object_name
               FROM core.automation_rules
              WHERE enabled AND next_run_at <= now() AND ($1::uuid IS NULL OR workspace_id = $1)
              ORDER BY next_run_at LIMIT 20 FOR UPDATE SKIP LOCKED",
        )
        .bind(workspace)
        .fetch_all(&mut *tx)
        .await?;
        for row in &rows {
            let rule_id: Uuid = row.get("id");
            let workspace_id: Uuid = row.get("workspace_id");
            let object: String = row.get("object_name");
            let rule = rule(row)?;
            let next = self.next_run(&rule.trigger).await?;
            let repeat = match &rule.trigger {
                Trigger::Schedule {
                    repeat_after_days, ..
                } => *repeat_after_days,
                _ => None,
            };
            let found = async {
                let object = self.crm_object(workspace_id, &object).await?;
                let fields = self.crm_fields(workspace_id, &object).await?;
                // Runs already made are left out below, so look past them.
                self.matching(
                    workspace_id,
                    &object,
                    &fields,
                    rule.filter.as_ref(),
                    rule.trigger.time_zone(),
                    None,
                    i64::MAX,
                )
                .await
            }
            .await;
            match found {
                Ok(ids) => {
                    sqlx::query(
                        "INSERT INTO core.automation_runs (workspace_id, rule_id, object_name, record_id, event)
                         SELECT $1, $2, $3, u.id, 'schedule' FROM unnest($4::uuid[]) WITH ORDINALITY AS u(id, n)
                          WHERE NOT EXISTS (SELECT 1 FROM core.automation_runs x
                                             WHERE x.rule_id = $2 AND x.record_id = u.id
                                               AND ($5::int IS NULL OR x.created_at > now() - make_interval(days => $5)
                                                    OR x.state IN ('pending', 'running')))
                          ORDER BY u.n LIMIT $6",
                    )
                    .bind(workspace_id)
                    .bind(rule_id)
                    .bind(&object)
                    .bind(&ids)
                    .bind(repeat)
                    .bind(MAX_SCHEDULED)
                    .execute(&mut *tx)
                    .await?;
                }
                Err(error) if error.downcast_ref::<CrmError>().is_some() => {
                    tracing::warn!(%error, %rule_id, "scheduled rule could not be evaluated");
                }
                Err(error) => return Err(error),
            }
            sqlx::query("UPDATE core.automation_rules SET next_run_at = $2 WHERE id = $1")
                .bind(rule_id)
                .bind(next)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    async fn claim_runs(&self, workspace: Option<Uuid>, limit: i64) -> anyhow::Result<Vec<Run>> {
        // A run nobody finished in ten minutes belonged to a server that died.
        let rows = sqlx::query(
            "WITH due AS (
                SELECT id FROM core.automation_runs
                 WHERE ((state = 'pending' AND run_at <= now())
                        OR (state = 'running' AND updated_at < now() - interval '10 minutes'))
                   AND ($1::uuid IS NULL OR workspace_id = $1)
                 ORDER BY seq LIMIT $2 FOR UPDATE SKIP LOCKED),
             claimed AS (
                UPDATE core.automation_runs r SET state = 'running', attempts = attempts + 1, updated_at = now()
                  FROM due WHERE r.id = due.id RETURNING r.*)
             SELECT id, workspace_id, rule_id, object_name, record_id, chain, attempts,
                    jsonb_array_length(results) AS done FROM claimed ORDER BY seq",
        )
        .bind(workspace)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .iter()
            .map(|row| Run {
                id: row.get("id"),
                workspace_id: row.get("workspace_id"),
                rule_id: row.get("rule_id"),
                object: row.get("object_name"),
                record_id: row.get("record_id"),
                chain: row.get("chain"),
                done: row.get::<i32, _>("done") as usize,
                attempts: row.get("attempts"),
            })
            .collect())
    }

    async fn carry_out(&self, run: Run, changes: &mut Vec<Change>) -> anyhow::Result<()> {
        let row = sqlx::query(
            "SELECT id, name, trigger, filter, actions, stop_after FROM core.automation_rules
              WHERE id = $1 AND enabled",
        )
        .bind(run.rule_id)
        .fetch_optional(&self.pool)
        .await?;
        let Some(rule) = row.as_ref().map(rule).transpose()? else {
            return self
                .finish(&run, "skipped", Some("The rule was turned off"))
                .await;
        };
        // It may have been restricted, converted or archived while it waited.
        let fields = self.crm_fields(run.workspace_id, &run.object).await;
        let live = match fields {
            Ok(fields) => {
                self.matching(
                    run.workspace_id,
                    &run.object,
                    &fields,
                    None,
                    "UTC",
                    Some(&[run.record_id]),
                    1,
                )
                .await?
            }
            Err(error) if error.downcast_ref::<CrmError>().is_some() => Vec::new(),
            Err(error) => return Err(error),
        };
        if live.is_empty() {
            return self
                .finish(
                    &run,
                    "skipped",
                    Some("The record is gone, converted or restricted"),
                )
                .await;
        }
        let mut chain = run.chain.clone();
        chain.push(rule.id);
        let by = json!({"type": "AUTOMATION", "id": rule.id, "name": rule.name});
        for (step, action) in rule.actions.iter().enumerate().skip(run.done) {
            let result = actor::automation(
                Some(by.clone()),
                &chain,
                self.act(&run, step, action, changes),
            )
            .await;
            match result {
                Ok(result) => {
                    sqlx::query(
                        "UPDATE core.automation_runs SET results = results || jsonb_build_array($2::jsonb),
                                updated_at = now() WHERE id = $1",
                    )
                    .bind(run.id)
                    .bind(result)
                    .execute(&self.pool)
                    .await?;
                }
                Err(error) => {
                    // Asking again does not change what the CRM refused.
                    let refused = error.downcast_ref::<CrmError>().is_some()
                        || error.downcast_ref::<crate::ErasedSubject>().is_some();
                    if refused || run.attempts >= MAX_ATTEMPTS {
                        let message = if refused {
                            error.to_string()
                        } else {
                            tracing::error!(%error, run = %run.id, "automation run failed");
                            "Internal error; see the server log".to_string()
                        };
                        return self.finish(&run, "failed", Some(&message)).await;
                    }
                    tracing::warn!(%error, run = %run.id, "automation run will be tried again");
                    sqlx::query(
                        "UPDATE core.automation_runs SET state = 'pending', updated_at = now(),
                                last_error = 'Internal error; trying again',
                                run_at = now() + interval '30 seconds' * attempts WHERE id = $1",
                    )
                    .bind(run.id)
                    .execute(&self.pool)
                    .await?;
                    return Ok(());
                }
            }
        }
        self.finish(&run, "succeeded", None).await
    }

    async fn finish(&self, run: &Run, state: &str, error: Option<&str>) -> anyhow::Result<()> {
        sqlx::query(
            "UPDATE core.automation_runs SET state = $2, last_error = $3, updated_at = now(), completed_at = now()
              WHERE id = $1",
        )
        .bind(run.id)
        .bind(state)
        .bind(error)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn act(
        &self,
        run: &Run,
        step: usize,
        action: &Action,
        changes: &mut Vec<Change>,
    ) -> anyhow::Result<Value> {
        let (workspace_id, object, id) = (run.workspace_id, run.object.as_str(), run.record_id);
        let mut changed = |object: &str, id: Uuid, action: &'static str| {
            changes.push(Change {
                workspace_id,
                object: object.to_string(),
                id,
                action,
            });
        };
        match action {
            Action::UpdateFields { values } => {
                self.write_record(workspace_id, object, Some(id), values)
                    .await?;
                changed(object, id, "updated");
                Ok(json!({"type": "updateFields", "fields": values.keys().collect::<Vec<_>>()}))
            }
            Action::Assign {
                members,
                strategy,
                reassign,
                respond_within_minutes,
            } => {
                let given = self
                    .assign(run, members, *strategy, *reassign, *respond_within_minutes)
                    .await?;
                if given.is_some() {
                    changed(object, id, "updated");
                }
                Ok(json!({"type": "assign", "memberId": given,
                          "note": given.is_none().then_some("It already has an owner")}))
            }
            Action::CreateTask {
                title,
                body,
                due_in_days,
                priority,
                assignee_id,
            } => {
                let key = (object.to_string(), id);
                let titles = self
                    .record_titles(workspace_id, &BTreeSet::from([key.clone()]), false)
                    .await?;
                let name = titles
                    .get(&key)
                    .ok_or_else(|| not_found("Record not found"))?;
                let owner = match (assignee_id, owner_field(object)) {
                    (Some(id), _) => Some(*id),
                    (None, Some((_, column))) => {
                        let schema = Self::schema(workspace_id)?;
                        // An owner who left the workspace cannot be given tasks.
                        sqlx::query_scalar::<_, Uuid>(&format!(
                            "SELECT m.id FROM {schema}.{} t JOIN core.workspace_members m
                                 ON m.id = t.{column} AND m.workspace_id = $2 WHERE t.id = $1",
                            quote_identifier(object)
                        ))
                        .bind(id)
                        .bind(workspace_id)
                        .fetch_optional(&self.pool)
                        .await?
                    }
                    (None, None) => None,
                };
                let mut values = Map::new();
                values.insert("title".into(), json!(title.replace("{record}", name)));
                values.insert("status".into(), json!("TODO"));
                for (key, value) in [
                    (
                        "body",
                        body.as_ref().map(|b| json!(b.replace("{record}", name))),
                    ),
                    ("priority", priority.as_ref().map(|p| json!(p))),
                    ("assigneeId", owner.map(|o| json!(o))),
                    (
                        "dueAt",
                        due_in_days.map(|days| {
                            json!(chrono::Utc::now() + chrono::Duration::days(days.into()))
                        }),
                    ),
                ] {
                    if let Some(value) = value {
                        values.insert(key.into(), value);
                    }
                }
                let task = self
                    .write_record(workspace_id, "task", None, &values)
                    .await?;
                self.create_association(
                    workspace_id,
                    &RecordRef {
                        object: object.to_string(),
                        id,
                    },
                    &RecordRef {
                        object: "task".into(),
                        id: task,
                    },
                    "",
                )
                .await?;
                changed("task", task, "created");
                Ok(json!({"type": "createTask", "taskId": task, "assigneeId": owner}))
            }
            Action::MoveStage { stage_id } => {
                let input = MoveInput {
                    stage_id: *stage_id,
                    before_id: None,
                    fields: Map::new(),
                };
                let (moved, _) = self.move_opportunity(workspace_id, id, &input).await?;
                if moved {
                    changed(object, id, "updated");
                }
                Ok(json!({"type": "moveStage", "stageId": stage_id, "moved": moved}))
            }
            Action::SendWebhook { webhook_id } => {
                // The job carries ids; the record is read when it is sent.
                let job = self
                    .enqueue_job(
                        Some(workspace_id),
                        "automation.webhook",
                        &json!({"webhookId": webhook_id, "object": object, "recordId": id,
                                "ruleId": run.rule_id, "runId": run.id, "step": step}),
                        chrono::Utc::now(),
                        5,
                    )
                    .await?;
                Ok(json!({"type": "sendWebhook", "webhookId": webhook_id, "jobId": job}))
            }
        }
    }

    /// Give the record to the member whose turn it is. None if it has an
    /// owner already.
    async fn assign(
        &self,
        run: &Run,
        members: &[Uuid],
        strategy: Strategy,
        reassign: bool,
        minutes: Option<i32>,
    ) -> anyhow::Result<Option<Uuid>> {
        let schema = Self::schema(run.workspace_id)?;
        let (_, column) = owner_field(&run.object)
            .ok_or_else(|| invalid("Records of this kind have no owner"))?;
        let table = format!("{schema}.{}", quote_identifier(&run.object));
        let mut active = self.active_members(run.workspace_id, members).await?;
        let mut tx = self.pool.begin().await?;
        // One turn at a time, also between servers.
        sqlx::query("SELECT 1 FROM core.automation_rules WHERE id = $1 FOR UPDATE")
            .bind(run.rule_id)
            .execute(&mut *tx)
            .await?;
        let owner: Option<Option<Uuid>> = sqlx::query_scalar(&format!(
            "SELECT {column} FROM {table} WHERE id = $1 AND deleted_at IS NULL FOR UPDATE"
        ))
        .bind(run.record_id)
        .fetch_optional(&mut *tx)
        .await?;
        let owner = owner.ok_or_else(|| not_found("Record not found"))?;
        if owner.is_some() && !reassign {
            return Ok(None);
        }
        if active.len() > 1 {
            active.retain(|id| Some(*id) != owner);
        }
        if active.is_empty() {
            return Err(invalid(
                "None of the rule's members is in the workspace any more",
            ));
        }
        let open = match run.object.as_str() {
            "lead" => "t.status IN ('NEW', 'CONTACTED', 'QUALIFIED')".to_string(),
            "opportunity" => format!(
                "t.pipeline_stage_id IN (SELECT id FROM {schema}.\"crm$pipeline_stage\" WHERE kind = 'OPEN')"
            ),
            _ => "true".to_string(),
        };
        let load: BTreeMap<Uuid, i64> = match strategy {
            Strategy::RoundRobin => BTreeMap::new(),
            Strategy::LeastLoaded => sqlx::query_as(&format!(
                "SELECT t.{column}, count(*) FROM {table} t
                  WHERE t.deleted_at IS NULL AND t.{column} = ANY($1) AND {open} GROUP BY 1"
            ))
            .bind(&active)
            .fetch_all(&mut *tx)
            .await?
            .into_iter()
            .collect(),
        };
        let last: BTreeMap<Uuid, chrono::DateTime<chrono::Utc>> = sqlx::query_as(
            "SELECT member_id, last_assigned_at FROM core.automation_rotation WHERE rule_id = $1",
        )
        .bind(run.rule_id)
        .fetch_all(&mut *tx)
        .await?
        .into_iter()
        .collect();
        // Ties go to whoever waited longest, then to the order in the rule.
        let place = |id: &Uuid| members.iter().position(|m| m == id);
        let member = active
            .into_iter()
            .min_by_key(|id| {
                (
                    load.get(id).copied().unwrap_or(0),
                    last.get(id).copied(),
                    place(id),
                )
            })
            .ok_or_else(|| invalid("The rule has no members"))?;
        let deadline = if run.object == "lead" {
            ", assigned_at = clock_timestamp(), respond_by = clock_timestamp() + make_interval(mins => $3),
               response_missed_at = NULL"
        } else {
            ", updated_at = now()"
        };
        let sql = format!(
            "UPDATE {table} SET {column} = $2 {deadline}{} WHERE id = $1 AND ($3::int IS NULL OR true)",
            if run.object == "lead" { ", updated_at = now()" } else { "" }
        );
        sqlx::query(&sql)
            .bind(run.record_id)
            .bind(member)
            .bind(minutes)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO core.automation_rotation (rule_id, member_id, last_assigned_at)
             VALUES ($1, $2, clock_timestamp())
             ON CONFLICT (rule_id, member_id) DO UPDATE SET last_assigned_at = EXCLUDED.last_assigned_at",
        )
        .bind(run.rule_id)
        .bind(member)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Some(member))
    }

    /// Drop runs older than 90 days. Those of scheduled rules stay: they say
    /// which records the rule has already taken.
    pub async fn prune_automation_runs(&self) -> anyhow::Result<u64> {
        Ok(sqlx::query(
            "DELETE FROM core.automation_runs x USING core.automation_rules r
              WHERE r.id = x.rule_id AND x.completed_at < now() - interval '90 days'
                AND r.trigger->>'type' <> 'schedule'",
        )
        .execute(&self.pool)
        .await?
        .rows_affected())
    }
}

fn rule(row: &sqlx::postgres::PgRow) -> anyhow::Result<Rule> {
    Ok(Rule {
        id: row.get("id"),
        name: row.get("name"),
        trigger: serde_json::from_value(row.get("trigger"))?,
        filter: row
            .get::<Option<Value>, _>("filter")
            .map(serde_json::from_value)
            .transpose()?,
        actions: serde_json::from_value(row.get("actions"))?,
        stop_after: row.get("stop_after"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn any_change_leaves_out_what_the_crm_keeps_itself() {
        let any = Trigger::Updated { fields: Vec::new() };
        assert!(any.fires(&[], "updated", &strings(&["status"])));
        assert!(!any.fires(&[], "updated", &strings(&["score", "score_reasons"])));
        assert!(!any.fires(&[], "created", &strings(&["status"])));
    }

    #[test]
    fn a_new_deadline_is_not_a_missed_one() {
        let overdue = Trigger::ResponseOverdue {};
        assert!(overdue.fires(
            &[],
            "updated",
            &strings(&["response_missed_at", "response_misses"])
        ));
        assert!(!overdue.fires(
            &[],
            "updated",
            &strings(&["response_missed_at", "respond_by"])
        ));
    }

    #[test]
    fn clock_takes_only_times() {
        for good in ["00:00", "09:30", "23:59"] {
            assert!(clock(good).is_ok(), "{good}");
        }
        for bad in ["24:00", "9:30", "09:60", "+9:30", "09:3a", "", "09-30"] {
            assert!(clock(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn unknown_settings_are_refused() {
        let parse = |value: Value| serde_json::from_value::<Action>(value);
        assert!(parse(json!({"type": "moveStage", "stageId": Uuid::nil()})).is_ok());
        assert!(parse(json!({"type": "moveStage", "stageId": Uuid::nil(), "x": 1})).is_err());
        assert!(parse(json!({"type": "runCode"})).is_err());
    }
}
