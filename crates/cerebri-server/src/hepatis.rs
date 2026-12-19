//! Hepatis, the clipboard history. Keeping a copy there runs the hooks the user
//! installed (Hepatis's spec/hooks.md). `cerebri keep` is Cerebri's hook: it
//! saves the kept copy through the public API, as any client does. Settings
//! installs it (spec/provenance.md, PROV-HEPATIS-001).

use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use reqwest::Method;
use reqwest::multipart::{Form, Part};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use time::format_description::well_known::Rfc3339;
use time::{OffsetDateTime, UtcOffset};

use crate::app::App;
use crate::client::{Refusal, Service};
use crate::{PORT, default_data, pasteboard};

/// Who sends a kept copy here: the user kept it in Hepatis. Whoever recorded
/// its source first is told by `observed_by`, as with a paste.
pub const CLIENT: &str = "hepatis";
/// Where Hepatis looks for hooks, in the home folder. macOS gives this folder
/// to the sandboxed Hepatis, which can run what is there but not write there.
const HOOKS: &str = "Library/Application Scripts/dev.corporis.hepatis";
/// Hepatis waits 30 s for a hook. Giving up first leaves time to say `retry`.
const PATIENCE: Duration = Duration::from_secs(25);
/// `NewItem.idempotency_key` has at most this many characters.
const LONGEST_KEY: usize = 200;

/// What Hepatis writes on standard input. Fields it may add are ignored.
#[derive(Deserialize)]
struct Kept {
    intent: Option<String>,
    key: String,
    kept_at: Option<String>,
    item: Copied,
}

#[derive(Deserialize)]
struct Copied {
    kind: String,
    application: Option<String>,
    last_copied_at: Option<String>,
    text: Option<String>,
    image: Option<Picture>,
    files: Option<Vec<PathBuf>>,
    source: Option<Value>,
}

#[derive(Deserialize)]
struct Picture {
    uti: Option<String>,
    base64: String,
}

/// What became of a kept copy. Hepatis reads it from the exit status.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The ids of what was saved, or found saved before.
    Saved(Vec<String>),
    /// Not a kept copy; nothing to do.
    Ignored,
    /// Worth trying again later, with why not now.
    Retry(String),
    /// Trying again would not help. The message is shown to the user.
    Failed(String),
}

/// One `NewItem`, with its file.
struct Upload {
    item: Value,
    file: Option<(Vec<u8>, String)>,
}

/// Saves what Hepatis kept, given as its JSON.
pub async fn keep(service: &Service, input: &str) -> Outcome {
    let value: Value = match serde_json::from_str(input) {
        Ok(value) => value,
        Err(e) => return Outcome::Failed(format!("Hepatis sent something that is not JSON: {e}")),
    };
    // Any version: what is added later is ignored. Other events are not ours.
    if value["event"] != "keep" {
        return Outcome::Ignored;
    }
    let kept: Kept = match serde_json::from_value(value) {
        Ok(kept) => kept,
        Err(e) => return Outcome::Failed(format!("Cerebri cannot read this kept copy: {e}")),
    };
    let uploads = match uploads(&kept) {
        Ok(uploads) => uploads,
        Err(why) => return Outcome::Failed(why),
    };
    let mut saved = Vec::new();
    for upload in uploads {
        match send(service, upload).await {
            Ok(id) => saved.push(id),
            // The key is the same for the same content: it is here already,
            // kept before at another time.
            Err(refusal) if refusal.code == "idempotency_key_reused" => {}
            Err(refusal) if refusal.retry => return Outcome::Retry(refusal.message),
            Err(refusal) => {
                return Outcome::Failed(format!("Cerebri refused it: {}", refusal.message));
            }
        }
    }
    Outcome::Saved(saved)
}

async fn send(service: &Service, upload: Upload) -> Result<String, Refusal> {
    let mut form = Form::new().text("item", upload.item.to_string());
    if let Some((bytes, name)) = upload.file {
        form = form.part("file", Part::bytes(bytes).file_name(name));
    }
    let request = service.request(Method::POST, "/items").multipart(form).timeout(PATIENCE);
    let saved = service.json(request).await?;
    Ok(saved["id"].as_str().unwrap_or_default().to_owned())
}

