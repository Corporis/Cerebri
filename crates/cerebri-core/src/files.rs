//! Original files. Written once, never changed, never overwritten.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

use crate::{Error, Library, Result, hex, picture};

/// Files on their way in. On the same volume as the library, so that the last
/// step is a rename and not a copy.
const INCOMING: &str = ".incoming";

pub(crate) fn clear_incoming(root: &Path) -> io::Result<()> {
    let folder = root.join(INCOMING);
    match fs::remove_dir_all(&folder) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    fs::create_dir_all(folder)
}

pub struct UploadWriter {
    file: NamedTempFile,
    hash: Sha256,
    head: Vec<u8>,
    bytes: u64,
    limit: u64,
}

/// A complete file on disk that does not belong to an item yet. Dropping it
/// removes it.
pub struct Upload {
    file: NamedTempFile,
    pub sha256: String,
    pub bytes: u64,
    pub media_type: &'static str,
    pub name: Option<String>,
}

impl UploadWriter {
    pub fn write(&mut self, chunk: &[u8]) -> Result<()> {
        self.bytes += chunk.len() as u64;
        if self.bytes > self.limit {
            return Err(Error::TooLarge);
        }
        let missing = 64_usize.saturating_sub(self.head.len());
        self.head.extend_from_slice(&chunk[..chunk.len().min(missing)]);
        self.hash.update(chunk);
        Ok(self.file.write_all(chunk)?)
    }

    /// `name` is what the sender calls the file, if it says.
    pub fn finish(self, name: Option<String>) -> Result<Upload> {
        let media_type = picture::media_type(&self.head).unwrap_or("application/octet-stream");
        self.file.as_file().sync_all()?;
        Ok(Upload {
            file: self.file,
            sha256: hex(&self.hash.finalize()),
            bytes: self.bytes,
            media_type,
            name,
        })
    }
}

impl Upload {
    pub(crate) fn path(&self) -> &Path {
        self.file.path()
    }

    /// Moves the file into the library and returns its path there. A name that
    /// is taken gets a number.
    pub(crate) fn place(
        self,
        root: &Path,
        folder: &Path,
        name: &str,
        extension: &str,
    ) -> Result<PathBuf> {
        fs::create_dir_all(root.join(folder))?;
        let mut file = self.file;
        for n in 1..10_000 {
            let full = if n == 1 {
                format!("{name}.{extension}")
            } else {
                format!("{name} {n}.{extension}")
            };
            let path = folder.join(full);
            match file.persist_noclobber(root.join(&path)) {
                Ok(_) => {
                    File::open(root.join(folder))?.sync_all()?;
                    make_readable(&root.join(&path))?;
                    return Ok(path);
                }
                Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => file = e.file,
                Err(e) => return Err(e.error.into()),
            }
        }
        Err(Error::Conflict("too many files with this name".into()))
    }
}

/// Temporary files are private to the user; these are ordinary pictures.
fn make_readable(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o644))?;
    }
    Ok(())
}

/// A file only this user can read.
pub fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(bytes)
}

/// Moves a file inside the library without overwriting, and returns where it went.
pub(crate) fn relocate(root: &Path, from: &Path, to: &Path) -> Result<PathBuf> {
    let folder = to.parent().unwrap_or(Path::new(""));
    let stem = to.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let extension = to.extension().unwrap_or_default().to_string_lossy().into_owned();
    fs::create_dir_all(root.join(folder))?;
    for n in 1..10_000 {
        let target =
            if n == 1 { to.to_path_buf() } else { folder.join(format!("{stem} {n}.{extension}")) };
        // A hard link fails if the name is taken, where a rename would overwrite.
        match fs::hard_link(root.join(from), root.join(&target)) {
            Ok(()) => {
                fs::remove_file(root.join(from))?;
                return Ok(target);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
    }
    Err(Error::Conflict("too many files with this name".into()))
}

/// Turns a name from outside into one that is safe on disk.
pub(crate) fn safe_name(name: &str) -> Option<String> {
    let stem = Path::new(name).file_stem()?.to_string_lossy().into_owned();
    let clean: String = stem
        .chars()
        .map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '-' } else { c })
        .take(80)
        .collect();
    let clean = clean.trim().trim_start_matches('.').trim();
    (!clean.is_empty()).then(|| clean.to_owned())
}

