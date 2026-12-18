//! Into and out of the library as a whole: import, export, backup.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use scraper::{ElementRef, Html, Selector};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::macros::format_description;

use crate::collections::collect_by_name;
use crate::items::same_address;
use crate::{
    Edit, Error, Intent, Item, Kind, Library, NewItem, NewMetadata, NewSource, Result, Shelf,
    files, page, random_hex, rfc3339,
};

// --- Import ------------------------------------------------------------------

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Imported {
    pub saved: usize,
    /// The address or the text was there before.
    pub already: usize,
    /// Cannot be saved from a file like this one, such as images by reference.
    pub skipped: usize,
}

#[derive(Debug, Default, PartialEq)]
struct Incoming {
    url: Option<String>,
    text: Option<String>,
    title: Option<String>,
    note: Option<String>,
    tags: Vec<String>,
    collections: Vec<String>,
    archived: bool,
    at: Option<OffsetDateTime>,
}

fn moment(seconds: i64) -> Option<OffsetDateTime> {
    // Some programs write milliseconds or microseconds.
    let seconds = match seconds {
        100_000_000_000_000.. => seconds / 1_000_000,
        100_000_000_000.. => seconds / 1000,
        _ => seconds,
    };
    (seconds > 0).then(|| OffsetDateTime::from_unix_timestamp(seconds).ok()).flatten()
}

