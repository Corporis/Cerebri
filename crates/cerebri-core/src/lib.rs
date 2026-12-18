//! The library itself: files, database, jobs and search. No HTTP server and no
//! user interface.

mod access;
mod agents;
mod citation;
mod collections;
mod crossref;
mod files;
mod highlights;
mod items;
mod jobs;
pub mod ocr;
pub mod page;
pub mod picture;
mod provenance;
pub mod query;
mod search;
mod snapshot;
pub mod text;
mod transfer;
mod understanding;
mod zotero;

use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::{Arc, Mutex};

use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::sync::Notify;

pub use access::{Caller, Scope, TokenInfo};
pub use agents::{Access, Approval, Settings, Task, Usage};
pub use collections::{Bulk, Collection};
pub use files::{Upload, UploadWriter, write_private};
pub use highlights::{Highlight, Marked, NewHighlight};
pub use items::{
    Day, Edit, Intent, Item, Kind, NewItem, NewMetadata, NewSource, Overview, Saved, Shelf, Tag,
    kind_of_name,
};
pub use jobs::{JobView, Stage, State};
pub use provenance::{
    Anchor, Level, Observed, ObservedBy, Provenance, Work, WorkCount, check as check_source,
};
pub use search::{Filter, Hit, MatchedIn, Page};
pub use transfer::{Backup, Exported, Imported};
pub use understanding::{
    Answer, Asking, CONTENT_TYPES, Described, INSTRUCTIONS, Model, Question, Understanding,
};
pub use zotero::{LOCAL_API as ZOTERO_LOCAL_API, ZoteroSettings, ZoteroSync};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(String),
    #[error("not found")]
    NotFound,
    #[error("this key was used for a different item")]
    KeyReused,
    #[error("the file does not match its checksum")]
    Checksum,
    #[error("the file is too large")]
    TooLarge,
    #[error("this type of file is not supported")]
    Unsupported,
    #[error("{0}")]
    Conflict(String),
    /// With a code that clients decide by.
    #[error("{1}")]
    Refused(&'static str, &'static str),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Migration(#[from] sqlx::migrate::MigrateError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

pub struct Library {
    pool: SqlitePool,
    /// The folder people see in Finder.
    root: PathBuf,
    /// The database and everything that can be made again.
    data: PathBuf,
    reader: Option<Box<dyn ocr::Reader>>,
    fetcher: page::Fetcher,
    work: Notify,
    model: Mutex<Option<Arc<dyn Model>>>,
}

impl Library {
    pub async fn open(
        root: &Path,
        data: &Path,
        reader: Option<Box<dyn ocr::Reader>>,
        fetcher: page::Fetcher,
    ) -> Result<Self> {
        files::clear_incoming(root)?;
        let library = Self::connect(root, data, reader, fetcher).await?;
        library.recover_jobs().await?;
        Ok(library)
    }

    /// Beside a running service: leaves its uploads and jobs alone.
    pub async fn open_index_only(root: &Path, data: &Path) -> Result<Self> {
        Self::connect(root, data, None, page::Fetcher::new()).await
    }

    async fn connect(
        root: &Path,
        data: &Path,
        reader: Option<Box<dyn ocr::Reader>>,
        fetcher: page::Fetcher,
    ) -> Result<Self> {
        std::fs::create_dir_all(root)?;
        std::fs::create_dir_all(data.join("derived"))?;
        std::fs::create_dir_all(data.join("snapshots"))?;
        #[cfg(unix)]
        {
            // Other people on this Mac have no business in the database.
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(data, std::fs::Permissions::from_mode(0o700))?;
        }
        let options = SqliteConnectOptions::from_str("sqlite:")?
            .filename(data.join("cerebri.db"))
            .create_if_missing(true)
            .foreign_keys(true)
            .journal_mode(SqliteJournalMode::Wal)
            // An answer of "saved" must survive a power cut.
            .synchronous(SqliteSynchronous::Full)
            .busy_timeout(std::time::Duration::from_secs(10));
        let pool = SqlitePoolOptions::new().max_connections(6).connect_with(options).await?;
        sqlx::migrate!().run(&pool).await?;
        let root = root.canonicalize()?;
        let library = Library {
            pool,
            root,
            data: data.canonicalize()?,
            reader,
            fetcher,
            work: Notify::new(),
            model: Mutex::default(),
        };
        // A migration that changes the index leaves it empty.
        let empty: bool = sqlx::query_scalar(
            "SELECT NOT EXISTS (SELECT 1 FROM search) AND EXISTS (SELECT 1 FROM items)",
        )
        .fetch_one(&library.pool)
        .await?;
        if empty {
            library.rebuild_index().await?;
        }
        Ok(library)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn data(&self) -> &Path {
        &self.data
    }

    /// A write transaction. It takes the lock at once, so what it reads stays true.
    async fn write(&self) -> Result<sqlx::Transaction<'static, sqlx::Sqlite>> {
        Ok(self.pool.begin_with("BEGIN IMMEDIATE").await?)
    }
}

pub(crate) fn millis(time: OffsetDateTime) -> i64 {
    (time.unix_timestamp_nanos() / 1_000_000) as i64
}

pub(crate) fn rfc3339(time: OffsetDateTime) -> String {
    time.truncate_to_second().format(&Rfc3339).expect("a valid time formats")
}

/// Letters and digits that cannot be guessed.
pub(crate) fn random_hex(bytes: usize) -> String {
    let mut buffer = vec![0; bytes];
    getrandom::fill(&mut buffer).expect("the system gives random bytes");
    hex(&buffer)
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
