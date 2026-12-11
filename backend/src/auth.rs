use std::sync::Arc;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::SqlitePool;

use crate::{http_client::SafeClient, normalize::now_rfc3339, repo};

pub const TOKEN_KIND: &str = "token";
pub const API_KEY_KIND: &str = "api_key";
pub const BASIC_KIND: &str = "basic";
pub const TWITCH_KIND: &str = "twitch";
pub const YOUTUBE_KIND: &str = "youtube";

pub const CREDENTIAL_KINDS: &[&str] = &[
    TOKEN_KIND,
    API_KEY_KIND,
    BASIC_KIND,
    TWITCH_KIND,
    YOUTUBE_KIND,
];

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct CredentialRow {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub inject: String,
    pub header_name: Option<String>,
    pub secret_json: String,
    pub created_at: String,
    pub updated_at: String,
}

impl CredentialRow {
    pub fn secret(&self) -> Value {
        serde_json::from_str(&self.secret_json).unwrap_or(Value::Null)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CredentialView {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub inject: String,
    pub header_name: Option<String>,
    pub source_count: i64,
    pub has_token: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("credential not found")]
    NotFound,
    #[error("invalid credential: {0}")]
    Invalid(String),
    #[error("token refresh failed: {0}")]
    Refresh(String),
}

/// The material an auth step needs after a credential is resolved. Static
/// credentials return their secret directly; Twitch refreshes an app token and
/// adds the Client-Id header its API requires.
#[derive(Debug, Clone)]
pub struct CredentialMaterial {
    pub value: String,
    pub inject: String,
    pub name: Option<String>,
    pub extra_headers: Vec<(String, String)>,
}

pub fn validate_kind(kind: &str) -> Result<(), String> {
    if CREDENTIAL_KINDS.contains(&kind) {
        Ok(())
    } else {
        Err(format!("unsupported credential kind `{kind}`"))
    }
}

/// Normalize how a credential is injected. Specialized kinds have fixed
/// injection rules; generic tokens and API keys choose theirs.
pub fn normalize_injection(
    kind: &str,
    inject: Option<&str>,
    header_name: Option<&str>,
) -> Result<(String, Option<String>), String> {
    validate_kind(kind)?;
    let inject = inject.unwrap_or("").trim();
    let name = header_name.unwrap_or("").trim();
    let named = |fallback: &str| -> Result<(String, Option<String>), String> {
        let name = if name.is_empty() { fallback } else { name };
        if name.len() > 100 {
            return Err("connection header or parameter name is too long".to_string());
        }
        Ok(("header".to_string(), Some(name.to_string())))
    };
    match kind {
        BASIC_KIND => Ok(("header".to_string(), Some("Authorization".to_string()))),
        TWITCH_KIND => Ok(("bearer".to_string(), None)),
        YOUTUBE_KIND => Ok(("query".to_string(), Some("key".to_string()))),
        TOKEN_KIND => match inject {
            "" | "bearer" => Ok(("bearer".to_string(), None)),
            "header" => named("Authorization"),
            "query" => {
                let name = if name.is_empty() {
                    "access_token"
                } else {
                    name
                };
                if name.len() > 100 {
                    return Err("connection query parameter is too long".to_string());
                }
                Ok(("query".to_string(), Some(name.to_string())))
            }
            other => Err(format!("unsupported injection mode `{other}`")),
        },
        API_KEY_KIND => match inject {
            "" | "header" => named("X-API-Key"),
            "query" => {
                let name = if name.is_empty() { "api_key" } else { name };
                if name.len() > 100 {
                    return Err("connection query parameter is too long".to_string());
                }
                Ok(("query".to_string(), Some(name.to_string())))
            }
            "bearer" => Ok(("bearer".to_string(), None)),
            other => Err(format!("unsupported injection mode `{other}`")),
        },
        _ => Err(format!("unsupported credential kind `{kind}`")),
    }
}

pub fn validate_secret(kind: &str, secret: &Value) -> Result<Value, String> {
    let text = |key: &str, label: &str, max: usize| -> Result<String, String> {
        let value = secret
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| format!("{label} is required"))?;
        if value.len() > max {
            return Err(format!("{label} is unexpectedly long"));
        }
        Ok(value.to_string())
    };
    match kind {
        TOKEN_KIND => Ok(json!({ "token": text("token", "Token", 4096)? })),
        API_KEY_KIND => Ok(json!({ "api_key": text("api_key", "API key", 4096)? })),
        BASIC_KIND => Ok(json!({
            "username": text("username", "Username", 200)?,
            "password": text("password", "Password", 500)?,
        })),
        TWITCH_KIND => {
            let client_id = text("client_id", "Twitch Client ID", 200)?;
            let client_secret = text("client_secret", "Twitch Client Secret", 200)?;
            Ok(json!({
                "client_id": client_id,
                "client_secret": client_secret,
            }))
        }
        YOUTUBE_KIND => Ok(json!({ "api_key": text("api_key", "YouTube API key", 300)? })),
        _ => Err(format!("unsupported credential kind `{kind}`")),
    }
}

