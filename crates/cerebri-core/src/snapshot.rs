//! Keeps a page as one HTML file with its pictures, fonts and styles inside.
//! Scripts, frames and forms are left out. What a page builds with scripts is
//! therefore missing; a SingleFile upload keeps that.

use std::collections::{HashMap, HashSet};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use scraper::{Html, Node};
use sha2::{Digest, Sha256};
use sqlx::SqliteConnection;
use time::OffsetDateTime;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tokio::time::Instant;
use url::Url;

use crate::page::{Failure, Fetcher};
use crate::{Library, Result, hex, rfc3339, write_private};

const MOST_FILES: usize = 400;
const MOST_BYTES: usize = 40 << 20;
const ONE_FILE: usize = 10 << 20;
const PATIENCE: Duration = Duration::from_secs(60);

/// Everything fetched for one page. What did not arrive is simply not shown.
struct Parts {
    fetcher: Fetcher,
    until: Instant,
    left: usize,
    tried: HashSet<Url>,
    got: HashMap<Url, (String, Vec<u8>)>,
}

/// An address inside a style sheet: where it stands and what it says.
struct Reference {
    from: usize,
    to: usize,
    url: String,
    import: bool,
}

fn references(css: &str) -> Vec<Reference> {
    let lower = css.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut at = 0;
    while at < css.len() {
        let next = ["/*", "url(", "@import"]
            .iter()
            .filter_map(|word| lower[at..].find(word).map(|i| (at + i, *word)))
            .min();
        let Some((from, word)) = next else { break };
        at = from + word.len();
        if word == "/*" {
            at = lower[at..].find("*/").map_or(css.len(), |i| at + i + 2);
            continue;
        }
        let rest = &css[at..];
        let space = rest.len() - rest.trim_start().len();
        let mut start = at + space;
        let import =
            word == "@import" || css[..from].trim_end().to_ascii_lowercase().ends_with("@import");
        if word == "@import" && !css[start..].starts_with(['"', '\'']) {
            // The url( that follows is found on its own.
            continue;
        }
        let quote = css[start..].chars().next().filter(|c| matches!(c, '"' | '\''));
        start += usize::from(quote.is_some());
        let Some(length) = css[start..].find(quote.unwrap_or(')')) else { break };
        let url = css[start..start + length].trim().to_owned();
        let mut to = start + length + usize::from(quote.is_some());
        if word == "url(" {
            to = css[to..].find(')').map_or(css.len(), |i| to + i + 1);
        }
        let from = if word == "url(" { from } else { at + space };
        at = to;
        out.push(Reference { from, to, url, import });
    }
    out
}

fn data_url(kind: &str, bytes: &[u8]) -> String {
    // Out of a header, so only what a type can hold.
    let kind: String =
        kind.chars().filter(|c| c.is_ascii_alphanumeric() || "/+-.".contains(*c)).collect();
    format!("data:{kind};base64,{}", STANDARD.encode(bytes))
}

impl Parts {
    async fn fetch(&mut self, urls: Vec<Url>) {
        let gate = Arc::new(Semaphore::new(8));
        let mut running = JoinSet::new();
        for url in urls {
            if self.tried.len() >= MOST_FILES || !self.tried.insert(url.clone()) {
                continue;
            }
            let (fetcher, gate) = (self.fetcher.clone(), gate.clone());
            running.spawn(async move {
                let _turn = gate.acquire_owned().await.ok()?;
                let (kind, bytes) = fetcher.file(&url, ONE_FILE).await.ok()?;
                Some((url, kind, bytes))
            });
        }
        while let Ok(Some(done)) = tokio::time::timeout_at(self.until, running.join_next()).await {
            let Ok(Some((url, kind, bytes))) = done else { continue };
            if bytes.len() <= self.left {
                self.left -= bytes.len();
                self.got.insert(url, (kind, bytes));
            }
        }
    }

    fn shown(&self, url: &Url) -> Option<String> {
        let (kind, bytes) = self.got.get(url)?;
        let fits = [
            "image/",
            "font/",
            "application/font",
            "application/x-font",
            "application/octet-stream",
            "application/vnd.ms-fontobject",
        ];
        fits.iter().any(|f| kind.starts_with(f)).then(|| data_url(kind, bytes))
    }