fn heading_of(list: ElementRef<'_>) -> Option<ElementRef<'_>> {
    list.prev_siblings().filter_map(ElementRef::wrap).find(|s| s.value().name() == "h3")
}

/// The file every browser writes. Folders become collections.
fn browser_bookmarks(source: &str) -> Vec<Incoming> {
    let html = Html::parse_document(source);
    let links = Selector::parse("dt > a[href]").expect("the selector is valid");
    let text = |e: ElementRef| e.text().collect::<String>().trim().to_owned();
    let mut out = Vec::new();
    for link in html.select(&links) {
        let mut folder = None;
        for list in
            link.ancestors().filter_map(ElementRef::wrap).filter(|a| a.value().name() == "dl")
        {
            let Some(head) = heading_of(list) else { continue };
            let is_root = ["personal_toolbar_folder", "unfiled_bookmarks_folder"]
                .iter()
                .any(|a| head.value().attr(a).is_some());
            if folder.is_none() && !is_root {
                folder = Some(text(head)).filter(|f| !f.is_empty());
            }
        }
        let place = link.parent().and_then(ElementRef::wrap);
        let note = place.and_then(|dt| {
            let next = dt.next_siblings().filter_map(ElementRef::wrap).next()?;
            let own = next.children().next()?.value().as_text()?.trim().to_owned();
            (next.value().name() == "dd" && !own.is_empty()).then_some(own)
        });
        let attr = |name| link.value().attr(name);
        out.push(Incoming {
            url: attr("href").map(str::to_owned),
            title: Some(text(link)).filter(|t| !t.is_empty()),
            note,
            tags: attr("tags").into_iter().flat_map(|t| t.split(',')).map(str::to_owned).collect(),
            collections: folder.into_iter().collect(),
            at: attr("add_date").and_then(|d| d.parse().ok()).and_then(moment),
            ..Incoming::default()
        });
    }
    out
}

/// A Karakeep export. Read by the names of its fields, whatever else it holds.
fn karakeep(all: &[Value]) -> Vec<Incoming> {
    let text = |v: &Value| v.as_str().map(str::to_owned).filter(|t| !t.trim().is_empty());
    let names = |v: &Value| -> Vec<String> {
        let all = v.as_array().into_iter().flatten();
        all.filter_map(|t| text(t).or_else(|| text(&t["name"]))).collect()
    };
    all.iter()
        .map(|b| Incoming {
            url: text(&b["content"]["url"]),
            text: text(&b["content"]["text"]),
            title: text(&b["title"]),
            note: text(&b["note"]),
            tags: names(&b["tags"]),
            collections: names(&b["lists"]),
            archived: b["archived"].as_bool().unwrap_or(false),
            at: b["createdAt"].as_i64().and_then(moment),
        })
        .collect()
}

fn read_import(source: &str) -> Result<Vec<Incoming>> {
    let unknown = || Error::Invalid("This is not a bookmarks file or a Karakeep export.".into());
    if source.trim_start().starts_with('{') {
        let value: Value = serde_json::from_str(source).map_err(|_| unknown())?;
        return value["bookmarks"].as_array().map(|all| karakeep(all)).ok_or_else(unknown);
    }
    let found = browser_bookmarks(source);
    if found.is_empty() { Err(unknown()) } else { Ok(found) }
}

impl Library {
    /// Adds what is new in the file. Doing it twice changes nothing.
    pub async fn import(&self, source: &str) -> Result<Imported> {
        let mut done = Imported::default();
        let links: Vec<String> =
            sqlx::query_scalar("SELECT url FROM items WHERE kind = 'link' AND trashed_at IS NULL")
                .fetch_all(&self.pool)
                .await?;
        let mut known: std::collections::HashSet<String> =
            links.iter().filter_map(|u| same_address(u)).collect();
        let texts: Vec<String> =
            sqlx::query_scalar("SELECT body FROM items WHERE kind = 'text' AND trashed_at IS NULL")
                .fetch_all(&self.pool)
                .await?;
        known.extend(texts.iter().map(|t| format!("text:{}", t.trim())));
        for thing in read_import(source)? {
            let key = match (&thing.url, &thing.text) {
                (Some(url), _) if url.starts_with("http") => same_address(url),
                (None, Some(text)) => Some(format!("text:{}", text.trim())),
                _ => None,
            };
            let Some(key) = key else {
                done.skipped += 1;
                continue;
            };
            if !known.insert(key) {
                done.already += 1;
                continue;
            }
            let (collections, archived) = (thing.collections, thing.archived);
            let tags = thing.tags.iter().map(|t| page::cut(t.trim().to_owned(), 100));
            let new = NewItem {
                schema_version: 1,
                kind: if thing.url.is_some() { Kind::Link } else { Kind::Text },
                source: NewSource {
                    captured_at: thing.at.unwrap_or_else(OffsetDateTime::now_utc),
                    intent: Intent::Explicit,
                    url: thing.url,
                    ..NewSource::new("import")
                },
                metadata: NewMetadata {
                    title: thing.title.map(|t| page::cut(t, 500)),
                    note: thing.note,
                    tags: tags.filter(|t| !t.is_empty()).take(50).collect(),
                },
                text: thing.text,
                sha256: None,
                idempotency_key: random_hex(16),
            };
            let item = match self.save(None, new, None, Shelf::Library).await {
                Ok(saved) => saved.item,
                Err(Error::Invalid(_)) => {
                    done.skipped += 1;
                    continue;
                }
                Err(other) => return Err(other),
            };
            if archived {
                self.edit(&item.uid, Edit { archived: Some(true), ..Edit::default() }).await?;
            }
            let mut db = self.write().await?;
            for name in &collections {
                match collect_by_name(&mut db, &page::cut(name.clone(), 100), item.row).await {
                    Ok(()) | Err(Error::Invalid(_)) => {}
                    Err(other) => return Err(other),
                }
            }
            db.commit().await?;
            done.saved += 1;
        }
        Ok(done)
    }
}

// --- Export ------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct Exported {
    pub folder: PathBuf,
    pub items: usize,
    pub files: usize,
    /// Titles of items whose original is gone from the library folder.
    pub missing: Vec<String>,
}

/// A new folder with the date in its name. It carries another name until it is
/// complete, so that a broken one cannot be taken for a good one.
struct Fresh {
    making: PathBuf,
    ready: PathBuf,
}

impl Fresh {
    fn new(parent: &Path, name: &str) -> Result<Self> {
        let stamp = format_description!("[year]-[month]-[day] [hour]-[minute]-[second]");
        let now = OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc());
        let now = now.format(stamp).expect("a valid time formats");
        let ready = parent.join(format!("{name} {now}"));
        let making = parent.join(format!("{name} {now} (incomplete)"));
        if ready.exists() {
            return Err(Error::Conflict("There is already a folder with this name.".into()));
        }
        fs::create_dir_all(parent)?;
        fs::create_dir(&making)?;
        Ok(Fresh { making, ready })
    }

    fn done(self) -> Result<PathBuf> {
        fs::rename(&self.making, &self.ready)?;
        Ok(self.ready)
    }
}

