//! `/rest/crm/*`: timeline, pipelines, leads, record lists and views, reports
//! and the PyOutreach message intake. See `docs/crm-api.md`.

use std::collections::{BTreeMap, HashMap};

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use squid_crm_auth::AuthContext;
use squid_crm_core::AppError;
use squid_crm_db::crm::activity::{ActivityInput, ActivityPatch, RecordRef, TimelineQuery};
use squid_crm_db::crm::field::{Field, Kind};
use squid_crm_db::crm::insight::ReportQuery;
use squid_crm_db::crm::lead::ConvertInput;
use squid_crm_db::crm::outreach::{ExternalPerson, Ingested, MessageEvent};
use squid_crm_db::crm::pipeline::{
    BoardQuery, MoveInput, PipelineInput, PipelinePatch, StageInput, StagePatch,
};
use squid_crm_db::crm::query::{RecordQuery, MAX_PAGE};
use squid_crm_db::crm::view::{ViewInput, ViewPatch};
use squid_crm_db::crm::voxora::VoxoraCall;
use squid_crm_db::crm::CrmError;
use uuid::Uuid;

use crate::graphql::has_permission;
use crate::rest::{
    csv_response, emit_webhooks, require, require_capability, role_can, send_webhooks, Capability,
};
use crate::AppState;

const MAX_BULK: usize = 200;
const MAX_IMPORT: usize = 2000;
const MAX_EXPORT: i64 = 10_000;

pub(crate) enum Fail {
    App(AppError),
    /// Fields a stage needs, as (key, label).
    Missing(Vec<(String, String)>),
}

pub(crate) type Answer<T = Json<Value>> = Result<T, Fail>;

impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        match self {
            Fail::App(error) => error.into_response(),
            Fail::Missing(fields) => {
                let labels: Vec<&str> = fields.iter().map(|f| f.1.as_str()).collect();
                let body = json!({
                    "statusCode": 409,
                    "error": "ConflictException",
                    "messages": [format!("This stage needs: {}", labels.join(", "))],
                    "code": "MISSING_FIELDS",
                    "missingFields": fields.iter().map(|(key, label)| json!({"key": key, "label": label})).collect::<Vec<_>>(),
                });
                (StatusCode::CONFLICT, Json(body)).into_response()
            }
        }
    }
}

impl From<AppError> for Fail {
    fn from(error: AppError) -> Self {
        Fail::App(error)
    }
}

impl From<anyhow::Error> for Fail {
    fn from(error: anyhow::Error) -> Self {
        match error.downcast::<CrmError>() {
            Ok(CrmError::Invalid(message)) => Fail::App(AppError::BadRequest(message)),
            Ok(CrmError::NotFound(message)) => Fail::App(AppError::NotFound(message)),
            Ok(CrmError::Conflict(message)) => Fail::App(AppError::Conflict(message)),
            Ok(CrmError::Forbidden(message)) => Fail::App(AppError::Forbidden(message)),
            Ok(CrmError::Busy(message)) => Fail::App(AppError::TooManyRequests(message)),
            Ok(CrmError::MissingFields(fields)) => Fail::Missing(fields),
            Err(error) => Fail::App(AppError::Internal(error)),
        }
    }
}

pub(crate) fn bad(message: impl Into<String>) -> Fail {
    Fail::App(AppError::BadRequest(message.into()))
}

/// Parse a body so that the client is told what is wrong with it.
pub(crate) fn body<T: DeserializeOwned>(bytes: &[u8]) -> Answer<T> {
    serde_json::from_slice(bytes).map_err(|error| bad(format!("Invalid body: {error}")))
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/rest/crm/config", get(config))
        .route("/rest/crm/records/{object}", post(create_record))
        .route(
            "/rest/crm/records/{object}/{id}",
            get(read_record).patch(update_record).delete(delete_record),
        )
        .route(
            "/rest/crm/records/{object}/{id}/restore",
            post(restore_record),
        )
        .route(
            "/rest/crm/records/{object}/{id}/timeline",
            get(record_timeline),
        )
        .route(
            "/rest/crm/records/{object}/{id}/associations",
            get(associations),
        )
        .route("/rest/crm/fields/{object}", get(fields))
        .route("/rest/crm/query/{object}", post(query))
        .route("/rest/crm/bulk/{object}", post(bulk))
        .route("/rest/crm/export/{object}", post(export))
        .route("/rest/crm/import/{object}", post(import))
        .route(
            "/rest/crm/activities",
            get(activities).post(create_activity),
        )
        .route(
            "/rest/crm/activities/{id}",
            patch(update_activity).delete(delete_activity),
        )
        .route("/rest/crm/associations", post(create_association))
        .route(
            "/rest/crm/associations/{id}",
            axum::routing::delete(delete_association),
        )
        .route("/rest/crm/pipelines", get(pipelines).post(create_pipeline))
        .route(
            "/rest/crm/pipelines/{id}",
            patch(update_pipeline).delete(delete_pipeline),
        )
        .route("/rest/crm/pipelines/{id}/board", get(board))
        .route("/rest/crm/pipelines/{id}/stages", post(create_stage))
        .route(
            "/rest/crm/stages/{id}",
            patch(update_stage).delete(delete_stage),
        )
        .route("/rest/crm/opportunities/{id}/move", post(move_opportunity))
        .route("/rest/crm/opportunities/{id}/history", get(stage_history))
        .route("/rest/crm/leads/{id}/matches", get(lead_matches))
        .route("/rest/crm/leads/{id}/convert", post(convert_lead))
        .route("/rest/crm/views/{object}", get(views).post(create_view))
        .route(
            "/rest/crm/saved-views/{id}",
            patch(update_view).delete(delete_view),
        )
        .route(
            "/rest/crm/preferences/{key}",
            get(preference).put(set_preference),
        )
        .route("/rest/crm/dashboard", get(dashboard))
        .route("/rest/crm/reports/{name}", get(report))
        .route("/rest/crm/data-quality", get(data_quality))
        .route("/rest/crm/duplicates/{object}", get(duplicates))
        .route(
            "/rest/crm/duplicates/{object}/dismiss",
            post(dismiss_duplicate),
        )
        .route("/rest/crm/duplicates/{object}/merge", post(merge))
        .route(
            "/rest/crm/ingest/pyoutreach/messages",
            post(ingest_messages),
        )
        .route("/rest/crm/ingest/pyoutreach/people", post(ingest_people))
        .route("/rest/crm/ingest/voxora/calls", post(ingest_calls))
}

