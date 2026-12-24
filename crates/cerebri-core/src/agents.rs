//! What agents may do: take waiting work, ask to see an original, leave
//! suggestions. And what the user decides about them.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;
use time::OffsetDateTime;

use crate::items::load;
use crate::jobs::Stage;
use crate::understanding::{Answer, Model, Understanding};
use crate::{
    Caller, Error, Intent, Item, Kind, Library, Result, Scope, millis, random_hex, rfc3339,
};

const CLAIM_MS: i64 = 15 * 60_000;
/// After this many claims without a result the user has a look.
const CLAIMS: i64 = 3;
const ANSWER_MS: i64 = 10 * 60_000;
const VIEW_MS: i64 = 5 * 60_000;
const LOG_ROWS: i64 = 2000;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Who describes images without being called: `codex`, `anthropic`…
    pub provider: Option<String>,
    pub model: Option<String>,
    /// For a local model or another compatible service.
    pub address: Option<String>,
    /// Questions a month, for providers that cost money.
    pub monthly_limit: Option<i64>,
    /// No new work for any agent or model.
    pub paused: bool,
    /// Images go to the model only if the user saved them on purpose, not every
    /// one of the library.
    pub only_chosen: bool,
    /// Agents that collect work may see images saved after this moment.
    pub images_since_ms: Option<i64>,
}

impl Settings {
    /// Whether the connected model may get this image without being asked to.
    pub(crate) fn may_send(&self, item: &Item) -> bool {
        item.kind == Kind::Image
            && !item.kept_out
            && item.trashed_at.is_none()
            && (item.intent == Intent::Explicit || !self.only_chosen)
    }
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Usage {
    pub calls: i64,
    pub tokens_in: i64,
    pub tokens_out: i64,
}

#[derive(Debug, Clone)]
pub struct Task {
    pub item: Item,
    pub claim: String,
    pub expires_at: String,
    pub image_allowed: bool,
    pub known_tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Approval {
    pub id: String,
    pub item_id: String,
    pub state: String,
    pub who: String,
    pub reason: String,
    #[serde(skip)]
    pub expires_ms: i64,
}

impl Approval {
    pub fn expires_at(&self) -> String {
        at(self.expires_ms)
    }
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Access {
    pub at: String,
    pub who: String,
    pub action: String,
    pub detail: String,
    pub found: Option<i64>,
}

fn at(ms: i64) -> String {
    let time = OffsetDateTime::from_unix_timestamp(ms / 1000).unwrap_or(OffsetDateTime::UNIX_EPOCH);
    rfc3339(time)
}

fn now() -> i64 {
    millis(OffsetDateTime::now_utc())
}

fn month() -> String {
    OffsetDateTime::now_utc().date().to_string()[..7].to_owned()
}

impl Library {
    pub(crate) async fn settings_in(&self, db: &mut SqliteConnection) -> Result<Settings> {
        let text: Option<String> =
            sqlx::query_scalar("SELECT value FROM settings WHERE name = 'agents'")
                .fetch_optional(db)
                .await?;
        Ok(text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default())
    }

    pub async fn settings(&self) -> Result<Settings> {
        self.settings_in(&mut *self.pool.acquire().await?).await
    }

    pub async fn set_settings(&self, settings: &Settings) -> Result<()> {
        sqlx::query("INSERT OR REPLACE INTO settings (name, value) VALUES ('agents', ?)")
            .bind(serde_json::to_string(settings).expect("settings serialise"))
            .execute(&self.pool)
            .await?;
        self.work.notify_one();
        Ok(())
    }

    /// Connects a model, or none.
    pub fn set_model(&self, model: Option<Arc<dyn Model>>) {
        *self.model.lock().expect("not poisoned") = model;
        self.work.notify_one();
    }

    pub(crate) fn model(&self) -> Option<Arc<dyn Model>> {
        self.model.lock().expect("not poisoned").clone()
    }

