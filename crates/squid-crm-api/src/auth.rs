//! REST auth endpoints used by the slice. The GraphQL equivalents live in
//! `graphql.rs` and share the same session/token flow.

use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{AppendHeaders, IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::json;
use squid_crm_auth::{hash_password, verify_password};
use squid_crm_core::{AppError, AppResult, User, Workspace};

use crate::{clear_session_cookies, resolve_auth, session_cookie, AppState, AuthTokenPair};

/// The peer address, when the server was started with connect info
/// (`into_make_service_with_connect_info`). `None` in tests and behind
/// setups that do not pass it.
#[derive(Clone, Copy, Debug)]
pub struct ClientAddr(pub Option<std::net::IpAddr>);

impl<S: Send + Sync> axum::extract::FromRequestParts<S> for ClientAddr {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> Result<Self, Self::Rejection> {
        Ok(ClientAddr(
            parts
                .extensions
                .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
                .map(|info| info.0.ip()),
        ))
    }
}

/// Limiter key for a credential attempt: the address and the email
/// together. Keyed on the email alone, anyone could lock a person out by
/// failing ten sign-ins with their address book.
pub(crate) fn credential_key(kind: &str, addr: Option<std::net::IpAddr>, email: &str) -> String {
    match addr {
        Some(addr) => format!("{kind}:{addr}:{email}"),
        None => format!("{kind}:-:{email}"),
    }
}

/// The refusal for an email with no account, after hashing the password
/// against a dummy hash, so it takes as long as a wrong password. It used to
/// answer before any hashing, which told callers which emails have accounts.
pub(crate) fn refuse_unknown_user(password: &str) -> AppError {
    static DUMMY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let dummy = DUMMY
        .get_or_init(|| hash_password("squid-crm-timing-dummy").expect("hashing a fixed password"));
    let _ = verify_password(password, dummy);
    AppError::Unauthorized("Invalid email or password".to_string())
}

#[derive(Debug, Deserialize)]
pub struct SignupInput {
    pub email: String,
    pub password: String,
    #[serde(rename = "workspaceName")]
    pub workspace_name: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SigninInput {
    pub email: String,
    pub password: String,
}

#[derive(Debug, Deserialize)]
pub struct RefreshInput {
    #[serde(rename = "refreshToken")]
    pub refresh_token: String,
}

#[derive(Debug, Serialize)]
pub struct TokensResponse {
    pub tokens: AuthTokenPair,
}

#[derive(Debug, Serialize)]
pub struct AuthResponse {
    pub tokens: AuthTokenPair,
    pub user: User,
    pub workspace: Workspace,
}

pub async fn signup(
    State(state): State<AppState>,
    ClientAddr(addr): ClientAddr,
    Json(input): Json<SignupInput>,
) -> AppResult<Response> {
    let email = normalize_email(&input.email)?;
    state
        .auth_limiter
        .check(&credential_key("signup", addr, &email))?;
    let password_hash = hash_password(&input.password)?;

    let display_name = input
        .workspace_name
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| format!("{}'s workspace", email.split('@').next().unwrap_or("My")));

    let subdomain = unique_subdomain(&display_name);

    let (user, workspace) = state
        .db
        .bootstrap_user_workspace(&email, &password_hash, &display_name, &subdomain)
        .await
        .map_err(map_signup_error)?;

    if let Err(error) = state.db.create_workspace_schema(workspace.id).await {
        tracing::error!(workspace_id = %workspace.id, %error, "workspace schema creation failed; rolling back");
        let _ = state.db.delete_workspace(workspace.id).await;
        let _ = state.db.delete_user(user.id).await;
        return Err(AppError::Internal(error));
    }

    let (tokens, raw_token, expires_at) = state.issue_session(user.id, workspace.id).await?;
    let cookie = session_cookie(&raw_token, expires_at, state.config.cookie_secure);

    Ok((
        StatusCode::CREATED,
        [(header::SET_COOKIE, cookie)],
        Json(AuthResponse {
            tokens,
            user,
            workspace,
        }),
    )
        .into_response())
}

pub async fn signin(
    State(state): State<AppState>,
    ClientAddr(addr): ClientAddr,
    Json(input): Json<SigninInput>,
) -> AppResult<Response> {
    let email = normalize_email(&input.email)?;
    state
        .auth_limiter
        .check(&credential_key("signin", addr, &email))?;
    let Some((user, password_hash)) = state
        .db
        .find_user_by_email(&email)
        .await
        .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?
    else {
        return Err(refuse_unknown_user(&input.password));
    };
    verify_password(&input.password, &password_hash)?;

    let (workspace, _role) = state
        .db
        .find_workspace_for_user(user.id)
        .await
        .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?
        .ok_or_else(|| {
            AppError::Forbidden("No workspace is available for this user".to_string())
        })?;

    let (tokens, raw_token, expires_at) = state.issue_session(user.id, workspace.id).await?;
    let cookie = session_cookie(&raw_token, expires_at, state.config.cookie_secure);

    Ok((
        StatusCode::OK,
        [(header::SET_COOKIE, cookie)],
        Json(AuthResponse {
            tokens,
            user,
            workspace,
        }),
    )
        .into_response())
}

pub async fn refresh(
    State(state): State<AppState>,
    Json(input): Json<RefreshInput>,
) -> AppResult<Json<TokensResponse>> {
    let tokens = state.renew_session(&input.refresh_token).await?;
    Ok(Json(TokensResponse { tokens }))
}

pub async fn signout(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Option<Json<RefreshInput>>,
) -> AppResult<Response> {
    if let Some(Json(input)) = body {
        let _ = state.revoke_refresh_token(&input.refresh_token).await;
    } else if let Some(context) = resolve_auth(&state, &headers).await {
        if let Some(session_id) = context.session_id {
            let _ = state.db.delete_session(session_id).await;
        }
    }

    let cookies = clear_session_cookies(state.config.cookie_secure);
    Ok((
        StatusCode::OK,
        AppendHeaders(cookies.map(|cookie| (header::SET_COOKIE, cookie))),
        Json(json!({ "success": true })),
    )
        .into_response())
}

pub(crate) fn normalize_email(email: &str) -> AppResult<String> {
    let email = email.trim().to_lowercase();
    let valid = email.len() <= 254
        && email
            .split_once('@')
            .map(|(local, domain)| !local.is_empty() && domain.contains('.'))
            .unwrap_or(false);
    if !valid {
        return Err(AppError::BadRequest(
            "A valid email is required".to_string(),
        ));
    }
    Ok(email)
}

pub(crate) fn unique_subdomain(name: &str) -> String {
    let slug = slugify(name);
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    format!("{slug}-{}", &suffix[..8])
}

fn slugify(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        "workspace".to_string()
    } else {
        out.chars().take(40).collect()
    }
}

