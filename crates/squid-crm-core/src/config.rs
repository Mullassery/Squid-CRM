use std::env;

/// Read a variable that was renamed: the current name, else the old one. An
/// empty value counts as unset.
pub fn env_renamed(name: &str, legacy: &str) -> Option<String> {
    let get = |key: &str| env::var(key).ok().filter(|v| !v.trim().is_empty());
    get(name).or_else(|| get(legacy))
}

/// Runtime configuration, loaded from the environment.
///
/// Secrets are never logged. `jwt_secret` must be supplied by the operator.
#[derive(Clone)]
pub struct Config {
    pub database_url: String,
    pub bind_addr: String,
    pub frontend_url: String,
    pub jwt_secret: String,
    pub login_token_ttl_secs: i64,
    pub access_token_ttl_secs: i64,
    pub refresh_token_ttl_secs: i64,
    pub max_page_size: i64,
    pub cookie_secure: bool,
    pub s3: Option<S3Config>,
    pub http_job_allow_private: bool,
    pub http_job_allowed_hosts: Vec<String>,
    /// Language model for summaries and filters. None: nothing is sent anywhere.
    pub ai: Option<AiConfig>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiProvider {
    Anthropic,
    /// Any server with `/chat/completions`, including one on your own machine.
    OpenAiCompatible,
}

#[derive(Clone)]
pub struct AiConfig {
    pub provider: AiProvider,
    pub api_key: Option<String>,
    pub model: String,
    pub base_url: String,
}

#[derive(Clone)]
pub struct S3Config {
    pub endpoint: String,
    pub bucket: String,
    pub region: String,
    pub access_key_id: String,
    pub secret_access_key: String,
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let database_url = env::var("DATABASE_URL")
            .or_else(|_| env::var("PG_DATABASE_URL"))
            .map_err(|_| "DATABASE_URL (or PG_DATABASE_URL) must be set".to_string())?;

        let jwt_secret = env::var("APP_SECRET")
            .or_else(|_| env::var("JWT_SECRET"))
            .map_err(|_| "APP_SECRET (or JWT_SECRET) must be set".to_string())?;

        if jwt_secret.len() < 32 {
            return Err("APP_SECRET must be at least 32 characters".to_string());
        }