async fn may_configure(state: &AppState, headers: &HeaderMap) -> Answer<AuthContext> {
    let auth = require(state, headers).await?;
    if has_permission(state, &auth, "DATA_MODEL")
        .await
        .map_err(|e| AppError::Forbidden(e.message))?
    {
        Ok(auth)
    } else {
        Err(
            AppError::Forbidden("You do not have permission to configure this workspace".into())
                .into(),
        )
    }
}

/// Tell webhooks about a change, with the record as the REST API shows it.
/// Custom objects have never sent webhooks and still do not.
pub(crate) async fn announce(
    state: &AppState,
    workspace_id: Uuid,
    object: &str,
    id: Uuid,
    action: &str,
) {
    match record_payload(state, workspace_id, object, id).await {
        Ok(Some(record)) => {
            emit_webhooks(state, workspace_id, &format!("{object}.{action}"), record).await
        }
        Ok(None) => {}
        Err(error) => tracing::error!(%error, object, %id, "webhook payload could not be read"),
    }
}

/// A record as webhooks carry it. None for custom objects, or if it is gone.
pub(crate) async fn record_payload(
    state: &AppState,
    workspace_id: Uuid,
    object: &str,
    id: Uuid,
) -> anyhow::Result<Option<Value>> {
    let db = &state.db;
    Ok(match object {
        "person" => db
            .get_person(workspace_id, id)
            .await?
            .map(serde_json::to_value),
        "company" => db
            .get_company(workspace_id, id)
            .await?
            .map(serde_json::to_value),
        "opportunity" => db
            .get_opportunity(workspace_id, id)
            .await?
            .map(serde_json::to_value),
        "task" => db
            .get_task(workspace_id, id)
            .await?
            .map(serde_json::to_value),
        "note" => db
            .get_note(workspace_id, id)
            .await?
            .map(serde_json::to_value),
        "lead" => {
            let mut record = match db.read_record(workspace_id, "lead", id).await {
                Ok(mut record) => record["fields"].take(),
                Err(error)
                    if matches!(
                        error.downcast_ref::<CrmError>(),
                        Some(CrmError::NotFound(_))
                    ) =>
                {
                    return Ok(None)
                }
                Err(error) => return Err(error),
            };
            record["id"] = json!(id);
            Some(Ok(record))
        }
        _ => None,
    }
    .transpose()?)
}

async fn announce_gone(state: &AppState, workspace_id: Uuid, object: &str, id: Uuid, soft: bool) {
    if matches!(
        object,
        "person" | "company" | "opportunity" | "task" | "note" | "lead"
    ) {
        let action = if soft { "soft_deleted" } else { "deleted" };
        emit_webhooks(
            state,
            workspace_id,
            &format!("{object}.{action}"),
            json!({"id": id}),
        )
        .await;
    }
}

/// What the client may offer this caller.
async fn config(State(state): State<AppState>, headers: HeaderMap) -> Answer {
    let auth = require(&state, &headers).await?;
    let can = |capability| role_can(&state, &auth, capability);
    Ok(Json(json!({
        "leads": state.db.has_leads(auth.workspace_id).await?,
        "memberId": state.db.member_id(auth.workspace_id, auth.user_id).await?,
        // The member sees where text would go before asking.
        "assist": state.config.ai.as_ref().map(|ai| json!({
            "model": ai.model,
            "host": reqwest::Url::parse(&ai.base_url).ok().and_then(|u| u.host_str().map(str::to_string)),
        })),
        "can": {
            "read": can(Capability::Read).await?,
            "update": can(Capability::Update).await?,
            "archive": can(Capability::SoftDelete).await?,
            "destroy": can(Capability::Destroy).await?,
            "shareViews": has_permission(&state, &auth, "VIEWS").await.unwrap_or(false),
            "configure": has_permission(&state, &auth, "DATA_MODEL").await.unwrap_or(false),
            "automate": has_permission(&state, &auth, "WORKFLOWS").await.unwrap_or(false),
            "connect": has_permission(&state, &auth, "API_KEYS_AND_WEBHOOKS").await.unwrap_or(false),
        },
    })))
}

// ----- records --------------------------------------------------------------

async fn fields(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(object): Path<String>,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Read).await?;
    let object = state.db.crm_object(auth.workspace_id, &object).await?;
    let fields = state.db.crm_fields(auth.workspace_id, &object).await?;
    Ok(Json(json!({"object": object, "fields": fields})))
}

async fn query(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(object): Path<String>,
    bytes: axum::body::Bytes,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Read).await?;
    let object = state.db.crm_object(auth.workspace_id, &object).await?;
    let query: RecordQuery = body(&bytes)?;
    Ok(Json(
        state
            .db
            .query_records(auth.workspace_id, &object, &query, auth.user_id)
            .await?,
    ))
}

async fn read_record(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((object, id)): Path<(String, Uuid)>,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Read).await?;
    let object = state.db.crm_object(auth.workspace_id, &object).await?;
    let mut record = state.db.read_record(auth.workspace_id, &object, id).await?;
    record["object"] = json!(object);
    Ok(Json(record))
}

async fn create_record(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(object): Path<String>,
    bytes: axum::body::Bytes,
) -> Answer<(StatusCode, Json<Value>)> {
    let auth = require_capability(&state, &headers, Capability::Update).await?;
    let object = state.db.crm_object(auth.workspace_id, &object).await?;
    let id = state
        .db
        .write_record(
            auth.workspace_id,
            &object,
            None,
            &body::<Map<String, Value>>(&bytes)?,
        )
        .await?;
    announce(&state, auth.workspace_id, &object, id, "created").await;
    let record = state.db.read_record(auth.workspace_id, &object, id).await?;
    Ok((StatusCode::CREATED, Json(record)))
}

async fn update_record(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((object, id)): Path<(String, Uuid)>,
    bytes: axum::body::Bytes,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Update).await?;
    let object = state.db.crm_object(auth.workspace_id, &object).await?;
    state
        .db
        .write_record(
            auth.workspace_id,
            &object,
            Some(id),
            &body::<Map<String, Value>>(&bytes)?,
        )
        .await?;
    announce(&state, auth.workspace_id, &object, id, "updated").await;
    Ok(Json(
        state.db.read_record(auth.workspace_id, &object, id).await?,
    ))
}

