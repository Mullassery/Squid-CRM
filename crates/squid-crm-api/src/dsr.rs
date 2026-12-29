//! Data-subject request tasks from PyDSR (`dsr-task.v1`).
//!
//! `POST /api/dsr/tasks?workspace_id=<uuid>`, signed with
//! `X-DSR-Signature: t=<unix>,v1=<hex HMAC-SHA256 of "<t>." + body>` under
//! `SQUID_CRM_DSR_SECRET`. No API key: PyDSR authenticates by signature, and the
//! route fails closed (503) without a secret. See `squid_crm_db::dsr` for what
//! each request type does to the data.

use std::collections::BTreeMap;

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use hmac::{Hmac, KeyInit, Mac};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sha2::Sha256;
use squid_crm_db::DsrSubject;
use uuid::Uuid;

use crate::AppState;

const SECRET_ENV: &str = "SQUID_CRM_DSR_SECRET";
const LEGACY_SECRET_ENV: &str = "SQUID_DSR_SECRET";
const TOLERANCE_SECS: i64 = 300;

#[derive(Debug, Deserialize)]
pub struct WorkspaceQuery {
    pub workspace_id: Uuid,
}

#[derive(Debug, Deserialize)]
pub struct DsrTask {
    pub schema: String,
    pub task_id: String,
    pub request_id: String,
    pub request_type: String,
    #[serde(default)]
    pub identifiers: BTreeMap<String, String>,
    #[serde(default)]
    pub rectification: Map<String, Value>,
    #[serde(default)]
    pub scope: Vec<String>,
}

/// Check a PyDSR `X-DSR-Signature` header.
pub fn verify_signature(secret: &[u8], header: &str, body: &[u8], now: i64) -> bool {
    let mut t = None;
    let mut v1 = None;
    for part in header.split(',') {
        match part.trim().split_once('=') {
            Some(("t", value)) => t = value.parse::<i64>().ok(),
            Some(("v1", value)) => v1 = hex::decode(value).ok(),
            _ => {}
        }
    }
    let (Some(t), Some(given)) = (t, v1) else {
        return false;
    };
    if (now - t).abs() > TOLERANCE_SECS {
        return false;
    }
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret) else {
        return false;
    };
    mac.update(format!("{t}.").as_bytes());
    mac.update(body);
    mac.verify_slice(&given).is_ok()
}

fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

pub async fn task(
    State(state): State<AppState>,
    Query(q): Query<WorkspaceQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(secret) = squid_crm_core::config::env_renamed(SECRET_ENV, LEGACY_SECRET_ENV) else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "DSR tasks are not configured; set SQUID_CRM_DSR_SECRET",
        );
    };
    let signature = headers
        .get("x-dsr-signature")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !verify_signature(
        secret.as_bytes(),
        signature,
        &body,
        chrono::Utc::now().timestamp(),
    ) {
        return error(StatusCode::UNAUTHORIZED, "invalid or stale X-DSR-Signature");
    }
    let task = match serde_json::from_slice::<DsrTask>(&body) {
        Ok(task) if task.schema == "dsr-task.v1" => task,
        _ => return error(StatusCode::BAD_REQUEST, "body is not a dsr-task.v1"),
    };
    match handle(&state, q.workspace_id, &task).await {
        Ok((answer, people)) => {
            let outcome = answer["outcome"].as_str().unwrap_or("failed").to_string();
            let detail = answer
                .get("detail")
                .and_then(Value::as_str)
                .map(str::to_string);
            if let Err(e) = state
                .db
                .dsr_log(
                    q.workspace_id,
                    &task.request_id,
                    &task.task_id,
                    &task.request_type,
                    &outcome,
                    detail.as_deref(),
                    people,
                )
                .await
            {
                tracing::error!(request_id = %task.request_id, error = %e, "dsr task log failed");
            }
            tracing::info!(request_id = %task.request_id, request_type = %task.request_type, %outcome, people, "dsr task handled");
            (StatusCode::OK, Json(answer)).into_response()
        }
        Err(e) => {
            tracing::error!(request_id = %task.request_id, error = %e, "dsr task failed");
            error(StatusCode::INTERNAL_SERVER_ERROR, "dsr task failed; retry")
        }
    }
}