fn map_signup_error(error: sqlx::Error) -> AppError {
    if error
        .as_database_error()
        .map(|db| db.is_unique_violation())
        .unwrap_or(false)
    {
        AppError::Conflict("A user with this email already exists".to_string())
    } else {
        AppError::Internal(anyhow::anyhow!(error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_and_validates_email() {
        assert_eq!(
            normalize_email("  Alice@Example.COM ").unwrap(),
            "alice@example.com"
        );
        assert!(normalize_email("not-an-email").is_err());
        assert!(normalize_email("a@b").is_err());
    }

    #[test]
    fn subdomains_are_slugged_and_unique() {
        let a = unique_subdomain("My Company");
        let b = unique_subdomain("My Company");
        assert!(a.starts_with("my-company-"));
        assert_ne!(a, b);
        assert!(a.len() <= 48);
    }
}

#[cfg(test)]
mod credential_tests {
    use super::*;

    #[test]
    fn one_address_cannot_lock_out_another() {
        let limiter = crate::rate_limit::AuthRateLimiter::default();
        let attacker = Some("203.0.113.9".parse().unwrap());
        let owner = Some("198.51.100.7".parse().unwrap());
        for _ in 0..10 {
            let _ = limiter.check(&credential_key("signin", attacker, "ann@example.com"));
        }
        assert!(limiter
            .check(&credential_key("signin", attacker, "ann@example.com"))
            .is_err());
        assert!(limiter
            .check(&credential_key("signin", owner, "ann@example.com"))
            .is_ok());
    }

    #[test]
    fn an_unknown_email_is_refused_only_after_hashing() {
        let real = hash_password("correct horse").unwrap();
        let started = std::time::Instant::now();
        let _ = verify_password("wrong password", &real);
        let wrong_password = started.elapsed();
        let started = std::time::Instant::now();
        let err = refuse_unknown_user("whatever");
        let unknown_email = started.elapsed();
        assert!(matches!(err, AppError::Unauthorized(_)));
        // Both run Argon2; without the dummy hash the second took microseconds.
        assert!(
            unknown_email * 4 > wrong_password,
            "{unknown_email:?} vs {wrong_password:?}"
        );
    }
}