#[derive(Deserialize)]
struct DeleteParams {
    /// Delete for good instead of archiving.
    #[serde(default)]
    permanent: bool,
}

async fn delete_record(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((object, id)): Path<(String, Uuid)>,
    Query(params): Query<DeleteParams>,
) -> Answer {
    let capability = if params.permanent {
        Capability::Destroy
    } else {
        Capability::SoftDelete
    };
    let auth = require_capability(&state, &headers, capability).await?;
    let object = state.db.crm_object(auth.workspace_id, &object).await?;
    let done = if params.permanent {
        state
            .db
            .destroy_record(auth.workspace_id, &object, id)
            .await?
    } else {
        state
            .db
            .archive_record(auth.workspace_id, &object, id, true)
            .await?
    };
    if !done {
        return Err(AppError::NotFound("Record not found".into()).into());
    }
    announce_gone(&state, auth.workspace_id, &object, id, !params.permanent).await;
    Ok(Json(json!({"id": id})))
}

async fn restore_record(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((object, id)): Path<(String, Uuid)>,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Update).await?;
    let object = state.db.crm_object(auth.workspace_id, &object).await?;
    if !state
        .db
        .archive_record(auth.workspace_id, &object, id, false)
        .await?
    {
        return Err(AppError::NotFound("Record not found".into()).into());
    }
    announce(&state, auth.workspace_id, &object, id, "restored").await;
    Ok(Json(json!({"id": id})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BulkInput {
    /// `update`, `archive`, `restore` or `delete`.
    action: String,
    ids: Vec<Uuid>,
    #[serde(default)]
    values: Map<String, Value>,
}

/// Each record is changed on its own; the answer says which failed and why.
async fn bulk(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(object): Path<String>,
    bytes: axum::body::Bytes,
) -> Answer {
    let auth = require(&state, &headers).await?;
    let input: BulkInput = body(&bytes)?;
    let capability = match input.action.as_str() {
        "update" | "restore" => Capability::Update,
        "archive" => Capability::SoftDelete,
        "delete" => Capability::Destroy,
        _ => return Err(bad("action must be update, archive, restore or delete")),
    };
    let auth = if role_can(&state, &auth, capability).await? {
        auth
    } else {
        return Err(AppError::Forbidden(
            "You do not have permission to perform this action".into(),
        )
        .into());
    };
    if input.ids.is_empty() || input.ids.len() > MAX_BULK {
        return Err(bad(format!("Choose 1 to {MAX_BULK} records")));
    }
    let workspace = auth.workspace_id;
    let object = state.db.crm_object(workspace, &object).await?;
    let mut done = Vec::new();
    let mut errors = Vec::new();
    for id in input.ids {
        let result = match input.action.as_str() {
            "update" => state
                .db
                .write_record(workspace, &object, Some(id), &input.values)
                .await
                .map(|_| true),
            "archive" => state.db.archive_record(workspace, &object, id, true).await,
            "restore" => state.db.archive_record(workspace, &object, id, false).await,
            _ => state.db.destroy_record(workspace, &object, id).await,
        };
        match result {
            Ok(true) => {
                match input.action.as_str() {
                    "update" => announce(&state, workspace, &object, id, "updated").await,
                    "archive" => announce_gone(&state, workspace, &object, id, true).await,
                    "delete" => announce_gone(&state, workspace, &object, id, false).await,
                    _ => announce(&state, workspace, &object, id, "restored").await,
                }
                done.push(id);
            }
            Ok(false) => errors.push(json!({"id": id, "message": "Record not found"})),
            Err(error) => match Fail::from(error) {
                Fail::App(AppError::Internal(error)) => {
                    return Err(Fail::App(AppError::Internal(error)))
                }
                Fail::App(error) => {
                    errors.push(json!({"id": id, "message": error.public_message()}))
                }
                missing => return Err(missing),
            },
        }
    }
    Ok(Json(json!({"done": done, "errors": errors})))
}

// ----- CSV ------------------------------------------------------------------

/// A spreadsheet runs a cell that starts like a formula.
fn cell(text: &str) -> String {
    if text.starts_with(['=', '@', '\t', '\r'])
        || (text.starts_with(['+', '-']) && text.contains(|c: char| c.is_alphabetic() || c == '('))
    {
        format!("'{text}")
    } else {
        text.to_string()
    }
}

/// Micros as a decimal, without going through a float.
fn decimal(micros: i64) -> String {
    let (whole, part) = (
        micros.unsigned_abs() / 1_000_000,
        micros.unsigned_abs() % 1_000_000,
    );
    let sign = if micros < 0 { "-" } else { "" };
    let fraction = format!("{part:06}");
    let fraction = fraction.trim_end_matches('0');
    if fraction.is_empty() {
        format!("{sign}{whole}")
    } else {
        format!("{sign}{whole}.{fraction}")
    }
}

fn micros(text: &str) -> Option<i64> {
    let text = text.trim().replace(',', "");
    let (sign, text) = text
        .strip_prefix('-')
        .map_or((1, text.as_str()), |rest| (-1, rest));
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    if (whole.is_empty() && fraction.is_empty())
        || fraction.len() > 6
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let whole: i64 = if whole.is_empty() {
        0
    } else {
        whole.parse().ok()?
    };
    let fraction: i64 = format!("{fraction:0<6}").parse().ok()?;
    whole
        .checked_mul(1_000_000)?
        .checked_add(fraction)?
        .checked_mul(sign)
}

/// Rows of a CSV file, quoted line breaks included.
fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut value = String::new();
    let mut quoted = false;
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                value.push('"');
            }
            '"' if quoted => quoted = false,
            '"' if value.is_empty() => quoted = true,
            ',' if !quoted => row.push(std::mem::take(&mut value)),
            '\r' if !quoted && chars.peek() == Some(&'\n') => {}
            '\n' if !quoted => {
                row.push(std::mem::take(&mut value));
                rows.push(std::mem::take(&mut row));
            }
            _ => value.push(c),
        }
    }
    if !value.is_empty() || !row.is_empty() {
        row.push(value);
        rows.push(row);
    }
    rows.retain(|row| row.iter().any(|value| !value.trim().is_empty()));
    rows
}