    /// Whether the connected model may take work now.
    pub(crate) async fn model_is_ready(&self) -> Result<bool> {
        Ok(self.model().is_some() && !self.settings().await?.paused && !self.over_limit().await?)
    }

    pub async fn usage(&self) -> Result<Usage> {
        let found =
            sqlx::query_as("SELECT calls, tokens_in, tokens_out FROM usage WHERE month = ?")
                .bind(month())
                .fetch_optional(&self.pool)
                .await?;
        Ok(found.unwrap_or(Usage { calls: 0, tokens_in: 0, tokens_out: 0 }))
    }

    pub(crate) async fn over_limit(&self) -> Result<bool> {
        let limit = self.settings().await?.monthly_limit;
        Ok(match limit {
            Some(limit) => self.usage().await?.calls >= limit,
            None => false,
        })
    }

    pub(crate) async fn count_use(&self, answer: &Answer) -> Result<()> {
        sqlx::query(
            "INSERT INTO usage (month, calls, tokens_in, tokens_out) VALUES (?, 1, ?, ?)
             ON CONFLICT (month) DO UPDATE SET calls = calls + 1,
               tokens_in = tokens_in + excluded.tokens_in,
               tokens_out = tokens_out + excluded.tokens_out",
        )
        .bind(month())
        .bind(answer.tokens_in)
        .bind(answer.tokens_out)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Whether some agent has the permission to collect work.
    pub(crate) async fn has_worker(&self, db: &mut SqliteConnection) -> Result<bool> {
        let found: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM tokens WHERE revoked_at IS NULL
               AND ' ' || scopes || ' ' LIKE '% tasks:work %' LIMIT 1",
        )
        .fetch_optional(db)
        .await?;
        Ok(found.is_some())
    }

    /// An item as this client may see it. One that is kept from agents looks
    /// the same as one that does not exist.
    pub async fn shared_item(&self, uid: &str) -> Result<Item> {
        let item = self.item(uid).await?;
        if item.trashed_at.is_some() || item.kept_out { Err(Error::NotFound) } else { Ok(item) }
    }

    pub async fn private_folders(&self) -> Result<Vec<String>> {
        Ok(sqlx::query_scalar("SELECT path FROM private_folders ORDER BY path")
            .fetch_all(&self.pool)
            .await?)
    }

    pub async fn set_private_folder(&self, path: &str, private: bool) -> Result<()> {
        let path = path.trim().trim_matches('/');
        if path.is_empty() {
            return Err(Error::Invalid("Choose a folder in the library.".into()));
        }
        let sql = if private {
            "INSERT OR IGNORE INTO private_folders (path) VALUES (?)"
        } else {
            "DELETE FROM private_folders WHERE path = ?"
        };
        sqlx::query(sql).bind(path).execute(&self.pool).await?;
        Ok(())
    }

    // --- Work ---------------------------------------------------------------

