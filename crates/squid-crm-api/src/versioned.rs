//! `/api/v1/crm/`: the same routes, answering as
//! schemas/shared/response.v1.json. Sign-in, rights and `Idempotency-Key` are
//! those of the route behind it. Only here: a limit per caller.
//!
//! | `/api/v1/crm/` | |
//! |---|---|
//! | `contacts`, `companies`, `leads`, `opportunities` | The CRM's records. `GET` on one of these lists them: `limit`, `offset`, `search` |
//! | `tasks`, `notes` | `/rest/tasks`, `/rest/notes` |
//! | anything else, such as `activities` | `/rest/crm/…` |

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::{to_bytes, Body};
use axum::extract::{OriginalUri, Query, Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use tower::ServiceExt;
use uuid::Uuid;

use crate::{resolve_auth, AppState};

const PREFIX: &str = "/api/v1/crm";
const MAX_BODY: usize = 32 * 1024 * 1024;
const MINUTE: Duration = Duration::from_secs(60);
const RECORDS: &[(&str, &str)] = &[
    ("contacts", "person"),
    ("companies", "company"),
    ("leads", "lead"),
    ("opportunities", "opportunity"),
];

type Windows = HashMap<Vec<u8>, (Instant, u32)>;

#[derive(Clone)]
struct Api {
    inner: Router,
    state: AppState,
    per_minute: u32,
    calls: Arc<Mutex<Windows>>,
}

/// `inner`, and beside it the versioned API. `per_minute` 0 is no limit.
pub fn beside(inner: Router, state: AppState, per_minute: u32) -> Router {
    let api = Api {
        inner,
        state,
        per_minute,
        calls: Arc::default(),
    };
    // Not a route: its path parameters would reach the route it asks.
    Router::new().fallback(either).with_state(api)
}

pub fn limit_from_env() -> u32 {
    std::env::var("API_RATE_LIMIT_PER_MINUTE")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(1200)
}

async fn either(State(api): State<Api>, mut request: Request) -> Response {
    // The router inside sets it again, to the address it is asked.
    request.extensions_mut().remove::<OriginalUri>();
    let ours = request
        .uri()
        .path()
        .strip_prefix(PREFIX)
        .is_some_and(|rest| rest.starts_with('/'));
    if ours {
        return api.serve(request).await;
    }
    run(api.inner, request).await
}

async fn run(inner: Router, request: Request) -> Response {
    match inner.oneshot(request).await {
        Ok(response) => response,
        Err(never) => match never {},
    }
}

impl Api {
    async fn serve(self, mut request: Request) -> Response {
        let headers = request.headers();
        let id = headers
            .get("x-request-id")
            .or_else(|| headers.get("x-correlation-id"))
            .and_then(|v| v.to_str().ok())
            .filter(|v| (1..=100).contains(&v.len()))
            .map_or_else(|| Uuid::new_v4().to_string(), str::to_string);
        let mut meta = json!({"request_id": id, "tenant_id": null, "api_version": "v1"});
        let mut caller = Sha256::new();
        for name in [header::AUTHORIZATION, header::COOKIE] {
            caller.update(headers.get(name).map_or(&b""[..], HeaderValue::as_bytes));
        }
        if !self.within_limit(caller.finalize().to_vec()) {
            let message = "too many requests: try again in a minute";
            let mut response = failed(StatusCode::TOO_MANY_REQUESTS, message.into(), None, meta);
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
            return response;
        }
        if let Some(auth) = resolve_auth(&self.state, headers).await {
            meta["tenant_id"] = json!(auth.workspace_id);
        }
        if let Ok(value) = HeaderValue::from_str(&id) {
            request.headers_mut().insert("x-request-id", value);
        }
        if let Err(message) = translate(&mut request) {
            return failed(StatusCode::BAD_REQUEST, message.into(), None, meta);
        }

        let (parts, body) = run(self.inner, request).await.into_parts();
        let is_json = parts
            .headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("application/json"));
        if parts.status.is_success() && !is_json && parts.headers.contains_key(header::CONTENT_TYPE)
        {
            // A file, such as an export.
            return Response::from_parts(parts, body);
        }
        let bytes = to_bytes(body, MAX_BODY).await.unwrap_or_default();
        let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        let mut response = if parts.status.is_success() {
            // An envelope is a body, which 204 may not have.
            let status = match parts.status {
                StatusCode::NO_CONTENT => StatusCode::OK,
                other => other,
            };
            let envelope = json!({"success": true, "data": body, "meta": meta, "error": null});
            (status, Json(envelope)).into_response()
        } else {
            let message = body["messages"][0]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| match String::from_utf8_lossy(&bytes) {
                    text if text.is_empty() || is_json => parts.status.to_string(),
                    text => text.into_owned(),
                });
            let details: Map<String, Value> = body
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(key, _)| !["statusCode", "error", "messages"].contains(&key.as_str()))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            let details = (!details.is_empty()).then_some(details);
            // The routes say 403 to somebody who is not signed in, too.
            let status = match parts.status {
                StatusCode::FORBIDDEN if meta["tenant_id"].is_null() => StatusCode::UNAUTHORIZED,
                other => other,
            };
            failed(status, message, details, meta)
        };
        for name in ["idempotency-replayed", "x-correlation-id", "retry-after"] {
            if let Some(value) = parts.headers.get(name) {
                response.headers_mut().insert(name, value.clone());
            }
        }
        response
    }

    fn within_limit(&self, caller: Vec<u8>) -> bool {
        if self.per_minute == 0 {
            return true;
        }
        let mut calls = self.calls.lock().expect("not poisoned");
        if calls.len() > 10_000 {
            calls.retain(|_, (since, _)| since.elapsed() < MINUTE);
        }
        let window = calls.entry(caller).or_insert((Instant::now(), 0));
        if window.0.elapsed() >= MINUTE {
            *window = (Instant::now(), 0);
        }
        window.1 += 1;
        window.1 <= self.per_minute
    }
}

