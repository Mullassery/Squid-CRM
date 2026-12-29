//! Invitations, joining a workspace and leaving it.
//!
//! Squid-CRM sends no mail: inviting returns a link once, for the
//! administrator to pass on. The token sits after `#`, so it reaches neither
//! server logs nor `Referer` headers.

use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use chrono::{Duration, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use squid_crm_auth::{
    generate_session_token, hash_password, hash_token, verify_password, AuthContext,
};
use squid_crm_core::{AppError, AppResult, Role, RoleRecord};
use squid_crm_db::crm::CrmError;
use uuid::Uuid;

use crate::auth::normalize_email;
use crate::rest::require;
use crate::{session_cookie, AppState};

const VALID_DAYS: i64 = 7;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/rest/crm/invitations", get(list).post(invite))
        .route("/rest/crm/invitations/{id}", delete(withdraw))
        .route("/rest/crm/members/{id}", delete(remove))
        .route("/auth/invitations/lookup", post(lookup))
        .route("/auth/invitations/accept", post(accept))
}

pub(crate) fn app_error(error: anyhow::Error) -> AppError {
    match error.downcast::<CrmError>() {
        Ok(CrmError::Invalid(message)) => AppError::BadRequest(message),
        Ok(CrmError::NotFound(message)) => AppError::NotFound(message),
        Ok(CrmError::Conflict(message)) => AppError::Conflict(message),
        Ok(CrmError::Forbidden(message)) => AppError::Forbidden(message),
        Ok(CrmError::Busy(message)) => AppError::TooManyRequests(message),
        Ok(missing @ CrmError::MissingFields(_)) => AppError::Conflict(missing.to_string()),
        Err(error) => AppError::Internal(error),
    }
}

/// A role the caller may hand out: owner is given by owners only, except to
/// a workspace that has none.
pub(crate) async fn grantable_role(
    state: &AppState,
    auth: &AuthContext,
    role_id: Uuid,
) -> AppResult<RoleRecord> {
    let role = state
        .db
        .get_role(auth.workspace_id, role_id)
        .await
        .map_err(AppError::Internal)?
        .ok_or_else(|| AppError::NotFound("Role not found".to_string()))?;
    if role.label == "Owner"
        && auth.role != Role::Owner
        && state
            .db
            .workspace_has_owner(auth.workspace_id)
            .await
            .map_err(AppError::Internal)?
    {
        return Err(AppError::Forbidden(
            "Only an owner can make someone an owner".to_string(),
        ));
    }
    Ok(role)
}

async fn admin(state: &AppState, headers: &HeaderMap) -> AppResult<AuthContext> {
    let auth = require(state, headers).await?;
    auth.require_admin()?;
    Ok(auth)
}

async fn list(State(state): State<AppState>, headers: HeaderMap) -> AppResult<Json<Value>> {
    let auth = admin(&state, &headers).await?;
    let invitations = state
        .db
        .list_invitations(auth.workspace_id)
        .await
        .map_err(app_error)?;
    Ok(Json(json!({ "invitations": invitations })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Invite {
    email: String,
    role_id: Uuid,
}

async fn invite(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<Invite>,
) -> AppResult<(StatusCode, Json<Value>)> {
    let auth = admin(&state, &headers).await?;
    let email = normalize_email(&input.email)?;
    let role = grantable_role(&state, &auth, input.role_id).await?;
    if !role.can_be_assigned_to_users {
        return Err(AppError::BadRequest(
            "This role cannot be given to members".to_string(),
        ));
    }
    let token = generate_session_token();
    let invitation = state
        .db
        .create_invitation(
            auth.workspace_id,
            auth.user_id,
            &email,
            role.id,
            &hash_token(&token),
            Utc::now() + Duration::days(VALID_DAYS),
        )
        .await
        .map_err(app_error)?;
    let link = format!(
        "{}/invite#{token}",
        state.config.frontend_url.trim_end_matches('/')
    );
    Ok((
        StatusCode::CREATED,
        Json(json!({ "invitation": invitation, "link": link })),
    ))
}

async fn withdraw(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    let auth = admin(&state, &headers).await?;
    match state
        .db
        .delete_invitation(auth.workspace_id, id)
        .await
        .map_err(app_error)?
    {
        true => Ok(StatusCode::NO_CONTENT),
        false => Err(AppError::NotFound("Invitation not found".to_string())),
    }
}

async fn remove(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    let auth = admin(&state, &headers).await?;
    match state
        .db
        .remove_member(auth.workspace_id, id, auth.role == Role::Owner)
        .await
        .map_err(app_error)?
    {
        true => Ok(StatusCode::NO_CONTENT),
        false => Err(AppError::NotFound("Member not found".to_string())),
    }
}

#[derive(Deserialize)]
struct Token {
    token: String,
}

fn no_longer_valid() -> AppError {
    AppError::NotFound("This invitation is no longer valid".to_string())
}

/// What an invitation is for, for the page that accepts it.
async fn lookup(State(state): State<AppState>, Json(input): Json<Token>) -> AppResult<Json<Value>> {
    let invitation = state
        .db
        .find_invitation(&hash_token(&input.token))
        .await
        .map_err(app_error)?
        .ok_or_else(no_longer_valid)?;
    let known = state
        .db
        .find_user_by_email(&invitation.email)
        .await
        .map_err(|e| AppError::Internal(e.into()))?
        .is_some();
    Ok(Json(json!({
        "email": invitation.email,
        "workspaceName": invitation.workspace_name,
        "roleLabel": invitation.role_label,
        "expiresAt": invitation.expires_at,
        "hasAccount": known,
    })))
}

#[derive(Deserialize)]
struct Accept {
    token: String,
    password: String,
}

/// Join with a new password, or with the current one if the address already
/// has an account (someone who left another workspace).
async fn accept(State(state): State<AppState>, Json(input): Json<Accept>) -> AppResult<Response> {
    let hash = hash_token(&input.token);
    let invitation = state
        .db
        .find_invitation(&hash)
        .await
        .map_err(app_error)?
        .ok_or_else(no_longer_valid)?;
    state
        .auth_limiter
        .check(&format!("invitation:{}", invitation.email))?;
    let known = state
        .db
        .find_user_by_email(&invitation.email)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    let (user, password_hash) = match known {
        Some((user, current)) => {
            verify_password(&input.password, &current)?;
            (Some(user.id), None)
        }
        None => (None, Some(hash_password(&input.password)?)),
    };
    let (user, workspace) = state
        .db
        .accept_invitation(&hash, user, password_hash.as_deref())
        .await
        .map_err(app_error)?;
    let (tokens, raw, expires_at) = state.issue_session(user, workspace).await?;
    let cookie = session_cookie(&raw, expires_at, state.config.cookie_secure);
    Ok((
        StatusCode::CREATED,
        [(header::SET_COOKIE, cookie)],
        Json(json!({ "tokens": tokens, "email": invitation.email, "workspaceId": workspace })),
    )
        .into_response())
}