    /// Claims that ran out go back to the queue, or to the user.
    pub(crate) async fn expire_claims(&self) -> Result<()> {
        sqlx::query(
            "UPDATE jobs SET claim = NULL, updated_ms = ?1,
               state = CASE WHEN claims >= ?2 THEN 'failed' ELSE 'waiting' END,
               error = CASE WHEN claims >= ?2 THEN 'Agents took this three times without a result.'
                 ELSE NULL END
             WHERE claim IS NOT NULL AND state = 'running' AND claim_until_ms < ?1",
        )
        .bind(now())
        .bind(CLAIMS)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Hands out up to `limit` waiting captures and says how many are left.
    pub async fn claim_tasks(&self, caller: &Caller, limit: u32) -> Result<(Vec<Task>, i64)> {
        self.expire_claims().await?;
        let settings = self.settings().await?;
        if settings.paused {
            return Ok((Vec::new(), 0));
        }
        const READY: &str = " FROM jobs j JOIN items i ON i.id = j.item_id
            LEFT JOIN originals o ON o.item_id = i.id
            WHERE j.stage = 'understanding' AND j.state = 'waiting' AND j.next_try_ms <= ?1
              AND i.trashed_at IS NULL AND NOT i.private
              AND NOT EXISTS (SELECT 1 FROM private_folders f
                WHERE substr(o.path, 1, length(f.path) + 1) = f.path || '/')
              AND NOT EXISTS (SELECT 1 FROM jobs t WHERE t.item_id = i.id AND t.stage IN ('text', 'page')
                AND t.state IN ('waiting', 'running'))";
        let until = now() + CLAIM_MS;
        let mut tasks = Vec::new();
        let mut db = self.write().await?;
        let ready: Vec<(i64, String, bool, i64)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT j.id, i.uid, j.by_user, i.saved_ms {READY} ORDER BY j.by_user DESC, j.id LIMIT ?2"
        )))
        .bind(now())
        .bind(limit)
        .fetch_all(&mut *db)
        .await?;
        for (job, uid, by_user, saved_ms) in ready {
            let claim = random_hex(16);
            sqlx::query(
                "UPDATE jobs SET state = 'running', claim = ?, claim_token = ?, claim_until_ms = ?,
                   claims = claims + 1, updated_ms = ? WHERE id = ?",
            )
            .bind(&claim)
            .bind(caller.token_id)
            .bind(until)
            .bind(now())
            .bind(job)
            .execute(&mut *db)
            .await?;
            let item = load(&mut db, &uid).await?;
            tasks.push(Task {
                claim,
                expires_at: at(until),
                image_allowed: item.kind == Kind::Image
                    && (by_user || settings.images_since_ms.is_some_and(|t| saved_ms >= t)),
                item,
                known_tags: Vec::new(),
            });
        }
        let left = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) {READY}")))
            .bind(now())
            .fetch_one(&mut *db)
            .await?;
        db.commit().await?;
        for task in &mut tasks {
            task.known_tags = self.known_tags(&task.item).await?;
        }
        Ok((tasks, left))
    }

    /// The running job behind a claim of this caller.
    async fn claimed(
        &self,
        db: &mut SqliteConnection,
        caller: &Caller,
        uid: &str,
        claim: &str,
    ) -> Result<(i64, Item, bool)> {
        let item = load(db, uid).await?;
        if item.kept_out || item.trashed_at.is_some() {
            return Err(Error::NotFound);
        }
        let job: Option<(i64, bool)> = sqlx::query_as(
            "SELECT id, by_user FROM jobs WHERE item_id = ? AND stage = ? AND claim = ?
               AND claim_token = ? AND claim_until_ms >= ?",
        )
        .bind(item.row)
        .bind(Stage::Understanding)
        .bind(claim)
        .bind(caller.token_id)
        .bind(now())
        .fetch_optional(db)
        .await?;
        let (id, by_user) =
            job.ok_or(Error::Refused("claim_expired", "This claim has run out."))?;
        Ok((id, item, by_user))
    }

    /// The file of a task's image.
    pub async fn task_image(&self, caller: &Caller, uid: &str, claim: &str) -> Result<Item> {
        let mut db = self.pool.acquire().await?;
        let (_, item, by_user) = self.claimed(&mut db, caller, uid, claim).await?;
        if item.kind != Kind::Image {
            return Err(Error::NotFound);
        }
        let saved_ms: i64 = sqlx::query_scalar("SELECT saved_ms FROM items WHERE id = ?")
            .bind(item.row)
            .fetch_one(&mut *db)
            .await?;
        let since = self.settings_in(&mut db).await?.images_since_ms;
        if by_user || since.is_some_and(|t| saved_ms >= t) {
            return Ok(item);
        }
        Err(Error::Refused("images_off", "The user has not let agents see new captures."))
    }