async fn handle(
    state: &AppState,
    workspace_id: Uuid,
    task: &DsrTask,
) -> anyhow::Result<(Value, usize)> {
    let db = &state.db;
    let get = |k: &str| task.identifiers.get(k).map(String::as_str);
    let subject = DsrSubject {
        emails: get("email").into_iter().collect(),
        phones: get("phone").into_iter().collect(),
        person_ids: get("squid_crm_person_id")
            .or_else(|| get("squid_person_id")) // pre-rename identifier
            .and_then(|p| Uuid::parse_str(p.trim()).ok())
            .into_iter()
            .collect(),
    };
    let people = db.dsr_find_people(workspace_id, &subject).await?;
    let extra: Vec<(&str, &str)> = task
        .identifiers
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let leads = db.dsr_find_leads(workspace_id, &people, &extra).await?;
    let subjects: Vec<Uuid> = people.iter().chain(&leads).copied().collect();
    let n = people.len();
    let answer = match task.request_type.as_str() {
        "erasure" => {
            db.dsr_erase(workspace_id, &people, &extra, &task.request_id)
                .await?;
            if people.is_empty() && !leads.is_empty() {
                json!({"outcome": "done", "detail": format!("leads:{}", leads.len())})
            } else if people.is_empty() {
                json!({"outcome": "not_found", "detail": "tombstoned"})
            } else {
                json!({"outcome": "done", "detail": format!("people:{n}")})
            }
        }
        "access" | "portability" if !(people.is_empty() && leads.is_empty()) => {
            let mut data = db.dsr_export(workspace_id, &people).await?;
            data["leads"] = db.dsr_export_leads(workspace_id, &leads).await?;
            json!({"outcome": "done", "data": data})
        }
        _ if people.is_empty() && leads.is_empty() => json!({"outcome": "not_found"}),
        "rectification" => match db
            .dsr_rectify(workspace_id, &people, &leads, &task.rectification)
            .await?
        {
            Ok(count) if count > 0 => {
                json!({"outcome": "done", "detail": format!("fields:{count}")})
            }
            Ok(_) => json!({"outcome": "failed", "detail": "no_changes"}),
            Err(_) => json!({"outcome": "failed", "detail": "field_not_rectifiable"}),
        },
        "restriction" => {
            db.dsr_restrict(
                workspace_id,
                &subjects,
                &["all".to_string()],
                &task.request_id,
            )
            .await?;
            json!({"outcome": "done", "detail": "restricted:all"})
        }
        "objection" => {
            let scope = if task.scope.is_empty() {
                vec!["direct_marketing".to_string()]
            } else {
                task.scope.clone()
            };
            db.dsr_restrict(workspace_id, &subjects, &scope, &task.request_id)
                .await?;
            json!({"outcome": "done", "detail": format!("objection:{}", scope.join("+"))})
        }
        // A score only orders leads for the sales team, but it is profiling:
        // answer with what it is made of.
        "automated_decision_review" => {
            let scores = db.dsr_lead_scores(workspace_id, &leads).await?;
            if scores.is_empty() {
                json!({"outcome": "not_found", "detail": "no_automated_decisions"})
            } else {
                json!({"outcome": "done", "detail": "lead_scoring", "data": {"lead_scores": scores}})
            }
        }
        _ => json!({"outcome": "failed", "detail": "unsupported_request_type"}),
    };
    Ok((answer, n))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_pydsr_signatures() {
        // Produced by pydsr.sign(b"shared-secret", b'{"a":1}', timestamp=1000).
        let header = "t=1000,v1=3e5d5dac3cdd1fe2aa15cde4037099d2f050940a00bc8441faff6a4c578ff645";
        assert!(verify_signature(
            b"shared-secret",
            header,
            br#"{"a":1}"#,
            1000
        ));
        assert!(!verify_signature(
            b"shared-secret",
            header,
            br#"{"a":2}"#,
            1000
        ));
        assert!(!verify_signature(
            b"shared-secret",
            header,
            br#"{"a":1}"#,
            5000
        ));
        assert!(!verify_signature(b"other", header, br#"{"a":1}"#, 1000));
    }
}
