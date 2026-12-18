//! Work after saving. Every stage is a row, so it survives a restart.

use std::io::{BufReader, Cursor};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use sqlx::SqliteConnection;
use time::OffsetDateTime;
use url::Url;

use crate::citation::{self, Citation};
use crate::ocr::{Line, Pdf, Reader, Sheet};
use crate::page::{Failure, Page};
use crate::picture::{self, Color};
use crate::provenance;
use crate::search::reindex;
use crate::understanding::Understanding;
use crate::{Error, Item, Kind, Library, Result, files, millis, page, snapshot};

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
    Snapshot,
    Understanding,
    /// The publication behind the address a capture came from.
    Source,
    /// Title, authors and year of a work that has only its DOI.
    Details,
}

impl Stage {
    pub(crate) fn for_kind(kind: Kind, with_file: bool) -> &'static [Stage] {
        match kind {
            Kind::Image => &[Stage::Thumbnail, Stage::Text, Stage::Properties, Stage::Hash],
            Kind::Pdf => &[Stage::Thumbnail, Stage::Text, Stage::Hash],
            Kind::File => &[Stage::Text, Stage::Hash],
            // The file is the snapshot.
            Kind::Link if with_file => &[Stage::Page],
            Kind::Link => &[Stage::Page, Stage::Snapshot],
            Kind::Text => &[],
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
    Properties {
        width: u32,
        height: u32,
        colors: Vec<Color>,
    },
    Text(Vec<Line>),
    Document(Pdf),
    PlainText(String),
    Page(Box<Page>),
    Cited(Citation),
    Filled(Citation),
    Snapshot(String),
    /// Nothing to write down.
    Checked,
    Understood(String, Box<Understanding>),
    Skipped(&'static str),
}

/// Reading text from a scan takes about half a second a page.
const MOST_SCANS: usize = 500;

fn refused(failure: Failure) -> Error {
    match failure {
        Failure::Later(why) | Failure::Never(why) => Error::Conflict(why),
    }
}

fn is_heic(path: &Path) -> bool {
    let mut head = [0; 64];
    let read = std::fs::File::open(path).and_then(|mut f| std::io::Read::read(&mut f, &mut head));
    read.is_ok_and(|n| picture::media_type(&head[..n]) == Some(picture::HEIC))
}

/// The text of a file that is text. Anything else is kept without.
async fn read_file(path: PathBuf) -> std::result::Result<Outcome, Failure> {
    if tokio::fs::metadata(&path).await.map_err(later)?.len() > 20 << 20 {
        return Ok(Outcome::Skipped("The file is too large to search in."));
    }
    let bytes = tokio::fs::read(&path).await.map_err(later)?;
    match String::from_utf8(bytes) {
        Ok(text) if !text.contains('\0') => {
            let text = text.trim_start_matches('\u{feff}').to_owned();
            Ok(Outcome::PlainText(page::cut(text, page::MAX_TEXT)))
        }
        _ => Ok(Outcome::Skipped("This type of file has no text that can be read.")),
    }
}

fn sheet_text(sheet: &Sheet) -> String {
    sheet.lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n")
}

/// A work that has only its DOI gets a `details` stage on this item.
async fn queue_details(db: &mut SqliteConnection, item: i64) -> Result<()> {
    if provenance::wants_details(db, item).await?.is_some() {
        sqlx::query(
            "INSERT INTO jobs (item_id, stage, updated_ms) VALUES (?, 'details', ?)
             ON CONFLICT (item_id, stage) DO NOTHING",
        )
        .bind(item)
        .bind(millis(OffsetDateTime::now_utc()))
        .execute(db)
        .await?;
    }
    Ok(())
}

async fn keep_document(
    db: &mut SqliteConnection,
    item: i64,
    title: Option<&str>,
    pages: Option<i64>,
    text: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT OR REPLACE INTO documents (item_id, title, pages, text) VALUES (?, ?, ?, ?)",
    )
    .bind(item)
    .bind(title)
    .bind(pages)
    .bind(text)
    .execute(db)
    .await?;
    Ok(())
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
                 ORDER BY j.urgency DESC, i.saved_ms DESC, i.id DESC LIMIT 200",
            )
            .build_query_as()
            .fetch_all(&self.pool)
            .await?)
    }

    /// Runs a stage again, whatever its state.
    pub async fn retry(&self, item: &Item, stage: Stage) -> Result<()> {
        self.set_state(item, stage, "waiting", "state <> 'running'").await?;
        if stage == Stage::Page {
            // It was skipped if the page could not be read.
            let only = "state IN ('failed', 'skipped')";
            self.set_state(item, Stage::Snapshot, "waiting", only).await.ok();
        }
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
                   SELECT 1 FROM jobs t WHERE t.item_id = i.id AND t.stage IN ('text', 'page')
                     AND t.state IN ('waiting', 'running'))))
                 AND (j.stage <> 'snapshot' OR NOT EXISTS (
                   SELECT 1 FROM jobs t WHERE t.item_id = i.id AND t.stage = 'page'
                     AND t.state IN ('waiting', 'running')))
               ORDER BY j.stage IN ('understanding', 'snapshot'), j.next_try_ms, j.id LIMIT 1)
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
        let (uid, kind): (String, Kind) =
            sqlx::query_as("SELECT uid, kind FROM items WHERE id = ?")
                .bind(job.item_id)
                .fetch_one(&self.pool)
                .await
                .map_err(later)?;
        if job.stage == Stage::Page {
            return self.read_page(job.item_id, &uid).await;
        }
        if job.stage == Stage::Snapshot {
            return self.take_snapshot(job.item_id).await;
        }
        if job.stage == Stage::Source {
            return self.read_source(job.item_id).await;
        }
        if job.stage == Stage::Details {
            return self.find_details(job.item_id).await;
        }
        let Some(path) = self.locate(job.item_id).await.map_err(later)? else {
            return Err(Failure::Never("The original file is missing.".into()));
        };
        if kind == Kind::File && job.stage == Stage::Text {
            return read_file(path).await;
        }
        if kind == Kind::Pdf && job.stage != Stage::Hash {
            return self.read_pdf(job.stage, path, &uid).await;
        }
        if job.stage == Stage::Text {
            let Some(engine) = &self.reader else {
                return Ok(Outcome::Skipped("No text recognition on this system."));
            };
            let bytes = self.readable(&path).await?;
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
        let converted = if is_heic(&path) { Some(self.readable(&path).await?) } else { None };
        tokio::task::spawn_blocking(move || {
            if stage == Stage::Hash && files::hash_file(&path).map_err(later)? != expected {
                return Err(Failure::Never(
                    "The original file was changed outside Cerebri.".into(),
                ));
            }
            if kind != Kind::Image {
                return Ok(Outcome::Checked);
            }
            let image = match converted {
                Some(png) => picture::decode(Cursor::new(png)),
                None => picture::decode(BufReader::new(std::fs::File::open(&path).map_err(later)?)),
            };
            let image = image.map_err(broken)?;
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
        let given: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM snapshots WHERE item_id = ? AND given)",
        )
        .bind(item)
        .fetch_one(&self.pool)
        .await
        .map_err(later)?;
        let page = if given {
            let html = tokio::fs::read(self.snapshot_path(uid)).await.map_err(later)?;
            page::read(&String::from_utf8_lossy(&html), &url)
        } else {
            self.fetcher.page(&url).await?
        };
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
        Ok(Outcome::Page(Box::new(page)))
    }

    /// The address alone first; the page only if the address names nothing.
    /// A page that cannot be read leaves the capture as it was.
    async fn read_source(&self, item: i64) -> std::result::Result<Outcome, Failure> {
        let url: Option<String> = sqlx::query_scalar("SELECT url FROM items WHERE id = ?")
            .bind(item)
            .fetch_one(&self.pool)
            .await
            .map_err(later)?;
        let Some(url) = url.and_then(|u| Url::parse(&u).ok()) else {
            return Ok(Outcome::Skipped("There is no address."));
        };
        let from_address = citation::from_url(&url);
        if from_address.names_a_work() {
            return Ok(Outcome::Cited(from_address));
        }
        let Ok((url, html)) = self.fetcher.html(&url).await else {
            return Ok(Outcome::Skipped("The page could not be read."));
        };
        let found = citation::read(&scraper::Html::parse_document(&html), &url);
        if !found.names_a_work() {
            return Ok(Outcome::Skipped("The page names no publication."));
        }
        Ok(Outcome::Cited(found))
    }

    /// Asks Crossref, once, for what a work with only a DOI lacks.
    async fn find_details(&self, item: i64) -> std::result::Result<Outcome, Failure> {
        let mut db = self.pool.acquire().await.map_err(later)?;
        let doi = provenance::wants_details(&mut db, item).await.map_err(later)?;
        drop(db);
        let Some(doi) = doi else { return Ok(Outcome::Checked) };
        match self.fetcher.crossref(&doi).await? {
            Some(found) => Ok(Outcome::Filled(found)),
            None => Ok(Outcome::Skipped("Crossref does not know this DOI.")),
        }
    }

    /// Bytes that every part of Cerebri can decode.
    async fn readable(&self, path: &Path) -> std::result::Result<Vec<u8>, Failure> {
        let bytes = tokio::fs::read(path).await.map_err(later)?;
        if picture::media_type(&bytes) != Some(picture::HEIC) {
            return Ok(bytes);
        }
        let reader = self.reader()?;
        tokio::task::block_in_place(|| reader.convert(&bytes)).map_err(Failure::Never)
    }

    fn reader(&self) -> std::result::Result<&dyn Reader, Failure> {
        let missing = || Failure::Never("This system cannot read this type of file.".into());
        self.reader.as_deref().ok_or_else(missing)
    }

    async fn read_pdf(
        &self,
        stage: Stage,
        path: PathBuf,
        uid: &str,
    ) -> std::result::Result<Outcome, Failure> {
        let bytes = tokio::fs::read(&path).await.map_err(later)?;
        let reader = self.reader()?;
        if stage == Stage::Thumbnail {
            let target = self.thumbnail_path(uid);
            return tokio::task::block_in_place(|| {
                let page = reader.pdf_page(&bytes, 0, 1000).map_err(Failure::Never)?;
                let page = picture::decode(Cursor::new(page)).map_err(broken)?;
                let (small, _) = picture::thumbnail(&page).map_err(broken)?;
                std::fs::write(target, small).map_err(later)?;
                Ok(Outcome::Thumbnail)
            });
        }
        let mut pdf = tokio::task::block_in_place(|| reader.pdf(&bytes)).map_err(Failure::Never)?;
        let scans = pdf.sheets.iter_mut().enumerate().filter(|(_, s)| s.lines.is_empty());
        for (number, sheet) in scans.take(MOST_SCANS) {
            // One page at a time, so that other work gets its turn.
            sheet.lines = tokio::task::block_in_place(|| {
                reader.recognize(&reader.pdf_page(&bytes, number, 1800)?)
            })
            .unwrap_or_default();
            tokio::task::yield_now().await;
        }
        Ok(Outcome::Document(pdf))
    }

    async fn take_snapshot(&self, item: i64) -> std::result::Result<Outcome, Failure> {
        // Where the page stage ended up, after redirects.
        let url: Option<String> =
            sqlx::query_scalar("SELECT final_url FROM pages WHERE item_id = ?")
                .bind(item)
                .fetch_optional(&self.pool)
                .await
                .map_err(later)?;
        let Some(url) = url.and_then(|u| Url::parse(&u).ok()) else {
            return Ok(Outcome::Skipped("The page could not be read."));
        };
        Ok(match snapshot::take(&self.fetcher, &url).await {
            Err(Failure::Never(why)) if why.contains("not a web page") => {
                Outcome::Skipped("This is not a web page.")
            }
            other => Outcome::Snapshot(other?),
        })
    }

    /// What can be shown of an original: HEIC becomes PNG, the rest stays.
    pub async fn view(&self, item: &Item) -> Result<(Vec<u8>, String)> {
        let path = self.original(item).await?;
        let kind = item.media_type.clone().unwrap_or_default();
        if kind != picture::HEIC {
            return Ok((tokio::fs::read(path).await?, kind));
        }
        let made = self.data().join("derived").join(format!("{}.view", item.uid));
        if let Ok(bytes) = tokio::fs::read(&made).await {
            return Ok((bytes, "image/png".into()));
        }
        let bytes = self.readable(&path).await.map_err(refused)?;
        tokio::fs::write(made, &bytes).await?;
        Ok((bytes, "image/png".into()))
    }

    /// Widths and heights of the pages of a PDF.
    pub async fn sheets(&self, item: &Item) -> Result<Vec<(f64, f64)>> {
        Ok(sqlx::query_as("SELECT width, height FROM sheets WHERE item_id = ? ORDER BY number")
            .bind(item.row)
            .fetch_all(&self.pool)
            .await?)
    }

    pub async fn sheet_lines(&self, item: &Item, number: u32) -> Result<Vec<Line>> {
        let lines: Option<String> =
            sqlx::query_scalar("SELECT lines FROM sheets WHERE item_id = ? AND number = ?")
                .bind(item.row)
                .bind(number)
                .fetch_optional(&self.pool)
                .await?;
        Ok(serde_json::from_str(&lines.ok_or(Error::NotFound)?).unwrap_or_default())
    }

    /// PNG bytes of one page.
    pub async fn sheet_image(&self, item: &Item, number: u32, width: u32) -> Result<Vec<u8>> {
        if item.kind != Kind::Pdf {
            return Err(Error::NotFound);
        }
        let bytes = tokio::fs::read(self.original(item).await?).await?;
        let reader = self.reader().map_err(refused)?;
        let width = width.clamp(100, 4000);
        tokio::task::block_in_place(|| reader.pdf_page(&bytes, number as usize, width))
            .map_err(Error::Conflict)
    }

    /// The file with the page as it was saved.
    pub async fn snapshot(&self, item: &Item) -> Result<Vec<u8>> {
        if item.snapshot_at.is_none() {
            return Err(Error::NotFound);
        }
        Ok(tokio::fs::read(self.snapshot_path(&item.uid)).await?)
    }

    async fn record(&self, db: &mut SqliteConnection, item: i64, outcome: Outcome) -> Result<()> {
        match outcome {
            Outcome::Skipped(_) | Outcome::Thumbnail | Outcome::Checked => return Ok(()),
            Outcome::Snapshot(html) => {
                let uid: String = sqlx::query_scalar("SELECT uid FROM items WHERE id = ?")
                    .bind(item)
                    .fetch_one(&mut *db)
                    .await?;
                return self.keep_snapshot(db, item, &uid, html.as_bytes(), false).await;
            }
            Outcome::PlainText(text) => keep_document(db, item, None, None, &text).await?,
            Outcome::Document(pdf) => {
                let text = pdf.sheets.iter().map(sheet_text).collect::<Vec<_>>().join("\n\n");
                let pages = Some(pdf.sheets.len() as i64);
                let text = page::cut(text, 4 * page::MAX_TEXT);
                keep_document(db, item, pdf.title.as_deref(), pages, &text).await?;
                sqlx::query("DELETE FROM sheets WHERE item_id = ?")
                    .bind(item)
                    .execute(&mut *db)
                    .await?;
                for (number, sheet) in pdf.sheets.iter().enumerate() {
                    sqlx::query("INSERT INTO sheets (item_id, number, width, height, lines) VALUES (?, ?, ?, ?, ?)")
                        .bind(item)
                        .bind(number as i64)
                        .bind(sheet.width)
                        .bind(sheet.height)
                        .bind(serde_json::to_string(&sheet.lines).expect("lines serialise"))
                        .execute(&mut *db)
                        .await?;
                }
            }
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
                let Some(engine) = &self.reader else { return Ok(()) };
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
                let page = *page;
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
                provenance::cited(db, item, &page.citation).await?;
                queue_details(db, item).await?;
            }
            Outcome::Cited(found) => {
                provenance::cited(db, item, &found).await?;
                return queue_details(db, item).await;
            }
            Outcome::Filled(found) => return provenance::fill(db, &found).await,
        }
        reindex(db, item).await
    }
}
