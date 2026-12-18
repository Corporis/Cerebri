//! Annotations made in Zotero, read through its local API only, while Zotero
//! runs with "allow other apps" on (spec/provenance.md). Its database is never
//! opened. Every text from Zotero is untrusted.
//!
//! An annotation's source is its PDF on disk and its page. Everything else
//! Zotero says about it, the paper's DOI, authors and so on, goes in the
//! source's `extra` as Zotero gave it, for agents. Cerebri reads none of it.

use std::collections::HashMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use url::Url;

use crate::items::{Intent, Kind, NewItem, NewMetadata, NewSource, Shelf};
use crate::source::{Anchor, Observed, ObservedBy};
use crate::{Error, Library, Result, rfc3339};

/// Where Zotero listens on this Mac: the user's own library.
pub const LOCAL_API: &str = "http://127.0.0.1:23119/api/users/0/";
const PAGE: usize = 100;
const MOST_ANNOTATIONS: usize = 100_000;
static SYNCING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ZoteroSettings {
    /// Off until the user turns it on.
    pub on: bool,
    pub last_sync: Option<String>,
    pub last_result: Option<ZoteroSync>,
    /// Why the last sync did not happen, such as Zotero being closed.
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ZoteroSync {
    pub added: usize,
    /// Already here from an earlier sync.
    pub known: usize,
    /// Drawings and areas, which have no words, and annotations too long to keep.
    pub skipped: usize,
}

/// One entry as Zotero gives it: the fields Cerebri needs, and all of it.
struct Entry {
    data: Value,
    /// `links.enclosure.href` of an attachment: its file.
    file: Option<String>,
}

impl Entry {
    fn from(raw: Value) -> Self {
        let file = raw.pointer("/links/enclosure/href").and_then(Value::as_str).map(str::to_owned);
        Entry { data: raw.get("data").cloned().unwrap_or(Value::Null), file }
    }

    fn text(&self, field: &str) -> Option<&str> {
        self.data.get(field).and_then(Value::as_str).filter(|t| !t.trim().is_empty())
    }
}

/// What Cerebri knows of the attachment an annotation is on.
struct Parent {
    attachment: Entry,
    /// The item above it, if any: the paper.
    item: Option<Entry>,
}

/// Zotero's keys: eight capitals and digits.
fn is_key(key: &str) -> bool {
    key.len() == 8 && key.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

/// A PDF on this Mac, as a `file://` link.
fn pdf_file(link: Option<&str>) -> Option<String> {
    let url = Url::parse(link?).ok()?;
    let pdf = url.scheme() == "file" && url.path().to_ascii_lowercase().ends_with(".pdf");
    pdf.then(|| url.to_string())
}

fn web_address(text: Option<&str>) -> Option<String> {
    let url = Url::parse(text?).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.to_string())
}

struct Zotero {
    http: reqwest::Client,
    base: Url,
}

impl Zotero {
    fn new(base: &Url) -> Result<Self> {
        // Only ever the address given: no proxy, no redirect.
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|e| Error::Conflict(e.to_string()))?;
        Ok(Zotero { http, base: base.clone() })
    }

    async fn get(&self, path: &str) -> Result<(Value, Option<usize>)> {
        let url = self.base.join(path).map_err(|e| Error::Invalid(e.to_string()))?;
        let response = self.http.get(url).send().await.map_err(|error| {
            if error.is_connect() {
                Error::Conflict("Zotero is not open.".into())
            } else {
                Error::Conflict(format!("Zotero did not answer: {error}"))
            }
        })?;
        let status = response.status();
        if !status.is_success() {
            return Err(Error::Conflict(format!(
                "Zotero answered {status}. In Zotero's settings, under Advanced, allow other \
                 applications on this computer to communicate with Zotero."
            )));
        }
        let total = response
            .headers()
            .get("Total-Results")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse().ok());
        let bytes = response.bytes().await.map_err(|e| Error::Conflict(e.to_string()))?;
        let value = serde_json::from_slice(&bytes)
            .map_err(|e| Error::Conflict(format!("Zotero's answer cannot be read: {e}")))?;
        Ok((value, total))
    }

    async fn annotations(&self) -> Result<Vec<Entry>> {
        let mut all = Vec::new();
        loop {
            let path = format!("items?itemType=annotation&limit={PAGE}&start={}", all.len());
            let (page, total) = self.get(&path).await?;
            let Value::Array(page) = page else {
                return Err(Error::Conflict("Zotero's answer is not a list.".into()));
            };
            let empty = page.is_empty();
            all.extend(page.into_iter().map(Entry::from));
            // Without Total-Results, until a page comes back empty.
            let all_there = total.is_some_and(|total| all.len() >= total);
            if empty || all_there || all.len() >= MOST_ANNOTATIONS {
                return Ok(all);
            }
        }
    }

    async fn item(&self, key: &str) -> Result<Entry> {
        // A key goes into the path, so it must be a key and nothing else.
        if !is_key(key) {
            return Err(Error::Conflict(format!("Zotero gave a key that is not one: {key}")));
        }
        Ok(Entry::from(self.get(&format!("items/{key}")).await?.0))
    }

    /// The attachment an annotation is on, and the item above it.
    async fn parent(&self, attachment: &str) -> Result<Parent> {
        let attachment = self.item(attachment).await?;
        let item = match attachment.text("parentItem").filter(|k| is_key(k)) {
            Some(top) => Some(self.item(top).await?),
            None => None,
        };
        Ok(Parent { attachment, item })
    }
}

