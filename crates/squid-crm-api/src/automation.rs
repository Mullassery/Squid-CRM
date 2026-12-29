//! `/rest/crm/automations` and `/rest/crm/lead-scoring`, and the worker that
//! carries rules out. The rules themselves are in `squid_crm_db::crm::automation`.

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use squid_crm_auth::AuthContext;
use squid_crm_core::{AppError, AppResult};
use squid_crm_db::crm::automation::RuleInput;
use squid_crm_db::crm::scoring::ScoreRule;
use squid_crm_db::crm::CrmError;
use uuid::Uuid;

use crate::crm::{announce, body, record_payload, Answer};
use crate::graphql::has_permission;
use crate::rest::{emit_webhooks, require, require_capability, send_webhooks, Capability};
use crate::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/rest/crm/automations", get(list).post(create))
        .route("/rest/crm/automations/order", post(order))
        .route("/rest/crm/automations/runs", get(runs))
        .route(
            "/rest/crm/automations/{id}",
            get(read).put(replace).delete(remove),
        )
        .route("/rest/crm/lead-scoring", get(scoring).put(set_scoring))
        .route("/rest/crm/leads/{id}/score", get(score))
}

/// Rules change records for everybody, so writing them is its own permission.
pub(crate) async fn may_automate(state: &AppState, headers: &HeaderMap) -> Answer<AuthContext> {
    let auth = require(state, headers).await?;
    if has_permission(state, &auth, "WORKFLOWS")
        .await
        .map_err(|e| AppError::Forbidden(e.message))?
    {
        Ok(auth)
    } else {
        Err(AppError::Forbidden("You do not have permission to manage automation".into()).into())
    }
}

/// Webhooks a rule can use: where they go, never their secrets.
async fn webhooks(state: &AppState, workspace_id: Uuid) -> anyhow::Result<Vec<Value>> {
    Ok(state
        .db
        .list_webhooks(workspace_id)
        .await?
        .into_iter()
        .map(|hook| {
            let host = reqwest::Url::parse(&hook.target_url)
                .ok()
                .and_then(|url| url.host_str().map(str::to_string));
            json!({"id": hook.id, "host": host, "description": hook.description})
        })
        .collect())
}

async fn list(State(state): State<AppState>, headers: HeaderMap) -> Answer {
    let auth = may_automate(&state, &headers).await?;
    Ok(Json(json!({
        "rules": state.db.list_automations(auth.workspace_id).await?,
        "webhooks": webhooks(&state, auth.workspace_id).await?,
    })))
}

async fn read(State(state): State<AppState>, headers: HeaderMap, Path(id): Path<Uuid>) -> Answer {
    let auth = may_automate(&state, &headers).await?;
    Ok(Json(state.db.get_automation(auth.workspace_id, id).await?))
}

