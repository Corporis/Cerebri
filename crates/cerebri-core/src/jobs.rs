//! Work after saving. Every stage is a row, so it survives a restart.

use std::io::{BufReader, Cursor};
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use sqlx::SqliteConnection;
use time::OffsetDateTime;
use url::Url;

use crate::ocr::Line;
use crate::page::{Failure, Page};
use crate::picture::{self, Color};
use crate::search::reindex;
use crate::understanding::Understanding;
use crate::{Error, Item, Kind, Library, Result, files, millis};

/// Minutes to wait after the first, second and third failure. Then the user decides.
const RETRY_MINUTES: [i64; 3] = [1, 5, 30];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(rename_all = "lowercase")]
pub enum Stage {
    Hash,
    Thumbnail,
    Properties,
    Text,
    Page,
    Understanding,
}

impl Stage {
    pub(crate) fn for_kind(kind: Kind) -> &'static [Stage] {
        match kind {
            Kind::Image => &[Stage::Thumbnail, Stage::Text, Stage::Properties, Stage::Hash],
            Kind::Link => &[Stage::Page],
            _ => &[],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(rename_all = "lowercase")]
pub enum State {
    Waiting,
    Running,
    Done,
    Failed,
    Skipped,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct JobView {
    pub stage: Stage,
    pub state: State,
    pub attempts: i64,
    pub error: Option<String>,
}

#[derive(sqlx::FromRow)]
struct Job {
    id: i64,
    item_id: i64,
    stage: Stage,
    attempts: i64,
}

enum Outcome {
    Hash(u64),
    Thumbnail,
    Properties { width: u32, height: u32, colors: Vec<Color> },
    Text(Vec<Line>),
    Page(Page),
    Understood(String, Box<Understanding>),
    Skipped(&'static str),
}

fn broken(error: image::ImageError) -> Failure {
    Failure::Never(format!("The image could not be read: {error}."))
}

fn later(error: impl std::fmt::Display) -> Failure {
    Failure::Later(error.to_string())
}

impl Library {
    /// Work cut off by a crash or a quit starts again.
    pub(crate) async fn recover_jobs(&self) -> Result<()> {
        sqlx::query("UPDATE jobs SET state = 'waiting' WHERE state = 'running' AND claim IS NULL")
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn jobs(&self, item: &Item) -> Result<Vec<JobView>> {
        Ok(sqlx::query_as(
            "SELECT stage, state, attempts, error FROM jobs WHERE item_id = ? ORDER BY id",
        )
        .bind(item.row)
        .fetch_all(&self.pool)
        .await?)
    }

    /// Items with unfinished or failed work, then the latest finished ones.
    pub async fn inbox(&self) -> Result<Vec<Item>> {
        Ok(sqlx::QueryBuilder::new(crate::search::ITEM_COLUMNS)
            .push(
                " JOIN (SELECT item_id,
                     max(CASE state WHEN 'failed' THEN 2 WHEN 'waiting' THEN 1 WHEN 'running' THEN 1
                         ELSE 0 END) AS urgency
                   FROM jobs GROUP BY item_id) j ON j.item_id = i.id
                 WHERE i.trashed_at IS NULL
                 ORDER BY j.urgency DESC, i.saved_ms DESC, i.id DESC LIMIT 60",
            )
            .build_query_as()
            .fetch_all(&self.pool)
            .await?)
    }

    /// Runs a stage again, whatever its state.
    pub async fn retry(&self, item: &Item, stage: Stage) -> Result<()> {
        self.set_state(item, stage, "waiting", "state <> 'running'").await?;
        self.work.notify_one();
        Ok(())
    }

    /// Runs a stage again for everything, such as text after a new macOS.
    pub async fn rerun(&self, stage: Stage) -> Result<u64> {
        let done = sqlx::query(
            "UPDATE jobs SET state = 'waiting', attempts = 0, next_try_ms = 0, error = NULL
             WHERE stage = ? AND state NOT IN ('waiting', 'running')",
        )
        .bind(stage)
        .execute(&self.pool)
        .await?;
        self.work.notify_one();
        Ok(done.rows_affected())
    }

    /// A stage that is already running finishes, but its result is dropped.
    pub async fn cancel(&self, item: &Item, stage: Stage) -> Result<()> {
        self.set_state(item, stage, "cancelled", "state IN ('waiting', 'running')").await
    }