    /// The style sheet with everything it points to inside.
    fn css<'a>(
        &'a mut self,
        css: String,
        base: Url,
        depth: usize,
    ) -> Pin<Box<dyn Future<Output = String> + Send + 'a>> {
        Box::pin(async move {
            let found = references(&css);
            let address = |r: &Reference| {
                let given = !r.url.is_empty() && !r.url.starts_with(['#']);
                given
                    .then(|| base.join(&r.url).ok())
                    .flatten()
                    .filter(|u| u.scheme().starts_with("http"))
            };
            self.fetch(found.iter().filter_map(address).collect()).await;
            let mut out = String::with_capacity(css.len());
            let mut at = 0;
            for r in &found {
                out.push_str(&css[at..r.from]);
                at = r.to;
                if r.url.starts_with('#') || r.url.starts_with("data:") {
                    out.push_str(&css[r.from..r.to]);
                    continue;
                }
                let new = match address(r) {
                    Some(url) if r.import => match self.got.get(&url).cloned() {
                        Some((_, bytes)) if depth < 4 => {
                            let inner = String::from_utf8_lossy(&bytes).into_owned();
                            let inner = self.css(inner, url, depth + 1).await;
                            data_url("text/css", inner.as_bytes())
                        }
                        _ => "data:text/css,".into(),
                    },
                    Some(url) => self.shown(&url).unwrap_or_else(|| "data:,".into()),
                    None => "data:,".into(),
                };
                out.push_str(&format!("url(\"{new}\")"));
            }
            out.push_str(&css[at..]);
            out
        })
    }
}

/// The picture an `img` would show: what it names, or what it loads later.
fn picture_of(element: &scraper::node::Element) -> Option<String> {
    let largest = |set: &str| {
        let mut all: Vec<(f64, &str)> = set
            .split(", ")
            .filter_map(|part| {
                let mut words = part.split_whitespace();
                let url = words.next()?.trim_end_matches(',');
                let size = words.next().and_then(|s| s.trim_end_matches(['w', 'x']).parse().ok());
                Some((size.unwrap_or(1.0), url))
            })
            // Larger ones are for walls.
            .filter(|(size, _)| *size <= 2000.0)
            .collect();
        all.sort_by(|a, b| a.0.total_cmp(&b.0));
        all.pop().map(|(_, url)| url.to_owned())
    };
    let real = |name: &str| {
        element
            .attr(name)
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.starts_with("data:"))
            .map(str::to_owned)
    };
    real("data-src")
        .or_else(|| element.attr("srcset").or(element.attr("data-srcset")).and_then(largest))
        .or_else(|| real("src"))
        .or_else(|| element.attr("src").map(str::to_owned))
}

const DROP: [&str; 13] = [
    "script", "noscript", "template", "iframe", "frame", "frameset", "object", "embed", "applet",
    "base", "source", "track", "portal",
];
const VOID: [&str; 9] = ["area", "br", "col", "hr", "img", "input", "link", "meta", "wbr"];

fn escape(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
}

/// What `write` needs: the pictures, and the style sheets by their node.
struct Inside<'a> {
    parts: &'a Parts,
    base: &'a Url,
    sheets: HashMap<ego_tree::NodeId, String>,
    inline: HashMap<ego_tree::NodeId, String>,
}

