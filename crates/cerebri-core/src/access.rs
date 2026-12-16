//! Who may call. Only hashes are stored, so the database gives nobody access.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;

use crate::{Error, Library, Result, hex, millis, random_hex, rfc3339};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scope {
    #[serde(rename = "items:write")]
    ItemsWrite,
    #[serde(rename = "items:read")]
    ItemsRead,
    #[serde(rename = "originals:request")]
    OriginalsRequest,
    #[serde(rename = "suggestions:write")]
    SuggestionsWrite,
    #[serde(rename = "tasks:work")]
    TasksWork,
}

impl Scope {
    const ALL: [Scope; 5] = [
        Scope::ItemsWrite,
        Scope::ItemsRead,
        Scope::OriginalsRequest,
        Scope::SuggestionsWrite,
        Scope::TasksWork,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Scope::ItemsWrite => "items:write",
            Scope::ItemsRead => "items:read",
            Scope::OriginalsRequest => "originals:request",
            Scope::SuggestionsWrite => "suggestions:write",
            Scope::TasksWork => "tasks:work",
        }
    }
}

/// A client with a valid token.
#[derive(Debug, Clone)]
pub struct Caller {
    pub token_id: i64,
    pub name: String,
    scopes: Vec<Scope>,
}

impl Caller {
    pub fn may(&self, scope: Scope) -> bool {
        self.scopes.contains(&scope)
    }
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct TokenInfo {
    pub id: String,
    pub name: String,
    #[sqlx(try_from = "String")]
    pub scopes: Scopes,
    pub created_at: String,
    pub last_used_at: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(transparent)]
pub struct Scopes(Vec<Scope>);

impl From<String> for Scopes {
    fn from(text: String) -> Self {
        Scopes(Scope::ALL.into_iter().filter(|s| text.split(' ').any(|t| t == s.name())).collect())
    }
}

fn digest(secret: &str) -> String {
    hex(&Sha256::digest(secret.as_bytes()))
}

const SESSION_DAYS: i64 = 90;

impl Library {
    /// Returns the secret. It cannot be shown again.
    pub async fn create_token(&self, name: &str, scopes: &[Scope]) -> Result<String> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 100 {
            return Err(Error::Invalid("A name of up to 100 characters is needed.".into()));
        }
        if scopes.is_empty() {
            return Err(Error::Invalid("Choose at least one permission.".into()));
        }
        let secret = format!("cerebri_{}", random_hex(32));
        let names: Vec<_> = scopes.iter().map(|s| s.name()).collect();
        sqlx::query(
            "INSERT INTO tokens (uid, name, scopes, hash, created_at) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(random_hex(8))
        .bind(name)
        .bind(names.join(" "))
        .bind(digest(&secret))
        .bind(rfc3339(OffsetDateTime::now_utc()))
        .execute(&self.pool)
        .await?;
        Ok(secret)
    }

    pub async fn tokens(&self) -> Result<Vec<TokenInfo>> {
        Ok(sqlx::query_as(
            "SELECT uid AS id, name, scopes, created_at, last_used_at FROM tokens
             WHERE revoked_at IS NULL ORDER BY id DESC",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn revoke_token(&self, uid: &str) -> Result<()> {
        let done =
            sqlx::query("UPDATE tokens SET revoked_at = ? WHERE uid = ? AND revoked_at IS NULL")
                .bind(rfc3339(OffsetDateTime::now_utc()))
                .bind(uid)
                .execute(&self.pool)
                .await?;
        if done.rows_affected() == 0 { Err(Error::NotFound) } else { Ok(()) }
    }

    pub async fn caller(&self, secret: &str) -> Result<Option<Caller>> {
        let row: Option<(i64, String, String)> = sqlx::query_as(
            "UPDATE tokens SET last_used_at = ? WHERE hash = ? AND revoked_at IS NULL
             RETURNING id, name, scopes",
        )
        .bind(rfc3339(OffsetDateTime::now_utc()))
        .bind(digest(secret))
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|(token_id, name, scopes)| Caller {
            token_id,
            name,
            scopes: Scopes::from(scopes).0,
        }))
    }

    /// A browser that opened the link printed at start.
    pub async fn create_session(&self) -> Result<String> {
        let secret = random_hex(32);
        let now = millis(OffsetDateTime::now_utc());
        sqlx::query("DELETE FROM sessions WHERE created_ms < ?")
            .bind(now - SESSION_DAYS * 86_400_000)
            .execute(&self.pool)
            .await?;
        sqlx::query("INSERT INTO sessions (hash, created_ms) VALUES (?, ?)")
            .bind(digest(&secret))
            .bind(now)
            .execute(&self.pool)
            .await?;
        Ok(secret)
    }

    pub async fn session_is_valid(&self, secret: &str) -> Result<bool> {
        let oldest = millis(OffsetDateTime::now_utc()) - SESSION_DAYS * 86_400_000;
        let found: Option<i64> = sqlx::query_scalar(
            "SELECT created_ms FROM sessions WHERE hash = ? AND created_ms >= ?",
        )
        .bind(digest(secret))
        .bind(oldest)
        .fetch_optional(&self.pool)
        .await?;
        Ok(found.is_some())
    }
}
