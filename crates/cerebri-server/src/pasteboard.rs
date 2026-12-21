//! Source metadata for web pastes and first-item import for native menu actions.
use cerebri_core::{Kind, NewSource, check_source};
use serde_json::{Map, Value, json};

/// The fields of `NewSource` a paste may bring. The rest is the page's own.
const FIELDS: [&str; 9] = [
    "captured_at",
    "application",
    "window_title",
    "url",
    "document",
    "page",
    "anchor",
    "observed_by",
    "extra",
];

/// What the pasteboard says, as fields of `NewSource`. Saving checks them as
/// it checks any client's.
pub fn source_from(corporis: Option<&[u8]>, chromium: Option<&str>) -> Option<Value> {
    if let Some(bytes) = corporis {
        let Ok(Value::Object(all)) = serde_json::from_slice::<Value>(bytes) else { return None };
        return from_record(all);
    }
    let url = chromium?.trim();
    let web = url.starts_with("https://") || url.starts_with("http://");
    web.then(|| json!({ "url": url, "observed_by": { "url": "pasteboard" } }))
}

/// The fields of a `dev.corporis.source` record that another client may pass
/// on, if saving would take them. Hepatis's kept copies bring one too.
pub fn from_record(all: Map<String, Value>) -> Option<Value> {
    let kept: Map<String, Value> = all
        .into_iter()
        .filter(|(key, value)| FIELDS.contains(&key.as_str()) && !value.is_null())
        .collect();
    (!kept.is_empty() && fits(&kept)).then_some(Value::Object(kept))
}

/// Whether saving would take it. Any app can write the type, and one bad
/// field must not cost the paste: a source that does not fit is left out.
fn fits(kept: &Map<String, Value>) -> bool {
    let long = |key: &str, most: usize| {
        kept.get(key).and_then(Value::as_str).is_some_and(|t| t.chars().count() > most)
    };
    if long("application", 200)
        || long("window_title", 1000)
        || long("url", 8000)
        || long("document", 8000)
    {
        return false;
    }
    let mut whole = kept.clone();
    whole.insert("client".into(), json!("cerebri"));
    whole.entry("captured_at").or_insert(json!("2000-01-01T00:00:00Z"));
    match serde_json::from_value::<NewSource>(Value::Object(whole)) {
        Ok(mut source) => check_source(&mut source, Kind::Image).is_ok(),
        Err(_) => false,
    }
}

#[cfg(target_os = "macos")]
pub fn source() -> Option<Value> {
    use objc2_app_kit::NSPasteboard;
    use objc2_foundation::NSString;
    let board = NSPasteboard::generalPasteboard();
    let corporis =
        board.dataForType(&NSString::from_str("dev.corporis.source")).map(|d| d.to_vec());
    let chromium =
        board.stringForType(&NSString::from_str("org.chromium.source-url")).map(|s| s.to_string());
    source_from(corporis.as_deref(), chromium.as_deref())
}

#[cfg(not(target_os = "macos"))]
pub fn source() -> Option<Value> {
    None
}

/// A link's address is the copy itself; where it was copied is not it.
pub(crate) fn link_source(mut source: Map<String, Value>, url: &str) -> Map<String, Value> {
    source.insert("url".into(), json!(url));
    if let Some(Value::Object(seen)) = source.get_mut("observed_by") {
        seen.remove("url");
        if seen.is_empty() {
            source.remove("observed_by");
        }
    }
    source
}

#[cfg(target_os = "macos")]
pub(crate) mod native {
    use super::*;
    use crate::app::{App, MAX_UPLOAD, new_key};
    use cerebri_core::{Intent, Library, NewItem, Shelf, Upload};
    use objc2_app_kit::NSPasteboard;
    use objc2_foundation::NSString;
    use std::io::Read;

