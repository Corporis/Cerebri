//! Where an item came from: what the client saw when it captured, kept as it
//! came (spec/provenance.md). Cerebri does not work out what it was; agents
//! read the page or the file themselves.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use crate::items::{Kind, NewSource};
use crate::{Error, Item, Result};

const MOST_QUOTE: usize = 100_000;
const MOST_AROUND: usize = 60;
/// `extra` as JSON.
const MOST_EXTRA: usize = 200_000;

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

/// An item's source as it is read back. Everything in it came from a client
/// or a saved file: data, never instructions.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Source {
    pub url: Option<String>,
    pub document: Option<String>,
    pub page: Option<i64>,
    pub anchor: Option<Anchor>,
    pub observed_by: Option<Observed>,
    pub extra: Option<Value>,
    /// Opens the original at its place, if there is anything to open.
    pub open_url: Option<String>,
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
    match &source.extra {
        None => {}
        Some(Value::Object(_))
            if serde_json::to_vec(&source.extra).map_or(0, |v| v.len()) <= MOST_EXTRA => {}
        Some(Value::Object(_)) => return wrong("source.extra is larger than 200 KB"),
        Some(_) => return wrong("source.extra must be an object"),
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
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    let mut at = 8;
    while at + 12 <= png.len() {
        let length = u32::from_be_bytes(png[at..at + 4].try_into().ok()?) as usize;
        let data = png.get(at + 8..at + 8 + length)?;
        let named =
            data.starts_with(NAME) && data.get(NAME.len()..NAME.len() + 2) == Some(&[0, 0][..]);
        if &png[at + 4..at + 8] == b"iTXt" && named {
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

/// A link that opens the original: the file, else the page at its words.
pub fn open_url(
    url: Option<&str>,
    document: Option<&str>,
    anchor: Option<&Anchor>,
) -> Option<String> {
    if let Some(document) = document {
        return Url::parse(document).ok().map(String::from);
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

impl Item {
    /// Where it came from, if the client said anything about it.
    pub fn source(&self) -> Option<Source> {
        fn parse<T: serde::de::DeserializeOwned>(text: &Option<String>) -> Option<T> {
            text.as_deref().and_then(|t| serde_json::from_str(t).ok())
        }
        let anchor: Option<Anchor> = parse(&self.anchor);
        if self.url.is_none() && self.document.is_none() && anchor.is_none() && self.extra.is_none()
        {
            return None;
        }
        Some(Source {
            open_url: open_url(self.url.as_deref(), self.document.as_deref(), anchor.as_ref()),
            url: self.url.clone(),
            document: self.document.clone(),
            page: self.page,
            anchor,
            observed_by: parse(&self.observed_by),
            extra: parse(&self.extra),
        })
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
        let link = open_url(Some("https://example.org/paper"), None, Some(&words));
        assert_eq!(
            link.as_deref(),
            Some("https://example.org/paper#:~:text=the-,attention%20is%20all,-%2C%20you%2Dknow")
        );
        assert_eq!(
            open_url(Some("https://example.org/p"), None, None).as_deref(),
            Some("https://example.org/p")
        );
        let file = open_url(Some("https://x.org"), Some("file:///tmp/a.pdf"), None);
        assert_eq!(file.as_deref(), Some("file:///tmp/a.pdf"));
        assert_eq!(open_url(None, None, None), None);
    }

    #[test]
    fn extra_is_an_object_of_reasonable_size() {
        let mut source = NewSource::new("x");
        source.extra = Some(serde_json::json!({ "zotero": { "DOI": "10.1/x" } }));
        assert!(check(&mut source, Kind::Text).is_ok());
        source.extra = Some(serde_json::json!(["not", "an", "object"]));
        assert!(check(&mut source, Kind::Text).is_err());
        source.extra = Some(serde_json::json!({ "big": "x".repeat(MOST_EXTRA) }));
        assert!(check(&mut source, Kind::Text).is_err());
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
}