    pub async fn finish_task(
        &self,
        caller: &Caller,
        uid: &str,
        claim: &str,
        result: Understanding,
    ) -> Result<usize> {
        let mut db = self.write().await?;
        let (job, item, _) = self.claimed(&mut db, caller, uid, claim).await?;
        let stored =
            self.store_understanding(&mut db, item.row, &caller.name, result, true).await?;
        // The claim stays until it runs out, so sending the result again works.
        sqlx::query("UPDATE jobs SET state = 'done', error = NULL, updated_ms = ? WHERE id = ?")
            .bind(now())
            .bind(job)
            .execute(&mut *db)
            .await?;
        db.commit().await?;
        Ok(stored)
    }

    pub async fn release_task(
        &self,
        caller: &Caller,
        uid: &str,
        claim: &str,
        reason: &str,
    ) -> Result<()> {
        let mut db = self.write().await?;
        let (job, ..) = self.claimed(&mut db, caller, uid, claim).await?;
        sqlx::query(
            "UPDATE jobs SET claim = NULL, error = ?, updated_ms = ?,
               state = CASE WHEN claims >= ? THEN 'failed' ELSE 'waiting' END
             WHERE id = ? AND state = 'running'",
        )
        .bind(reason)
        .bind(now())
        .bind(CLAIMS)
        .bind(job)
        .execute(&mut *db)
        .await?;
        Ok(db.commit().await?)
    }

    pub async fn suggest(
        &self,
        caller: &Caller,
        uid: &str,
        result: Understanding,
    ) -> Result<usize> {
        self.shared_item(uid).await?;
        let mut db = self.write().await?;
        let item = load(&mut db, uid).await?;
        let stored =
            self.store_understanding(&mut db, item.row, &caller.name, result, false).await?;
        db.commit().await?;
        Ok(stored)
    }

    // --- Originals ----------------------------------------------------------

    pub async fn request_original(
        &self,
        caller: &Caller,
        uid: &str,
        reason: &str,
    ) -> Result<Approval> {
        let reason = reason.trim();
        if !(1..=300).contains(&reason.chars().count()) {
            return Err(Error::Invalid("reason must have 1 to 300 characters".into()));
        }
        let item = self.shared_item(uid).await?;
        if item.kind != Kind::Image {
            return Err(Error::NotFound);
        }
        let mut db = self.write().await?;
        // Asking again while the question is open does not ask twice.
        let open: Option<String> = sqlx::query_scalar(
            "SELECT uid FROM approvals WHERE item_id = ? AND token_id = ? AND state = 'pending'
               AND expires_ms >= ?",
        )
        .bind(item.row)
        .bind(caller.token_id)
        .bind(now())
        .fetch_optional(&mut *db)
        .await?;
        let id = match open {
            Some(id) => id,
            None => {
                let many: i64 = sqlx::query_scalar(
                    "SELECT count(*) FROM approvals WHERE token_id = ? AND state = 'pending'
                       AND expires_ms >= ?",
                )
                .bind(caller.token_id)
                .bind(now())
                .fetch_one(&mut *db)
                .await?;
                if many >= 5 {
                    return Err(Error::Conflict("Five requests already wait for the user.".into()));
                }
                let id = random_hex(12);
                sqlx::query(
                    "INSERT INTO approvals (uid, item_id, token_id, reason, expires_ms)
                     VALUES (?, ?, ?, ?, ?)",
                )
                .bind(&id)
                .bind(item.row)
                .bind(caller.token_id)
                .bind(reason)
                .bind(now() + ANSWER_MS)
                .execute(&mut *db)
                .await?;
                id
            }
        };
        db.commit().await?;
        self.approval(caller, &id).await
    }