async fn create(
    State(state): State<AppState>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Answer<(StatusCode, Json<Value>)> {
    let auth = may_automate(&state, &headers).await?;
    let input: RuleInput = body(&bytes)?;
    let rule = state
        .db
        .save_automation(auth.workspace_id, None, &input)
        .await?;
    Ok((StatusCode::CREATED, Json(rule)))
}

async fn replace(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    bytes: Bytes,
) -> Answer {
    let auth = may_automate(&state, &headers).await?;
    let input: RuleInput = body(&bytes)?;
    Ok(Json(
        state
            .db
            .save_automation(auth.workspace_id, Some(id), &input)
            .await?,
    ))
}

async fn remove(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Answer<StatusCode> {
    let auth = may_automate(&state, &headers).await?;
    state.db.delete_automation(auth.workspace_id, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Order {
    ids: Vec<Uuid>,
}

async fn order(State(state): State<AppState>, headers: HeaderMap, bytes: Bytes) -> Answer {
    let auth = may_automate(&state, &headers).await?;
    let order: Order = body(&bytes)?;
    state
        .db
        .order_automations(auth.workspace_id, &order.ids)
        .await?;
    Ok(Json(
        json!({"rules": state.db.list_automations(auth.workspace_id).await?}),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunQuery {
    rule_id: Option<Uuid>,
    state: Option<String>,
    limit: Option<i64>,
}

async fn runs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<RunQuery>,
) -> Answer {
    let auth = may_automate(&state, &headers).await?;
    let runs = state
        .db
        .automation_runs(
            auth.workspace_id,
            q.rule_id,
            q.state.as_deref(),
            q.limit.unwrap_or(50),
        )
        .await?;
    Ok(Json(json!({ "runs": runs })))
}

async fn scoring(State(state): State<AppState>, headers: HeaderMap) -> Answer {
    let auth = may_automate(&state, &headers).await?;
    Ok(Json(
        json!({"rules": state.db.lead_scoring(auth.workspace_id).await?}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scoring {
    rules: Vec<ScoreRule>,
}

async fn set_scoring(State(state): State<AppState>, headers: HeaderMap, bytes: Bytes) -> Answer {
    let auth = may_automate(&state, &headers).await?;
    let input: Scoring = body(&bytes)?;
    let changed = state
        .db
        .set_lead_scoring(auth.workspace_id, &input.rules)
        .await?;
    Ok(Json(json!({
        "rules": state.db.lead_scoring(auth.workspace_id).await?,
        "changed": changed,
    })))
}

/// Why a lead has its score. Anybody who can see the lead may ask.
async fn score(State(state): State<AppState>, headers: HeaderMap, Path(id): Path<Uuid>) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Read).await?;
    Ok(Json(state.db.lead_score(auth.workspace_id, id).await?))
}

/// One round of due work; see `Db::run_automations`. Returns whether there
/// may be more.
pub async fn run_automations(state: &AppState, workspace: Option<Uuid>) -> anyhow::Result<bool> {
    let (mut changes, more) = state.db.run_automations(workspace).await?;
    // Several actions on one record make one event.
    let mut seen = std::collections::BTreeSet::new();
    changes.retain(|c| seen.insert((c.workspace_id, c.object.clone(), c.id, c.action)));
    for change in changes {
        announce(
            state,
            change.workspace_id,
            &change.object,
            change.id,
            change.action,
        )
        .await;
    }
    Ok(more)
}

/// Leads announced in one go. Rules can change every score at once, and a
/// receiver should not get them all in the same second.
const SCORES_AT_ONCE: i64 = 100;

/// Send `lead.updated` for leads whose score changed.
pub async fn announce_scores(state: &AppState, workspace: Option<Uuid>) -> anyhow::Result<()> {
    for (workspace_id, lead) in state
        .db
        .take_score_changes(workspace, SCORES_AT_ONCE)
        .await?
    {
        match state.db.read_record(workspace_id, "lead", lead).await {
            Ok(mut record) if record["archivedAt"].is_null() => {
                let mut fields = record["fields"].take();
                fields["id"] = json!(lead);
                emit_webhooks(state, workspace_id, "lead.updated", fields).await;
            }
            // Archived meanwhile.
            Ok(_) => {}
            // Gone meanwhile, or not readable: the others still go out.
            Err(error) if error.downcast_ref::<CrmError>().is_some() => {}
            Err(error) => tracing::error!(%error, %lead, "score could not be announced"),
        }
    }
    Ok(())
}

pub async fn run_automation_worker(state: AppState) {
    let mut ticker = tokio::time::interval(std::time::Duration::from_secs(2));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let hour = std::time::Duration::from_secs(3600);
    let mut hourly: Option<std::time::Instant> = None;
    loop {
        ticker.tick().await;
        if hourly.is_none_or(|last| last.elapsed() >= hour) {
            hourly = Some(std::time::Instant::now());
            if let Err(error) = state.db.rescore_all_workspaces().await {
                tracing::error!(%error, "leads could not be scored");
            }
            if let Err(error) = state.db.prune_automation_runs().await {
                tracing::error!(%error, "automation history could not be pruned");
            }
        }
        loop {
            match run_automations(&state, None).await {
                Ok(true) => {}
                Ok(false) => break,
                Err(error) => {
                    tracing::error!(%error, "automation round failed");
                    tokio::time::sleep(std::time::Duration::from_secs(10)).await;
                    break;
                }
            }
        }
        if let Err(error) = announce_scores(&state, None).await {
            tracing::error!(%error, "scores could not be announced");
        }
    }
}

/// The `automation.webhook` job: send a record to the webhook a rule named.
/// Read now, so a record that was erased meanwhile is not sent.
pub(crate) async fn send_webhook(state: &AppState, job: &squid_crm_db::JobRecord) -> AppResult<()> {
    let id = |key: &str| -> AppResult<Uuid> {
        job.payload[key]
            .as_str()
            .and_then(|v| v.parse().ok())
            .ok_or_else(|| AppError::BadRequest(format!("automation.webhook needs {key}")))
    };
    let workspace_id = job
        .workspace_id
        .ok_or_else(|| AppError::BadRequest("workspace is required".into()))?;
    let object = job.payload["object"].as_str().unwrap_or_default();
    let record_id = id("recordId")?;
    let Some(hook) = state
        .db
        .get_webhook(workspace_id, id("webhookId")?)
        .await
        .map_err(AppError::Internal)?
    else {
        return Ok(());
    };
    let restricted = state
        .db
        .restricted_person_ids(workspace_id)
        .await
        .map_err(AppError::Internal)?;
    if restricted.contains(&record_id) {
        return Ok(());
    }
    let Some(record) = record_payload(state, workspace_id, object, record_id)
        .await
        .map_err(AppError::Internal)?
    else {
        return Ok(());
    };
    send_webhooks(
        state,
        workspace_id,
        vec![hook],
        "automation.triggered",
        json!({"ruleId": job.payload["ruleId"], "runId": job.payload["runId"], "object": object,
               "id": record_id, "record": record}),
    )
    .await;
    Ok(())
}