/// Points the request at the route behind the versioned address.
fn translate(request: &mut Request) -> Result<(), &'static str> {
    let path = request.uri().path()[PREFIX.len() + 1..].to_string();
    let query = request.uri().query().map(str::to_string);
    let (first, rest) = path.split_once('/').unwrap_or((&path, ""));
    let rest = rest.to_string();
    let object = RECORDS.iter().find(|(name, _)| *name == first);
    let mut path = match object {
        // An action of its own, such as leads/{id}/convert.
        Some(_)
            if ["/convert", "/matches", "/score", "/move", "/history"]
                .iter()
                .any(|action| rest.ends_with(action)) =>
        {
            format!("/rest/crm/{first}/{rest}")
        }
        Some((_, object)) if rest.is_empty() && request.method() == Method::GET => {
            let asked = Query::<HashMap<String, String>>::try_from_uri(request.uri())
                .map_err(|_| "the query cannot be read")?
                .0;
            let mut body = Map::new();
            for (key, value) in asked {
                let value = match key.as_str() {
                    "limit" | "offset" => json!(value
                        .parse::<i64>()
                        .map_err(|_| "limit and offset are numbers")?),
                    "search" => json!(value),
                    _ => return Err("only limit, offset and search are known here"),
                };
                body.insert(key, value);
            }
            *request.method_mut() = Method::POST;
            *request.body_mut() = Body::from(Value::Object(body).to_string());
            let headers = request.headers_mut();
            headers.remove(header::CONTENT_LENGTH);
            headers.remove("idempotency-key");
            headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            set(request, format!("/rest/crm/query/{object}"))?;
            return Ok(());
        }
        Some((_, object)) if rest.is_empty() => format!("/rest/crm/records/{object}"),
        Some((_, object)) => format!("/rest/crm/records/{object}/{rest}"),
        None if ["tasks", "notes"].contains(&first) => format!("/rest/{path}"),
        None => format!("/rest/crm/{path}"),
    };
    if let Some(query) = query {
        path = format!("{path}?{query}");
    }
    set(request, path)
}

fn set(request: &mut Request, path: String) -> Result<(), &'static str> {
    *request.uri_mut() = path
        .parse::<Uri>()
        .map_err(|_| "the address cannot be read")?;
    Ok(())
}

fn failed(
    status: StatusCode,
    message: String,
    details: Option<Map<String, Value>>,
    meta: Value,
) -> Response {
    let code = code(status, &message);
    let error = json!({"code": code, "message": message, "details": details});
    let envelope = json!({"success": false, "data": null, "meta": meta, "error": error});
    (status, Json(envelope)).into_response()
}

fn code(status: StatusCode, message: &str) -> &'static str {
    match status.as_u16() {
        401 => "AUTHENTICATION_REQUIRED",
        403 => "PERMISSION_DENIED",
        404 | 405 | 410 => "RESOURCE_NOT_FOUND",
        409 if message.contains("Idempotency-Key") || message.contains("identical request") => {
            "IDEMPOTENCY_CONFLICT"
        }
        409 => "CONFLICT",
        429 => "RATE_LIMIT_EXCEEDED",
        502..=504 => "DEPENDENCY_UNAVAILABLE",
        400..=499 => "VALIDATION_FAILED",
        _ => "INTERNAL_ERROR",
    }
}