    async fn set_state(&self, item: &Item, stage: Stage, state: &str, only_if: &str) -> Result<()> {
        let done = sqlx::QueryBuilder::new(
            "UPDATE jobs SET attempts = 0, claims = 0, claim = NULL, next_try_ms = 0, error = NULL, state = ",
        )
        .push_bind(state)
        .push(", updated_ms = ")
        .push_bind(millis(OffsetDateTime::now_utc()))
        .push(" WHERE item_id = ")
        .push_bind(item.row)
        .push(" AND stage = ")
        .push_bind(stage)
        .push(" AND ")
        .push(only_if)
        .build()
        .execute(&self.pool)
        .await?;
        if done.rows_affected() == 0 {
            return Err(Error::Conflict("This step cannot do that now.".into()));
        }
        Ok(())
    }

    /// Works until the process ends. Run two or three of these.
    pub async fn work(self: Arc<Self>) {
        loop {
            match self.run_one().await {
                // Others may be asleep while more work waits.
                Ok(true) => self.work.notify_one(),
                Ok(false) => {
                    // The timeout picks up retries that have come due.
                    tokio::time::timeout(Duration::from_secs(20), self.work.notified()).await.ok();
                }
                Err(error) => {
                    tracing::error!(%error, "a job could not be recorded");
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        }
    }

    /// Takes the next job and finishes it. False if there is none.
    pub async fn run_one(&self) -> Result<bool> {
        let now = millis(OffsetDateTime::now_utc());
        self.expire_claims().await?;
        let model_is_ready = self.model_is_ready().await?;
        let job: Option<Job> = sqlx::query_as(
            "UPDATE jobs SET state = 'running', attempts = attempts + 1, updated_ms = ?
             WHERE id = (SELECT j.id FROM jobs j JOIN items i ON i.id = j.item_id
               WHERE j.state = 'waiting' AND j.next_try_ms <= ? AND i.trashed_at IS NULL
                 AND (j.stage <> 'understanding' OR (? AND NOT EXISTS (
                   SELECT 1 FROM jobs t WHERE t.item_id = i.id AND t.stage = 'text'
                     AND t.state IN ('waiting', 'running'))))
               ORDER BY j.stage = 'understanding', j.next_try_ms, j.id LIMIT 1)
             RETURNING id, item_id, stage, attempts",
        )
        .bind(now)
        .bind(now)
        .bind(model_is_ready)
        .fetch_optional(&self.pool)
        .await?;
        let Some(job) = job else { return Ok(false) };
        let outcome = self.perform(&job).await;

        let mut db = self.write().await?;
        let (state, error, next) = match &outcome {
            Ok(Outcome::Skipped(why)) => ("skipped", Some((*why).to_owned()), 0),
            Ok(_) => ("done", None, 0),
            Err(Failure::Never(why)) => ("failed", Some(why.clone()), 0),
            Err(Failure::Later(why)) => match RETRY_MINUTES.get(job.attempts as usize - 1) {
                Some(minutes) => ("waiting", Some(why.clone()), now + minutes * 60_000),
                None => ("failed", Some(why.clone()), 0),
            },
        };
        let still_wanted = sqlx::query(
            "UPDATE jobs SET state = ?, error = ?, next_try_ms = ?, updated_ms = ?
             WHERE id = ? AND state = 'running'",
        )
        .bind(state)
        .bind(error)
        .bind(next)
        .bind(millis(OffsetDateTime::now_utc()))
        .bind(job.id)
        .execute(&mut *db)
        .await?
        .rows_affected()
            > 0;
        if still_wanted && let Ok(outcome) = outcome {
            self.record(&mut db, job.item_id, outcome).await?;
        }
        db.commit().await?;
        Ok(true)
    }

    async fn perform(&self, job: &Job) -> std::result::Result<Outcome, Failure> {
        if job.stage == Stage::Understanding {
            let (provider, result) = self.understand(job.item_id).await?;
            return Ok(Outcome::Understood(provider, Box::new(result)));
        }
        let uid: String = sqlx::query_scalar("SELECT uid FROM items WHERE id = ?")
            .bind(job.item_id)
            .fetch_one(&self.pool)
            .await
            .map_err(later)?;
        if job.stage == Stage::Page {
            return self.read_page(job.item_id, &uid).await;
        }
        let Some(path) = self.locate(job.item_id).await.map_err(later)? else {
            return Err(Failure::Never("The original file is missing.".into()));
        };
        if job.stage == Stage::Text {
            let Some(engine) = &self.recognizer else {
                return Ok(Outcome::Skipped("No text recognition on this system."));
            };
            let bytes = tokio::fs::read(&path).await.map_err(later)?;
            let lines = tokio::task::block_in_place(|| engine.recognize(&bytes));
            return lines.map(Outcome::Text).map_err(Failure::Later);
        }
        let stage = job.stage;
        let thumbnail = self.thumbnail_path(&uid);
        let expected: String = sqlx::query_scalar("SELECT sha256 FROM originals WHERE item_id = ?")
            .bind(job.item_id)
            .fetch_one(&self.pool)
            .await
            .map_err(later)?;
        tokio::task::spawn_blocking(move || {
            if stage == Stage::Hash && files::hash_file(&path).map_err(later)? != expected {
                return Err(Failure::Never(
                    "The original file was changed outside Cerebri.".into(),
                ));
            }
            let source = BufReader::new(std::fs::File::open(&path).map_err(later)?);
            let image = picture::decode(source).map_err(broken)?;
            Ok(match stage {
                Stage::Hash => Outcome::Hash(picture::perceptual_hash(&image)),
                Stage::Properties => Outcome::Properties {
                    width: image.width(),
                    height: image.height(),
                    colors: picture::colors(&image),
                },
                _ => {
                    let (bytes, _) = picture::thumbnail(&image).map_err(broken)?;
                    std::fs::write(&thumbnail, bytes).map_err(later)?;
                    Outcome::Thumbnail
                }
            })
        })
        .await
        .map_err(|_| Failure::Never("The image could not be read.".into()))?
    }

    async fn read_page(&self, item: i64, uid: &str) -> std::result::Result<Outcome, Failure> {
        let url: Option<String> = sqlx::query_scalar("SELECT url FROM items WHERE id = ?")
            .bind(item)
            .fetch_one(&self.pool)
            .await
            .map_err(later)?;
        let url = url.and_then(|u| Url::parse(&u).ok());
        let url = url.ok_or(Failure::Never("The address cannot be read.".into()))?;
        let page = self.fetcher.page(&url).await?;
        // The preview is a bonus; without it the page is still saved.
        if let Some(image) = &page.image
            && let Ok(bytes) = self.fetcher.image(image).await
        {
            let thumbnail = self.thumbnail_path(uid);
            let made = tokio::task::spawn_blocking(move || {
                let image = picture::decode(Cursor::new(bytes)).ok()?;
                let (bytes, _) = picture::thumbnail(&image).ok()?;
                std::fs::write(thumbnail, bytes).ok()
            });
            made.await.ok();
        }
        Ok(Outcome::Page(page))
    }

    async fn record(&self, db: &mut SqliteConnection, item: i64, outcome: Outcome) -> Result<()> {
        match outcome {
            Outcome::Skipped(_) | Outcome::Thumbnail => return Ok(()),
            Outcome::Understood(provider, result) => {
                self.store_understanding(db, item, &provider, *result, true).await?;
                return Ok(());
            }
            Outcome::Hash(hash) => {
                sqlx::query("UPDATE originals SET phash = ? WHERE item_id = ?")
                    .bind(hash as i64)
                    .bind(item)
                    .execute(&mut *db)
                    .await?;
                return Ok(());
            }
            Outcome::Properties { width, height, colors } => {
                sqlx::query("UPDATE originals SET width = ?, height = ? WHERE item_id = ?")
                    .bind(width)
                    .bind(height)
                    .bind(item)
                    .execute(&mut *db)
                    .await?;
                sqlx::query("DELETE FROM colors WHERE item_id = ?")
                    .bind(item)
                    .execute(&mut *db)
                    .await?;
                for c in colors {
                    sqlx::query("INSERT INTO colors (item_id, hex, share, l, a, b) VALUES (?, ?, ?, ?, ?, ?)")
                        .bind(item)
                        .bind(c.hex)
                        .bind(c.share)
                        .bind(c.lab.l)
                        .bind(c.lab.a)
                        .bind(c.lab.b)
                        .execute(&mut *db)
                        .await?;
                }
                return Ok(());
            }
            Outcome::Text(lines) => {
                let Some(engine) = &self.recognizer else { return Ok(()) };
                let text = lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n");
                sqlx::query(
                    "INSERT OR REPLACE INTO text_layers
                       (item_id, engine, engine_version, languages, text, lines)
                     VALUES (?, ?, ?, ?, ?, ?)",
                )
                .bind(item)
                .bind(engine.engine())
                .bind(engine.version())
                .bind(engine.languages().join(" "))
                .bind(text)
                .bind(serde_json::to_string(&lines).expect("lines serialise"))
                .execute(&mut *db)
                .await?;
            }
            Outcome::Page(page) => {
                sqlx::query(
                    "INSERT OR REPLACE INTO pages (item_id, final_url, title, description, site, text)
                     VALUES (?, ?, ?, ?, ?, ?)",
                )
                .bind(item)
                .bind(page.final_url)
                .bind(page.title)
                .bind(page.description)
                .bind(page.site)
                .bind(page.text)
                .execute(&mut *db)
                .await?;
            }
        }
        reindex(db, item).await
    }
}