/// All records a query matches, as CSV. Without columns, every field that can
/// be imported again, custom fields included; related records are given by id
/// with their name next to it.
async fn export(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(object): Path<String>,
    bytes: axum::body::Bytes,
) -> Answer<Response> {
    let auth = require_capability(&state, &headers, Capability::Read).await?;
    let workspace = auth.workspace_id;
    let object = state.db.crm_object(workspace, &object).await?;
    let mut query: RecordQuery = body(&bytes)?;
    let fields = state.db.crm_fields(workspace, &object).await?;
    if query.columns.is_empty() {
        query.columns = fields
            .iter()
            .filter(|f| {
                f.group.is_none()
                    && (f.editable || f.custom || matches!(f.key.as_str(), "stageId" | "createdAt"))
            })
            .map(|f| f.key.clone())
            .collect();
    }
    let chosen: Vec<&Field> = query
        .columns
        .iter()
        .filter_map(|key| fields.iter().find(|f| &f.key == key))
        .collect();
    let mut header = vec!["id".to_string()];
    for field in &chosen {
        header.push(field.key.clone());
        match field.kind {
            Kind::Money => header.push(format!("{}Currency", field.key)),
            Kind::Relation => header.push(format!("{}Name", field.key)),
            _ => {}
        }
    }
    let mut rows = vec![header];
    query.limit = Some(MAX_PAGE);
    let mut offset = 0;
    // The engine takes 40 columns at a time.
    let parts: Vec<Vec<String>> = query.columns.chunks(40).map(<[String]>::to_vec).collect();
    loop {
        query.offset = Some(offset);
        let mut pages = Vec::new();
        for part in &parts {
            let part = RecordQuery {
                columns: part.clone(),
                group_by: None,
                ..query.clone()
            };
            pages.push(
                state
                    .db
                    .query_records(workspace, &object, &part, auth.user_id)
                    .await?,
            );
        }
        let total = pages.first().and_then(|p| p["total"].as_i64()).unwrap_or(0);
        if total > MAX_EXPORT {
            return Err(bad(format!(
                "{total} records match; narrow the filter to {MAX_EXPORT} or fewer"
            )));
        }
        let count = pages
            .first()
            .and_then(|p| p["records"].as_array())
            .map_or(0, Vec::len);
        let mut merged: BTreeMap<usize, Map<String, Value>> = BTreeMap::new();
        for page in &pages {
            for (index, record) in page["records"].as_array().into_iter().flatten().enumerate() {
                merged
                    .entry(index)
                    .or_default()
                    .extend(record.as_object().cloned().unwrap_or_default());
            }
        }
        for record in merged.values() {
            let mut row = vec![record["id"].as_str().unwrap_or_default().to_string()];
            for field in &chosen {
                let value = record.get(&field.key).unwrap_or(&Value::Null);
                match field.kind {
                    Kind::Money => {
                        let amount = value["amountMicros"].as_i64();
                        row.push(amount.map(decimal).unwrap_or_default());
                        row.push(
                            amount
                                .and(value["currencyCode"].as_str())
                                .unwrap_or_default()
                                .to_string(),
                        );
                    }
                    Kind::Relation => {
                        let id = value.as_str().unwrap_or_default();
                        let to = field.relation.as_deref().unwrap_or_default();
                        let name = pages
                            .iter()
                            .find_map(|p| p["labels"][to][id].as_str())
                            .unwrap_or_default();
                        row.push(id.to_string());
                        row.push(cell(name));
                    }
                    _ => row.push(match value {
                        Value::Null => String::new(),
                        Value::String(text) => cell(text),
                        other => other.to_string(),
                    }),
                }
            }
            rows.push(row);
        }
        offset += MAX_PAGE;
        if count == 0 || offset >= total {
            break;
        }
    }
    Ok(csv_response(rows)?)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ImportInput {
    csv: String,
    /// CSV column to field key; columns left out are ignored. Without it,
    /// columns named like a field are used.
    #[serde(default)]
    mapping: Option<HashMap<String, String>>,
    /// `id`, `email` or `name`: update the matching record instead of adding.
    #[serde(default)]
    match_by: Option<String>,
    #[serde(default)]
    dry_run: bool,
}

async fn import(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(object): Path<String>,
    bytes: axum::body::Bytes,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Update).await?;
    let workspace = auth.workspace_id;
    let object = state.db.crm_object(workspace, &object).await?;
    let input: ImportInput = body(&bytes)?;
    let fields = state.db.crm_fields(workspace, &object).await?;
    let mut rows = parse_csv(&input.csv).into_iter();
    let header = rows.next().ok_or_else(|| bad("The file is empty"))?;
    let known = |key: &str| {
        key == "id"
            || fields.iter().any(|f| {
                f.editable
                    && (f.key == key
                        || (f.kind == Kind::Money && format!("{}Currency", f.key) == key))
            })
    };
    let mut columns = Vec::new();
    for name in &header {
        let name = name.trim();
        let key = match &input.mapping {
            Some(mapping) => {
                let key = mapping.get(name).filter(|k| !k.is_empty()).cloned();
                if let Some(key) = key.as_ref().filter(|k| !known(k)) {
                    return Err(bad(format!("{key} cannot be imported")));
                }
                key
            }
            None => Some(name.to_string()).filter(|k| known(k)),
        };
        columns.push(key);
    }
    let used: Vec<&String> = columns.iter().flatten().collect();
    if used.is_empty() {
        return Err(bad("No column matches a field"));
    }
    if used.iter().collect::<std::collections::BTreeSet<_>>().len() != used.len() {
        return Err(bad("Two columns are mapped to the same field"));
    }
    if rows.len() > MAX_IMPORT {
        return Err(bad(format!(
            "{} rows; import at most {MAX_IMPORT} at a time",
            rows.len()
        )));
    }

    // Combine an amount with its currency; keep rows that cannot be read as
    // errors so row numbers stay right.
    let mut values = Vec::new();
    let mut numbers = Vec::new();
    let mut errors: Vec<(usize, String)> = Vec::new();
    for (index, row) in rows.enumerate() {
        let number = index + 2;
        let mut cells: HashMap<&str, String> = HashMap::new();
        for (key, value) in columns.iter().zip(&row) {
            if let Some(key) = key {
                // Undo what `cell` adds on export.
                let value = value
                    .strip_prefix('\'')
                    .filter(|v| v.starts_with(['=', '@', '+', '-']))
                    .unwrap_or(value);
                cells.insert(key, value.to_string());
            }
        }
        let mut record = Map::new();
        let mut problem = None;
        for (key, value) in &cells {
            let Some(field) = fields.iter().find(|f| &f.key == key) else {
                if *key == "id" {
                    record.insert("id".into(), json!(value));
                }
                continue;
            };
            if field.kind != Kind::Money || value.trim().is_empty() {
                record.insert((*key).into(), json!(value));
                continue;
            }
            let currency = cells
                .get(format!("{key}Currency").as_str())
                .cloned()
                .unwrap_or_default();
            match micros(value) {
                Some(amount) => {
                    record.insert(
                        (*key).into(),
                        json!({"amountMicros": amount, "currencyCode": currency}),
                    );
                }
                None => problem = Some(format!("{}: {value} is not an amount", field.label)),
            }
        }
        match problem {
            Some(problem) => errors.push((number, problem)),
            None => {
                values.push(record);
                numbers.push(number);
            }
        }
    }
    let result = state
        .db
        .import_records(
            workspace,
            &object,
            values,
            input.match_by.as_deref(),
            input.dry_run,
        )
        .await?;
    for id in &result.created {
        announce(&state, workspace, &object, *id, "created").await;
    }
    for id in &result.updated {
        announce(&state, workspace, &object, *id, "updated").await;
    }
    errors.extend(
        result
            .errors
            .into_iter()
            .map(|(index, message)| (numbers[index], message)),
    );
    errors.sort();
    Ok(Json(json!({
        "dryRun": input.dry_run,
        "created": result.created.len() + result.would_create,
        "updated": result.updated.len() + result.would_update,
        "errors": errors.iter().map(|(row, message)| json!({"row": row, "message": message})).collect::<Vec<_>>(),
        "ignoredColumns": header.iter().zip(&columns).filter(|(_, key)| key.is_none()).map(|(name, _)| name).collect::<Vec<_>>(),
    })))
}