/// What to send for a kept copy: one item, or one for each file.
fn uploads(kept: &Kept) -> Result<Vec<Upload>, String> {
    let copy = &kept.item;
    let source = source(kept);
    let item = |kind: &str, key: &str, source: &Map<String, Value>| json!({ "schema_version": 1, "kind": kind, "source": source, "idempotency_key": key });
    match copy.kind.as_str() {
        "file" => files(kept, |kind, key| item(kind, key, &source)),
        "image" => {
            let picture = copy.image.as_ref().ok_or("Hepatis kept an image without the image")?;
            let bytes = BASE64
                .decode(picture.base64.trim())
                .map_err(|e| format!("The kept image cannot be read: {e}"))?;
            let name = format!("Kept.{}", extension(picture.uti.as_deref()));
            Ok(vec![Upload { item: item("image", &kept.key, &source), file: Some((bytes, name)) }])
        }
        "link" => {
            let url = copy.text.as_deref().map(str::trim).unwrap_or_default();
            Ok(vec![Upload {
                item: item("link", &kept.key, &link_source(source, url)),
                file: None,
            }])
        }
        // `text`, and any kind added later that has text.
        _ => {
            let text = copy.text.as_deref().filter(|t| !t.trim().is_empty());
            let text = text.ok_or("Hepatis kept a copy with nothing Cerebri can save")?;
            let mut item = item("text", &kept.key, &source);
            item["text"] = json!(text);
            Ok(vec![Upload { item, file: None }])
        }
    }
}

/// Each file is an item of its own. Folders are left out.
fn files(kept: &Kept, item: impl Fn(&str, &str) -> Value) -> Result<Vec<Upload>, String> {
    let named = kept.item.files.as_deref().unwrap_or_default();
    let paths: Vec<&PathBuf> = named.iter().filter(|p| !p.is_dir()).collect();
    if paths.is_empty() {
        let why = if named.is_empty() {
            "Hepatis kept files without naming them"
        } else {
            "Cerebri keeps files, not folders"
        };
        return Err(why.to_owned());
    }
    let one = paths.len() == 1;
    paths
        .iter()
        .enumerate()
        .map(|(n, path)| {
            if !path.is_absolute() {
                return Err(format!("{}: not a full path", path.display()));
            }
            let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let key = if one { kept.key.clone() } else { numbered(&kept.key, n + 1) };
            let kind = cerebri_core::kind_of_name(path);
            Ok(Upload { item: item(kind, &key), file: Some((bytes, name)) })
        })
        .collect()
}

/// The key of the `n`th file, from 1, still at most [`LONGEST_KEY`] long.
fn numbered(key: &str, n: usize) -> String {
    let suffix = format!("#{n}");
    let kept: String = key.chars().take(LONGEST_KEY - suffix.len()).collect();
    kept + &suffix
}

fn extension(uti: Option<&str>) -> &'static str {
    match uti {
        Some("public.jpeg") => "jpg",
        Some("public.heic") => "heic",
        Some("public.tiff") => "tiff",
        _ => "png",
    }
}

/// The source the copy carried, as a paste would pass it on, with what
/// Hepatis knows itself: when it was copied, the app in front, and whether the
/// user chose to keep it.
fn source(kept: &Kept) -> Map<String, Value> {
    let copy = &kept.item;
    let carried = match copy.source.clone() {
        Some(Value::Object(record)) => pasteboard::from_record(record),
        _ => None,
    };
    let mut source = match carried {
        Some(Value::Object(fields)) => fields,
        _ => Map::new(),
    };
    let at = [source.get("captured_at").and_then(Value::as_str), copy.last_copied_at.as_deref()]
        .into_iter()
        .chain([kept.kept_at.as_deref()])
        .flatten()
        .find_map(local_time)
        .unwrap_or_else(|| here(OffsetDateTime::now_utc()));
    source.insert("captured_at".into(), json!(at));
    source.insert("client".into(), json!(CLIENT));
    let explicit = kept.intent.as_deref() == Some("explicit");
    source.insert("intent".into(), json!(if explicit { "explicit" } else { "automatic" }));
    let app = copy.application.as_deref().map(str::trim);
    if let Some(app) = app.filter(|a| !a.is_empty() && a.chars().count() <= 200)
        && !source.contains_key("application")
    {
        // Seen as the app in front, which is what an entry left out means.
        source.insert("application".into(), json!(app));
    }
    source
}

/// A link's address is the copy itself; where it was copied is not it.
fn link_source(mut source: Map<String, Value>, url: &str) -> Map<String, Value> {
    source.insert("url".into(), json!(url));
    if let Some(Value::Object(seen)) = source.get_mut("observed_by") {
        seen.remove("url");
        if seen.is_empty() {
            source.remove("observed_by");
        }
    }
    source
}

/// With the offset of this place, which decides the day folder. Hepatis
/// writes UTC.
fn local_time(text: &str) -> Option<String> {
    OffsetDateTime::parse(text, &Rfc3339).ok().map(here)
}

fn here(at: OffsetDateTime) -> String {
    let at = at.to_offset(UtcOffset::local_offset_at(at).unwrap_or(UtcOffset::UTC));
    at.format(&Rfc3339).unwrap_or_default()
}

/* --- The hook ------------------------------------------------------------ */

/// The folder Hepatis runs hooks from.
pub fn hooks_folder() -> Option<PathBuf> {
    Some(std::env::home_dir()?.join(HOOKS))
}

