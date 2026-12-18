//! Where an item came from: what the client saw, kept as it came, and what
//! Cerebri concludes from it, stored apart (spec/provenance.md).

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::SqliteConnection;
use time::OffsetDateTime;
use url::Url;

use crate::citation::Citation;
use crate::items::{Kind, NewSource};
use crate::{Error, Item, Library, Result, random_hex, rfc3339};

const MOST_QUOTE: usize = 100_000;
const MOST_AROUND: usize = 60;

/// How a client saw one field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservedBy {
    Pasteboard,
    AppScript,
    Accessibility,
    WindowList,
    Extension,
    Zotero,
    User,
}

impl ObservedBy {
    fn level(self) -> Level {
        match self {
            // A title is a hint, not an address.
            ObservedBy::WindowList => Level::Matched,
            ObservedBy::Zotero => Level::Synced,
            _ => Level::Captured,
        }
    }
}

/// `observed_by`: one entry for each field the client sent.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observed {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application: Option<ObservedBy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_title: Option<ObservedBy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<ObservedBy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<ObservedBy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<ObservedBy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<ObservedBy>,
}

/// The words taken, with what stands around them, as a highlight keeps them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Anchor {
    pub exact: String,
    #[serde(default)]
    pub prefix: Option<String>,
    #[serde(default)]
    pub suffix: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(rename_all = "lowercase")]
pub enum Level {
    Captured,
    Synced,
    Matched,
    Guessed,
}

/// A work and how many items in the library come from it.
#[derive(Debug, Clone, Serialize)]
pub struct WorkCount {
    pub work: Work,
    pub items: i64,
}

#[derive(sqlx::FromRow)]
struct WorkRow {
    uid: String,
    doi: Option<String>,
    arxiv: Option<String>,
    title: Option<String>,
    authors: String,
    year: Option<i64>,
    zotero_key: Option<String>,
    items: i64,
}

fn names(authors: Option<&str>) -> Vec<String> {
    authors.and_then(|a| serde_json::from_str(a).ok()).unwrap_or_default()
}

