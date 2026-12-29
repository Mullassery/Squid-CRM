//! Leads and activity from outside: web forms (`/public/forms/{id}`) and
//! phone or messaging providers (`/hooks/channels/{id}`), with their settings
//! under `/rest/crm/forms` and `/rest/crm/channels`.

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sha2::Sha256;
use squid_crm_auth::{generate_session_token, hash_token, AuthContext};
use squid_crm_core::AppError;
use squid_crm_db::crm::channel::{ChannelInput, CHANNEL_FIELDS};
use squid_crm_db::crm::form::{FormInput, Submission, CONSENT_PURPOSES, FORM_FIELDS};
use squid_crm_db::ErasedSubject;
use uuid::Uuid;

use crate::automation::may_automate;
use crate::crm::{announce, bad, body, Answer, Fail};
use crate::graphql::has_permission;
use crate::rest::{emit_webhooks, require, require_capability, Capability};
use crate::AppState;

/// A person needs longer than this to fill in a form.
const MIN_SECONDS: i64 = 2;
const MAX_SECONDS: i64 = 12 * 3600;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/rest/crm/forms", get(forms).post(create_form))
        .route(
            "/rest/crm/forms/{id}",
            put(replace_form).delete(delete_form),
        )
        .route("/rest/crm/consents/{object}/{id}", get(consents))
        .route("/public/forms/{id}", get(show_form).post(submit_form))
        .route("/rest/crm/channels", get(channels).post(create_channel))
        .route(
            "/rest/crm/channels/{id}",
            put(replace_channel).delete(delete_channel),
        )
        .route("/rest/crm/channels/{id}/token", post(rotate_channel))
        .route("/hooks/channels/{id}", post(channel_event))
}

// ----- forms ------------------------------------------------------------------

async fn forms(State(state): State<AppState>, headers: HeaderMap) -> Answer {
    let auth = may_automate(&state, &headers).await?;
    Ok(Json(json!({
        "forms": state.db.list_forms(auth.workspace_id).await?,
        "fields": FORM_FIELDS,
        "purposes": CONSENT_PURPOSES,
    })))
}

