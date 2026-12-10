use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::SqlitePool;

use crate::{http_client::SafeClient, normalize::now_rfc3339, repo};

pub const TWITCH_PROVIDER: &str = "twitch";
pub const YOUTUBE_PROVIDER: &str = "youtube";

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct CredentialRow {
    pub id: String,
    pub provider: String,
    pub name: String,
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
    pub provider: String,
    pub name: String,
    pub source_count: i64,
    pub has_token: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("credential not found")]
    NotFound,
    #[error("credential belongs to a different provider")]
    ProviderMismatch,
    #[error("invalid credential: {0}")]
    Invalid(String),
    #[error("token refresh failed: {0}")]
    Refresh(String),
}

pub struct ProviderToken {
    pub access_token: String,
    pub client_id: String,
}

pub fn validate_provider(provider: &str) -> Result<(), String> {
    match provider {
        TWITCH_PROVIDER | YOUTUBE_PROVIDER => Ok(()),
        _ => Err(format!("unsupported credential provider `{provider}`")),
    }
}

pub fn validate_secret(provider: &str, secret: &Value) -> Result<Value, String> {
    match provider {
        TWITCH_PROVIDER => {
            let client_id = secret
                .get("client_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| "Twitch Client ID is required".to_string())?;
            let client_secret = secret
                .get("client_secret")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| "Twitch Client Secret is required".to_string())?;
            if client_id.len() > 200 || client_secret.len() > 200 {
                return Err("Twitch credentials are unexpectedly long".to_string());
            }
            Ok(json!({
                "client_id": client_id,
                "client_secret": client_secret,
            }))
        }
        YOUTUBE_PROVIDER => {
            let api_key = secret
                .get("api_key")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| "YouTube API key is required".to_string())?;
            if api_key.len() > 300 {
                return Err("YouTube API key is unexpectedly long".to_string());
            }
            Ok(json!({ "api_key": api_key }))
        }
        _ => Err(format!("unsupported credential provider `{provider}`")),
    }
}

