//! Saving, reading and editing items.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::SqliteConnection;
use time::OffsetDateTime;
use time::macros::format_description;
use url::Url;

use crate::jobs::Stage;
use crate::ocr::Line;
use crate::picture::{Color, Lab};
use crate::provenance::{self, Anchor, Observed};
use crate::search::{ITEM_COLUMNS, reindex};
use crate::understanding::queue_understanding;
use crate::{Error, Library, Result, Upload, files, hex, millis, picture, random_hex, rfc3339};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(rename_all = "lowercase")]
pub enum Kind {
    Image,
    Link,
    Text,
    Pdf,
    File,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(rename_all = "lowercase")]
pub enum Intent {
    #[default]
    Automatic,
    Explicit,
}

/// What a client sends. Mirrors `NewItem` in spec/api-v1.yaml.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewItem {
    pub schema_version: u32,
    pub kind: Kind,
    pub source: NewSource,
    #[serde(default)]
    pub metadata: NewMetadata,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
    pub idempotency_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewSource {
    pub client: String,
    #[serde(with = "time::serde::rfc3339")]
    pub captured_at: OffsetDateTime,
    #[serde(default)]
    pub intent: Intent,
    #[serde(default)]
    pub application: Option<String>,
    #[serde(default)]
    pub window_title: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub device: Option<String>,
    // Left out when empty, so that a request repeated across an upgrade hashes
    // the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Anchor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_by: Option<Observed>,
}

