//! Where the thing being pasted came from. The page sees only plain types; the
//! service runs on the same Mac and reads the rest: `dev.corporis.source`,
//! which Oculi writes and Hepatis keeps, else Chromium's source address
//! (spec/provenance.md, PROV-PASTE-001). Nothing of the content itself.

use serde_json::{Map, Value, json};

/// The fields of `NewSource` a paste may bring. The rest is the page's own.
const FIELDS: [&str; 8] = [
    "captured_at",
    "application",
    "window_title",
    "url",
    "document",
    "page",
    "anchor",
    "observed_by",
];

/// What the pasteboard says, as fields of `NewSource`. Saving checks them as
/// it checks any client's.
pub fn source_from(corporis: Option<&[u8]>, chromium: Option<&str>) -> Option<Value> {
    if let Some(bytes) = corporis {
        let Ok(Value::Object(all)) = serde_json::from_slice::<Value>(bytes) else { return None };
        let kept: Map<String, Value> = all
            .into_iter()
            .filter(|(key, value)| FIELDS.contains(&key.as_str()) && !value.is_null())
            .collect();
        return (!kept.is_empty()).then_some(Value::Object(kept));
    }
    let url = chromium?.trim();
    let web = url.starts_with("https://") || url.starts_with("http://");
    web.then(|| json!({ "url": url, "observed_by": { "url": "pasteboard" } }))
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