pub async fn list_credentials(pool: &SqlitePool) -> sqlx::Result<Vec<CredentialView>> {
    let rows = sqlx::query_as::<_, CredentialRow>(
        "SELECT id, provider, name, secret_json, created_at, updated_at
         FROM provider_credentials ORDER BY provider, lower(name), created_at",
    )
    .fetch_all(pool)
    .await?;
    let mut out = Vec::new();
    for row in rows {
        let source_count: i64 = if row.provider == YOUTUBE_PROVIDER {
            sqlx::query_scalar("SELECT COUNT(*) FROM sources WHERE kind = 'youtube'")
                .fetch_one(pool)
                .await
                .unwrap_or(0)
        } else {
            sqlx::query_scalar(
                "SELECT COUNT(*) FROM sources
                 WHERE json_extract(config_json, '$.credential_id') = ?",
            )
            .bind(&row.id)
            .fetch_one(pool)
            .await
            .unwrap_or(0)
        };
        let has_token: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM provider_tokens WHERE credential_id = ?")
                .bind(&row.id)
                .fetch_one(pool)
                .await
                .unwrap_or(0);
        out.push(CredentialView {
            id: row.id,
            provider: row.provider,
            name: row.name,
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
        "SELECT id, provider, name, secret_json, created_at, updated_at
         FROM provider_credentials WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn create_credential(
    pool: &SqlitePool,
    provider: &str,
    name: &str,
    secret: Value,
) -> sqlx::Result<CredentialRow> {
    let id = repo::new_id();
    let now = now_rfc3339();
    let secret_json = serde_json::to_string(&secret).unwrap_or_else(|_| "{}".to_string());
    sqlx::query(
        "INSERT INTO provider_credentials
         (id, provider, name, secret_json, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(provider)
    .bind(name)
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
        "UPDATE provider_credentials SET name = ?, secret_json = ?, updated_at = ?
         WHERE id = ?",
    )
    .bind(name)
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
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM sources
         WHERE json_extract(config_json, '$.credential_id') = ?",
    )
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

    pub async fn first_credential_id(&self, provider: &str) -> Result<Option<String>, AuthError> {
        sqlx::query_scalar(
            "SELECT id FROM provider_credentials
             WHERE provider = ? ORDER BY created_at DESC, id DESC LIMIT 1",
        )
        .bind(provider)
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| AuthError::Refresh(error.to_string()))
    }

    pub async fn token(
        &self,
        provider: &str,
        credential_id: &str,
    ) -> Result<ProviderToken, AuthError> {
        let row = get_credential(&self.pool, credential_id)
            .await
            .map_err(|error| AuthError::Refresh(error.to_string()))?
            .ok_or(AuthError::NotFound)?;
        if row.provider != provider {
            return Err(AuthError::ProviderMismatch);
        }
        let secret = row.secret();
        if provider == YOUTUBE_PROVIDER {
            let api_key = secret
                .get("api_key")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| AuthError::Invalid("YouTube API key is missing".to_string()))?;
            return Ok(ProviderToken {
                access_token: api_key.to_string(),
                client_id: String::new(),
            });
        }
        let client_id = secret
            .get("client_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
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
                    return Ok(ProviderToken {
                        access_token: token.to_string(),
                        client_id,
                    });
                }
            }
        }

        let value = match provider {
            TWITCH_PROVIDER => self.twitch_token(&secret).await?,
            _ => {
                return Err(AuthError::Invalid(format!(
                    "unsupported credential provider `{provider}`"
                )));
            }
        };
        let access_token = value
            .get("access_token")
            .and_then(Value::as_str)
            .ok_or_else(|| AuthError::Refresh("token response had no access_token".to_string()))?
            .to_string();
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
        Ok(ProviderToken {
            access_token,
            client_id,
        })
    }

    async fn twitch_token(&self, secret: &Value) -> Result<Value, AuthError> {
        let client_id = secret
            .get("client_id")
            .and_then(Value::as_str)
            .ok_or_else(|| AuthError::Invalid("Twitch Client ID is missing".to_string()))?;
        let client_secret = secret
            .get("client_secret")
            .and_then(Value::as_str)
            .ok_or_else(|| AuthError::Invalid("Twitch Client Secret is missing".to_string()))?;
        let response = self
            .client
            .post_form(
                "https://id.twitch.tv/oauth2/token",
                &[],
                &[
                    ("client_id", client_id),
                    ("client_secret", client_secret),
                    ("grant_type", "client_credentials"),
                ],
                128 * 1024,
            )
            .await
            .map_err(|error| AuthError::Refresh(error.to_string()))?;
        let value: Value = serde_json::from_slice(&response.body)
            .map_err(|error| AuthError::Refresh(error.to_string()))?;
        if !response.is_success() || value.get("access_token").is_none() {
            let message = value
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Twitch rejected the credentials");
            return Err(AuthError::Refresh(message.to_string()));
        }
        Ok(value)
    }

    pub async fn test(&self, credential_id: &str) -> Result<(), AuthError> {
        let row = get_credential(&self.pool, credential_id)
            .await
            .map_err(|error| AuthError::Refresh(error.to_string()))?
            .ok_or(AuthError::NotFound)?;
        if row.provider == YOUTUBE_PROVIDER {
            let token = self.token(&row.provider, credential_id).await?;
            return self.test_youtube(&token.access_token).await;
        }
        self.token(&row.provider, credential_id).await?;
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
    fn accepts_twitch_app_credentials() {
        let value = validate_secret(
            TWITCH_PROVIDER,
            &json!({"client_id": " abc ", "client_secret": " def "}),
        )
        .unwrap();
        assert_eq!(value["client_id"], "abc");
        assert_eq!(value["client_secret"], "def");
        assert!(validate_secret(TWITCH_PROVIDER, &json!({"client_id": "x"})).is_err());
    }

    #[test]
    fn accepts_youtube_api_keys() {
        let value =
            validate_secret(YOUTUBE_PROVIDER, &json!({"api_key": " AIzaSyExampleKey "})).unwrap();
        assert_eq!(value["api_key"], "AIzaSyExampleKey");
        assert!(validate_secret(YOUTUBE_PROVIDER, &json!({})).is_err());
    }
}