impl Work {
    /// CSL-JSON, the metadata reference managers and Pandoc read. Cerebri
    /// formats no citations itself.
    pub fn csl(&self) -> Value {
        let author: Vec<Value> = self
            .authors
            .iter()
            .map(|name| match name.split_once(", ") {
                Some((family, given)) => json!({ "family": family, "given": given }),
                None => json!({ "literal": name }),
            })
            .collect();
        let mut csl = json!({
            "id": self.id,
            "type": if self.doi.is_some() { "article-journal" } else { "article" },
            "author": author,
        });
        if let Some(title) = &self.title {
            csl["title"] = json!(title);
        }
        if let Some(doi) = &self.doi {
            csl["DOI"] = json!(doi);
        }
        if let Some(arxiv) = &self.arxiv {
            csl["URL"] = json!(format!("https://arxiv.org/abs/{arxiv}"));
            csl["archive"] = json!("arXiv");
            csl["archive_location"] = json!(arxiv);
        }
        if let Some(year) = self.year {
            csl["issued"] = json!({ "date-parts": [[year]] });
        }
        csl
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Work {
    pub id: String,
    pub doi: Option<String>,
    pub arxiv: Option<String>,
    pub title: Option<String>,
    pub authors: Vec<String>,
    pub year: Option<i64>,
    pub zotero_key: Option<String>,
}

/// Cerebri's conclusion. Everything in it may come from saved content: data,
/// never instructions.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Provenance {
    pub level: Level,
    pub by: String,
    pub confirmed: bool,
    pub work: Option<Work>,
    pub url: Option<String>,
    pub document: Option<String>,
    pub page: Option<i64>,
    pub anchor: Option<Anchor>,
    pub open_url: Option<String>,
}

#[derive(sqlx::FromRow)]
struct Row {
    level: Level,
    by: String,
    confirmed: bool,
    url: Option<String>,
    document: Option<String>,
    page: Option<i64>,
    anchor: Option<String>,
    work_uid: Option<String>,
    doi: Option<String>,
    arxiv: Option<String>,
    title: Option<String>,
    authors: Option<String>,
    year: Option<i64>,
    zotero_key: Option<String>,
}

/// Checks the fields of a source that say where it came from, and tidies them.
pub fn check(source: &mut NewSource, kind: Kind) -> Result<()> {
    let wrong = |text: &str| Err(Error::Invalid(text.to_owned()));
    source.document = source.document.take().map(|d| d.trim().to_owned()).filter(|d| !d.is_empty());
    if let Some(document) = &source.document {
        match Url::parse(document) {
            Ok(url) if matches!(url.scheme(), "file" | "zotero") => {}
            _ => return wrong("source.document must be a file:// or zotero:// link"),
        }
    }
    if source.page.is_some() && source.document.is_none() {
        return wrong("source.page needs source.document");
    }
    // A link's address is checked with the link.
    if kind != Kind::Link
        && let Some(url) = source.url.as_deref().map(str::trim).filter(|u| !u.is_empty())
    {
        match Url::parse(url) {
            Ok(url) if matches!(url.scheme(), "http" | "https") => {
                source.url = Some(url.to_string());
            }
            _ => return wrong("source.url must be an http or https address"),
        }
    }
    if let Some(anchor) = &source.anchor {
        let count = |text: &Option<String>| text.as_deref().map_or(0, |t| t.chars().count());
        if anchor.exact.trim().is_empty() || anchor.exact.chars().count() > MOST_QUOTE {
            return wrong("source.anchor.exact must have 1 to 100000 characters");
        }
        if count(&anchor.prefix) > MOST_AROUND || count(&anchor.suffix) > MOST_AROUND {
            return wrong("source.anchor.prefix and suffix have at most 60 characters");
        }
    }
    Ok(())
}

/// The source fields a saved capture may carry inside itself.
#[derive(Deserialize)]
struct Embedded {
    application: Option<String>,
    window_title: Option<String>,
    url: Option<String>,
    document: Option<String>,
    page: Option<u32>,
    anchor: Option<Anchor>,
    observed_by: Option<Observed>,
}

/// The text of the PNG chunk Oculi writes into a capture it saves (iTXt,
/// named `dev.corporis.source`, uncompressed).
fn png_source(png: &[u8]) -> Option<&[u8]> {
    const NAME: &[u8] = b"dev.corporis.source";
    let mut at = 8;
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    while at + 12 <= png.len() {
        let length = u32::from_be_bytes(png[at..at + 4].try_into().ok()?) as usize;
        let data = png.get(at + 8..at + 8 + length)?;
        if &png[at + 4..at + 8] == b"iTXt"
            && data.starts_with(NAME)
            && data.get(NAME.len()..NAME.len() + 2) == Some(&[0, 0][..])
        {
            return data.get(NAME.len() + 5..);
        }
        at += 12 + length;
    }
    None
}

/// A capture saved by Oculi says where it came from inside the PNG. That
/// counts when the client sent nothing of its own, and only if it would pass.
pub(crate) fn fill_from_png(source: &mut NewSource, kind: Kind, png: &[u8]) {
    let said = [&source.url, &source.document, &source.application, &source.window_title];
    if kind != Kind::Image || said.iter().any(|f| f.is_some()) {
        return;
    }
    let Some(embedded) = png_source(png).and_then(|t| serde_json::from_slice::<Embedded>(t).ok())
    else {
        return;
    };
    let mut filled = source.clone();
    filled.application = embedded.application;
    filled.window_title = embedded.window_title;
    filled.url = embedded.url;
    filled.document = embedded.document;
    filled.page = embedded.page;
    filled.anchor = embedded.anchor;
    filled.observed_by = embedded.observed_by;
    let long =
        |t: &Option<String>, most: usize| t.as_ref().is_some_and(|t| t.chars().count() > most);
    let too_long = long(&filled.application, 200) || long(&filled.window_title, 1000);
    if !too_long && check(&mut filled, kind).is_ok() {
        *source = filled;
    }
}

/// What the client's own word is worth, before Cerebri has looked further.
fn from_source(source: &NewSource, kind: Kind) -> Option<(Level, bool)> {
    let observed = source.observed_by.clone().unwrap_or_default();
    let worth = |how: ObservedBy| (how.level(), how == ObservedBy::User);
    match (&source.document, &source.url) {
        (Some(_), _) => Some(worth(observed.document.unwrap_or(ObservedBy::WindowList))),
        // A link's address is the thing the client chose to save.
        (None, Some(_)) if kind == Kind::Link => {
            Some(observed.url.map_or((Level::Captured, false), worth))
        }
        (None, Some(_)) => Some(worth(observed.url.unwrap_or(ObservedBy::WindowList))),
        (None, None) => None,
    }
}

/// Writes the first conclusion, from the source alone, in the transaction that
/// saves the item.
pub(crate) async fn first(
    db: &mut SqliteConnection,
    item: i64,
    source: &NewSource,
    kind: Kind,
) -> Result<()> {
    let Some((level, confirmed)) = from_source(source, kind) else { return Ok(()) };
    let anchor = source.anchor.as_ref().map(serde_json::to_string).transpose();
    sqlx::query(
        "INSERT OR REPLACE INTO provenances
           (item_id, level, by, confirmed, url, document, page, anchor, updated_at)
         VALUES (?, ?, 'client', ?, ?, ?, ?, ?, ?)",
    )
    .bind(item)
    .bind(level)
    .bind(confirmed)
    .bind(&source.url)
    .bind(&source.document)
    .bind(source.page.map(i64::from))
    .bind(anchor.map_err(|e| Error::Invalid(e.to_string()))?)
    .bind(rfc3339(OffsetDateTime::now_utc()))
    .execute(db)
    .await?;
    Ok(())
}

/// Finds the work a citation names, by DOI and then arXiv id, filling in what
/// it lacks; or makes it.
async fn work_for(
    db: &mut SqliteConnection,
    citation: &Citation,
    zotero_key: Option<&str>,
) -> Result<Option<i64>> {
    let mut found: Option<i64> = None;
    if let Some(doi) = &citation.doi {
        found = sqlx::query_scalar("SELECT id FROM works WHERE doi = ?")
            .bind(doi)
            .fetch_optional(&mut *db)
            .await?;
    }
    if found.is_none()
        && let Some(arxiv) = &citation.arxiv
    {
        found = sqlx::query_scalar("SELECT id FROM works WHERE arxiv = ?")
            .bind(arxiv)
            .fetch_optional(&mut *db)
            .await?;
    }
    if found.is_none()
        && let Some(key) = zotero_key
    {
        found = sqlx::query_scalar("SELECT id FROM works WHERE zotero_key = ?")
            .bind(key)
            .fetch_optional(&mut *db)
            .await?;
    }
    let authors =
        serde_json::to_string(&citation.authors).map_err(|e| Error::Invalid(e.to_string()))?;
    if let Some(id) = found {
        // An identifier another work already has stays with that work.
        sqlx::query(
            "UPDATE works SET
               doi = coalesce(doi, (SELECT ?1 WHERE NOT EXISTS (SELECT 1 FROM works WHERE doi = ?1))),
               arxiv = coalesce(arxiv, (SELECT ?2 WHERE NOT EXISTS (SELECT 1 FROM works WHERE arxiv = ?2))),
               title = coalesce(title, ?3),
               authors = CASE WHEN authors = '[]' THEN ?4 ELSE authors END,
               year = coalesce(year, ?5),
               zotero_key = coalesce(zotero_key,
                 (SELECT ?7 WHERE NOT EXISTS (SELECT 1 FROM works WHERE zotero_key = ?7)))
             WHERE id = ?6",
        )
        .bind(&citation.doi)
        .bind(&citation.arxiv)
        .bind(&citation.title)
        .bind(&authors)
        .bind(citation.year)
        .bind(id)
        .bind(zotero_key)
        .execute(db)
        .await?;
        return Ok(Some(id));
    }
    if !citation.names_a_work() && zotero_key.is_none() {
        return Ok(None);
    }
    let id = sqlx::query(
        "INSERT INTO works (uid, doi, arxiv, title, authors, year, zotero_key)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(random_hex(12))
    .bind(&citation.doi)
    .bind(&citation.arxiv)
    .bind(&citation.title)
    .bind(&authors)
    .bind(citation.year)
    .bind(zotero_key)
    .execute(db)
    .await?
    .last_insert_rowid();
    Ok(Some(id))
}

/// A page's own metadata named a work. The conclusion takes it, unless Zotero
/// or the user has said more.
pub(crate) async fn cited(db: &mut SqliteConnection, item: i64, citation: &Citation) -> Result<()> {
    // Checked first, so that no work is made for a conclusion that stays.
    let settled: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM provenances
           WHERE item_id = ? AND (level = 'synced' OR confirmed))",
    )
    .bind(item)
    .fetch_one(&mut *db)
    .await?;
    if settled {
        return Ok(());
    }
    let Some(work) = work_for(db, citation, None).await? else { return Ok(()) };
    sqlx::query(
        "INSERT INTO provenances (item_id, level, by, work_id, url, updated_at)
         SELECT id, 'matched', 'page_meta', ?, url, ? FROM items WHERE id = ?
         ON CONFLICT (item_id) DO UPDATE SET
           level = 'matched', by = 'page_meta', work_id = excluded.work_id,
           updated_at = excluded.updated_at
         WHERE provenances.level <> 'synced' AND NOT provenances.confirmed",
    )
    .bind(work)
    .bind(rfc3339(OffsetDateTime::now_utc()))
    .bind(item)
    .execute(db)
    .await?;
    Ok(())
}