    async fn approvals_where(
        &self,
        rest: &str,
        value: String,
        token: i64,
    ) -> Result<Vec<Approval>> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT a.uid AS id, i.uid AS item_id, t.name AS who, a.reason, a.expires_ms,
               CASE WHEN a.state IN ('pending', 'allowed') AND a.expires_ms < ?1 THEN 'expired'
                 ELSE a.state END AS state
             FROM approvals a JOIN items i ON i.id = a.item_id JOIN tokens t ON t.id = a.token_id
             WHERE {rest}"
        )))
        .bind(now())
        .bind(value)
        .bind(token)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn approval(&self, caller: &Caller, id: &str) -> Result<Approval> {
        self.approvals_where("a.uid = ?2 AND a.token_id = ?3", id.into(), caller.token_id)
            .await?
            .pop()
            .ok_or(Error::NotFound)
    }

    /// Questions that wait for the user.
    pub async fn open_approvals(&self) -> Result<Vec<Approval>> {
        let rest = "a.state = ?2 AND a.expires_ms >= ?1 AND ?3 = 0 ORDER BY a.id";
        self.approvals_where(rest, "pending".into(), 0).await
    }

    pub async fn answer_approval(&self, id: &str, allow: bool) -> Result<()> {
        let done = sqlx::query(
            "UPDATE approvals SET state = ?, expires_ms = ?
             WHERE uid = ? AND state = 'pending' AND expires_ms >= ?",
        )
        .bind(if allow { "allowed" } else { "denied" })
        .bind(now() + VIEW_MS)
        .bind(id)
        .bind(now())
        .execute(&self.pool)
        .await?;
        if done.rows_affected() == 0 {
            return Err(Error::Conflict("This request is no longer open.".into()));
        }
        Ok(())
    }

    /// Uses up an approval and returns the item whose original may be read.
    pub async fn use_approval(&self, caller: &Caller, id: &str) -> Result<Item> {
        let found = self.approval(caller, id).await?;
        match found.state.as_str() {
            "pending" => {
                return Err(Error::Refused("approval_pending", "The user has not answered yet."));
            }
            "allowed" => {}
            _ => return Err(Error::Refused("approval_closed", "This request is closed.")),
        }
        let item = self.shared_item(&found.item_id).await?;
        let used =
            sqlx::query("UPDATE approvals SET state = 'used' WHERE uid = ? AND state = 'allowed'")
                .bind(id)
                .execute(&self.pool)
                .await?;
        if used.rows_affected() == 0 {
            return Err(Error::Refused("approval_closed", "This request is closed."));
        }
        Ok(item)
    }

    // --- What agents did ----------------------------------------------------

    pub async fn log_access(
        &self,
        who: &str,
        action: &str,
        detail: &str,
        found: Option<i64>,
    ) -> Result<()> {
        let detail: String = detail.chars().take(300).collect();
        sqlx::query(
            "INSERT INTO access_log (at, who, action, detail, found) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(rfc3339(OffsetDateTime::now_utc()))
        .bind(who)
        .bind(action)
        .bind(detail)
        .bind(found)
        .execute(&self.pool)
        .await?;
        sqlx::query("DELETE FROM access_log WHERE id <= (SELECT max(id) FROM access_log) - ?")
            .bind(LOG_ROWS)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn access_log(&self) -> Result<Vec<Access>> {
        Ok(sqlx::query_as(
            "SELECT at, who, action, detail, found FROM access_log ORDER BY id DESC LIMIT 200",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    /// The token of one of this Mac's own agents, kept in a file that only the
    /// user can read. Made again if it was revoked.
    pub async fn local_token(&self, file: &str, name: &str, scopes: &[Scope]) -> Result<()> {
        let folder = self.data.join("agents");
        std::fs::create_dir_all(&folder)?;
        let path = folder.join(file);
        if let Ok(secret) = std::fs::read_to_string(&path)
            && self.caller(secret.trim()).await?.is_some()
        {
            return Ok(());
        }
        let secret = self.create_token(name, scopes).await?;
        crate::files::write_private(&path, secret.as_bytes())?;
        Ok(())
    }
}