async fn create_form(
    State(state): State<AppState>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Answer<(StatusCode, Json<Value>)> {
    let auth = may_automate(&state, &headers).await?;
    let form: FormInput = body(&bytes)?;
    let id = state.db.save_form(auth.workspace_id, None, &form).await?;
    Ok((StatusCode::CREATED, Json(json!({ "id": id }))))
}

async fn replace_form(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    bytes: Bytes,
) -> Answer {
    let auth = may_automate(&state, &headers).await?;
    let form: FormInput = body(&bytes)?;
    state
        .db
        .save_form(auth.workspace_id, Some(id), &form)
        .await?;
    Ok(Json(json!({ "id": id })))
}

async fn delete_form(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Answer<StatusCode> {
    let auth = may_automate(&state, &headers).await?;
    state.db.delete_form(auth.workspace_id, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn consents(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((object, id)): Path<(String, Uuid)>,
) -> Answer {
    let auth = require_capability(&state, &headers, Capability::Read).await?;
    let object = state.db.crm_object(auth.workspace_id, &object).await?;
    Ok(Json(json!({
        "consents": state.db.form_consents(auth.workspace_id, &object, id).await?,
    })))
}

fn sign(secret: &str, form: Uuid, issued: i64, nonce: &str) -> Hmac<Sha256> {
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
    mac.update(format!("squid-crm-form:{form}:{issued}:{nonce}").as_bytes());
    mac
}

/// Proves that the form was opened a moment ago; good for one submission.
fn form_token(secret: &str, form: Uuid, now: i64) -> String {
    let nonce = Uuid::new_v4().simple().to_string();
    let mac = hex::encode(sign(secret, form, now, &nonce).finalize().into_bytes());
    format!("{now}.{nonce}.{mac}")
}

fn check_token(secret: &str, form: Uuid, token: &str, now: i64) -> Result<(), &'static str> {
    const STALE: &str = "This page was open for too long. Reload it and send again.";
    let mut parts = token.split('.');
    let (Some(issued), Some(nonce), Some(mac), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(STALE);
    };
    let (Ok(issued), Ok(mac)) = (issued.parse::<i64>(), hex::decode(mac)) else {
        return Err(STALE);
    };
    sign(secret, form, issued, nonce)
        .verify_slice(&mac)
        .map_err(|_| STALE)?;
    match now - issued {
        age if age > MAX_SECONDS => Err(STALE),
        age if age < MIN_SECONDS => Err("Please wait a moment and send again."),
        _ => Ok(()),
    }
}

async fn show_form(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Answer<([(header::HeaderName, &'static str); 1], Json<Value>)> {
    let public = state.db.public_form(id).await?;
    let form = &public.form;
    Ok((
        // The token inside is for one visitor.
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({
            "id": id,
            "title": form.title,
            "intro": form.intro,
            "fields": form.fields,
            "consentText": form.consent_text,
            "consentRequired": form.consent_required,
            "privacyUrl": form.privacy_url,
            "token": form_token(&state.config.jwt_secret, id, chrono::Utc::now().timestamp()),
        })),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Sent {
    token: String,
    answers: Map<String, Value>,
    #[serde(default)]
    consent: bool,
    #[serde(default)]
    page_url: Option<String>,
    /// Hidden on the page: only programs fill it in.
    #[serde(default)]
    fax: String,
}

/// The page a form was sent from, without what follows the path: queries can
/// hold names and addresses.
fn page(url: &str) -> Option<String> {
    let mut url = reqwest::Url::parse(url).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    url.set_query(None);
    url.set_fragment(None);
    let _ = url.set_username("");
    let _ = url.set_password(None);
    Some(url.to_string()).filter(|u| u.len() <= 1000)
}

async fn submit_form(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    bytes: Bytes,
) -> Answer<(StatusCode, Json<Value>)> {
    if bytes.len() > 64 * 1024 {
        return Err(bad("That is too much text"));
    }
    let sent: Sent = body(&bytes)?;
    let public = state.db.public_form(id).await?;
    // The same answer for everybody, so that nobody learns who is a lead.
    let thanks = || {
        (
            StatusCode::CREATED,
            Json(json!({"message": public.form.success_message})),
        )
    };
    if !sent.fax.is_empty() {
        return Ok(thanks());
    }
    check_token(
        &state.config.jwt_secret,
        id,
        &sent.token,
        chrono::Utc::now().timestamp(),
    )
    .map_err(bad)?;
    let submission = Submission {
        answers: sent.answers,
        consent: sent.consent,
        page_url: sent.page_url.as_deref().and_then(page),
        token_hash: hash_token(&sent.token),
    };
    let done = match state.db.submit_form(&public, &submission).await {
        Ok(done) => done,
        Err(error) if error.downcast_ref::<ErasedSubject>().is_some() => {
            return Err(bad(
                "This form cannot take your details. Please contact us another way.",
            ));
        }
        Err(error) => return Err(error.into()),
    };
    if done.created {
        announce(&state, public.workspace_id, "lead", done.lead_id, "created").await;
    }
    // Ids and what was agreed to. The answers are in the lead.
    emit_webhooks(
        &state,
        public.workspace_id,
        "form.submitted",
        json!({
            "id": done.lead_id,
            "leadId": done.lead_id,
            "leadCreated": done.created,
            "formId": id,
            "formName": public.form.name,
            "consent": public.form.consent_text.as_ref().map(|text| json!({
                "given": submission.consent,
                "text": text,
                "purposes": public.form.consent_purposes,
                "privacyUrl": public.form.privacy_url,
                "at": chrono::Utc::now(),
            })),
        }),
    )
    .await;
    Ok(thanks())
}

// ----- channels -----------------------------------------------------------------

async fn may_connect(state: &AppState, headers: &HeaderMap) -> Answer<AuthContext> {
    let auth = require(state, headers).await?;
    if has_permission(state, &auth, "API_KEYS_AND_WEBHOOKS")
        .await
        .map_err(|e| AppError::Forbidden(e.message))?
    {
        Ok(auth)
    } else {
        Err(AppError::Forbidden("You do not have permission to manage connections".into()).into())
    }
}

/// Where Twilio puts each value. Links to recordings are left out: keeping
/// them is for the workspace to decide.
fn presets() -> Value {
    json!([
        {"name": "Twilio Voice", "kind": "CALL", "mapping": {
            "externalId": "CallSid", "direction": "Direction", "from": "From", "to": "To",
            "startedAt": "Timestamp", "duration": "CallDuration", "status": "CallStatus"},
         "recordingUrl": "RecordingUrl"},
        {"name": "Twilio SMS and WhatsApp", "kind": "MESSAGE", "mapping": {
            "externalId": "MessageSid", "from": "From", "to": "To", "body": "Body", "status": "SmsStatus"}},
    ])
}

async fn channels(State(state): State<AppState>, headers: HeaderMap) -> Answer {
    let auth = may_connect(&state, &headers).await?;
    Ok(Json(json!({
        "channels": state.db.list_channels(auth.workspace_id).await?,
        "fields": CHANNEL_FIELDS,
        "presets": presets(),
    })))
}

async fn create_channel(
    State(state): State<AppState>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Answer<(StatusCode, Json<Value>)> {
    let auth = may_connect(&state, &headers).await?;
    let input: ChannelInput = body(&bytes)?;
    let token = generate_session_token();
    let channel = state
        .db
        .create_channel(auth.workspace_id, &input, &hash_token(&token))
        .await?;
    // The only time the token is shown.
    Ok((
        StatusCode::CREATED,
        Json(json!({"channel": channel, "token": token})),
    ))
}

async fn replace_channel(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    bytes: Bytes,
) -> Answer {
    let auth = may_connect(&state, &headers).await?;
    let input: ChannelInput = body(&bytes)?;
    let channel = state
        .db
        .update_channel(auth.workspace_id, id, &input)
        .await?;
    Ok(Json(json!({ "channel": channel })))
}

async fn rotate_channel(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Answer {
    let auth = may_connect(&state, &headers).await?;
    let token = generate_session_token();
    state
        .db
        .rotate_channel(auth.workspace_id, id, &hash_token(&token))
        .await?;
    Ok(Json(json!({ "token": token })))
}

async fn delete_channel(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Answer<StatusCode> {
    let auth = may_connect(&state, &headers).await?;
    state.db.delete_channel(auth.workspace_id, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct TokenParam {
    token: Option<String>,
}

/// The token from a header, from the password of an address like
/// `https://squid:<token>@crm.example/...`, or from `?token=`.
fn given_token(headers: &HeaderMap, param: Option<String>) -> Option<String> {
    let text = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    if let Some(token) = text("x-squid-token") {
        return Some(token.trim().to_string());
    }
    if let Some(basic) = text("authorization").and_then(|v| v.strip_prefix("Basic ")) {
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(basic.trim())
            .ok()?;
        let decoded = String::from_utf8(decoded).ok()?;
        return Some(decoded.split_once(':')?.1.to_string());
    }
    param
}

/// A report as JSON; form-encoded reports become an object of texts.
fn read_report(headers: &HeaderMap, bytes: &[u8]) -> Answer<Value> {
    let kind = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if kind.starts_with("application/x-www-form-urlencoded") {
        let text = std::str::from_utf8(bytes).map_err(|_| bad("The report is not text"))?;
        let mut url = reqwest::Url::parse("http://form/").expect("a constant address");
        url.set_query(Some(text));
        return Ok(Value::Object(
            url.query_pairs()
                .map(|(k, v)| (k.into_owned(), json!(v)))
                .collect(),
        ));
    }
    let report: Value =
        serde_json::from_slice(bytes).map_err(|_| bad("The report is not JSON or a form"))?;
    if report.is_object() {
        Ok(report)
    } else {
        Err(bad("The report must be one object"))
    }
}

async fn channel_event(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Query(param): Query<TokenParam>,
    bytes: Bytes,
) -> Answer {
    let refused = || Fail::App(AppError::Unauthorized("Unknown connection or token".into()));
    let token = given_token(&headers, param.token).ok_or_else(refused)?;
    let channel = state
        .db
        .channel(id)
        .await?
        .filter(|c| c.token_hash == hash_token(&token))
        .ok_or_else(refused)?;
    if bytes.len() > 256 * 1024 {
        return Err(bad("The report is too large"));
    }
    let report = read_report(&headers, &bytes)?;
    let done = state.db.report_channel_event(&channel, &report).await?;
    if let Some(lead) = done.lead_created {
        announce(&state, channel.workspace_id, "lead", lead, "created").await;
    }
    if let Some(id) = done.logged {
        // Without the text: it is somebody's message, and readable by its id.
        let event = state
            .db
            .activity_event(channel.workspace_id, id, false)
            .await?;
        if let Some(event) = event {
            emit_webhooks(&state, channel.workspace_id, "activity.created", event).await;
        }
    }
    Ok(Json(json!({
        "matched": done.matched,
        "leadCreated": done.lead_created,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_form_token_is_for_one_form_and_a_limited_time() {
        let form = Uuid::new_v4();
        let token = form_token("secret", form, 1000);
        assert!(check_token("secret", form, &token, 1010).is_ok());
        assert!(
            check_token("secret", form, &token, 1000).is_err(),
            "too fast"
        );
        assert!(check_token("secret", form, &token, 1000 + MAX_SECONDS + 1).is_err());
        assert!(check_token("other", form, &token, 1010).is_err());
        assert!(check_token("secret", Uuid::new_v4(), &token, 1010).is_err());
        let later = token.replacen("1000", "1005", 1);
        assert!(check_token("secret", form, &later, 1010).is_err());
        assert!(check_token("secret", form, "", 1010).is_err());
    }

    #[test]
    fn pages_are_kept_without_their_query() {
        assert_eq!(
            page("https://a:b@shop.example/contact?email=x@y.example#top").as_deref(),
            Some("https://shop.example/contact")
        );
        assert_eq!(page("javascript:alert(1)"), None);
    }

    #[test]
    fn form_encoded_reports_are_decoded() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::CONTENT_TYPE,
            "application/x-www-form-urlencoded; charset=utf-8"
                .parse()
                .unwrap(),
        );
        let report = read_report(&headers, b"From=%2B14155550100&Body=Hi+there%26").ok();
        assert_eq!(
            report,
            Some(json!({"From": "+14155550100", "Body": "Hi there&"}))
        );
    }
}
