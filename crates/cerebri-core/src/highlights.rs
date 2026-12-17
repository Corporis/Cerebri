//! Words the user marked in a text, with notes.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::items::load;
use crate::search::reindex;
use crate::{Error, Item, Library, Result, random_hex, rfc3339};

const COLORS: [&str; 4] = ["yellow", "green", "blue", "pink"];

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Highlight {
    #[sqlx(rename = "uid")]
    pub id: String,
    pub color: String,
    pub quote: String,
    /// The words around it, by which it is found after the text has changed.
    pub before: String,
    pub after: String,
    pub start: i64,
    /// Of a PDF, from 0.
    pub page: Option<i64>,
    pub note: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewHighlight {
    pub color: String,
    pub quote: String,
    #[serde(default)]
    pub before: String,
    #[serde(default)]
    pub after: String,
    #[serde(default)]
    pub start: i64,
    #[serde(default)]
    pub page: Option<i64>,
}

/// A highlight together with where it is.
#[derive(Debug)]
pub struct Marked {
    pub highlight: Highlight,
    pub item: Item,
}

fn check_color(color: &str) -> Result<()> {
    let known = COLORS.contains(&color);
    known.then_some(()).ok_or(Error::Invalid("this color is not known".into()))
}

impl Library {
    pub async fn highlights(&self, item: &Item) -> Result<Vec<Highlight>> {
        Ok(sqlx::query_as(
            "SELECT * FROM highlights WHERE item_id = ? ORDER BY coalesce(page, 0), start, id",
        )
        .bind(item.row)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn highlight(&self, uid: &str, new: NewHighlight) -> Result<Highlight> {
        check_color(&new.color)?;
        let sizes = [(&new.quote, 10_000), (&new.before, 200), (&new.after, 200)];
        if new.quote.trim().is_empty() || sizes.iter().any(|(t, max)| t.chars().count() > *max) {
            return Err(Error::Invalid("a highlight has 1 to 10000 characters".into()));
        }
        let mut db = self.write().await?;
        let item = load(&mut db, uid).await?;
        let made: Highlight = sqlx::query_as(
            "INSERT INTO highlights
               (uid, item_id, color, quote, before, after, start, page, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING *",
        )
        .bind(random_hex(12))
        .bind(item.row)
        .bind(new.color)
        .bind(new.quote)
        .bind(new.before)
        .bind(new.after)
        .bind(new.start)
        .bind(new.page)
        .bind(rfc3339(OffsetDateTime::now_utc()))
        .fetch_one(&mut *db)
        .await?;
        reindex(&mut db, item.row).await?;
        db.commit().await?;
        Ok(made)
    }

    pub async fn change_highlight(
        &self,
        id: &str,
        color: Option<String>,
        note: Option<String>,
    ) -> Result<()> {
        if let Some(color) = &color {
            check_color(color)?;
        }
        if note.as_ref().is_some_and(|n| n.chars().count() > 10_000) {
            return Err(Error::Invalid("a note has at most 10000 characters".into()));
        }
        let mut db = self.write().await?;
        let item: Option<i64> = sqlx::query_scalar(
            "UPDATE highlights SET color = coalesce(?, color),
               note = CASE WHEN ? IS NULL THEN note ELSE nullif(trim(?), '') END
             WHERE uid = ? RETURNING item_id",
        )
        .bind(color)
        .bind(&note)
        .bind(&note)
        .bind(id)
        .fetch_optional(&mut *db)
        .await?;
        reindex(&mut db, item.ok_or(Error::NotFound)?).await?;
        Ok(db.commit().await?)
    }

    pub async fn remove_highlight(&self, id: &str) -> Result<()> {
        let mut db = self.write().await?;
        let item: Option<i64> =
            sqlx::query_scalar("DELETE FROM highlights WHERE uid = ? RETURNING item_id")
                .bind(id)
                .fetch_optional(&mut *db)
                .await?;
        reindex(&mut db, item.ok_or(Error::NotFound)?).await?;
        Ok(db.commit().await?)
    }

    /// The newest of the whole library.
    pub async fn all_highlights(&self) -> Result<Vec<Marked>> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT h.uid, i.uid FROM highlights h JOIN items i ON i.id = h.item_id
             WHERE i.trashed_at IS NULL ORDER BY h.id DESC LIMIT 300",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut out = Vec::new();
        for (id, item) in rows {
            let highlight = sqlx::query_as("SELECT * FROM highlights WHERE uid = ?")
                .bind(id)
                .fetch_one(&self.pool)
                .await?;
            out.push(Marked { highlight, item: self.item(&item).await? });
        }
        Ok(out)
    }
}