fn write(html: &Html, inside: &Inside) -> String {
    enum Step<'a> {
        Open(ego_tree::NodeRef<'a, Node>),
        Close(&'a str),
    }
    let mut out = String::from("<!DOCTYPE html>");
    let mut stack = vec![Step::Open(html.tree.root())];
    while let Some(step) = stack.pop() {
        let node = match step {
            Step::Close(name) => {
                out.push_str(&format!("</{name}>"));
                continue;
            }
            Step::Open(node) => node,
        };
        match node.value() {
            Node::Text(text) => escape(text, &mut out),
            Node::Element(element) => {
                let name = element.name();
                if let Some(css) = inside.sheets.get(&node.id()) {
                    out.push_str("<style");
                    if let Some(media) = element.attr("media") {
                        out.push_str(" media=\"");
                        escape(media, &mut out);
                        out.push('"');
                    }
                    out.push('>');
                    // Nothing in a style sheet may end it early.
                    out.push_str(&css.replace("</", "<\\/"));
                    out.push_str("</style>");
                    continue;
                }
                let plain = name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
                let dead = name == "link"
                    || name == "style"
                    || (name == "meta"
                        && element.attr("charset").is_none()
                        && element.attr("name") != Some("viewport"));
                if !plain || dead || DROP.contains(&name) {
                    continue;
                }
                out.push('<');
                out.push_str(name);
                for (key, value) in element.attrs() {
                    let value = match key {
                        "style" => {
                            inside.inline.get(&node.id()).cloned().unwrap_or(value.to_owned())
                        }
                        "href" if name == "a" || name == "area" => {
                            if value.starts_with('#') {
                                value.to_owned()
                            } else {
                                let url = inside.base.join(value).ok();
                                let Some(url) = url
                                    .filter(|u| matches!(u.scheme(), "http" | "https" | "mailto"))
                                else {
                                    continue;
                                };
                                out.push_str(" target=\"_blank\" rel=\"noreferrer noopener\"");
                                url.to_string()
                            }
                        }
                        // Inside SVG these point to a part of the same file.
                        "href" | "xlink:href" if value.starts_with('#') => value.to_owned(),
                        "poster" => {
                            let url = inside.base.join(value).ok();
                            let Some(url) = url.and_then(|u| inside.parts.shown(&u)) else {
                                continue;
                            };
                            url
                        }
                        "src" | "srcset" | "href" | "xlink:href" | "target" | "rel" | "action"
                        | "formaction" | "integrity" | "nonce" | "ping" | "background"
                        | "data-src" | "data-srcset" | "loading" | "srcdoc" | "autofocus"
                        | "http-equiv" => continue,
                        _ if key.starts_with("on") => continue,
                        _ if !key
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-_:.".contains(&b)) =>
                        {
                            continue;
                        }
                        _ => value.to_owned(),
                    };
                    out.push_str(&format!(" {key}=\""));
                    escape(&value, &mut out);
                    out.push('"');
                }
                if name == "img"
                    && let Some(source) = picture_of(element)
                {
                    let shown = if source.starts_with("data:image/") {
                        Some(source)
                    } else {
                        inside.base.join(&source).ok().and_then(|u| inside.parts.shown(&u))
                    };
                    if let Some(shown) = shown {
                        out.push_str(" src=\"");
                        escape(&shown, &mut out);
                        out.push('"');
                    }
                }
                out.push('>');
                if name == "head" {
                    out.push_str("<meta charset=\"utf-8\">");
                }
                if !VOID.contains(&name) {
                    stack.push(Step::Close(name));
                    let children: Vec<_> = node.children().map(Step::Open).collect();
                    stack.extend(children.into_iter().rev());
                }
            }
            Node::Document | Node::Fragment => {
                let children: Vec<_> = node.children().map(Step::Open).collect();
                stack.extend(children.into_iter().rev());
            }
            _ => {}
        }
    }
    out
}

/// What has to be fetched, read out first: the parsed page cannot wait
/// across a fetch.
struct Plan {
    pictures: Vec<Url>,
    linked: Vec<(ego_tree::NodeId, Url)>,
    written: Vec<(ego_tree::NodeId, String)>,
    inline: Vec<(ego_tree::NodeId, String)>,
    base: Url,
}

fn plan(html: &Html, url: &Url) -> Plan {
    let elements = || html.tree.nodes().filter_map(|n| Some((n, n.value().as_element()?)));
    let base = elements()
        .find(|(_, e)| e.name() == "base")
        .and_then(|(_, e)| url.join(e.attr("href")?).ok())
        .unwrap_or_else(|| url.clone());
    let mut plan = Plan { pictures: vec![], linked: vec![], written: vec![], inline: vec![], base };
    for (node, element) in elements() {
        let address =
            |text: &str| plan.base.join(text).ok().filter(|u| u.scheme().starts_with("http"));
        match element.name() {
            "img" => plan.pictures.extend(picture_of(element).and_then(|s| address(&s))),
            "video" => plan.pictures.extend(element.attr("poster").and_then(address)),
            "style" => {
                let css: String = node
                    .children()
                    .filter_map(|c| c.value().as_text().map(|t| t.to_string()))
                    .collect();
                plan.written.push((node.id(), css));
            }
            "link" => {
                let rel = element.attr("rel").unwrap_or("").to_ascii_lowercase();
                let words: Vec<&str> = rel.split_whitespace().collect();
                if words.contains(&"stylesheet")
                    && !words.contains(&"alternate")
                    && let Some(url) = element.attr("href").and_then(address)
                {
                    plan.linked.push((node.id(), url));
                }
            }
            _ => {}
        }
        if let Some(style) = element.attr("style").filter(|s| s.contains("url(")) {
            plan.inline.push((node.id(), style.to_owned()));
        }
    }
    plan
}

pub(crate) async fn take(fetcher: &Fetcher, url: &Url) -> std::result::Result<String, Failure> {
    let (url, source) = fetcher.html(url).await?;
    let Plan { pictures, linked, written, inline, base } = {
        let html = Html::parse_document(&source);
        plan(&html, &url)
    };
    let mut parts = Parts {
        fetcher: fetcher.clone(),
        until: Instant::now() + PATIENCE,
        left: MOST_BYTES,
        tried: HashSet::new(),
        got: HashMap::new(),
    };
    // Styles first: without them the rest is hard to read.
    parts.fetch(linked.iter().map(|(_, url)| url.clone()).collect()).await;
    let mut sheets = HashMap::new();
    for (node, url) in linked {
        if let Some((_, bytes)) = parts.got.get(&url) {
            let css = String::from_utf8_lossy(bytes).into_owned();
            sheets.insert(node, parts.css(css, url, 0).await);
        }
    }
    for (node, css) in written {
        sheets.insert(node, parts.css(css, base.clone(), 0).await);
    }
    let mut styles = HashMap::new();
    for (node, css) in inline {
        styles.insert(node, parts.css(css, base.clone(), 4).await);
    }
    parts.fetch(pictures).await;
    let made = tokio::task::spawn_blocking(move || {
        // Parsing the same text again gives the same nodes.
        let html = Html::parse_document(&source);
        write(&html, &Inside { parts: &parts, base: &base, sheets, inline: styles })
    });
    made.await.map_err(|_| Failure::Never("The page could not be kept.".into()))
}

impl Library {
    pub(crate) async fn keep_snapshot(
        &self,
        db: &mut SqliteConnection,
        item: i64,
        uid: &str,
        html: &[u8],
        given: bool,
    ) -> Result<()> {
        let path = self.snapshot_path(uid);
        let fresh = path.with_extension("new");
        write_private(&fresh, html)?;
        std::fs::rename(&fresh, &path)?;
        sqlx::query(
            "INSERT OR REPLACE INTO snapshots (item_id, sha256, bytes, saved_at, given)
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(item)
        .bind(hex(&Sha256::digest(html)))
        .bind(html.len() as i64)
        .bind(rfc3339(OffsetDateTime::now_utc()))
        .bind(given)
        .execute(db)
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_in_a_style_sheet_are_found() {
        let css = "/* url(no) */ @import 'a.css' print; @import url(\"b.css\");
            a { background: url( c.png ) } b { src: URL('d\\'x.woff') } i { mask: url(#m) }";
        let found = references(css);
        let seen: Vec<(&str, bool)> = found.iter().map(|r| (&*r.url, r.import)).collect();
        assert_eq!(seen[..3], [("a.css", true), ("b.css", true), ("c.png", false)]);
        assert_eq!(&css[found[0].from..found[0].to], "'a.css'");
        assert_eq!(&css[found[2].from..found[2].to], "url( c.png )");
        assert!(references("url(").is_empty() && references("@import \"x").is_empty());
    }
}