fn copy(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to.parent().expect("a file is in a folder"))?;
    fs::copy(from, to)?;
    fs::File::open(to)?.sync_all()?;
    Ok(())
}

fn markdown(item: &Item, entry: &Value) -> String {
    let mut out = String::from("---\n");
    for key in [
        "title",
        "kind",
        "url",
        "captured_at",
        "saved_at",
        "client",
        "tags",
        "collections",
        "archived",
        "file",
        "snapshot",
    ] {
        if !entry[key].is_null() {
            // JSON is also YAML, and needs no guessing about quotes.
            out.push_str(&format!("{key}: {}\n", entry[key]));
        }
    }
    out.push_str(&format!("---\n\n# {}\n", item.shown_title().replace('\n', " ")));
    if let Some(note) = &item.note {
        out.push_str(&format!("\n{note}\n"));
    }
    let highlights = entry["highlights"].as_array().into_iter().flatten();
    for (i, h) in highlights.enumerate() {
        if i == 0 {
            out.push_str("\n## Highlights\n");
        }
        let quote = h["quote"].as_str().unwrap_or("").replace('\n', "\n> ");
        out.push_str(&format!("\n> {quote}\n"));
        if let Some(note) = h["note"].as_str() {
            out.push_str(&format!("\n{note}\n"));
        }
    }
    if let Some(text) = item.image_text.as_ref().or(item.reading()).filter(|t| !t.trim().is_empty())
    {
        out.push_str(&format!("\n## Text\n\n{text}\n"));
    }
    out
}

impl Library {
    async fn all_uids(&self) -> Result<Vec<String>> {
        Ok(sqlx::query_scalar("SELECT uid FROM items ORDER BY id").fetch_all(&self.pool).await?)
    }

    /// Everything, in forms that other programs read: the originals, one
    /// Markdown file for each item, and `library.json`.
    pub async fn export(&self, parent: &Path) -> Result<Exported> {
        let fresh = Fresh::new(parent, "Cerebri export")?;
        let folder = &fresh.making;
        fs::create_dir(folder.join("markdown"))?;
        let mut entries = Vec::new();
        let (mut files, mut missing) = (0, Vec::new());
        for uid in self.all_uids().await? {
            let item = self.item(&uid).await?;
            let mut entry = json!({
                "id": item.uid, "kind": item.kind, "title": item.shown_title(), "own_title": item.title,
                "note": item.note, "text": item.body, "url": item.url, "tags": item.tags(),
                "captured_at": item.captured_at, "saved_at": item.saved_at, "client": item.client,
                "application": item.application, "window_title": item.window_title, "device": item.device,
                "source": { "document": item.document, "page": item.page,
                    "anchor": item.anchor.as_deref().and_then(|a| serde_json::from_str::<Value>(a).ok()),
                    "observed_by": item.observed_by.as_deref().and_then(|o| serde_json::from_str::<Value>(o).ok()) },
                "provenance": self.provenance(&item).await?,
                "archived": item.archived, "trashed_at": item.trashed_at, "private": item.private,
                "sha256": item.sha256, "media_type": item.media_type,
                "page": { "title": item.page_title, "description": item.page_description,
                    "site": item.page_site, "text": item.page_text },
                "text_in_image": item.image_text, "text_in_file": item.doc_text,
                "highlights": self.highlights(&item).await?,
                "collections": self.collections_of(&item).await?.iter().map(|c| &c.name).collect::<Vec<_>>(),
                "described_by_ai": self.described(&item).await?,
            });
            if item.path.is_some() {
                match self.locate(item.row).await? {
                    Some(from) => {
                        let inner =
                            Path::new("files").join(from.strip_prefix(&self.root).unwrap_or(&from));
                        copy(&from, &folder.join(&inner))?;
                        entry["file"] = json!(inner);
                        files += 1;
                    }
                    None => missing.push(item.shown_title()),
                }
            }
            if item.snapshot_at.is_some() {
                let inner = Path::new("pages").join(format!("{uid}.html"));
                copy(&self.snapshot_path(&uid), &folder.join(&inner))?;
                entry["snapshot"] = json!(inner);
                files += 1;
            }
            let name = files::safe_name(&format!("{}.x", item.shown_title().replace('/', "-")))
                .unwrap_or_default();
            let tail = &uid[uid.len() - 6..];
            fs::write(folder.join(format!("markdown/{name} {tail}.md")), markdown(&item, &entry))?;
            entries.push(entry);
        }
        let items = entries.len();
        let all = json!({
            "format": "cerebri-export", "version": 1, "exported_at": rfc3339(OffsetDateTime::now_utc()),
            "collections": self.collections().await?, "items": entries,
            "works": self.works().await?.iter().map(|w| w.work.csl()).collect::<Vec<_>>(),
        });
        fs::write(
            folder.join("library.json"),
            serde_json::to_vec_pretty(&all).expect("it serialises"),
        )?;
        Ok(Exported { folder: fresh.done()?, items, files, missing })
    }
}