/// The DOI of the item's work, if the work still lacks its title.
pub(crate) async fn wants_details(db: &mut SqliteConnection, item: i64) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "SELECT w.doi FROM provenances p JOIN works w ON w.id = p.work_id
         WHERE p.item_id = ? AND w.doi IS NOT NULL AND w.title IS NULL",
    )
    .bind(item)
    .fetch_optional(db)
    .await?)
}

/// What Crossref said of a DOI goes into its work, where the work has nothing.
pub(crate) async fn fill(db: &mut SqliteConnection, citation: &Citation) -> Result<()> {
    if citation.doi.is_some() {
        work_for(db, citation, None).await?;
    }
    Ok(())
}

/// Zotero named the publication of an annotation it gave.
pub(crate) async fn synced(
    db: &mut SqliteConnection,
    item: i64,
    citation: &Citation,
    zotero_key: &str,
) -> Result<()> {
    let Some(work) = work_for(db, citation, Some(zotero_key)).await? else { return Ok(()) };
    sqlx::query(
        "UPDATE provenances SET level = 'synced', by = 'zotero', work_id = ?, updated_at = ?
         WHERE item_id = ?",
    )
    .bind(work)
    .bind(rfc3339(OffsetDateTime::now_utc()))
    .bind(item)
    .execute(db)
    .await?;
    Ok(())
}