impl NewSource {
    /// Taken now, saved by a setting, with nothing else known.
    pub fn new(client: &str) -> Self {
        NewSource {
            client: client.into(),
            captured_at: OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc()),
            intent: Intent::Automatic,
            application: None,
            window_title: None,
            url: None,
            device: None,
            document: None,
            page: None,
            anchor: None,
            observed_by: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NewMetadata {
    pub title: Option<String>,
    pub note: Option<String>,
    pub tags: Vec<String>,
}

/// Where the original of a new image goes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shelf {
    /// `Daily captures/<day>`: everything that arrives through the public API.
    Daily,
    /// `Library/<year>/<month>`: what the user adds in Cerebri by hand, and
    /// everything that is not an image.
    Library,
}

#[derive(Debug)]
pub struct Saved {
    pub item: Item,
    /// False if an earlier request had saved it.
    pub created: bool,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Item {
    #[sqlx(rename = "id")]
    pub row: i64,
    pub uid: String,
    pub kind: Kind,
    /// The user's own title.
    pub title: Option<String>,
    pub note: Option<String>,
    pub body: Option<String>,
    pub url: Option<String>,
    pub captured_at: String,
    pub day: String,
    pub saved_at: String,
    pub client: String,
    pub intent: Intent,
    pub application: Option<String>,
    pub window_title: Option<String>,
    pub device: Option<String>,
    /// What the client saw: the file, its page from 0, and as JSON the words
    /// taken and how each field was seen.
    pub document: Option<String>,
    pub page: Option<i64>,
    pub anchor: Option<String>,
    pub observed_by: Option<String>,
    pub trashed_at: Option<String>,
    pub path: Option<String>,
    pub sha256: Option<String>,
    pub bytes: Option<i64>,
    pub media_type: Option<String>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub page_title: Option<String>,
    pub page_description: Option<String>,
    pub page_site: Option<String>,
    pub page_text: Option<String>,
    pub image_text: Option<String>,
    pub doc_title: Option<String>,
    pub pages: Option<i64>,
    pub doc_text: Option<String>,
    pub snapshot_at: Option<String>,
    /// Highlighted words and the notes on them.
    pub marked: Option<String>,
    pub ai_title: Option<String>,
    pub ai_caption: Option<String>,
    pub ai_words: Option<String>,
    pub archived: bool,
    /// The user marked this item itself as private.
    pub private: bool,
    /// Kept from agents and models, by its own mark or by its folder.
    pub kept_out: bool,
    tag_list: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Edit {
    /// An empty text clears the field.
    pub title: Option<String>,
    pub note: Option<String>,
    pub tags: Option<Vec<String>>,
    pub private: Option<bool>,
    pub archived: Option<bool>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Day {
    pub day: String,
    pub count: i64,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Tag {
    pub name: String,
    pub count: i64,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Overview {
    pub items: i64,
    pub captures_today: i64,
    pub in_progress: i64,
    /// Waiting for a model or an agent. Everything else about them is done.
    pub for_agents: i64,
    pub needs_attention: i64,
    pub trashed: i64,
    pub bytes: i64,
}

impl Item {
    pub fn tags(&self) -> Vec<String> {
        self.tag_list.iter().flat_map(|t| t.split('\u{1f}')).map(str::to_owned).collect()
    }

    /// What there is to read, apart from words in an image.
    pub fn reading(&self) -> Option<&String> {
        self.body.as_ref().or(self.page_text.as_ref()).or(self.doc_text.as_ref())
    }

    pub fn folder(&self) -> Option<&str> {
        self.path.as_deref().and_then(|p| Path::new(p).parent()).and_then(Path::to_str)
    }

    pub fn file_name(&self) -> Option<&str> {
        self.path.as_deref().and_then(|p| Path::new(p).file_name()).and_then(|n| n.to_str())
    }

    pub fn is_daily_capture(&self) -> bool {
        self.path.as_deref().is_some_and(|p| p.starts_with(DAILY))
    }

    /// The user's title, or the best name there is.
    pub fn shown_title(&self) -> String {
        let first_line = |text: &str| {
            let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
            line.chars().take(80).collect::<String>()
        };
        let time = || format!("Capture {}", self.captured_at.get(11..16).unwrap_or(""));
        let given = [&self.title, &self.page_title, &self.doc_title, &self.ai_title];
        let given = given.into_iter().flatten().next();
        given.cloned().unwrap_or_else(|| match self.kind {
            Kind::Image if self.is_daily_capture() => time(),
            Kind::Image | Kind::Pdf | Kind::File => self
                .file_name()
                .and_then(|n| Path::new(n).file_stem())
                .map_or_else(time, |n| n.to_string_lossy().into_owned()),
            Kind::Link => self.url.clone().unwrap_or_default(),
            _ => first_line(self.body.as_deref().unwrap_or("")),
        })
    }
}

const DAILY: &str = "Daily captures/";

fn check(new: &mut NewItem, media_type: Option<&str>) -> Result<()> {
    let wrong = |text: &str| Err(Error::Invalid(text.to_owned()));
    let long =
        |text: &Option<String>, max: usize| text.as_ref().is_some_and(|t| t.chars().count() > max);
    if new.schema_version != 1 {
        return wrong("schema_version must be 1");
    }
    if !(8..=200).contains(&new.idempotency_key.chars().count()) {
        return wrong("idempotency_key must have 8 to 200 characters");
    }
    if !(1..=50).contains(&new.source.client.trim().chars().count()) {
        return wrong("source.client must have 1 to 50 characters");
    }
    for (name, text, max) in [
        ("metadata.title", &new.metadata.title, 500),
        ("metadata.note", &new.metadata.note, 100_000),
        ("text", &new.text, 1_000_000),
        ("source.application", &new.source.application, 200),
        ("source.window_title", &new.source.window_title, 1000),
        ("source.url", &new.source.url, 8000),
        ("source.device", &new.source.device, 200),
        ("source.document", &new.source.document, 8000),
    ] {
        if long(text, max) {
            return Err(Error::Invalid(format!("{name} is longer than {max} characters")));
        }
    }
    new.metadata.tags = clean_tags(&new.metadata.tags)?;
    provenance::check(&mut new.source, new.kind)?;
    match new.kind {
        Kind::Image | Kind::Pdf | Kind::File => {
            let Some(given) = media_type else { return wrong("this kind needs a file") };
            let fits = match new.kind {
                Kind::Image => given.starts_with("image/"),
                Kind::Pdf => given == "application/pdf",
                _ => true,
            };
            if !fits {
                return Err(Error::Unsupported);
            }
        }
        Kind::Link => {
            let url = new.source.url.as_deref().and_then(|u| Url::parse(u.trim()).ok());
            match url {
                Some(url) if matches!(url.scheme(), "http" | "https") => {
                    new.source.url = Some(url.to_string());
                }
                _ => return wrong("a link needs source.url with http or https"),
            }
        }
        Kind::Text if new.text.as_deref().is_none_or(|t| t.trim().is_empty()) => {
            return wrong("a text item needs text");
        }
        Kind::Text => {}
    }
    match (new.kind, media_type) {
        (Kind::Text, Some(_)) => wrong("a text item has no file"),
        // The page itself, as one HTML file.
        (Kind::Link, Some(given)) if given != "text/html" => Err(Error::Unsupported),
        _ => Ok(()),
    }?;
    Ok(())
}

pub(crate) fn clean_tags(tags: &[String]) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for tag in tags {
        let tag = tag.split_whitespace().collect::<Vec<_>>().join(" ");
        if tag.is_empty() || tag.chars().count() > 100 || tag.contains('\u{1f}') {
            return Err(Error::Invalid("a tag has 1 to 100 characters".into()));
        }
        if !out.iter().any(|t| t.eq_ignore_ascii_case(&tag)) {
            out.push(tag);
        }
    }
    if out.len() > 50 {
        return Err(Error::Invalid("an item has at most 50 tags".into()));
    }
    Ok(out)
}

/// Removes tags that no item has, so that lists of tags stay honest.
async fn set_tags(db: &mut SqliteConnection, item: i64, tags: &[String]) -> Result<()> {
    sqlx::query("DELETE FROM item_tags WHERE item_id = ?").bind(item).execute(&mut *db).await?;
    for tag in tags {
        sqlx::query("INSERT INTO tags (name) VALUES (?) ON CONFLICT (name) DO NOTHING")
            .bind(tag)
            .execute(&mut *db)
            .await?;
        sqlx::query("INSERT INTO item_tags SELECT ?, id FROM tags WHERE name = ?")
            .bind(item)
            .bind(tag)
            .execute(&mut *db)
            .await?;
    }
    sqlx::query("DELETE FROM tags WHERE id NOT IN (SELECT tag_id FROM item_tags)")
        .execute(&mut *db)
        .await?;
    Ok(())
}

pub(crate) async fn load(db: &mut SqliteConnection, uid: &str) -> Result<Item> {
    sqlx::QueryBuilder::new(ITEM_COLUMNS)
        .push(" WHERE i.uid = ")
        .push_bind(uid)
        .build_query_as()
        .fetch_optional(db)
        .await?
        .ok_or(Error::NotFound)
}

impl Library {
    /// Returns once the original and its row are safely stored. `token` is the
    /// client that asked; the user's own interface has none.
    pub async fn save(
        &self,
        token: Option<i64>,
        mut new: NewItem,
        mut file: Option<Upload>,
        shelf: Shelf,
    ) -> Result<Saved> {
        if let Some(file) = file.as_ref().filter(|f| f.media_type == "image/png")
            && let Ok(png) = std::fs::read(file.path())
        {
            provenance::fill_from_png(&mut new.source, new.kind, &png);
        }
        check(&mut new, file.as_ref().map(|f| f.media_type))?;
        if let (Some(sent), Some(file)) = (&new.sha256, &file)
            && *sent != file.sha256
        {
            return Err(Error::Checksum);
        }
        let mut content = Sha256::new();
        content.update(serde_json::to_vec(&new).map_err(|e| Error::Invalid(e.to_string()))?);
        content.update(file.as_ref().map_or("", |f| &f.sha256));
        let content = hex(&content.finalize());

        let mut db = self.write().await?;
        if let Some(token) = token {
            let earlier: Option<(String, String)> = sqlx::query_as(
                "SELECT r.content_hash, i.uid FROM requests r JOIN items i ON i.id = r.item_id
                 WHERE r.token_id = ? AND r.key = ?",
            )
            .bind(token)
            .bind(&new.idempotency_key)
            .fetch_optional(&mut *db)
            .await?;
            if let Some((hash, uid)) = earlier {
                if hash != content {
                    return Err(Error::KeyReused);
                }
                return Ok(Saved { item: load(&mut db, &uid).await?, created: false });
            }
        }

        let uid = format!("{:012x}{}", millis(OffsetDateTime::now_utc()), random_hex(8));
        let at = new.source.captured_at;
        let day = at.date().to_string();
        let now = OffsetDateTime::now_utc();
        let row = sqlx::query(
            "INSERT INTO items (uid, kind, title, note, body, url, captured_at, captured_ms, day,
               saved_at, saved_ms, client, intent, application, window_title, device, document,
               page, anchor, observed_by)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&uid)
        .bind(new.kind)
        .bind(given(&new.metadata.title))
        .bind(given(&new.metadata.note))
        .bind(&new.text)
        .bind(given(&new.source.url))
        .bind(rfc3339(at))
        .bind(millis(at))
        .bind(&day)
        .bind(rfc3339(now))
        .bind(millis(now))
        .bind(new.source.client.trim())
        .bind(new.source.intent)
        .bind(given(&new.source.application))
        .bind(given(&new.source.window_title))
        .bind(given(&new.source.device))
        .bind(&new.source.document)
        .bind(new.source.page.map(i64::from))
        .bind(json(&new.source.anchor)?)
        .bind(json(&new.source.observed_by)?)
        .execute(&mut *db)
        .await?
        .last_insert_rowid();
        set_tags(&mut db, row, &new.metadata.tags).await?;
        provenance::first(&mut db, row, &new.source, new.kind).await?;
        if let Some(token) = token {
            sqlx::query(
                "INSERT INTO requests (token_id, key, content_hash, item_id) VALUES (?, ?, ?, ?)",
            )
            .bind(token)
            .bind(&new.idempotency_key)
            .bind(&content)
            .bind(row)
            .execute(&mut *db)
            .await?;
        }
        let mut stages = Stage::for_kind(new.kind, file.is_some()).to_vec();
        // Not for an address Zotero gave: Zotero already said what it is.
        let from_zotero = new.source.observed_by.as_ref().and_then(|o| o.url)
            == Some(provenance::ObservedBy::Zotero);
        if new.kind != Kind::Link && given(&new.source.url).is_some() && !from_zotero {
            stages.push(Stage::Source);
        }
        for stage in stages {
            sqlx::query("INSERT INTO jobs (item_id, stage, updated_ms) VALUES (?, ?, ?)")
                .bind(row)
                .bind(stage)
                .bind(millis(now))
                .execute(&mut *db)
                .await?;
        }

        // The file goes in last, so that a failure above leaves nothing behind.
        let mut placed = None;
        let stored: Result<Item> = async {
            if let Some(file) = file.take_if(|_| new.kind == Kind::Link) {
                self.keep_snapshot(&mut db, row, &uid, &std::fs::read(file.path())?, true).await?;
            }
            if let Some(file) = file {
                let shelf = if new.kind == Kind::Image { shelf } else { Shelf::Library };
                let (folder, name) = shelve(shelf, at, file.name.as_deref())?;
                let (sha256, bytes, media_type) =
                    (file.sha256.clone(), file.bytes as i64, file.media_type);
                let extension =
                    match (new.kind, file.name.as_deref().and_then(files::safe_extension)) {
                        (Kind::File, Some(own)) => own,
                        _ => picture::extension(file.media_type).to_owned(),
                    };
                let path = file.place(&self.root, &folder, &name, &extension)?;
                placed = Some(path.clone());
                sqlx::query(
                    "INSERT INTO originals (item_id, path, sha256, bytes, media_type)
                     VALUES (?, ?, ?, ?, ?)",
                )
                .bind(row)
                .bind(path.to_string_lossy())
                .bind(sha256)
                .bind(bytes)
                .bind(media_type)
                .execute(&mut *db)
                .await?;
            }
            reindex(&mut db, row).await?;
            let item = load(&mut db, &uid).await?;
            if self.wants_understanding(&mut db, &item).await? {
                queue_understanding(&mut db, row, false).await?;
            }
            db.commit().await?;
            Ok(item)
        }
        .await;
        match stored {
            Ok(item) => {
                self.work.notify_one();
                Ok(Saved { item, created: true })
            }
            Err(error) => {
                if let Some(path) = placed {
                    std::fs::remove_file(self.root.join(path)).ok();
                }
                Err(error)
            }
        }
    }

    pub async fn item(&self, uid: &str) -> Result<Item> {
        load(&mut *self.pool.acquire().await?, uid).await
    }

    /// What this client saved before with this key.
    pub async fn saved_with(&self, token: i64, key: &str) -> Result<Option<Item>> {
        let uid: Option<String> = sqlx::query_scalar(
            "SELECT i.uid FROM requests r JOIN items i ON i.id = r.item_id
             WHERE r.token_id = ? AND r.key = ?",
        )
        .bind(token)
        .bind(key)
        .fetch_optional(&self.pool)
        .await?;
        match uid {
            Some(uid) => Ok(Some(self.item(&uid).await?)),
            None => Ok(None),
        }
    }

    /// Whether this client added the item.
    pub async fn added_by(&self, item: &Item, token: i64) -> Result<bool> {
        let found: Option<i64> =
            sqlx::query_scalar("SELECT 1 FROM requests WHERE item_id = ? AND token_id = ?")
                .bind(item.row)
                .bind(token)
                .fetch_optional(&self.pool)
                .await?;
        Ok(found.is_some())
    }

    pub async fn lines(&self, item: &Item) -> Result<Vec<Line>> {
        let lines: Option<String> =
            sqlx::query_scalar("SELECT lines FROM text_layers WHERE item_id = ?")
                .bind(item.row)
                .fetch_optional(&self.pool)
                .await?;
        Ok(lines.and_then(|l| serde_json::from_str(&l).ok()).unwrap_or_default())
    }

    pub async fn colors(&self, item: &Item) -> Result<Vec<Color>> {
        let rows: Vec<(String, f32, f32, f32, f32)> = sqlx::query_as(
            "SELECT hex, share, l, a, b FROM colors WHERE item_id = ? ORDER BY share DESC",
        )
        .bind(item.row)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(hex, share, l, a, b)| Color { hex, share, lab: Lab { l, a, b } })
            .collect())
    }

    /// The same image or nearly the same, closest first.
    pub async fn alike(&self, item: &Item) -> Result<Vec<Item>> {
        let own: Option<Option<i64>> =
            sqlx::query_scalar("SELECT phash FROM originals WHERE item_id = ?")
                .bind(item.row)
                .fetch_optional(&self.pool)
                .await?;
        let others: Vec<(String, String, Option<i64>)> = sqlx::query_as(
            "SELECT i.uid, o.sha256, o.phash FROM originals o JOIN items i ON i.id = o.item_id
             WHERE i.trashed_at IS NULL AND i.id <> ?",
        )
        .bind(item.row)
        .fetch_all(&self.pool)
        .await?;
        let own = own.flatten().map(|h| h as u64);
        let mut found: Vec<(u32, String)> = others
            .into_iter()
            .filter_map(|(uid, sha256, phash)| {
                if Some(&sha256) == item.sha256.as_ref() {
                    return Some((0, uid));
                }
                let (a, b) = (own?, phash? as u64);
                picture::look_alike(a, b).then(|| (1 + (a ^ b).count_ones(), uid))
            })
            .collect();
        found.sort();
        let mut out = Vec::new();
        for (_, uid) in found.into_iter().take(12) {
            out.push(self.item(&uid).await?);
        }
        Ok(out)
    }

    pub async fn original(&self, item: &Item) -> Result<PathBuf> {
        self.locate(item.row).await?.ok_or(Error::NotFound)
    }

    pub fn thumbnail(&self, item: &Item) -> PathBuf {
        self.thumbnail_path(&item.uid)
    }

    pub async fn edit(&self, uid: &str, edit: Edit) -> Result<Item> {
        let mut db = self.write().await?;
        let item = load(&mut db, uid).await?;
        if let Some(title) = edit.title {
            if title.chars().count() > 500 {
                return Err(Error::Invalid("a title has at most 500 characters".into()));
            }
            sqlx::query("UPDATE items SET title = ? WHERE id = ?")
                .bind(given(&Some(title)))
                .bind(item.row)
                .execute(&mut *db)
                .await?;
        }
        if let Some(note) = edit.note {
            if note.chars().count() > 100_000 {
                return Err(Error::Invalid("a note has at most 100000 characters".into()));
            }
            sqlx::query("UPDATE items SET note = ? WHERE id = ?")
                .bind(given(&Some(note)))
                .bind(item.row)
                .execute(&mut *db)
                .await?;
        }
        if let Some(private) = edit.private {
            sqlx::query("UPDATE items SET private = ? WHERE id = ?")
                .bind(private)
                .bind(item.row)
                .execute(&mut *db)
                .await?;
        }
        if let Some(archived) = edit.archived {
            sqlx::query("UPDATE items SET archived = ? WHERE id = ?")
                .bind(archived)
                .bind(item.row)
                .execute(&mut *db)
                .await?;
        }
        if let Some(tags) = edit.tags {
            set_tags(&mut db, item.row, &clean_tags(&tags)?).await?;
        }
        reindex(&mut db, item.row).await?;
        let item = load(&mut db, uid).await?;
        db.commit().await?;
        Ok(item)
    }

    /// Nothing is deleted: the original moves to the library's Trash folder.
    pub async fn trash(&self, uid: &str) -> Result<()> {
        let found = self.item(uid).await?;
        self.locate(found.row).await?;
        let mut db = self.write().await?;
        let item = load(&mut db, uid).await?;
        if item.trashed_at.is_some() {
            return Ok(());
        }
        sqlx::query("UPDATE items SET trashed_at = ? WHERE id = ?")
            .bind(rfc3339(OffsetDateTime::now_utc()))
            .bind(item.row)
            .execute(&mut *db)
            .await?;
        let target = item.file_name().map(|name| Path::new("Trash").join(uid).join(name));
        self.move_original(db, &item, target, item.path.clone()).await
    }

    pub async fn restore(&self, uid: &str) -> Result<()> {
        let mut db = self.write().await?;
        let item = load(&mut db, uid).await?;
        if item.trashed_at.is_none() {
            return Ok(());
        }
        sqlx::query("UPDATE items SET trashed_at = NULL WHERE id = ?")
            .bind(item.row)
            .execute(&mut *db)
            .await?;
        let before: Option<Option<String>> =
            sqlx::query_scalar("SELECT path_before_trash FROM originals WHERE item_id = ?")
                .bind(item.row)
                .fetch_optional(&mut *db)
                .await?;
        self.move_original(db, &item, before.flatten().map(PathBuf::from), None).await
    }

    /// Commits `db` with the new path, or puts the file back.
    async fn move_original(
        &self,
        mut db: sqlx::Transaction<'static, sqlx::Sqlite>,
        item: &Item,
        target: Option<PathBuf>,
        before_trash: Option<String>,
    ) -> Result<()> {
        let mut moved = None;
        if let (Some(from), Some(target)) = (&item.path, target)
            && self.root.join(from).is_file()
        {
            let to = files::relocate(&self.root, Path::new(from), &target)?;
            moved = Some((to.clone(), PathBuf::from(from)));
            let update = sqlx::query(
                "UPDATE originals SET path = ?, path_before_trash = ? WHERE item_id = ?",
            )
            .bind(to.to_string_lossy())
            .bind(before_trash)
            .bind(item.row)
            .execute(&mut *db)
            .await;
            if let Err(error) = update {
                files::relocate(&self.root, &to, Path::new(from))?;
                return Err(error.into());
            }
        }
        if let Err(error) = db.commit().await {
            if let Some((to, from)) = moved {
                files::relocate(&self.root, &to, &from)?;
            }
            return Err(error.into());
        }
        Ok(())
    }

    pub async fn days(&self) -> Result<Vec<Day>> {
        Ok(sqlx::query_as(
            "SELECT i.day, count(*) AS count FROM items i JOIN originals o ON o.item_id = i.id
             WHERE i.trashed_at IS NULL AND o.path LIKE 'Daily captures/%'
             GROUP BY i.day ORDER BY i.day DESC",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    /// Folders that hold something, newest first.
    pub async fn folders(&self) -> Result<Vec<String>> {
        let paths: Vec<String> = sqlx::query_scalar(
            "SELECT o.path FROM originals o JOIN items i ON i.id = o.item_id
             WHERE i.trashed_at IS NULL ORDER BY i.captured_ms DESC",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut out: Vec<String> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for path in &paths {
            let parents = Path::new(path).ancestors().skip(1).filter_map(Path::to_str);
            out.extend(
                parents.filter(|p| !p.is_empty() && seen.insert(p.to_string())).map(str::to_owned),
            );
        }
        Ok(out)
    }

    pub async fn all_tags(&self) -> Result<Vec<Tag>> {
        Ok(sqlx::query_as(
            "SELECT t.name, count(*) AS count FROM tags t
             JOIN item_tags x ON x.tag_id = t.id JOIN items i ON i.id = x.item_id
             WHERE i.trashed_at IS NULL GROUP BY t.id ORDER BY count DESC, t.name",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    /// Into a name that is taken only with `merge`: the two become one.
    pub async fn rename_tag(&self, from: &str, to: &str, merge: bool) -> Result<()> {
        let to = clean_tags(&[to.to_owned()])?.remove(0);
        let mut db = self.write().await?;
        let id_of = |name: String| {
            sqlx::query_scalar::<_, i64>("SELECT id FROM tags WHERE name = ?").bind(name)
        };
        let old = id_of(from.to_owned()).fetch_optional(&mut *db).await?.ok_or(Error::NotFound)?;
        let taken = id_of(to.clone()).fetch_optional(&mut *db).await?.filter(|id| *id != old);
        let kept = match taken {
            Some(_) if !merge => {
                return Err(Error::Refused("tag_exists", "There is already a tag with this name."));
            }
            Some(other) => {
                sqlx::query("UPDATE OR IGNORE item_tags SET tag_id = ? WHERE tag_id = ?")
                    .bind(other)
                    .bind(old)
                    .execute(&mut *db)
                    .await?;
                sqlx::query("DELETE FROM tags WHERE id = ?").bind(old).execute(&mut *db).await?;
                other
            }
            None => {
                sqlx::query("UPDATE tags SET name = ? WHERE id = ?")
                    .bind(&to)
                    .bind(old)
                    .execute(&mut *db)
                    .await?;
                old
            }
        };
        let items: Vec<i64> = sqlx::query_scalar("SELECT item_id FROM item_tags WHERE tag_id = ?")
            .bind(kept)
            .fetch_all(&mut *db)
            .await?;
        for item in items {
            reindex(&mut db, item).await?;
        }
        Ok(db.commit().await?)
    }

    /// Apps that items came from, the most used first.
    pub async fn clients(&self) -> Result<Vec<String>> {
        Ok(sqlx::query_scalar(
            "SELECT client FROM items WHERE trashed_at IS NULL GROUP BY client ORDER BY count(*) DESC",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    /// A link with the same address, if there is one.
    pub async fn saved_before(&self, address: &str) -> Result<Option<Item>> {
        let Some(wanted) = same_address(address) else { return Ok(None) };
        let host = Url::parse(address).ok().and_then(|u| u.host_str().map(str::to_owned));
        let near: Vec<(String, String)> = sqlx::query_as(
            "SELECT uid, url FROM items WHERE kind = 'link' AND trashed_at IS NULL
             AND instr(url, ?) > 0 ORDER BY id DESC",
        )
        .bind(host.unwrap_or_default().trim_start_matches("www."))
        .fetch_all(&self.pool)
        .await?;
        let found = near.into_iter().find(|(_, url)| same_address(url).as_ref() == Some(&wanted));
        match found {
            Some((uid, _)) => Ok(Some(self.item(&uid).await?)),
            None => Ok(None),
        }
    }

    /// `today` is the user's date; the server does not guess the time zone.
    pub async fn overview(&self, today: &str) -> Result<Overview> {
        Ok(sqlx::query_as(
            "SELECT
               (SELECT count(*) FROM items WHERE trashed_at IS NULL) AS items,
               (SELECT count(*) FROM items i JOIN originals o ON o.item_id = i.id
                  WHERE i.trashed_at IS NULL AND i.day = ? AND o.path LIKE 'Daily captures/%')
                 AS captures_today,
               (SELECT count(DISTINCT j.item_id) FROM jobs j JOIN items i ON i.id = j.item_id
                  WHERE i.trashed_at IS NULL AND j.stage <> 'understanding'
                    AND j.state IN ('waiting', 'running')) AS in_progress,
               (SELECT count(*) FROM jobs j JOIN items i ON i.id = j.item_id
                  WHERE i.trashed_at IS NULL AND j.stage = 'understanding'
                    AND j.state IN ('waiting', 'running')) AS for_agents,
               (SELECT count(DISTINCT j.item_id) FROM jobs j JOIN items i ON i.id = j.item_id
                  WHERE i.trashed_at IS NULL AND j.state = 'failed') AS needs_attention,
               (SELECT count(*) FROM items WHERE trashed_at IS NOT NULL) AS trashed,
               (SELECT coalesce(sum(bytes), 0) FROM originals) AS bytes",
        )
        .bind(today)
        .fetch_one(&self.pool)
        .await?)
    }
}

/// What two addresses of one page have in common: no tracking, no scheme, no
/// place in the page.
pub(crate) fn same_address(address: &str) -> Option<String> {
    let mut url = Url::parse(address.trim()).ok()?;
    // Some sites keep the page itself after the #.
    if !url.fragment().is_some_and(|f| f.starts_with(['/', '!'])) {
        url.set_fragment(None);
    }
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(k, _)| {
            !k.starts_with("utm_")
                && !matches!(&**k, "fbclid" | "gclid" | "mc_cid" | "mc_eid" | "igshid")
        })
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    url.set_query(None);
    if !kept.is_empty() {
        url.query_pairs_mut().extend_pairs(kept);
    }
    let rest = url.as_str().split_once("://")?.1;
    Some(rest.trim_start_matches("www.").trim_end_matches('/').to_owned())
}

/// The kind to send for a file, judged by its name. Its content decides later.
pub fn kind_of_name(path: &Path) -> &'static str {
    let extension = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    match extension.as_str() {
        "pdf" => "pdf",
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "tif" | "tiff" | "heic" | "heif" => "image",
        _ => "file",
    }
}

/// Empty text means nothing was given.
fn given(text: &Option<String>) -> Option<&str> {
    text.as_deref().map(str::trim).filter(|t| !t.is_empty())
}

fn json<T: Serialize>(value: &Option<T>) -> Result<Option<String>> {
    value.as_ref().map(serde_json::to_string).transpose().map_err(|e| Error::Invalid(e.to_string()))
}

fn shelve(shelf: Shelf, at: OffsetDateTime, name: Option<&str>) -> Result<(PathBuf, String)> {
    let wrong = |_| Error::Invalid("the capture time is out of range".into());
    let time = at.format(format_description!("[hour]-[minute]-[second]")).map_err(wrong)?;
    Ok(match shelf {
        Shelf::Daily => (Path::new(DAILY).join(at.date().to_string()), format!("{time} Capture")),
        Shelf::Library => (
            PathBuf::from(format!("Library/{:04}/{:02}", at.year(), u8::from(at.month()))),
            name.and_then(files::safe_name).unwrap_or(format!("{} {time}", at.date())),
        ),
    })
}
