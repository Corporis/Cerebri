//! Finding items. One function serves lists and searches.

use serde::Serialize;
use sqlx::{QueryBuilder, Sqlite, SqliteConnection};

use crate::picture::{Lab, parse_hex};
use crate::text::{self, Query};
use crate::{Error, Item, Kind, Library, Result};

pub(crate) const ITEM_COLUMNS: &str = "
  SELECT i.*, o.path, o.sha256, o.bytes, o.media_type, o.width, o.height,
    p.title AS page_title, p.description AS page_description, p.site AS page_site,
    p.text AS page_text, t.text AS image_text,
    (SELECT group_concat(name, char(31)) FROM (SELECT g.name FROM item_tags x
       JOIN tags g ON g.id = x.tag_id WHERE x.item_id = i.id ORDER BY g.name)) AS tag_list
  FROM items i
  LEFT JOIN originals o ON o.item_id = i.id
  LEFT JOIN pages p ON p.item_id = i.id
  LEFT JOIN text_layers t ON t.item_id = i.id";

#[derive(Debug, Default, Clone)]
pub struct Filter {
    pub q: Option<String>,
    pub kind: Option<Kind>,
    pub day: Option<String>,
    /// First and last day, both included.
    pub from: Option<String>,
    pub to: Option<String>,
    pub tag: Option<String>,
    pub client: Option<String>,
    pub color: Option<String>,
    pub daily_only: bool,
    pub trashed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchedIn {
    Title,
    Note,
    Tags,
    Body,
    TextInImage,
    Url,
    FileName,
    Color,
}

#[derive(Debug)]
pub struct Hit {
    pub item: Item,
    pub matched_in: Vec<MatchedIn>,
    pub snippet: Option<String>,
}

#[derive(Debug)]
pub struct Page {
    pub hits: Vec<Hit>,
    pub next: Option<u32>,
}

/// What each column of the index holds. Also used to say where a match was.
fn columns(item: &Item) -> [(MatchedIn, String); 7] {
    let join = |parts: &[&Option<String>]| {
        parts.iter().filter_map(|p| p.as_deref()).collect::<Vec<_>>().join("\n")
    };
    [
        (MatchedIn::Title, join(&[&item.title, &item.page_title])),
        (MatchedIn::Note, join(&[&item.note])),
        (MatchedIn::Tags, item.tags().join("\u{3001}")),
        (MatchedIn::Body, join(&[&item.body, &item.page_description, &item.page_text])),
        (MatchedIn::TextInImage, join(&[&item.image_text])),
        (MatchedIn::Url, join(&[&item.url])),
        (MatchedIn::FileName, item.file_name().unwrap_or("").to_owned()),
    ]
}

/// Brings the index in line with the database for one item.
pub(crate) async fn reindex(db: &mut SqliteConnection, row: i64) -> Result<()> {
    let item: Item = QueryBuilder::new(ITEM_COLUMNS)
        .push(" WHERE i.id = ")
        .push_bind(row)
        .build_query_as()
        .fetch_one(&mut *db)
        .await?;
    sqlx::query("DELETE FROM search WHERE rowid = ?").bind(row).execute(&mut *db).await?;
    let mut insert = sqlx::query(
        "INSERT INTO search (rowid, title, note, tags, body, text_in_image, url, file_name)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(row);
    for (_, text) in columns(&item) {
        insert = insert.bind(text::prepare(&text));
    }
    insert.execute(&mut *db).await?;
    Ok(())
}

impl Library {
    pub async fn find(&self, filter: &Filter, offset: u32, limit: u32) -> Result<Page> {
        let words = filter.q.as_deref().map(str::trim).filter(|q| !q.is_empty());
        let query = words.map(Query::parse);
        let fts = query.as_ref().and_then(Query::to_fts);
        if words.is_some() && fts.is_none() {
            // Only punctuation. It matches nothing, not everything.
            return Ok(Page { hits: Vec::new(), next: None });
        }
        let color = match &filter.color {
            Some(hex) => Some(Lab::from_rgb(
                parse_hex(hex).ok_or(Error::Invalid("a color looks like #1e90ff".into()))?,
            )),
            None => None,
        };

        let mut sql = QueryBuilder::<Sqlite>::new(ITEM_COLUMNS);
        if fts.is_some() {
            sql.push(" JOIN search ON search.rowid = i.id");
        }
        if let Some(c) = color {
            sql.push(" JOIN (SELECT item_id, min((l - ").push_bind(c.l);
            sql.push(") * (l - ").push_bind(c.l);
            sql.push(") + (a - ").push_bind(c.a).push(") * (a - ").push_bind(c.a);
            sql.push(") + (b - ").push_bind(c.b).push(") * (b - ").push_bind(c.b);
            sql.push(")) AS far FROM colors WHERE share >= 0.04 GROUP BY item_id) near");
            sql.push(" ON near.item_id = i.id AND near.far < 0.0144");
        }
        sql.push(if filter.trashed {
            " WHERE i.trashed_at IS NOT NULL"
        } else {
            " WHERE i.trashed_at IS NULL"
        });
        if let Some(fts) = &fts {
            sql.push(" AND search MATCH ").push_bind(fts);
        }
        if let Some(kind) = filter.kind {
            sql.push(" AND i.kind = ").push_bind(kind);
        }
        for (column, value) in [
            (" AND i.day = ", &filter.day),
            (" AND i.day >= ", &filter.from),
            (" AND i.day <= ", &filter.to),
            (" AND i.client = ", &filter.client),
        ] {
            if let Some(value) = value {
                sql.push(column).push_bind(value);
            }
        }
        if let Some(tag) = &filter.tag {
            sql.push(" AND i.id IN (SELECT x.item_id FROM item_tags x JOIN tags g ON g.id = x.tag_id WHERE g.name = ");
            sql.push_bind(tag).push(")");
        }
        if filter.daily_only {
            sql.push(" AND o.path LIKE 'Daily captures/%'");
        }
        sql.push(" ORDER BY ");
        if fts.is_some() {
            sql.push("bm25(search, 8.0, 5.0, 5.0, 1.0, 2.0, 1.0, 2.0), ");
        } else if color.is_some() {
            sql.push("near.far, ");
        }
        sql.push("i.captured_ms DESC, i.id DESC LIMIT ").push_bind(i64::from(limit) + 1);
        sql.push(" OFFSET ").push_bind(i64::from(offset));

        let mut items: Vec<Item> = sql.build_query_as().fetch_all(&self.pool).await?;
        let more = items.len() > limit as usize;
        items.truncate(limit as usize);
        let hits = items.into_iter().map(|item| explain(item, query.as_ref(), color.is_some()));
        Ok(Page { hits: hits.collect(), next: more.then_some(offset + limit) })
    }

    /// Makes the whole index again from the database.
    pub async fn rebuild_index(&self) -> Result<u64> {
        let mut db = self.write().await?;
        sqlx::query("DELETE FROM search").execute(&mut *db).await?;
        let rows: Vec<i64> = sqlx::query_scalar("SELECT id FROM items").fetch_all(&mut *db).await?;
        for row in &rows {
            reindex(&mut db, *row).await?;
        }
        db.commit().await?;
        Ok(rows.len() as u64)
    }
}

fn explain(item: Item, query: Option<&Query>, by_color: bool) -> Hit {
    let mut matched_in = Vec::new();
    let mut snippet = None;
    if let Some(query) = query {
        for (place, text) in columns(&item) {
            if query.find(&text).is_some() {
                matched_in.push(place);
                // The title is shown anyway; a piece of the text says more.
                if snippet.is_none() && place != MatchedIn::Title {
                    snippet = query.snippet(&text);
                }
            }
        }
    }
    if by_color {
        matched_in.push(MatchedIn::Color);
    }
    Hit { item, matched_in, snippet }
}