// ----- timeline and associations --------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TimelineParams {
    /// Comma-separated kinds.
    kinds: Option<String>,
    source: Option<String>,
    from: Option<DateTime<Utc>>,
    to: Option<DateTime<Utc>>,
    cursor: Option<String>,
    #[serde(default)]
    ascending: bool,
    limit: Option<i64>,
}

async fn timeline(
    state: &AppState,
    workspace_id: Uuid,
    target: Option<RecordRef>,
    params: TimelineParams,
) -> Answer {
    let limit = params.limit.unwrap_or(50).clamp(1, 200);
    let cursor = params
        .cursor
        .as_deref()
        .map(|raw| {
            let (at, id) = raw.split_once('_')?;
            Some((
                DateTime::from_timestamp_micros(at.parse().ok()?)?,
                id.parse().ok()?,
            ))
        })
        .map(|cursor| cursor.ok_or_else(|| bad("Invalid cursor")))
        .transpose()?;
    let query = TimelineQuery {
        target,
        kinds: params
            .kinds
            .iter()
            .flat_map(|k| k.split(','))
            .filter(|k| !k.is_empty())
            .map(str::to_string)
            .collect(),
        source: params.source,
        from: params.from,
        to: params.to,
        cursor,
        ascending: params.ascending,
        limit: limit + 1,
    };
    let mut items = state.db.timeline(workspace_id, &query).await?;
    let more = items.len() as i64 > limit;
    items.truncate(limit as usize);
    let next = items.last().filter(|_| more).and_then(|item| {
        let at: DateTime<Utc> = item["occurredAt"].as_str()?.parse().ok()?;
        Some(format!(
            "{}_{}",
            at.timestamp_micros(),
            item["id"].as_str()?
        ))
    });
    Ok(Json(json!({"items": items, "nextCursor": next})))
}

async fn record_timeline(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((object, id)): Path<(String, Uuid)>,
    Query(params): Query<TimelineParams>,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Read).await?;
    let object = state.db.crm_object(auth.workspace_id, &object).await?;
    timeline(
        &state,
        auth.workspace_id,
        Some(RecordRef { object, id }),
        params,
    )
    .await
}

async fn activities(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<TimelineParams>,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Read).await?;
    timeline(&state, auth.workspace_id, None, params).await
}

/// Who logged it and through what: users write as themselves, API keys may
/// name the system they report for.
fn attribution(auth: &AuthContext, source: Option<&str>) -> Answer<(Value, String)> {
    if let Some(user) = auth.user_id {
        return Ok((json!({"type": "USER", "id": user}), "APP".into()));
    }
    let source = source.unwrap_or("API").trim().to_uppercase();
    let valid = !source.is_empty()
        && source.len() <= 50
        && source
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b));
    // PYOUTREACH entries are built by the message intake, which keeps state in them.
    if !valid || matches!(source.as_str(), "APP" | "SYSTEM" | "PYOUTREACH") {
        return Err(bad("source must name your system (letters, digits, _ - .)"));
    }
    Ok((json!({"type": "API_KEY", "id": auth.api_key_id}), source))
}

async fn create_activity(
    State(state): State<AppState>,
    headers: HeaderMap,
    bytes: axum::body::Bytes,
) -> Answer<(StatusCode, Json<Value>)> {
    let auth = require_capability(&state, &headers, Capability::Update).await?;
    let input: ActivityInput = body(&bytes)?;
    let (actor, source) = attribution(&auth, input.source.as_deref())?;
    let (id, created) = state
        .db
        .create_activity(auth.workspace_id, &input, &actor, &source)
        .await?;
    if created {
        let event = state.db.activity_event(auth.workspace_id, id, true).await?;
        if let Some(event) = event {
            emit_webhooks(&state, auth.workspace_id, "activity.created", event).await;
        }
    }
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(json!({"id": id, "created": created}))))
}

async fn update_activity(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    bytes: axum::body::Bytes,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Update).await?;
    let patch: ActivityPatch = body(&bytes)?;
    state
        .db
        .update_activity(auth.workspace_id, id, &patch)
        .await?;
    Ok(Json(json!({"id": id})))
}