/// The hook: it hands the kept copy to this program, for this service.
pub fn hook_script(app: &App) -> String {
    let mut line = format!("exec {} keep", quoted(&app.command_line));
    if default_data().as_deref() != Some(app.library.data()) {
        line += &format!(" --data {}", quoted(app.library.data()));
    }
    if app.port() != PORT {
        line += &format!(" --port {}", app.port());
    }
    format!("#!/bin/sh\n# Saves what you keep in Hepatis to Cerebri.\n{line}\n")
}

/// For the shell, in single quotes.
fn quoted(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', r"'\''"))
}

/// Writes the hook where the user chose, and lets it run.
pub fn write_hook(path: &Path, script: &str) -> std::io::Result<()> {
    std::fs::write(path, script)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

/// Whether Hepatis would run this very hook. `None` if its folder cannot be
/// read, as from a sandbox.
pub(crate) fn installed(folder: &Path, script: &str) -> Option<bool> {
    let entries = std::fs::read_dir(folder).ok()?;
    Some(entries.flatten().any(|entry| {
        let runs = entry.metadata().is_ok_and(|m| m.is_file() && runs(&m));
        let visible = !entry.file_name().to_string_lossy().starts_with('.');
        let same =
            || std::fs::read_to_string(entry.path()).is_ok_and(|t| t.trim() == script.trim());
        runs && visible && same()
    }))
}

#[cfg(unix)]
fn runs(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn runs(_: &std::fs::Metadata) -> bool {
    false
}

/// For Settings: the hook, where it goes, and whether it is there.
pub async fn hook(State(app): State<App>) -> Json<Value> {
    let script = hook_script(&app);
    let folder = hooks_folder();
    let found = folder.as_deref().filter(|f| f.is_dir());
    Json(json!({
        "folder": folder,
        "script": script,
        "hepatis_found": found.is_some(),
        "installed": found.and_then(|f| installed(f, &script)),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(item: Value) -> Kept {
        let payload = json!({ "version": 1, "event": "keep", "intent": "explicit",
            "kept_at": "2026-12-18T10:00:05Z", "key": "hepatis-0123456789", "item": item });
        serde_json::from_value(payload).unwrap()
    }

    #[test]
    fn the_carried_source_is_passed_on_as_hepatis_sent_it() {
        let from_oculi =
            kept(json!({ "kind": "text", "text": "x", "application": "com.apple.Safari",
            "last_copied_at": "2026-12-18T10:00:00Z",
            "source": { "client": "oculi", "captured_at": "2026-12-17T09:00:00+01:00",
                "intent": "automatic", "application": "Skim", "document": "file:///p.pdf",
                "page": 3, "secret": 1, "observed_by": { "document": "app_script" } } }));
        let found = Value::Object(source(&from_oculi));
        assert_eq!(found["client"], "hepatis");
        assert_eq!(found["intent"], "explicit");
        // The recorder's own fields, as they came.
        assert_eq!(found["application"], "Skim");
        assert_eq!(found["observed_by"], json!({ "document": "app_script" }));
        assert_eq!((&found["document"], &found["page"]), (&json!("file:///p.pdf"), &json!(3)));
        assert!(found.get("secret").is_none());
        let at = OffsetDateTime::parse(found["captured_at"].as_str().unwrap(), &Rfc3339).unwrap();
        assert_eq!(at, OffsetDateTime::parse("2026-12-17T08:00:00Z", &Rfc3339).unwrap());

        let bare = kept(json!({ "kind": "text", "text": "x", "application": "com.apple.Safari",
            "last_copied_at": "2026-12-18T10:00:00Z", "source": null }));
        let found = Value::Object(source(&bare));
        assert_eq!(found["application"], "com.apple.Safari");
        assert!(found.get("observed_by").is_none());
        let at = OffsetDateTime::parse(found["captured_at"].as_str().unwrap(), &Rfc3339).unwrap();
        assert_eq!(at, OffsetDateTime::parse("2026-12-18T10:00:00Z", &Rfc3339).unwrap());
    }

    #[test]
    fn a_link_is_its_own_address() {
        let link = kept(json!({ "kind": "link", "text": " https://example.org/a ",
            "source": { "client": "hepatis", "captured_at": "2026-12-18T10:00:00Z",
                "url": "https://example.org/page", "observed_by": { "url": "pasteboard" } } }));
        let upload = &uploads(&link).unwrap()[0];
        assert_eq!(upload.item["source"]["url"], "https://example.org/a");
        assert!(upload.item["source"].get("observed_by").is_none());
    }

    #[test]
    fn keys_of_many_files_stay_short_enough() {
        assert_eq!(numbered("hepatis-1", 2), "hepatis-1#2");
        assert_eq!(numbered(&"k".repeat(200), 12).chars().count(), 200);
    }

    #[test]
    fn the_hook_quotes_its_path() {
        assert_eq!(quoted(Path::new("/A b/it's/cerebri")), r"'/A b/it'\''s/cerebri'");
    }
}
