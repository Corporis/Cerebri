//! Collections, smart collections, and doing one thing to many items.

use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;

use crate::items::clean_tags;
use crate::{Edit, Error, Item, Library, Result, query, random_hex};

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Collection {
    #[sqlx(rename = "uid")]
    pub id: String,
    pub name: String,
    /// A smart collection holds whatever this finds.
    pub query: Option<String>,
    /// Not counted for a smart one.
    pub count: Option<i64>,
}

const COLUMNS: &str = "SELECT c.uid, c.name, c.query,
  CASE WHEN c.query IS NULL THEN (SELECT count(*) FROM collection_items x
    JOIN items i ON i.id = x.item_id
    WHERE x.collection_id = c.id AND i.trashed_at IS NULL) END AS count
  FROM collections c";

/// What can be done to many items at once.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Bulk {
    AddTags(Vec<String>),
    Archive(bool),
    Collect(String),
    TakeOut(String),
    KeepFromAgents(bool),
    Trash,
}

fn clean_name(name: &str) -> Result<String> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() || name.chars().count() > 100 {
        return Err(Error::Invalid("a name has 1 to 100 characters".into()));
    }
    Ok(name)
}

fn clean_query(query: &str) -> Result<String> {
    let query = query.trim();
    if query.chars().count() > 2000 || query::parse(query).is_none() {
        return Err(Error::Invalid("a smart collection needs something to look for".into()));
    }
    Ok(query.to_owned())
}

fn taken(error: sqlx::Error) -> Error {
    match error.as_database_error() {
        Some(e) if e.is_unique_violation() => {
            Error::Conflict("There is already a collection with this name.".into())
        }
        _ => error.into(),
    }
}

/// Finds the collection by name or makes it.
pub(crate) async fn collect_by_name(
    db: &mut SqliteConnection,
    name: &str,
    item: i64,
) -> Result<()> {
    let name = clean_name(name)?;
    sqlx::query("INSERT INTO collections (uid, name) VALUES (?, ?) ON CONFLICT (name) DO NOTHING")
        .bind(random_hex(8))
        .bind(&name)
        .execute(&mut *db)
        .await?;
    sqlx::query(
        "INSERT OR IGNORE INTO collection_items
         SELECT id, ? FROM collections WHERE name = ? AND query IS NULL",
    )
    .bind(item)
    .bind(&name)
    .execute(db)
    .await?;
    Ok(())
}

impl Library {
    pub async fn collections(&self) -> Result<Vec<Collection>> {
        let sql = sqlx::QueryBuilder::<sqlx::Sqlite>::new(COLUMNS)
            .push(" ORDER BY c.name")
            .build_query_as()
            .fetch_all(&self.pool)
            .await?;
        Ok(sql)
    }

    pub async fn collection(&self, id: &str) -> Result<Collection> {
        sqlx::QueryBuilder::<sqlx::Sqlite>::new(COLUMNS)
            .push(" WHERE c.uid = ")
            .push_bind(id)
            .build_query_as()
            .fetch_optional(&self.pool)
            .await?
            .ok_or(Error::NotFound)
    }

    pub async fn collections_of(&self, item: &Item) -> Result<Vec<Collection>> {
        Ok(sqlx::QueryBuilder::<sqlx::Sqlite>::new(COLUMNS)
            .push(" JOIN collection_items y ON y.collection_id = c.id WHERE y.item_id = ")
            .push_bind(item.row)
            .push(" ORDER BY c.name")
            .build_query_as()
            .fetch_all(&self.pool)
            .await?)
    }

    pub async fn create_collection(&self, name: &str, query: Option<&str>) -> Result<Collection> {
        let id = random_hex(8);
        sqlx::query("INSERT INTO collections (uid, name, query) VALUES (?, ?, ?)")
            .bind(&id)
            .bind(clean_name(name)?)
            .bind(query.map(clean_query).transpose()?)
            .execute(&self.pool)
            .await
            .map_err(taken)?;
        self.collection(&id).await
    }

    pub async fn change_collection(
        &self,
        id: &str,
        name: Option<&str>,
        query: Option<&str>,
    ) -> Result<()> {
        let before = self.collection(id).await?;
        if query.is_some() && before.query.is_none() {
            return Err(Error::Invalid("this collection is filled by hand".into()));
        }
        sqlx::query("UPDATE collections SET name = ?, query = ? WHERE uid = ?")
            .bind(name.map(clean_name).transpose()?.unwrap_or(before.name))
            .bind(query.map(clean_query).transpose()?.or(before.query))
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(taken)?;
        Ok(())
    }

    /// The items stay.
    pub async fn remove_collection(&self, id: &str) -> Result<()> {
        let done = sqlx::query("DELETE FROM collections WHERE uid = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        (done.rows_affected() > 0).then_some(()).ok_or(Error::NotFound)
    }

    pub async fn bulk(&self, uids: &[String], what: &Bulk) -> Result<()> {
        if uids.len() > 1000 {
            return Err(Error::Invalid("at most 1000 items at once".into()));
        }
        match what {
            Bulk::Collect(id) | Bulk::TakeOut(id) => {
                if self.collection(id).await?.query.is_some() {
                    return Err(Error::Conflict("A smart collection fills itself.".into()));
                }
                let mut sql = sqlx::QueryBuilder::<sqlx::Sqlite>::new(match what {
                    Bulk::Collect(_) => {
                        "INSERT OR IGNORE INTO collection_items
                         SELECT c.id, i.id FROM collections c, items i WHERE c.uid = "
                    }
                    _ => {
                        "DELETE FROM collection_items WHERE (collection_id, item_id) IN
                         (SELECT c.id, i.id FROM collections c, items i WHERE c.uid = "
                    }
                });
                sql.push_bind(id).push(" AND i.uid IN (");
                let mut list = sql.separated(", ");
                for uid in uids {
                    list.push_bind(uid);
                }
                sql.push(if matches!(what, Bulk::Collect(_)) { ")" } else { "))" });
                sql.build().execute(&self.pool).await?;
            }
            Bulk::AddTags(tags) => {
                for uid in uids {
                    let mut all = self.item(uid).await?.tags();
                    all.extend(tags.iter().cloned());
                    let tags = Some(clean_tags(&all)?);
                    self.edit(uid, Edit { tags, ..Edit::default() }).await?;
                }
            }
            Bulk::Archive(on) => {
                for uid in uids {
                    self.edit(uid, Edit { archived: Some(*on), ..Edit::default() }).await?;
                }
            }
            Bulk::KeepFromAgents(on) => {
                for uid in uids {
                    self.edit(uid, Edit { private: Some(*on), ..Edit::default() }).await?;
                }
            }
            Bulk::Trash => {
                for uid in uids {
                    self.trash(uid).await?;
                }
            }
        }
        Ok(())
    }
}