pub(crate) fn safe_extension(name: &str) -> Option<String> {
    let given = Path::new(name).extension()?.to_str()?.to_ascii_lowercase();
    let fits = given.len() <= 10 && given.bytes().all(|b| b.is_ascii_alphanumeric());
    fits.then_some(given)
}

pub(crate) fn hash_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 1 << 16];
    loop {
        match file.read(&mut buffer)? {
            0 => return Ok(hex(&hash.finalize())),
            n => hash.update(&buffer[..n]),
        }
    }
}

/// Looks for a file that was renamed or moved in Finder.
fn find_by_hash(root: &Path, folder: &Path, bytes: u64, sha256: &str) -> Option<PathBuf> {
    for entry in fs::read_dir(folder).ok()?.flatten() {
        let Ok(kind) = entry.file_type() else { continue };
        let path = entry.path();
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        if kind.is_dir() {
            if let Some(found) = find_by_hash(root, &path, bytes, sha256) {
                return Some(found);
            }
        } else if kind.is_file()
            && entry.metadata().is_ok_and(|m| m.len() == bytes)
            && hash_file(&path).is_ok_and(|h| h == sha256)
        {
            return path.strip_prefix(root).ok().map(Path::to_path_buf);
        }
    }
    None
}

impl Library {
    pub fn upload(&self, limit: u64) -> Result<UploadWriter> {
        Ok(UploadWriter {
            file: NamedTempFile::new_in(self.root.join(INCOMING))?,
            hash: Sha256::new(),
            head: Vec::new(),
            bytes: 0,
            limit,
        })
    }

    pub(crate) fn thumbnail_path(&self, uid: &str) -> PathBuf {
        self.data.join("derived").join(format!("{uid}.thumb"))
    }

    pub(crate) fn snapshot_path(&self, uid: &str) -> PathBuf {
        self.data.join("snapshots").join(format!("{uid}.html"))
    }

    /// Where the original is now. Follows it if the user renamed or moved it
    /// inside the library; `None` if it is gone.
    pub(crate) async fn locate(&self, item_id: i64) -> Result<Option<PathBuf>> {
        let row: Option<(String, i64, String)> =
            sqlx::query_as("SELECT path, bytes, sha256 FROM originals WHERE item_id = ?")
                .bind(item_id)
                .fetch_optional(&self.pool)
                .await?;
        let Some((path, bytes, sha256)) = row else { return Ok(None) };
        let full = self.root.join(&path);
        if full.is_file() {
            return Ok(Some(full));
        }
        let root = self.root.clone();
        let found =
            tokio::task::spawn_blocking(move || find_by_hash(&root, &root, bytes as u64, &sha256))
                .await
                .unwrap_or(None);
        let Some(found) = found else { return Ok(None) };
        // Two items can hold the same image; do not take the other one's file.
        let taken: Option<i64> = sqlx::query_scalar("SELECT item_id FROM originals WHERE path = ?")
            .bind(found.to_string_lossy())
            .fetch_optional(&self.pool)
            .await?;
        if taken.is_none() {
            sqlx::query("UPDATE originals SET path = ? WHERE item_id = ?")
                .bind(found.to_string_lossy())
                .bind(item_id)
                .execute(&self.pool)
                .await?;
        }
        Ok(Some(self.root.join(found)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_outside_cannot_leave_the_folder() {
        assert_eq!(safe_name("../../etc/passwd").as_deref(), Some("passwd"));
        assert_eq!(safe_name("a:b?.png").as_deref(), Some("a-b-"));
        assert_eq!(safe_name("设计稿 v2.png").as_deref(), Some("设计稿 v2"));
        assert_eq!(safe_name(".hidden").as_deref(), Some("hidden"));
        assert_eq!(safe_name("..").as_deref(), None);
    }
}