        Ok(Self {
            database_url,
            bind_addr: env::var("BIND_ADDR").unwrap_or_else(|_| "0.0.0.0:3000".to_string()),
            frontend_url: env::var("FRONTEND_URL")
                .unwrap_or_else(|_| "http://localhost:3001".to_string()),
            jwt_secret,
            login_token_ttl_secs: parse_env("LOGIN_TOKEN_TTL_SECS", 300),
            access_token_ttl_secs: parse_env("ACCESS_TOKEN_TTL_SECS", 3600),
            refresh_token_ttl_secs: parse_env("REFRESH_TOKEN_TTL_SECS", 60 * 60 * 24 * 30),
            max_page_size: parse_env("MAX_PAGE_SIZE", 100),
            cookie_secure: env::var("COOKIE_SECURE")
                .map(|v| v == "true" || v == "1")
                .unwrap_or(false),
            s3: s3_from_env()?,
            http_job_allow_private: env::var("HTTP_JOB_ALLOW_PRIVATE")
                .map(|value| value == "true" || value == "1")
                .unwrap_or(false),
            http_job_allowed_hosts: env::var("HTTP_JOB_ALLOWED_HOSTS")
                .map(|value| {
                    value
                        .split(',')
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(ToString::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            ai: ai_from(|name| env::var(name).ok())?,
        })
    }
}

fn ai_from(get: impl Fn(&str) -> Option<String>) -> Result<Option<AiConfig>, String> {
    let get = |name: &str| {
        get(name)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    let Some(provider) = get("SQUID_CRM_AI_PROVIDER") else {
        return Ok(None);
    };
    let api_key = get("SQUID_CRM_AI_API_KEY");
    let model = get("SQUID_CRM_AI_MODEL");
    let base_url = get("SQUID_CRM_AI_BASE_URL");
    let config = match provider.as_str() {
        "anthropic" => AiConfig {
            provider: AiProvider::Anthropic,
            api_key: Some(api_key.ok_or("SQUID_CRM_AI_API_KEY must be set for anthropic")?),
            model: model.unwrap_or_else(|| "claude-opus-5-6".into()),
            base_url: base_url.unwrap_or_else(|| "https://api.anthropic.com".into()),
        },
        "openai-compatible" => AiConfig {
            provider: AiProvider::OpenAiCompatible,
            api_key,
            model: model.ok_or("SQUID_CRM_AI_MODEL must be set for openai-compatible")?,
            base_url: base_url.ok_or("SQUID_CRM_AI_BASE_URL must be set for openai-compatible")?,
        },
        other => {
            return Err(format!(
                "SQUID_CRM_AI_PROVIDER must be anthropic or openai-compatible, not {other}"
            ))
        }
    };
    if !config.base_url.starts_with("https://") && !config.base_url.starts_with("http://") {
        return Err("SQUID_CRM_AI_BASE_URL must be an http(s) address".into());
    }
    Ok(Some(AiConfig {
        base_url: config.base_url.trim_end_matches('/').to_string(),
        ..config
    }))
}

fn parse_env<T: std::str::FromStr>(key: &str, default: T) -> T {
    env::var(key)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn s3_from_env() -> Result<Option<S3Config>, String> {
    let values = [
        ("S3_ENDPOINT", env::var("S3_ENDPOINT").ok()),
        ("S3_BUCKET", env::var("S3_BUCKET").ok()),
        ("S3_REGION", env::var("S3_REGION").ok()),
        ("S3_ACCESS_KEY_ID", env::var("S3_ACCESS_KEY_ID").ok()),
        (
            "S3_SECRET_ACCESS_KEY",
            env::var("S3_SECRET_ACCESS_KEY").ok(),
        ),
    ];
    if values.iter().all(|(_, value)| value.is_none()) {
        return Ok(None);
    }
    let mut resolved = std::collections::HashMap::new();
    for (name, value) in values {
        let Some(value) = value.filter(|value| !value.trim().is_empty()) else {
            return Err(format!("{name} must be set when S3 storage is configured"));
        };
        resolved.insert(name, value);
    }
    Ok(Some(S3Config {
        endpoint: resolved["S3_ENDPOINT"].trim_end_matches('/').to_string(),
        bucket: resolved["S3_BUCKET"].clone(),
        region: resolved["S3_REGION"].clone(),
        access_key_id: resolved["S3_ACCESS_KEY_ID"].clone(),
        secret_access_key: resolved["S3_SECRET_ACCESS_KEY"].clone(),
    }))
}

#[cfg(test)]
mod tests {
    use super::{ai_from, env_renamed, AiProvider};

    #[test]
    fn the_assistant_is_off_until_it_is_fully_set_up() {
        let with = |pairs: &'static [(&str, &str)]| {
            ai_from(|name| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| value.to_string())
            })
        };
        assert!(with(&[("SQUID_CRM_AI_API_KEY", "k")]).unwrap().is_none());
        assert!(with(&[("SQUID_CRM_AI_PROVIDER", "anthropic")]).is_err());
        assert!(with(&[("SQUID_CRM_AI_PROVIDER", "other")]).is_err());
        let local = with(&[
            ("SQUID_CRM_AI_PROVIDER", "openai-compatible"),
            ("SQUID_CRM_AI_MODEL", "m"),
            ("SQUID_CRM_AI_BASE_URL", "http://localhost:11434/v1/"),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(local.provider, AiProvider::OpenAiCompatible);
        assert_eq!(local.base_url, "http://localhost:11434/v1");
    }

    #[test]
    fn renamed_variables_fall_back_to_the_old_name() {
        std::env::set_var("SQUID_TEST_RENAMED", "old");
        assert_eq!(
            env_renamed("SQUID_CRM_TEST_RENAMED", "SQUID_TEST_RENAMED").as_deref(),
            Some("old")
        );
        std::env::set_var("SQUID_CRM_TEST_RENAMED", "");
        assert_eq!(
            env_renamed("SQUID_CRM_TEST_RENAMED", "SQUID_TEST_RENAMED").as_deref(),
            Some("old")
        );
        std::env::set_var("SQUID_CRM_TEST_RENAMED", "new");
        assert_eq!(
            env_renamed("SQUID_CRM_TEST_RENAMED", "SQUID_TEST_RENAMED").as_deref(),
            Some("new")
        );
    }
}