async fn delete_activity(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::SoftDelete).await?;
    state.db.delete_activity(auth.workspace_id, id).await?;
    Ok(Json(json!({"id": id})))
}

async fn associations(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((object, id)): Path<(String, Uuid)>,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Read).await?;
    let object = state.db.crm_object(auth.workspace_id, &object).await?;
    let items = state
        .db
        .associations(auth.workspace_id, &RecordRef { object, id })
        .await?;
    Ok(Json(json!({"associations": items})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AssociationInput {
    from: RecordRef,
    to: RecordRef,
    #[serde(default)]
    label: String,
}

async fn create_association(
    State(state): State<AppState>,
    headers: HeaderMap,
    bytes: axum::body::Bytes,
) -> Answer<(StatusCode, Json<Value>)> {
    let auth = require_capability(&state, &headers, Capability::Update).await?;
    let input: AssociationInput = body(&bytes)?;
    let id = state
        .db
        .create_association(auth.workspace_id, &input.from, &input.to, &input.label)
        .await?;
    Ok((StatusCode::CREATED, Json(json!({"id": id}))))
}

async fn delete_association(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Update).await?;
    state.db.delete_association(auth.workspace_id, id).await?;
    Ok(Json(json!({"id": id})))
}

// ----- pipelines and leads --------------------------------------------------

async fn pipelines(State(state): State<AppState>, headers: HeaderMap) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Read).await?;
    Ok(Json(
        json!({"pipelines": state.db.list_pipelines(auth.workspace_id).await?}),
    ))
}

async fn create_pipeline(
    State(state): State<AppState>,
    headers: HeaderMap,
    bytes: axum::body::Bytes,
) -> Answer<(StatusCode, Json<Value>)> {
    let auth = may_configure(&state, &headers).await?;
    let input: PipelineInput = body(&bytes)?;
    let id = state.db.create_pipeline(auth.workspace_id, &input).await?;
    Ok((StatusCode::CREATED, Json(json!({"id": id}))))
}

async fn update_pipeline(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    bytes: axum::body::Bytes,
) -> Answer {
    let auth = may_configure(&state, &headers).await?;
    let patch: PipelinePatch = body(&bytes)?;
    state
        .db
        .update_pipeline(auth.workspace_id, id, &patch)
        .await?;
    Ok(Json(json!({"id": id})))
}

async fn delete_pipeline(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Answer {
    let auth = may_configure(&state, &headers).await?;
    state.db.delete_pipeline(auth.workspace_id, id).await?;
    Ok(Json(json!({"id": id})))
}

async fn create_stage(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    bytes: axum::body::Bytes,
) -> Answer<(StatusCode, Json<Value>)> {
    let auth = may_configure(&state, &headers).await?;
    let input: StageInput = body(&bytes)?;
    let id = state.db.create_stage(auth.workspace_id, id, &input).await?;
    Ok((StatusCode::CREATED, Json(json!({"id": id}))))
}

async fn update_stage(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    bytes: axum::body::Bytes,
) -> Answer {
    let auth = may_configure(&state, &headers).await?;
    let patch: StagePatch = body(&bytes)?;
    state.db.update_stage(auth.workspace_id, id, &patch).await?;
    Ok(Json(json!({"id": id})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeleteStageParams {
    move_to: Option<Uuid>,
}

async fn delete_stage(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Query(params): Query<DeleteStageParams>,
) -> Answer {
    let auth = may_configure(&state, &headers).await?;
    let moved = state
        .db
        .delete_stage(auth.workspace_id, id, params.move_to)
        .await?;
    for deal in &moved {
        announce(&state, auth.workspace_id, "opportunity", *deal, "updated").await;
    }
    Ok(Json(json!({"id": id, "moved": moved.len()})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BoardParams {
    owner_id: Option<String>,
    search: Option<String>,
    limit: Option<i64>,
}

async fn board(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Query(params): Query<BoardParams>,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Read).await?;
    let owner_id = member_param(&state, &auth, params.owner_id.as_deref()).await?;
    let query = BoardQuery {
        owner_id,
        search: params.search,
        limit: params.limit.unwrap_or(50),
    };
    Ok(Json(
        state
            .db
            .pipeline_board(auth.workspace_id, id, &query)
            .await?,
    ))
}

/// A member id, or `me`.
async fn member_param(
    state: &AppState,
    auth: &AuthContext,
    raw: Option<&str>,
) -> Answer<Option<Uuid>> {
    match raw {
        None | Some("") => Ok(None),
        Some("me") => Ok(Some(
            state
                .db
                .member_id(auth.workspace_id, auth.user_id)
                .await?
                .unwrap_or_default(),
        )),
        Some(id) => Ok(Some(id.parse().map_err(|_| bad("Invalid member id"))?)),
    }
}

async fn move_opportunity(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    bytes: axum::body::Bytes,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Update).await?;
    let input: MoveInput = body(&bytes)?;
    let (changed, from) = state
        .db
        .move_opportunity(auth.workspace_id, id, &input)
        .await?;
    // Reordering cards inside a stage changes nothing another system sees.
    if changed || !input.fields.is_empty() {
        announce(&state, auth.workspace_id, "opportunity", id, "updated").await;
    }
    Ok(Json(
        json!({"id": id, "stageChanged": changed, "from": from}),
    ))
}

async fn stage_history(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Read).await?;
    Ok(Json(
        json!({"history": state.db.stage_history(auth.workspace_id, id).await?}),
    ))
}

async fn lead_matches(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Read).await?;
    state.db.crm_object(auth.workspace_id, "lead").await?;
    Ok(Json(state.db.lead_matches(auth.workspace_id, id).await?))
}

async fn convert_lead(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    bytes: axum::body::Bytes,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Update).await?;
    let workspace = auth.workspace_id;
    state.db.crm_object(workspace, "lead").await?;
    let input: ConvertInput = body(&bytes)?;
    let done = state.db.convert_lead(workspace, id, &input).await?;
    // The company first: the person and deal refer to it.
    if let Some((company, true)) = done.company {
        announce(&state, workspace, "company", company, "created").await;
    }
    announce(
        &state,
        workspace,
        "person",
        done.person.0,
        if done.person.1 { "created" } else { "updated" },
    )
    .await;
    if let Some(deal) = done.opportunity {
        announce(&state, workspace, "opportunity", deal, "created").await;
    }
    announce(&state, workspace, "lead", id, "converted").await;
    Ok(Json(json!({
        "leadId": id,
        "personId": done.person.0,
        "companyId": done.company.map(|c| c.0),
        "opportunityId": done.opportunity,
    })))
}

// ----- views, preferences, insight ------------------------------------------

async fn share_allowed(state: &AppState, auth: &AuthContext) -> Answer<()> {
    if has_permission(state, auth, "VIEWS")
        .await
        .map_err(|e| AppError::Forbidden(e.message))?
    {
        Ok(())
    } else {
        Err(AppError::Forbidden("You do not have permission to change shared views".into()).into())
    }
}

async fn views(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(object): Path<String>,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Read).await?;
    let object = state.db.crm_object(auth.workspace_id, &object).await?;
    let member = state.db.member_id(auth.workspace_id, auth.user_id).await?;
    Ok(Json(
        json!({"views": state.db.list_saved_views(auth.workspace_id, &object, member).await?}),
    ))
}

async fn create_view(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(object): Path<String>,
    bytes: axum::body::Bytes,
) -> Answer<(StatusCode, Json<Value>)> {
    let auth = require_capability(&state, &headers, Capability::Read).await?;
    let input: ViewInput = body(&bytes)?;
    if input.shared {
        share_allowed(&state, &auth).await?;
    }
    let object = state.db.crm_object(auth.workspace_id, &object).await?;
    let member = state.db.member_id(auth.workspace_id, auth.user_id).await?;
    let id = state
        .db
        .create_saved_view(auth.workspace_id, &object, &input, member)
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(
            state
                .db
                .get_saved_view(auth.workspace_id, id, member)
                .await?,
        ),
    ))
}