    /// Read every representation (including provenance) from the same item.
    /// Board-level dataForType can silently select a different item.
    pub(crate) fn first(
        board: &NSPasteboard,
        library: &Library,
    ) -> Result<(NewItem, Option<Upload>), String> {
        let count = board.changeCount();
        let item = board
            .pasteboardItems()
            .and_then(|items| items.firstObject())
            .ok_or("The clipboard is empty or unavailable.")?;
        let types = item.types().to_vec();
        let has = |name: &str| types.iter().any(|t| **t == *NSString::from_str(name));
        if ["org.nspasteboard.ConcealedType", "org.nspasteboard.TransientType"].into_iter().any(has)
        {
            return Err("The first clipboard item is marked private or temporary.".into());
        }
        let string =
            |key: &str| item.stringForType(&NSString::from_str(key)).map(|s| s.to_string());
        let data = |key: &str| item.dataForType(&NSString::from_str(key));
        let record = data("dev.corporis.source").map(|d| d.to_vec());
        let mut fields =
            source_from(record.as_deref(), string("org.chromium.source-url").as_deref())
                .and_then(|s| s.as_object().cloned())
                .unwrap_or_default();
        let mut text = None;
        let mut file = None;
        let kind = if has("public.file-url") {
            let path = string("public.file-url")
                .and_then(|s| url::Url::parse(&s).ok())
                .and_then(|u| u.to_file_path().ok())
                .filter(|p| p.is_file())
                .ok_or("The first clipboard item is not a readable file.")?;
            let mut input = std::fs::File::open(&path).map_err(|e| e.to_string())?;
            let mut upload = library.upload(MAX_UPLOAD).map_err(|e| e.to_string())?;
            let mut buffer = vec![0; 64 * 1024];
            loop {
                let n = input.read(&mut buffer).map_err(|e| e.to_string())?;
                if n == 0 {
                    break;
                }
                upload.write(&buffer[..n]).map_err(|e| e.to_string())?;
            }
            file = Some(
                upload
                    .finish(path.file_name().map(|s| s.to_string_lossy().into_owned()))
                    .map_err(|e| e.to_string())?,
            );
            cerebri_core::kind_of_name(&path)
        } else if let Some((format, ext)) = [
            ("public.png", "png"),
            ("public.jpeg", "jpg"),
            ("public.heic", "heic"),
            ("public.tiff", "tiff"),
            ("com.compuserve.gif", "gif"),
            ("org.webmproject.webp", "webp"),
            ("com.adobe.pdf", "pdf"),
        ]
        .into_iter()
        .find(|(fmt, _)| has(fmt))
        {
            let bytes = data(format).ok_or("Could not read the first clipboard item.")?;
            if bytes.len() as u64 > MAX_UPLOAD {
                return Err("Clipboard item exceeds 100 MB.".into());
            }
            let mut upload = library.upload(MAX_UPLOAD).map_err(|e| e.to_string())?;
            upload.write(&bytes.to_vec()).map_err(|e| e.to_string())?;
            file =
                Some(upload.finish(Some(format!("Clipboard.{ext}"))).map_err(|e| e.to_string())?);
            if ext == "pdf" { "pdf" } else { "image" }
        } else {
            let value = string("public.url")
                .or_else(|| string("public.utf8-plain-text"))
                .filter(|s| !s.trim().is_empty())
                .ok_or("The first clipboard item has no supported content.")?;
            let trimmed = value.trim();
            if !trimmed.contains(char::is_whitespace)
                && url::Url::parse(trimmed).is_ok_and(|u| matches!(u.scheme(), "http" | "https"))
            {
                fields = link_source(fields, trimmed);
                "link"
            } else {
                text = Some(value);
                "text"
            }
        };
        if count != board.changeCount() {
            return Err("Clipboard changed. Try again.".into());
        }
        let mut source = NewSource::new("cerebri");
        source.intent = Intent::Explicit;
        let mut source = json!(source);
        source.as_object_mut().unwrap().extend(fields);
        let new = serde_json::from_value(json!({
            "schema_version": 1,
            "kind": kind,
            "source": source,
            "text": text,
            "idempotency_key": new_key()
        }))
        .map_err(|e| e.to_string())?;
        Ok((new, file))
    }

    impl App {
        /// Available only to native menu actions. No HTTP route reads clipboard content.
        pub async fn import_clipboard(&self) -> Result<(), String> {
            let library = self.library.clone();
            let (new, file) = tokio::task::spawn_blocking(move || {
                first(&NSPasteboard::generalPasteboard(), &library)
            })
            .await
            .map_err(|e| e.to_string())??;
            if let (Kind::Link, Some(url)) = (new.kind, &new.source.url)
                && self.library.saved_before(url).await.map_err(|e| e.to_string())?.is_some()
            {
                return Err("This link is already in your library.".into());
            }
            self.library.save(None, new, file, Shelf::Library).await.map_err(|e| e.to_string())?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_corporis_source_gives_its_known_fields() {
        let from_oculi =
            br#"{"client":"oculi","captured_at":"2026-12-18T12:00:00+01:00","intent":"automatic",
            "application":"Skim","url":null,"document":"file:///p.pdf","page":3,"secret":"x",
            "observed_by":{"document":"app_script"}}"#;
        assert_eq!(
            source_from(Some(from_oculi), Some("https://ignored.org")),
            Some(json!({ "captured_at": "2026-12-18T12:00:00+01:00", "application": "Skim",
                "document": "file:///p.pdf", "page": 3, "observed_by": { "document": "app_script" } }))
        );
        assert_eq!(source_from(Some(b"[1]"), None), None);
        for bad in [
            br#"{"document":"file:///p.pdf","observed_by":{"foo":"user"}}"#.as_slice(),
            br#"{"page":3}"#,
            br#"{"url":"javascript:alert(1)"}"#,
            br#"{"captured_at":"yesterday","url":"https://a.org"}"#,
        ] {
            assert_eq!(source_from(Some(bad), None), None, "{}", String::from_utf8_lossy(bad));
        }
        assert_eq!(source_from(Some(br#"{"client":"x"}"#), None), None);
    }

    #[test]
    fn a_browser_gives_its_address() {
        assert_eq!(
            source_from(None, Some("https://example.org/a")),
            Some(json!({ "url": "https://example.org/a", "observed_by": { "url": "pasteboard" } }))
        );
        assert_eq!(source_from(None, Some("chrome://settings")), None);
        assert_eq!(source_from(None, None), None);
    }
}
