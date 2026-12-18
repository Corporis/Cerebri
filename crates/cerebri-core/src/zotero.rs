//! Annotations made in Zotero, read through its local API only, while Zotero
//! runs with "allow other apps" on (spec/provenance.md). Its database is never
//! opened. Every text from Zotero is untrusted.

use std::collections::HashMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use url::Url;

use crate::citation::{Citation, arxiv_id, find_doi, year_in};
use crate::items::{Intent, Kind, NewItem, NewMetadata, NewSource, Shelf};
use crate::provenance::{self, Anchor, Observed, ObservedBy};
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

#[derive(Deserialize)]
struct Entry {
    data: Data,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Data {
    key: String,
    item_type: String,
    parent_item: Option<String>,
    // An annotation.
    annotation_type: Option<String>,
    annotation_text: Option<String>,
    annotation_comment: Option<String>,
    annotation_position: Option<String>,
    date_added: Option<String>,
    tags: Vec<Tag>,
    // A publication.
    title: Option<String>,
    creators: Vec<Creator>,
    date: Option<String>,
    #[serde(rename = "DOI")]
    doi: Option<String>,
    url: Option<String>,
    extra: Option<String>,
    #[serde(rename = "archiveID")]
    archive_id: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Tag {
    tag: String,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Creator {
    first_name: Option<String>,
    last_name: Option<String>,
    name: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Position {
    page_index: Option<u32>,
}

/// What Cerebri knows of the publication an attachment belongs to.
struct Parent {
    attachment: String,
    publication: Option<(String, Citation, Option<String>)>,
}

impl Data {
    fn citation(&self) -> Citation {
        let doi = self.doi.as_deref().and_then(find_doi);
        // Zotero keeps a preprint's id in Archive ID, older items in Extra.
        let from_extra = self.extra.as_deref().and_then(|extra| {
            extra.lines().find_map(|line| arxiv_id(line.trim().strip_prefix("arXiv:")?))
        });
        let from_archive =
            self.archive_id.as_deref().and_then(|a| arxiv_id(a.strip_prefix("arXiv:")?));
        let from_address = self
            .web_address()
            .and_then(|u| Url::parse(&u).ok())
            .and_then(|u| crate::citation::from_url(&u).arxiv);
        let authors = self
            .creators
            .iter()
            .filter_map(|c| match (&c.last_name, &c.first_name, &c.name) {
                (Some(last), Some(first), _) if !first.is_empty() => {
                    Some(format!("{last}, {first}"))
                }
                (Some(last), _, _) if !last.is_empty() => Some(last.clone()),
                (_, _, Some(name)) if !name.is_empty() => Some(name.clone()),
                _ => None,
            })
            .take(100)
            .collect();
        Citation {
            doi,
            arxiv: from_extra.or(from_archive).or(from_address),
            title: self.title.clone().filter(|t| !t.trim().is_empty()),
            authors,
            year: self.date.as_deref().and_then(year_in),
        }
        .completed()
    }

    fn web_address(&self) -> Option<String> {
        let url = Url::parse(self.url.as_deref()?).ok()?;
        matches!(url.scheme(), "http" | "https").then(|| url.to_string())
    }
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

    async fn get(&self, path: &str) -> Result<(Vec<u8>, Option<usize>)> {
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
        Ok((bytes.to_vec(), total))
    }

    async fn annotations(&self) -> Result<Vec<Data>> {
        let mut all = Vec::new();
        loop {
            let path = format!("items?itemType=annotation&limit={PAGE}&start={}", all.len());
            let (bytes, total) = self.get(&path).await?;
            let page: Vec<Entry> = serde_json::from_slice(&bytes)
                .map_err(|e| Error::Conflict(format!("Zotero's answer cannot be read: {e}")))?;
            let empty = page.is_empty();
            all.extend(page.into_iter().map(|e| e.data));
            // Without Total-Results, until a page comes back empty.
            let all_there = total.is_some_and(|total| all.len() >= total);
            if empty || all_there || all.len() >= MOST_ANNOTATIONS {
                return Ok(all);
            }
        }
    }

    async fn item(&self, key: &str) -> Result<Data> {
        // A key goes into the path, so it must be a key and nothing else.
        if !is_key(key) {
            return Err(Error::Conflict(format!("Zotero gave a key that is not one: {key}")));
        }
        let (bytes, _) = self.get(&format!("items/{key}")).await?;
        let entry: Entry = serde_json::from_slice(&bytes)
            .map_err(|e| Error::Conflict(format!("Zotero's answer cannot be read: {e}")))?;
        Ok(entry.data)
    }

    /// The attachment an annotation is on, and the publication above it.
    async fn parent(&self, attachment: &str) -> Result<Parent> {
        let data = self.item(attachment).await?;
        let publication = match data.parent_item.as_deref().filter(|k| is_key(k)) {
            Some(top) => {
                let top = self.item(top).await?;
                Some((top.key.clone(), top.citation(), top.web_address()))
            }
            None => None,
        };
        Ok(Parent { attachment: data.key, publication })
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
            let attachment =
                annotation.parent_item.clone().filter(|k| is_key(k)).unwrap_or_default();
            // Found by its link, so an item in the trash does not come back.
            let known: Option<(i64, bool)> = sqlx::query_as(
                "SELECT i.id, p.work_id IS NULL FROM items i
                 LEFT JOIN provenances p ON p.item_id = i.id
                 WHERE i.client = 'zotero' AND i.document = ?",
            )
            .bind(link(&attachment, &annotation.key))
            .fetch_optional(&self.pool)
            .await?;
            if let Some((row, without_work)) = known {
                // A sync that stopped halfway left it without its paper.
                if without_work && !attachment.is_empty() {
                    if !parents.contains_key(&attachment) {
                        parents.insert(attachment.clone(), zotero.parent(&attachment).await?);
                    }
                    if let Some((key, citation, _)) = &parents[&attachment].publication {
                        let mut db = self.write().await?;
                        provenance::synced(&mut db, row, citation, key).await?;
                        db.commit().await?;
                    }
                }
                done.known += 1;
                continue;
            }
            let text = annotation.annotation_text.clone().unwrap_or_default();
            let with_words = matches!(
                annotation.annotation_type.as_deref(),
                Some("highlight" | "underline" | "note" | "text")
            );
            let words = if text.trim().is_empty() {
                annotation.annotation_comment.clone()
            } else {
                Some(text)
            };
            let (Some(words), true, false) =
                (words.filter(|w| !w.trim().is_empty()), with_words, attachment.is_empty())
            else {
                done.skipped += 1;
                continue;
            };
            if !parents.contains_key(&attachment) {
                parents.insert(attachment.clone(), zotero.parent(&attachment).await?);
            }
            let parent = &parents[&attachment];
            match self.keep_annotation(&annotation, words, parent).await {
                Ok(()) => done.added += 1,
                // Too long for Cerebri, or otherwise not an item: the others go on.
                Err(Error::Invalid(why)) => {
                    tracing::info!(key = annotation.key, %why, "a Zotero annotation was left out");
                    done.skipped += 1;
                }
                Err(other) => return Err(other),
            }
        }
        Ok(done)
    }

    async fn keep_annotation(
        &self,
        annotation: &Data,
        words: String,
        parent: &Parent,
    ) -> Result<()> {
        let page = annotation
            .annotation_position
            .as_deref()
            .and_then(|p| serde_json::from_str::<Position>(p).ok())
            .and_then(|p| p.page_index);
        let document = link(&parent.attachment, &annotation.key);
        let at = annotation
            .date_added
            .as_deref()
            .and_then(|d| OffsetDateTime::parse(d, &Rfc3339).ok())
            .unwrap_or_else(OffsetDateTime::now_utc);
        let url = parent.publication.as_ref().and_then(|(_, _, url)| url.clone());
        let zotero = Some(ObservedBy::Zotero);
        let comment = annotation.annotation_comment.clone().filter(|c| !c.trim().is_empty());
        let note = comment.filter(|c| *c != words);
        let new = NewItem {
            schema_version: 1,
            kind: Kind::Text,
            source: NewSource {
                captured_at: at,
                intent: Intent::Explicit,
                url: url.clone(),
                document: Some(document),
                page,
                anchor: Some(Anchor { exact: words.clone(), prefix: None, suffix: None }),
                observed_by: Some(Observed {
                    url: url.as_ref().and(zotero),
                    document: zotero,
                    page: page.and(zotero),
                    anchor: zotero,
                    ..Observed::default()
                }),
                ..NewSource::new("zotero")
            },
            metadata: NewMetadata {
                title: None,
                note,
                tags: annotation
                    .tags
                    .iter()
                    .map(|t| t.tag.clone())
                    .filter(|t| !t.trim().is_empty())
                    .take(50)
                    .collect(),
            },
            text: Some(words),
            sha256: None,
            idempotency_key: format!("zotero-{}", annotation.key),
        };
        let saved = self.save(None, new, None, Shelf::Library).await?;
        if let Some((key, citation, _)) = &parent.publication {
            let mut db = self.write().await?;
            provenance::synced(&mut db, saved.item.row, citation, key).await?;
            db.commit().await?;
        }
        Ok(())
    }
}

/// Zotero's keys: eight capitals and digits.
fn is_key(key: &str) -> bool {
    key.len() == 8 && key.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

/// Opens the annotation in Zotero's reader.
fn link(attachment: &str, annotation: &str) -> String {
    format!("zotero://open-pdf/library/items/{attachment}?annotation={annotation}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_preprint_is_known_by_its_arxiv_id() {
        let preprint = Data {
            doi: Some("10.48550/arXiv.1706.03762".into()),
            archive_id: Some("arXiv:1706.03762".into()),
            date: Some("12 June 2017".into()),
            ..Data::default()
        };
        let found = preprint.citation();
        assert_eq!(found.arxiv.as_deref(), Some("1706.03762"));
        assert_eq!(
            (found.doi.as_deref(), found.year),
            (Some("10.48550/arxiv.1706.03762"), Some(2017))
        );
        let by_address =
            Data { url: Some("https://arxiv.org/abs/2101.00001v2".into()), ..Data::default() };
        assert_eq!(by_address.citation().arxiv.as_deref(), Some("2101.00001"));
    }

    #[test]
    fn only_keys_go_into_a_path() {
        assert!(is_key("ABCD1234"));
        for bad in ["//host/x", "abcd1234", "ABCD123", "ABCD12345", "ABCD/234"] {
            assert!(!is_key(bad), "{bad}");
        }
    }
}