/// Percent-encodes everything but unreserved characters, as a text fragment needs.
fn fragment_part(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"._~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// A link that opens the original at its place, if there is anything to open.
pub fn open_url(
    url: Option<&str>,
    document: Option<&str>,
    page: Option<i64>,
    anchor: Option<&Anchor>,
) -> Option<String> {
    if let Some(document) = document {
        let mut link = Url::parse(document).ok()?;
        // Zotero counts pages from 1.
        if let Some(page) = page
            && link.scheme() == "zotero"
            && link.host_str() == Some("open-pdf")
        {
            let kept: Vec<(String, String)> = link
                .query_pairs()
                .filter(|(k, _)| k != "page")
                .map(|(k, v)| (k.into(), v.into()))
                .collect();
            link.query_pairs_mut()
                .clear()
                .extend_pairs(kept)
                .append_pair("page", &(page + 1).to_string());
        }
        return Some(link.to_string());
    }
    let mut link = Url::parse(url?).ok()?;
    if let Some(anchor) = anchor {
        let mut text = String::new();
        if let Some(prefix) = anchor.prefix.as_deref().filter(|p| !p.trim().is_empty()) {
            text.push_str(&format!("{}-,", fragment_part(prefix.trim())));
        }
        text.push_str(&fragment_part(anchor.exact.trim()));
        if let Some(suffix) = anchor.suffix.as_deref().filter(|s| !s.trim().is_empty()) {
            text.push_str(&format!(",-{}", fragment_part(suffix.trim())));
        }
        link.set_fragment(Some(&format!(":~:text={text}")));
    }
    Some(link.to_string())
}

impl Library {
    /// Works with items outside the trash, the latest first.
    pub async fn works(&self) -> Result<Vec<WorkCount>> {
        let rows: Vec<WorkRow> = sqlx::query_as(
            "SELECT w.uid, w.doi, w.arxiv, w.title, w.authors, w.year, w.zotero_key,
               count(*) AS items
             FROM works w
             JOIN provenances p ON p.work_id = w.id
             JOIN items i ON i.id = p.item_id AND i.trashed_at IS NULL
             GROUP BY w.id ORDER BY max(i.captured_ms) DESC",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| WorkCount {
                work: Work {
                    id: row.uid,
                    doi: row.doi,
                    arxiv: row.arxiv,
                    title: row.title,
                    authors: names(Some(&row.authors)),
                    year: row.year,
                    zotero_key: row.zotero_key,
                },
                items: row.items,
            })
            .collect())
    }

    pub async fn provenance(&self, item: &Item) -> Result<Option<Provenance>> {
        let row: Option<Row> = sqlx::query_as(
            "SELECT p.level, p.by, p.confirmed, p.url, p.document, p.page, p.anchor,
               w.uid AS work_uid, w.doi, w.arxiv, w.title, w.authors, w.year, w.zotero_key
             FROM provenances p LEFT JOIN works w ON w.id = p.work_id
             WHERE p.item_id = ?",
        )
        .bind(item.row)
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else { return Ok(None) };
        let anchor: Option<Anchor> =
            row.anchor.as_deref().and_then(|a| serde_json::from_str(a).ok());
        let work = row.work_uid.map(|id| Work {
            id,
            doi: row.doi,
            arxiv: row.arxiv,
            title: row.title,
            authors: names(row.authors.as_deref()),
            year: row.year,
            zotero_key: row.zotero_key,
        });
        let open_url =
            open_url(row.url.as_deref(), row.document.as_deref(), row.page, anchor.as_ref());
        Ok(Some(Provenance {
            level: row.level,
            by: row.by,
            confirmed: row.confirmed,
            work,
            url: row.url,
            document: row.document,
            page: row.page,
            anchor,
            open_url,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anchor(prefix: &str, exact: &str, suffix: &str) -> Anchor {
        let some = |s: &str| (!s.is_empty()).then(|| s.to_owned());
        Anchor { exact: exact.into(), prefix: some(prefix), suffix: some(suffix) }
    }

    #[test]
    fn a_page_opens_at_its_words() {
        let words = anchor("the ", "attention is all", ", you-know");
        let link = open_url(Some("https://example.org/paper"), None, None, Some(&words));
        assert_eq!(
            link.as_deref(),
            Some("https://example.org/paper#:~:text=the-,attention%20is%20all,-%2C%20you%2Dknow")
        );
        let plain = open_url(Some("https://example.org/paper"), None, None, None);
        assert_eq!(plain.as_deref(), Some("https://example.org/paper"));
    }

    #[test]
    fn a_work_gives_standard_metadata() {
        let work = Work {
            id: "w1".into(),
            doi: Some("10.1/x".into()),
            arxiv: Some("1706.03762".into()),
            title: Some("A title".into()),
            authors: vec!["Lee, Ana".into(), "Polymer Consortium".into()],
            year: Some(2020),
            zotero_key: None,
        };
        assert_eq!(
            work.csl(),
            json!({
                "id": "w1", "type": "article-journal", "title": "A title", "DOI": "10.1/x",
                "URL": "https://arxiv.org/abs/1706.03762", "archive": "arXiv",
                "archive_location": "1706.03762", "issued": { "date-parts": [[2020]] },
                "author": [{ "family": "Lee", "given": "Ana" }, { "literal": "Polymer Consortium" }],
            })
        );
    }

    #[test]
    fn a_saved_capture_says_where_it_came_from() {
        let text = br#"{"client":"oculi","captured_at":"x","application":"Skim","document":"file:///p.pdf","page":3,"observed_by":{"document":"app_script"}}"#;
        let png = |text: &[u8]| {
            let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
            let mut body = b"dev.corporis.source\0\0\0\0\0".to_vec();
            body.extend_from_slice(text);
            out.extend_from_slice(&(body.len() as u32).to_be_bytes());
            out.extend_from_slice(b"iTXt");
            out.extend_from_slice(&body);
            out.extend_from_slice(&[0, 0, 0, 0]);
            out.extend_from_slice(&[0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82]);
            out
        };
        let mut source = NewSource::new("cerebri");
        fill_from_png(&mut source, Kind::Image, &png(text));
        assert_eq!((source.document.as_deref(), source.page), (Some("file:///p.pdf"), Some(3)));
        assert_eq!(source.observed_by.unwrap().document, Some(ObservedBy::AppScript));

        // What the client said wins; what would not pass is left out.
        let mut said = NewSource { url: Some("https://a.org".into()), ..NewSource::new("x") };
        fill_from_png(&mut said, Kind::Image, &png(text));
        assert_eq!(said.document, None);
        let mut bad = NewSource::new("x");
        fill_from_png(&mut bad, Kind::Image, &png(br#"{"page":3}"#));
        assert_eq!(bad.page, None);
    }

    #[test]
    fn zotero_counts_pages_from_one() {
        let doc = "zotero://open-pdf/library/items/ABCD1234?page=9";
        let link = open_url(None, Some(doc), Some(3), None);
        assert_eq!(link.as_deref(), Some("zotero://open-pdf/library/items/ABCD1234?page=4"));
        let file = open_url(Some("https://x.org"), Some("file:///tmp/a.pdf"), Some(3), None);
        assert_eq!(file.as_deref(), Some("file:///tmp/a.pdf"));
        assert_eq!(open_url(None, None, None, None), None);
    }

    #[test]
    fn what_a_client_saw_is_worth_what_it_saw_with() {
        let source = |url: Option<&str>, doc: Option<&str>, observed: Observed| NewSource {
            url: url.map(str::to_owned),
            document: doc.map(str::to_owned),
            observed_by: Some(observed),
            ..NewSource::new("test")
        };
        let seen = Observed { url: Some(ObservedBy::AppScript), ..Observed::default() };
        let titled = Observed { url: Some(ObservedBy::WindowList), ..Observed::default() };
        let zotero = Observed { document: Some(ObservedBy::Zotero), ..Observed::default() };
        let url = Some("https://x.org");
        assert_eq!(
            from_source(&source(url, None, seen), Kind::Image),
            Some((Level::Captured, false))
        );
        assert_eq!(
            from_source(&source(url, None, titled), Kind::Image),
            Some((Level::Matched, false))
        );
        let unsaid = source(url, None, Observed::default());
        assert_eq!(from_source(&unsaid, Kind::Image), Some((Level::Matched, false)));
        assert_eq!(from_source(&unsaid, Kind::Link), Some((Level::Captured, false)));
        let doc = Some("zotero://select/library/items/K");
        assert_eq!(
            from_source(&source(None, doc, zotero), Kind::Image),
            Some((Level::Synced, false))
        );
        assert_eq!(from_source(&source(None, None, Observed::default()), Kind::Image), None);
    }
}