pub async fn list_credentials(pool: &SqlitePool) -> sqlx::Result<Vec<CredentialView>> {
    let rows = sqlx::query_as::<_, CredentialRow>(
        "SELECT id, kind, name, inject, header_name, secret_json, created_at, updated_at
         FROM provider_credentials ORDER BY kind, lower(name), created_at",
    )
    .fetch_all(pool)
    .await?;
    let mut out = Vec::new();
    for row in rows {
        let source_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM sources WHERE instr(config_json, ?) > 0")
                .bind(&row.id)
                .fetch_one(pool)
                .await
                .unwrap_or(0);
        let has_token: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM provider_tokens WHERE credential_id = ?")
                .bind(&row.id)
                .fetch_one(pool)
                .await
                .unwrap_or(0);
        out.push(CredentialView {
            id: row.id,
            kind: row.kind,
            name: row.name,
            inject: row.inject,
            header_name: row.header_name,
            source_count,
            has_token: has_token > 0,
            created_at: row.created_at,
            updated_at: row.updated_at,
        });
    }
    Ok(out)
}

pub async fn get_credential(pool: &SqlitePool, id: &str) -> sqlx::Result<Option<CredentialRow>> {
    sqlx::query_as::<_, CredentialRow>(
        "SELECT id, kind, name, inject, header_name, secret_json, created_at, updated_at
         FROM provider_credentials WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn create_credential(
    pool: &SqlitePool,
    kind: &str,
    name: &str,
    inject: &str,
    header_name: Option<&str>,
    secret: Value,
) -> sqlx::Result<CredentialRow> {
    let id = repo::new_id();
    let now = now_rfc3339();
    let secret_json = serde_json::to_string(&secret).unwrap_or_else(|_| "{}".to_string());
    sqlx::query(
        "INSERT INTO provider_credentials
         (id, kind, name, inject, header_name, secret_json, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(kind)
    .bind(name)
    .bind(inject)
    .bind(header_name)
    .bind(secret_json)
    .bind(&now)
    .bind(&now)
    .execute(pool)
    .await?;
    get_credential(pool, &id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)
}

pub async fn update_credential(
    pool: &SqlitePool,
    id: &str,
    name: &str,
    inject: &str,
    header_name: Option<&str>,
    secret: Option<Value>,
) -> sqlx::Result<Option<CredentialRow>> {
    let Some(existing) = get_credential(pool, id).await? else {
        return Ok(None);
    };
    let secret_changed = secret.is_some();
    let secret_json = match secret {
        Some(secret) => serde_json::to_string(&secret).unwrap_or_else(|_| "{}".to_string()),
        None => existing.secret_json,
    };
    let mut tx = pool.begin().await?;
    sqlx::query(
        "UPDATE provider_credentials
         SET name = ?, inject = ?, header_name = ?, secret_json = ?, updated_at = ?
         WHERE id = ?",
    )
    .bind(name)
    .bind(inject)
    .bind(header_name)
    .bind(secret_json)
    .bind(now_rfc3339())
    .bind(id)
    .execute(&mut *tx)
    .await?;
    if secret_changed {
        sqlx::query("DELETE FROM provider_tokens WHERE credential_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    get_credential(pool, id).await
}

pub async fn delete_credential(pool: &SqlitePool, id: &str) -> sqlx::Result<bool> {
    let result = sqlx::query("DELETE FROM provider_credentials WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

pub async fn source_usage(pool: &SqlitePool, id: &str) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT COUNT(*) FROM sources WHERE instr(config_json, ?) > 0")
        .bind(id)
        .fetch_one(pool)
        .await
}

pub struct AuthManager {
    pool: SqlitePool,
    client: SafeClient,
}

impl AuthManager {
    pub fn new(pool: SqlitePool) -> Arc<Self> {
        Arc::new(Self {
            pool,
            client: SafeClient::new(format!(
                "Feed/{} (+https://orqella.io; Orqella module)",
                env!("CARGO_PKG_VERSION")
            )),
        })
    }

    pub async fn first_credential_id(&self, kind: &str) -> Result<Option<String>, AuthError> {
        sqlx::query_scalar(
            "SELECT id FROM provider_credentials
             WHERE kind = ? ORDER BY created_at DESC, id DESC LIMIT 1",
        )
        .bind(kind)
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| AuthError::Refresh(error.to_string()))
    }

    pub async fn credential_auth(
        &self,
        credential_id: &str,
    ) -> Result<CredentialMaterial, AuthError> {
        let row = get_credential(&self.pool, credential_id)
            .await
            .map_err(|error| AuthError::Refresh(error.to_string()))?
            .ok_or(AuthError::NotFound)?;
        let secret = row.secret();
        match row.kind.as_str() {
            TOKEN_KIND => {
                let token = secret
                    .get("token")
                    .and_then(Value::as_str)
                    .ok_or_else(|| AuthError::Invalid("token is missing".to_string()))?;
                Ok(CredentialMaterial {
                    value: token.to_string(),
                    inject: row.inject,
                    name: row.header_name,
                    extra_headers: Vec::new(),
                })
            }
            API_KEY_KIND => {
                let key = secret
                    .get("api_key")
                    .and_then(Value::as_str)
                    .ok_or_else(|| AuthError::Invalid("API key is missing".to_string()))?;
                Ok(CredentialMaterial {
                    value: key.to_string(),
                    inject: row.inject,
                    name: row.header_name,
                    extra_headers: Vec::new(),
                })
            }
            BASIC_KIND => {
                let username = secret
                    .get("username")
                    .and_then(Value::as_str)
                    .ok_or_else(|| AuthError::Invalid("username is missing".to_string()))?;
                let password = secret
                    .get("password")
                    .and_then(Value::as_str)
                    .ok_or_else(|| AuthError::Invalid("password is missing".to_string()))?;
                Ok(CredentialMaterial {
                    value: format!(
                        "Basic {}",
                        STANDARD.encode(format!("{username}:{password}"))
                    ),
                    inject: "header".to_string(),
                    name: Some("Authorization".to_string()),
                    extra_headers: Vec::new(),
                })
            }
            TWITCH_KIND => {
                let (access_token, client_id) = self.twitch_token(credential_id, &secret).await?;
                Ok(CredentialMaterial {
                    value: access_token,
                    inject: "bearer".to_string(),
                    name: None,
                    extra_headers: vec![("Client-Id".to_string(), client_id)],
                })
            }
            YOUTUBE_KIND => {
                let api_key = secret
                    .get("api_key")
                    .and_then(Value::as_str)
                    .ok_or_else(|| AuthError::Invalid("YouTube API key is missing".to_string()))?;
                Ok(CredentialMaterial {
                    value: api_key.to_string(),
                    inject: "query".to_string(),
                    name: Some("key".to_string()),
                    extra_headers: Vec::new(),
                })
            }
            other => Err(AuthError::Invalid(format!(
                "unsupported credential kind `{other}`"
            ))),
        }
    }

    async fn twitch_token(
        &self,
        credential_id: &str,
        secret: &Value,
    ) -> Result<(String, String), AuthError> {
        let client_id = secret
            .get("client_id")
            .and_then(Value::as_str)
            .ok_or_else(|| AuthError::Invalid("Twitch Client ID is missing".to_string()))?
            .to_string();
        let client_secret = secret
            .get("client_secret")
            .and_then(Value::as_str)
            .ok_or_else(|| AuthError::Invalid("Twitch Client Secret is missing".to_string()))?;
        let cached: Option<(String, Option<String>)> = sqlx::query_as(
            "SELECT token_json, expires_at FROM provider_tokens WHERE credential_id = ?",
        )
        .bind(credential_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| AuthError::Refresh(error.to_string()))?;
        if let Some((token_json, expires_at)) = cached {
            let expires_ok = expires_at
                .as_deref()
                .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
                .map(|value| value.with_timezone(&Utc) > Utc::now() + Duration::seconds(60))
                .unwrap_or(false);
            if expires_ok {
                let value: Value = serde_json::from_str(&token_json).unwrap_or(Value::Null);
                if let Some(token) = value.get("access_token").and_then(Value::as_str) {
                    return Ok((token.to_string(), client_id));
                }
            }
        }

        let response = self
            .client
            .post_form(
                "https://id.twitch.tv/oauth2/token",
                &[],
                &[
                    ("client_id", &client_id),
                    ("client_secret", client_secret),
                    ("grant_type", "client_credentials"),
                ],
                128 * 1024,
            )
            .await
            .map_err(|error| AuthError::Refresh(error.to_string()))?;
        let value: Value = serde_json::from_slice(&response.body)
            .map_err(|error| AuthError::Refresh(error.to_string()))?;
        let access_token = value
            .get("access_token")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                let message = value
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("Twitch rejected the credentials");
                AuthError::Refresh(message.to_string())
            })?
            .to_string();
        if !response.is_success() {
            return Err(AuthError::Refresh(
                value
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("Twitch rejected the credentials")
                    .to_string(),
            ));
        }
        let expires_in = value
            .get("expires_in")
            .and_then(Value::as_i64)
            .unwrap_or(3600)
            .max(60);
        let expires_at = (Utc::now() + Duration::seconds(expires_in - 60))
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let token_json = json!({ "access_token": access_token }).to_string();
        sqlx::query(
            "INSERT INTO provider_tokens (credential_id, token_json, expires_at, updated_at)
             VALUES (?, ?, ?, ?)
             ON CONFLICT(credential_id) DO UPDATE SET token_json = excluded.token_json,
             expires_at = excluded.expires_at, updated_at = excluded.updated_at",
        )
        .bind(credential_id)
        .bind(token_json)
        .bind(expires_at)
        .bind(now_rfc3339())
        .execute(&self.pool)
        .await
        .map_err(|error| AuthError::Refresh(error.to_string()))?;
        Ok((access_token, client_id))
    }

    pub async fn test(&self, credential_id: &str) -> Result<(), AuthError> {
        let row = get_credential(&self.pool, credential_id)
            .await
            .map_err(|error| AuthError::Refresh(error.to_string()))?
            .ok_or(AuthError::NotFound)?;
        let material = self.credential_auth(credential_id).await?;
        if row.kind == YOUTUBE_KIND {
            return self.test_youtube(&material.value).await;
        }
        Ok(())
    }

    async fn test_youtube(&self, api_key: &str) -> Result<(), AuthError> {
        let mut url = url::Url::parse("https://www.googleapis.com/youtube/v3/videos")
            .map_err(|error| AuthError::Refresh(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("part", "id")
            .append_pair("id", "dQw4w9WgXcQ")
            .append_pair("key", api_key);
        let response = self
            .client
            .get(url.as_str(), &[], 128 * 1024)
            .await
            .map_err(|error| AuthError::Refresh(error.to_string()))?;
        if response.is_success() {
            return Ok(());
        }
        let value: Value = serde_json::from_slice(&response.body).unwrap_or(Value::Null);
        let message = value
            .pointer("/error/message")
            .and_then(Value::as_str)
            .unwrap_or("YouTube rejected the API key");
        Err(AuthError::Refresh(message.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_generic_credentials() {
        assert_eq!(
            validate_secret(TOKEN_KIND, &json!({"token": " abc "})).unwrap()["token"],
            "abc"
        );
        assert_eq!(
            validate_secret(API_KEY_KIND, &json!({"api_key": " key "})).unwrap()["api_key"],
            "key"
        );
        assert_eq!(
            validate_secret(
                BASIC_KIND,
                &json!({"username": " user ", "password": " pass "})
            )
            .unwrap()["username"],
            "user"
        );
        assert!(validate_secret(TOKEN_KIND, &json!({})).is_err());
        assert!(validate_secret(BASIC_KIND, &json!({"username": "x"})).is_err());
    }

    #[test]
    fn normalizes_injection_defaults() {
        assert_eq!(
            normalize_injection(TOKEN_KIND, None, None).unwrap(),
            ("bearer".to_string(), None)
        );
        assert_eq!(
            normalize_injection(API_KEY_KIND, None, None).unwrap(),
            ("header".to_string(), Some("X-API-Key".to_string()))
        );
        assert_eq!(
            normalize_injection(API_KEY_KIND, Some("query"), Some("token")).unwrap(),
            ("query".to_string(), Some("token".to_string()))
        );
        assert_eq!(
            normalize_injection(BASIC_KIND, Some("query"), Some("ignored")).unwrap(),
            ("header".to_string(), Some("Authorization".to_string()))
        );
        assert_eq!(
            normalize_injection(YOUTUBE_KIND, None, None).unwrap(),
            ("query".to_string(), Some("key".to_string()))
        );
        assert_eq!(
            normalize_injection(TOKEN_KIND, Some("header"), None).unwrap(),
            ("header".to_string(), Some("Authorization".to_string()))
        );
        assert!(normalize_injection(TOKEN_KIND, Some("cookie"), None).is_err());
    }

    #[tokio::test]
    async fn builds_materials_for_generic_credentials() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("sqlite");
        sqlx::migrate!("./migrations")
            .run(&pool)
            .await
            .expect("migrate");
        let manager = AuthManager::new(pool.clone());

        let token = create_credential(
            &pool,
            TOKEN_KIND,
            "Header token",
            "header",
            Some("X-Auth"),
            json!({ "token": "secret-token" }),
        )
        .await
        .expect("token credential");
        let material = manager
            .credential_auth(&token.id)
            .await
            .expect("token auth");
        assert_eq!(material.value, "secret-token");
        assert_eq!(material.inject, "header");
        assert_eq!(material.name.as_deref(), Some("X-Auth"));

        let basic = create_credential(
            &pool,
            BASIC_KIND,
            "Basic login",
            "header",
            Some("Authorization"),
            json!({ "username": "alice", "password": "wonderland" }),
        )
        .await
        .expect("basic credential");
        let material = manager
            .credential_auth(&basic.id)
            .await
            .expect("basic auth");
        assert_eq!(material.inject, "header");
        assert_eq!(material.name.as_deref(), Some("Authorization"));
        assert_eq!(
            material.value,
            format!("Basic {}", STANDARD.encode("alice:wonderland"))
        );

        let key = create_credential(
            &pool,
            API_KEY_KIND,
            "Query key",
            "query",
            Some("api_key"),
            json!({ "api_key": "key-value" }),
        )
        .await
        .expect("api key");
        let material = manager.credential_auth(&key.id).await.expect("key auth");
        assert_eq!(material.value, "key-value");
        assert_eq!(material.inject, "query");
        assert_eq!(material.name.as_deref(), Some("api_key"));
    }

    #[test]
    fn accepts_twitch_app_credentials_and_youtube_keys() {
        let value = validate_secret(
            TWITCH_KIND,
            &json!({"client_id": " abc ", "client_secret": " def "}),
        )
        .unwrap();
        assert_eq!(value["client_id"], "abc");
        assert_eq!(value["client_secret"], "def");
        assert!(validate_secret(TWITCH_KIND, &json!({"client_id": "x"})).is_err());
        let value =
            validate_secret(YOUTUBE_KIND, &json!({"api_key": " AIzaSyExampleKey "})).unwrap();
        assert_eq!(value["api_key"], "AIzaSyExampleKey");
        assert!(validate_secret(YOUTUBE_KIND, &json!({})).is_err());
    }
}
