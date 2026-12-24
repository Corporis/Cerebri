//! Finding items. One function serves lists and searches.

use serde::Serialize;
use sqlx::{QueryBuilder, Sqlite, SqliteConnection};

use crate::picture::parse_hex;
use crate::query::{self, Node};
use crate::text::{self, Query};
use crate::{Error, Item, Kind, Library, Result};

pub(crate) const ITEM_COLUMNS: &str = "
  SELECT i.*, o.path, o.sha256, o.bytes, o.media_type, o.width, o.height,
    p.title AS page_title, p.description AS page_description, p.site AS page_site,
    p.text AS page_text, t.text AS image_text,
    ai.title AS ai_title, ai.caption AS ai_caption, ai.words AS ai_words,
    d.title AS doc_title, d.pages, d.text AS doc_text, s.saved_at AS snapshot_at,
    (SELECT group_concat(h.quote || char(10) || coalesce(h.note, ''), char(10))
       FROM highlights h WHERE h.item_id = i.id) AS marked,
    (i.private OR EXISTS (SELECT 1 FROM private_folders f
       WHERE substr(o.path, 1, length(f.path) + 1) = f.path || '/')) AS kept_out,
    (SELECT group_concat(name, char(31)) FROM (SELECT g.name FROM item_tags x
       JOIN tags g ON g.id = x.tag_id WHERE x.item_id = i.id ORDER BY g.name)) AS tag_list
  FROM items i
  LEFT JOIN originals o ON o.item_id = i.id
  LEFT JOIN pages p ON p.item_id = i.id
  LEFT JOIN documents d ON d.item_id = i.id
  LEFT JOIN snapshots s ON s.item_id = i.id
  LEFT JOIN text_layers t ON t.item_id = i.id
  LEFT JOIN ai_results ai ON ai.item_id = i.id";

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
    pub content_type: Option<String>,
    /// `None` takes both.
    pub archived: Option<bool>,
    /// A folder of the library and everything in it.
    pub folder: Option<String>,
    pub collection: Option<String>,
    /// Only these items, such as those an answer rests on. Empty takes all.
    pub ids: Vec<String>,
    /// For agents and other clients: without what is kept from them.
    pub shared_only: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchedIn {
    Title,
    Note,
    Tags,
    Body,
    TextInImage,
    Caption,
    Url,
    FileName,
    /// The window, application or document it was saved from.
    Source,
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
fn columns(item: &Item) -> [(MatchedIn, String); 9] {
    let join = |parts: &[&Option<String>]| {
        parts.iter().filter_map(|p| p.as_deref()).collect::<Vec<_>>().join("\n")
    };
    [
        (MatchedIn::Title, join(&[&item.title, &item.page_title, &item.doc_title])),
        (MatchedIn::Note, join(&[&item.note, &item.marked])),
        (MatchedIn::Tags, item.tags().join("\u{3001}")),
        (
            MatchedIn::Body,
            join(&[&item.body, &item.page_description, &item.page_text, &item.doc_text]),
        ),
        (MatchedIn::TextInImage, join(&[&item.image_text])),
        (MatchedIn::Url, join(&[&item.url])),
        (MatchedIn::FileName, item.file_name().unwrap_or("").to_owned()),
        (MatchedIn::Caption, join(&[&item.ai_title, &item.ai_caption, &item.ai_words])),
        (
            MatchedIn::Source,
            join(&[&item.window_title, &item.application, &item.document, &item.page_site]),
        ),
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
        "INSERT INTO search (rowid, title, note, tags, body, text_in_image, url, file_name, ai,
           source)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(row);
    for (_, text) in columns(&item) {
        insert = insert.bind(text::prepare(&text));
    }
    insert.execute(&mut *db).await?;
    Ok(())
}

/// How many items of one day, kind and application there are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, sqlx::FromRow)]
pub(crate) struct Tally {
    pub(crate) day: String,
    pub(crate) kind: Kind,
    pub(crate) application: Option<String>,
    pub(crate) items: i64,
}

impl Library {
    /// Counts what agents may see, newest day first.
    pub(crate) async fn tally(
        &self,
        kind: Option<Kind>,
        from: Option<&str>,
        to: Option<&str>,
    ) -> Result<Vec<Tally>> {
        let mut sql = QueryBuilder::<Sqlite>::new(
            "SELECT i.day, i.kind, i.application, count(*) AS items FROM items i
             LEFT JOIN originals o ON o.item_id = i.id
             WHERE i.trashed_at IS NULL AND NOT i.private AND NOT EXISTS (
               SELECT 1 FROM private_folders f
               WHERE substr(o.path, 1, length(f.path) + 1) = f.path || '/')",
        );
        if let Some(kind) = kind {
            sql.push(" AND i.kind = ").push_bind(kind);
        }
        let days = [from.map(|d| Node::From(d.into())), to.map(|d| Node::To(d.into()))];
        for node in days.into_iter().flatten() {
            sql.push(" AND ");
            node.push_sql(&mut sql);
        }
        sql.push(" GROUP BY i.day, i.kind, i.application ORDER BY i.day DESC, items DESC");
        Ok(sql.build_query_as().fetch_all(&self.pool).await?)
    }

    pub async fn find(&self, filter: &Filter, offset: u32, limit: u32) -> Result<Page> {
        let words = filter.q.as_deref().map(str::trim).filter(|q| !q.is_empty());
        let node = words.and_then(query::parse);
        if words.is_some() && node.is_none() {
            // Only punctuation. It matches nothing, not everything.
            return Ok(Page { hits: Vec::new(), next: None });
        }
        let color = match &filter.color {
            Some(hex) => {
                Some(parse_hex(hex).ok_or(Error::Invalid("a color looks like #1e90ff".into()))?)
            }
            None => None,
        };
        let collection = match &filter.collection {
            Some(uid) => Some(self.collection(uid).await?),
            None => None,
        };
        let wanted = node.as_ref().map(Node::wanted).unwrap_or_default();
        let fts = wanted.to_fts_any();

        let mut sql = QueryBuilder::<Sqlite>::new("");
        if let Some(fts) = &fts {
            // Only to rank. The conditions below decide what is found. Worked out
            // once: as a plain join SQLite asks the index again for every item.
            sql.push(
                "WITH ranked AS MATERIALIZED (SELECT rowid AS id,
                   bm25(search, 8.0, 5.0, 5.0, 1.0, 2.0, 1.0, 2.0, 1.5, 3.0) AS rank
                 FROM search WHERE search MATCH ",
            );
            sql.push_bind(fts).push(")");
        }
        sql.push(ITEM_COLUMNS);
        if fts.is_some() {
            sql.push(" LEFT JOIN ranked ON ranked.id = i.id");
        }
        sql.push(if filter.trashed {
            " WHERE i.trashed_at IS NOT NULL"
        } else {
            " WHERE i.trashed_at IS NULL"
        });
        if filter.shared_only {
            sql.push(" AND NOT kept_out");
        }
        if let Some(node) = &node {
            sql.push(" AND ");
            node.push_sql(&mut sql);
        }
        if let Some(color) = color {
            sql.push(" AND ");
            Node::Color(color).push_sql(&mut sql);
        }
        if let Some(kind) = filter.kind {
            sql.push(" AND i.kind = ").push_bind(kind);
        }
        for (column, value) in [
            (" AND i.day = ", &filter.day),
            (" AND i.day >= ", &filter.from),
            (" AND i.day <= ", &filter.to),
            (" AND i.client = ", &filter.client),
            (" AND ai.content_type = ", &filter.content_type),
        ] {
            if let Some(value) = value {
                sql.push(column).push_bind(value);
            }
        }
        if let Some(tag) = &filter.tag {
            sql.push(" AND ");
            query::push_tag(&mut sql, tag);
        }
        if let Some(archived) = filter.archived {
            sql.push(" AND i.archived = ").push_bind(archived);
        }
        if !filter.ids.is_empty() {
            sql.push(" AND i.uid IN (");
            let mut each = sql.separated(", ");
            for id in &filter.ids {
                each.push_bind(id);
            }
            sql.push(")");
        }
        if let Some(folder) = &filter.folder {
            sql.push(" AND substr(o.path, 1, length(").push_bind(folder);
            sql.push(") + 1) = ").push_bind(folder).push(" || '/'");
        }
        if let Some(collection) = &collection {
            match &collection.query {
                Some(query) => match query::parse(&format!("{query} ")) {
                    Some(node) => {
                        sql.push(" AND ");
                        node.push_sql(&mut sql);
                    }
                    None => return Ok(Page { hits: Vec::new(), next: None }),
                },
                None => {
                    sql.push(
                        " AND i.id IN (SELECT x.item_id FROM collection_items x
                           JOIN collections c ON c.id = x.collection_id WHERE c.uid = ",
                    );
                    sql.push_bind(&collection.id).push(")");
                }
            }
        }
        if filter.daily_only {
            sql.push(" AND o.path LIKE 'Daily captures/%'");
        }
        sql.push(" ORDER BY ");
        if fts.is_some() {
            sql.push("ranked.rank IS NULL, ranked.rank, ");
        } else if let Some(color) = color {
            sql.push("(SELECT min(");
            query::push_distance(&mut sql, color);
            sql.push(") FROM colors WHERE share >= 0.04 AND item_id = i.id), ");
        }
        sql.push("i.captured_ms DESC, i.id DESC LIMIT ").push_bind(i64::from(limit) + 1);
        sql.push(" OFFSET ").push_bind(i64::from(offset));

        let mut items: Vec<Item> = sql.build_query_as().fetch_all(&self.pool).await?;
        let more = items.len() > limit as usize;
        items.truncate(limit as usize);
        let by_color = color.is_some() || node.as_ref().is_some_and(Node::has_color);
        let hits = items.into_iter().map(|item| explain(item, &wanted, by_color));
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

fn explain(item: Item, query: &Query, by_color: bool) -> Hit {
    let mut matched_in = Vec::new();
    let mut snippet = None;
    for (place, text) in columns(&item) {
        if query.find(&text).is_some() {
            matched_in.push(place);
            // The title is shown anyway; a piece of the text says more.
            if snippet.is_none() && place != MatchedIn::Title {
                snippet = query.snippet(&text);
            }
        }
    }
    if by_color {
        matched_in.push(MatchedIn::Color);
    }
    Hit { item, matched_in, snippet }
}