impl Library {
    pub async fn zotero_settings(&self) -> Result<ZoteroSettings> {
        let text: Option<String> =
            sqlx::query_scalar("SELECT value FROM settings WHERE name = 'zotero'")
                .fetch_optional(&self.pool)
                .await?;
        Ok(text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default())
    }

    pub async fn set_zotero_settings(&self, settings: &ZoteroSettings) -> Result<()> {
        sqlx::query("INSERT OR REPLACE INTO settings (name, value) VALUES ('zotero', ?)")
            .bind(serde_json::to_string(settings).expect("settings serialise"))
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Brings in every annotation with words that is not here yet. One that
    /// changes or goes away in Zotero stays here as it came.
    pub async fn sync_zotero(&self, base: &Url) -> Result<ZoteroSync> {
        // Two at once would both find the same annotations new.
        let _one_at_a_time = SYNCING.lock().await;
        let result = self.sync_unlocked(base).await;
        let mut settings = self.zotero_settings().await?;
        settings.last_sync = Some(rfc3339(OffsetDateTime::now_utc()));
        match &result {
            Ok(done) => (settings.last_result, settings.last_error) = (Some(done.clone()), None),
            Err(why) => settings.last_error = Some(why.to_string()),
        }
        self.set_zotero_settings(&settings).await?;
        result
    }

    async fn sync_unlocked(&self, base: &Url) -> Result<ZoteroSync> {
        let zotero = Zotero::new(base)?;
        let mut done = ZoteroSync::default();
        let mut parents: HashMap<String, Parent> = HashMap::new();
        for annotation in zotero.annotations().await? {
            let key = annotation.text("key").unwrap_or_default().to_owned();
            // Found by its key, so an item in the trash does not come back.
            let known: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM items WHERE client = 'zotero'
                   AND json_extract(extra, '$.zotero.annotation.key') = ?)",
            )
            .bind(&key)
            .fetch_one(&self.pool)
            .await?;
            if known {
                done.known += 1;
                continue;
            }
            let with_words = matches!(
                annotation.text("annotationType"),
                Some("highlight" | "underline" | "note" | "text")
            );
            let words = annotation.text("annotationText").or(annotation.text("annotationComment"));
            let attachment = annotation.text("parentItem").filter(|k| is_key(k)).map(str::to_owned);
            let (Some(words), true, Some(attachment), true) =
                (words.map(str::to_owned), with_words, attachment, is_key(&key))
            else {
                done.skipped += 1;
                continue;
            };
            if !parents.contains_key(&attachment) {
                parents.insert(attachment.clone(), zotero.parent(&attachment).await?);
            }
            match self.keep_annotation(&annotation, words, &parents[&attachment]).await {
                Ok(()) => done.added += 1,
                // Too long for Cerebri, or otherwise not an item: the others go on.
                Err(Error::Invalid(why)) => {
                    tracing::info!(key, %why, "a Zotero annotation was left out");
                    done.skipped += 1;
                }
                Err(other) => return Err(other),
            }
        }
        Ok(done)
    }

    async fn keep_annotation(
        &self,
        annotation: &Entry,
        words: String,
        parent: &Parent,
    ) -> Result<()> {
        let page = annotation
            .text("annotationPosition")
            .and_then(|p| serde_json::from_str::<Value>(p).ok())
            .and_then(|p| p.get("pageIndex")?.as_u64())
            .and_then(|p| u32::try_from(p).ok());
        let document = pdf_file(parent.attachment.file.as_deref());
        let page = document.as_ref().and(page);
        let url = parent.item.as_ref().and_then(|item| web_address(item.text("url")));
        let at = annotation
            .text("dateAdded")
            .and_then(|d| OffsetDateTime::parse(d, &Rfc3339).ok())
            .unwrap_or_else(OffsetDateTime::now_utc);
        let comment = annotation.text("annotationComment").filter(|c| *c != words);
        let tags = annotation.data.get("tags").and_then(Value::as_array).into_iter().flatten();
        let tags = tags.filter_map(|t| t.get("tag")?.as_str()).filter(|t| !t.trim().is_empty());
        let zotero = Some(ObservedBy::Zotero);
        let mut extra =
            json!({ "annotation": annotation.data, "attachment": parent.attachment.data });
        if let Some(item) = &parent.item {
            extra["item"] = item.data.clone();
        }
        let new = NewItem {
            schema_version: 1,
            kind: Kind::Text,
            source: NewSource {
                captured_at: at,
                intent: Intent::Explicit,
                observed_by: Some(Observed {
                    url: url.as_ref().and(zotero),
                    document: document.as_ref().and(zotero),
                    page: page.and(zotero),
                    anchor: zotero,
                    ..Observed::default()
                }),
                url,
                document,
                page,
                anchor: Some(Anchor { exact: words.clone(), prefix: None, suffix: None }),
                extra: Some(json!({ "zotero": extra })),
                ..NewSource::new("zotero")
            },
            metadata: NewMetadata {
                title: None,
                note: comment.map(str::to_owned),
                tags: tags.map(str::to_owned).take(50).collect(),
            },
            text: Some(words),
            sha256: None,
            idempotency_key: format!("zotero-{}", annotation.text("key").unwrap_or_default()),
        };
        self.save(None, new, None, Shelf::Library).await.map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_keys_go_into_a_path() {
        assert!(is_key("ABCD1234"));
        for bad in ["//host/x", "abcd1234", "ABCD123", "ABCD12345", "ABCD/234"] {
            assert!(!is_key(bad), "{bad}");
        }
    }

    #[test]
    fn only_a_pdf_on_this_mac_is_a_document() {
        let pdf = "file:///Users/a/Zotero/storage/ABCD1234/Lee%20-%202020.pdf";
        assert_eq!(pdf_file(Some(pdf)).as_deref(), Some(pdf));
        assert_eq!(pdf_file(Some("file:///Applications/Calculator.app")), None);
        assert_eq!(pdf_file(Some("https://example.org/a.pdf")), None);
        assert_eq!(pdf_file(None), None);
    }
}