async fn update_view(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    bytes: axum::body::Bytes,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Read).await?;
    let patch: ViewPatch = body(&bytes)?;
    let member = state.db.member_id(auth.workspace_id, auth.user_id).await?;
    let view = state
        .db
        .get_saved_view(auth.workspace_id, id, member)
        .await?;
    if view["shared"] == true || patch.shared == Some(true) {
        share_allowed(&state, &auth).await?;
    }
    state
        .db
        .update_saved_view(auth.workspace_id, id, &patch, member)
        .await?;
    Ok(Json(
        state
            .db
            .get_saved_view(auth.workspace_id, id, member)
            .await?,
    ))
}

async fn delete_view(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Read).await?;
    let member = state.db.member_id(auth.workspace_id, auth.user_id).await?;
    if state
        .db
        .get_saved_view(auth.workspace_id, id, member)
        .await?["shared"]
        == true
    {
        share_allowed(&state, &auth).await?;
    }
    state
        .db
        .delete_saved_view(auth.workspace_id, id, member)
        .await?;
    Ok(Json(json!({"id": id})))
}

fn user(auth: &AuthContext) -> Answer<Uuid> {
    auth.user_id
        .ok_or_else(|| AppError::Forbidden("API keys have no preferences".into()).into())
}

async fn preference(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> Answer {
    let auth = require(&state, &headers).await?;
    Ok(Json(
        json!({"value": state.db.preference(auth.workspace_id, user(&auth)?, &key).await?}),
    ))
}

async fn set_preference(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(key): Path<String>,
    bytes: axum::body::Bytes,
) -> Answer {
    #[derive(Deserialize)]
    struct Input {
        value: Value,
    }
    let auth = require(&state, &headers).await?;
    let input: Input = body(&bytes)?;
    state
        .db
        .set_preference(auth.workspace_id, user(&auth)?, &key, &input.value)
        .await?;
    Ok(Json(json!({"value": input.value})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InsightParams {
    from: Option<DateTime<Utc>>,
    to: Option<DateTime<Utc>>,
    pipeline_id: Option<Uuid>,
    owner_id: Option<String>,
    time_zone: Option<String>,
    #[serde(default)]
    mine: bool,
}

async fn dashboard(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<InsightParams>,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Read).await?;
    Ok(Json(
        state
            .db
            .dashboard(
                auth.workspace_id,
                auth.user_id,
                params.time_zone.as_deref(),
                params.mine,
            )
            .await?,
    ))
}

async fn report(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
    Query(params): Query<InsightParams>,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Read).await?;
    let query = ReportQuery {
        from: params.from,
        to: params.to,
        pipeline_id: params.pipeline_id,
        owner_id: member_param(&state, &auth, params.owner_id.as_deref()).await?,
        time_zone: params.time_zone,
    };
    Ok(Json(
        state.db.report(auth.workspace_id, &name, &query).await?,
    ))
}

async fn data_quality(State(state): State<AppState>, headers: HeaderMap) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Read).await?;
    Ok(Json(
        json!({"checks": state.db.data_quality(auth.workspace_id).await?}),
    ))
}