// --- Backup ------------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct Backup {
    pub folder: PathBuf,
    pub items: usize,
    pub files: usize,
    pub bytes: u64,
    /// Originals that were already gone when the backup was made.
    pub missing: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Manifest {
    format: String,
    version: u32,
    made_at: String,
    items: usize,
    /// Path in the backup, and SHA-256.
    files: HashMap<String, String>,
    missing: Vec<String>,
}

fn damaged(what: &str) -> Error {
    Error::Conflict(format!("The backup is damaged: {what}."))
}

impl Library {
    /// Copies the database and every file, then restores the copy into a
    /// temporary place and reads it. Only then does it get its name.
    pub async fn back_up(&self, parent: &Path) -> Result<Backup> {
        if parent.starts_with(&self.root) || parent.starts_with(&self.data) {
            return Err(Error::Invalid("A backup cannot be inside the library.".into()));
        }
        let fresh = Fresh::new(parent, "Cerebri backup")?;
        let folder = fresh.making.clone();
        fs::create_dir(folder.join("data"))?;
        let copy_of_db = folder.join("data/cerebri.db");
        sqlx::query("VACUUM INTO ?").bind(copy_of_db.to_string_lossy()).execute(&self.pool).await?;
        let copied = sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new().filename(&copy_of_db),
        )
        .await?;
        // Browsers sign in again; a stolen backup opens nothing.
        sqlx::query("DELETE FROM sessions").execute(&copied).await?;
        type Row = (i64, String, Option<String>, Option<String>, Option<String>);
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT i.id, i.uid, o.path, o.sha256, s.sha256 FROM items i
             LEFT JOIN originals o ON o.item_id = i.id LEFT JOIN snapshots s ON s.item_id = i.id",
        )
        .fetch_all(&copied)
        .await?;
        copied.close().await;
        let mut manifest = Manifest {
            format: "cerebri-backup".into(),
            version: 1,
            made_at: rfc3339(OffsetDateTime::now_utc()),
            items: rows.len(),
            files: HashMap::new(),
            missing: Vec::new(),
        };
        for (id, uid, path, original, snapshot) in rows {
            if let (Some(path), Some(sha256)) = (path, original) {
                match self.locate(id).await? {
                    Some(from) => {
                        let inner = format!("files/{path}");
                        copy(&from, &folder.join(&inner))?;
                        manifest.files.insert(inner, sha256);
                    }
                    None => manifest.missing.push(path),
                }
            }
            if let Some(sha256) = snapshot {
                let inner = format!("data/snapshots/{uid}.html");
                copy(&self.snapshot_path(&uid), &folder.join(&inner))?;
                manifest.files.insert(inner, sha256);
            }
        }
        manifest.files.insert("data/cerebri.db".into(), files::hash_file(&copy_of_db)?);
        fs::write(
            folder.join("backup.json"),
            serde_json::to_vec_pretty(&manifest).expect("it serialises"),
        )?;
        let checked = Self::check_backup(&folder).await?;
        Ok(Backup { folder: fresh.done()?, ..checked })
    }

    /// Restores into a temporary place and reads everything back.
    pub async fn check_backup(folder: &Path) -> Result<Backup> {
        let text = fs::read(folder.join("backup.json"))
            .map_err(|_| Error::Invalid("This folder is not a Cerebri backup.".into()))?;
        let manifest: Manifest =
            serde_json::from_slice(&text).map_err(|_| damaged("backup.json"))?;
        if (manifest.format.as_str(), manifest.version) != ("cerebri-backup", 1) {
            return Err(Error::Invalid("This backup is from a newer Cerebri.".into()));
        }
        let inside = |p: &str| {
            !Path::new(p).components().any(|c| !matches!(c, std::path::Component::Normal(_)))
        };
        let mut bytes = 0;
        for (path, sha256) in &manifest.files {
            let full = folder.join(path);
            if !inside(path) || files::hash_file(&full).ok().as_ref() != Some(sha256) {
                return Err(damaged(path));
            }
            bytes += fs::metadata(full)?.len();
        }
        let trial = tempfile::tempdir()?;
        fs::create_dir(trial.path().join("data"))?;
        fs::copy(folder.join("data/cerebri.db"), trial.path().join("data/cerebri.db"))?;
        let opened =
            Self::open_index_only(&trial.path().join("files"), &trial.path().join("data")).await?;
        let health: String =
            sqlx::query_scalar("PRAGMA integrity_check").fetch_one(&opened.pool).await?;
        let items = opened.rebuild_index().await? as usize;
        let paths: Vec<String> =
            sqlx::query_scalar("SELECT path FROM originals").fetch_all(&opened.pool).await?;
        opened.pool.close().await;
        if health != "ok" || items != manifest.items {
            return Err(damaged("the database"));
        }
        let lost = |p: &&String| {
            !manifest.files.contains_key(&format!("files/{p}")) && !manifest.missing.contains(p)
        };
        if let Some(path) = paths.iter().find(lost) {
            return Err(damaged(path));
        }
        Ok(Backup {
            folder: folder.to_owned(),
            items,
            files: manifest.files.len() - 1,
            bytes,
            missing: manifest.missing,
        })
    }

    /// Into an empty place only.
    pub async fn restore_backup(folder: &Path, root: &Path, data: &Path) -> Result<Backup> {
        let used = |p: &Path| fs::read_dir(p).is_ok_and(|mut d| d.next().is_some());
        if used(root) || data.join("cerebri.db").exists() {
            return Err(Error::Conflict(
                "There is already a library here. Nothing was changed.".into(),
            ));
        }
        let checked = Self::check_backup(folder).await?;
        let manifest: Manifest = serde_json::from_slice(&fs::read(folder.join("backup.json"))?)
            .map_err(|_| damaged("backup.json"))?;
        // The database last: with it, the library counts as there.
        let mut all: Vec<&String> = manifest.files.keys().collect();
        all.sort_by_key(|p| *p == "data/cerebri.db");
        for path in all {
            let to = match path.strip_prefix("files/") {
                Some(inner) => root.join(inner),
                None => data.join(path.strip_prefix("data/").unwrap_or(path)),
            };
            copy(&folder.join(path), &to)?;
        }
        Ok(checked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOOKMARKS: &str = "<!DOCTYPE NETSCAPE-Bookmark-file-1>
<META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">
<H1>Bookmarks</H1>
<DL><p>
    <DT><H3 PERSONAL_TOOLBAR_FOLDER=\"true\">Bookmarks bar</H3>
    <DL><p>
        <DT><A HREF=\"https://a.example/\" ADD_DATE=\"1700000000\">A &amp; B</A>
        <DD>about A
        <DT><H3>渲染</H3>
        <DL><p>
            <DT><A HREF=\"https://b.example/x?utm_source=q\" TAGS=\"gpu,text\">B</A>
        </DL><p>
        <DT><A HREF=\"javascript:alert(1)\">no</A>
    </DL><p>
</DL>";

    #[test]
    fn browser_bookmarks_keep_folder_tags_date_and_note() {
        let found = browser_bookmarks(BOOKMARKS);
        assert_eq!(found.len(), 3);
        assert_eq!(found[0].title.as_deref(), Some("A & B"));
        assert_eq!(found[0].note.as_deref(), Some("about A"));
        assert_eq!(found[0].at.unwrap().unix_timestamp(), 1_700_000_000);
        assert!(found[0].collections.is_empty());
        assert_eq!(
            (found[1].collections.clone(), found[1].tags.clone()),
            (vec!["渲染".into()], vec!["gpu".into(), "text".into()])
        );
    }

    #[test]
    fn other_files_are_refused() {
        assert!(read_import("{\"x\": 1}").is_err() && read_import("hello").is_err());
    }
}