async fn duplicates(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(object): Path<String>,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Read).await?;
    let object = state.db.crm_object(auth.workspace_id, &object).await?;
    Ok(Json(
        json!({"pairs": state.db.duplicates(auth.workspace_id, &object, 100).await?}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DismissInput {
    ids: [Uuid; 2],
}

async fn dismiss_duplicate(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(object): Path<String>,
    bytes: axum::body::Bytes,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Update).await?;
    let object = state.db.crm_object(auth.workspace_id, &object).await?;
    let DismissInput { ids: [a, b] } = body(&bytes)?;
    state
        .db
        .dismiss_duplicate(auth.workspace_id, &object, a, b)
        .await?;
    Ok(Json(json!({"dismissed": true})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MergeInput {
    keep: Uuid,
    merge: Vec<Uuid>,
}

async fn merge(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(object): Path<String>,
    bytes: axum::body::Bytes,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Update).await?;
    if !role_can(&state, &auth, Capability::SoftDelete).await? {
        return Err(
            AppError::Forbidden("Merging archives records, which you may not do".into()).into(),
        );
    }
    let input: MergeInput = body(&bytes)?;
    let workspace = auth.workspace_id;
    let object = state.db.crm_object(workspace, &object).await?;
    match object.as_str() {
        "company" => {
            state
                .db
                .merge_companies(workspace, input.keep, &input.merge)
                .await?
        }
        "person" => {
            if input.merge.is_empty() || input.merge.len() > 20 || input.merge.contains(&input.keep)
            {
                return Err(bad("Choose 1 to 20 other people"));
            }
            let ids: Vec<Uuid> = std::iter::once(input.keep)
                .chain(input.merge.iter().copied())
                .collect();
            state
                .db
                .merge_people(workspace, &ids, 0, false)
                .await?
                .ok_or_else(|| AppError::NotFound("Person not found".into()))?;
        }
        _ => return Err(bad("Only people and companies can be merged")),
    }
    announce_merge(&state, workspace, &object, input.keep, &input.merge).await;
    Ok(Json(json!({"id": input.keep})))
}

pub(crate) async fn announce_merge(
    state: &AppState,
    workspace_id: Uuid,
    object: &str,
    keep: Uuid,
    merged: &[Uuid],
) {
    announce(state, workspace_id, object, keep, "updated").await;
    for id in merged.iter().filter(|id| **id != keep) {
        announce_gone(state, workspace_id, object, *id, true).await;
    }
}

// ----- PyOutreach -----------------------------------------------------------

/// One row, an array, or `{"records": [...]}`: whatever the sender batches.
fn rows<T: DeserializeOwned>(bytes: &[u8]) -> Answer<Vec<T>> {
    let value: Value = body(bytes)?;
    let items = match value {
        Value::Array(items) => items,
        Value::Object(mut map) if map.contains_key("records") => match map.remove("records") {
            Some(Value::Array(items)) => items,
            _ => return Err(bad("records must be an array")),
        },
        one => vec![one],
    };
    if items.len() > 1000 {
        return Err(bad("At most 1000 rows"));
    }
    items
        .into_iter()
        .enumerate()
        .map(|(i, item)| serde_json::from_value(item).map_err(|e| bad(format!("Row {i}: {e}"))))
        .collect()
}

/// The operation a webhook names to get `activity.created` for messages from
/// PyOutreach and calls from Voxora-Studio too.
const REPORTED: &str = "activity.reported";

/// Tell webhooks about calls and messages that another of our systems made.
/// Only those that ask for it: a journey that starts on `activity.created` would
/// hear about its own mail and start again.
async fn announce_reported(state: &AppState, workspace_id: Uuid, ids: &[Uuid]) -> Answer<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let mut hooks = state.db.list_webhooks(workspace_id).await?;
    hooks.retain(|hook| hook.operations.iter().any(|name| name == REPORTED));
    if hooks.is_empty() {
        return Ok(());
    }
    for id in ids {
        if let Some(event) = state.db.activity_event(workspace_id, *id, false).await? {
            send_webhooks(
                state,
                workspace_id,
                hooks.clone(),
                "activity.created",
                event,
            )
            .await;
        }
    }
    Ok(())
}

async fn ingest_messages(
    State(state): State<AppState>,
    headers: HeaderMap,
    bytes: axum::body::Bytes,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Update).await?;
    let mut counts = [0usize; 4];
    let mut new = Vec::new();
    for event in rows::<MessageEvent>(&bytes)? {
        let (outcome, id) = state
            .db
            .ingest_message_event(auth.workspace_id, &event)
            .await?;
        counts[match outcome {
            Ingested::Applied => 0,
            Ingested::Duplicate => 1,
            Ingested::Unmatched => 2,
            Ingested::Ignored => 3,
        }] += 1;
        new.extend(id);
    }
    announce_reported(&state, auth.workspace_id, &new).await?;
    let [applied, duplicates, unmatched, ignored] = counts;
    Ok(Json(
        json!({"applied": applied, "duplicates": duplicates, "unmatched": unmatched, "ignored": ignored}),
    ))
}

/// Finished calls from Voxora-Studio.
async fn ingest_calls(
    State(state): State<AppState>,
    headers: HeaderMap,
    bytes: axum::body::Bytes,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Update).await?;
    let mut counts = [0usize; 4];
    let mut new = Vec::new();
    for call in rows::<VoxoraCall>(&bytes)? {
        let (outcome, id) = state
            .db
            .ingest_voxora_call(auth.workspace_id, &call)
            .await?;
        counts[outcome as usize] += 1;
        new.extend(id);
    }
    announce_reported(&state, auth.workspace_id, &new).await?;
    let [applied, updated, unmatched, ignored] = counts;
    Ok(Json(
        json!({"applied": applied, "updated": updated, "unmatched": unmatched, "ignored": ignored}),
    ))
}

async fn ingest_people(
    State(state): State<AppState>,
    headers: HeaderMap,
    bytes: axum::body::Bytes,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Update).await?;
    let (mut linked, mut unknown) = (0, 0);
    for link in rows::<ExternalPerson>(&bytes)? {
        let known = state
            .db
            .link_external_person(auth.workspace_id, &link)
            .await?;
        if let Some(messages) = known {
            linked += 1;
            announce_reported(&state, auth.workspace_id, &messages).await?;
        } else {
            unknown += 1;
        }
    }
    Ok(Json(json!({"linked": linked, "unknown": unknown})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_keeps_quoted_line_breaks_and_quotes() {
        assert_eq!(
            parse_csv("\u{feff}a,b\r\n\"x\ny\",\"say \"\"hi\"\"\"\r\n,\n1,"),
            vec![vec!["a", "b"], vec!["x\ny", "say \"hi\""], vec!["1", ""]]
        );
    }

    #[test]
    fn amounts_are_exact() {
        for text in ["0.1", "1234567.89", "-3", "0.000001"] {
            assert_eq!(decimal(micros(text).unwrap()), text);
        }
        assert_eq!(micros("1,250.50"), Some(1_250_500_000));
        for text in ["", ".", "1.2.3", "1e5", "abc", "0.1234567"] {
            assert_eq!(micros(text), None, "{text}");
        }
    }

    #[test]
    fn formulas_are_escaped_but_phones_and_numbers_are_not() {
        assert_eq!(cell("=1+1"), "'=1+1");
        assert_eq!(cell("+SUM(A1)"), "'+SUM(A1)");
        assert_eq!(cell("+44 20 7946 0000"), "+44 20 7946 0000");
        assert_eq!(cell("-5"), "-5");
    }
}
