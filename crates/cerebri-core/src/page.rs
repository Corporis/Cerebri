//! Fetches a saved link and reads its title and text. Never runs its scripts.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::{Client, Response, StatusCode, redirect};
use scraper::{ElementRef, Html, Node, Selector};
use url::{Host, Url};

use crate::citation::{self, Citation};

const MAX_PAGE: usize = 10 << 20;
const MAX_IMAGE: usize = 20 << 20;
pub(crate) const MAX_TEXT: usize = 1_000_000;

#[derive(Debug, PartialEq)]
pub enum Failure {
    /// May work later.
    Later(String),
    /// Will not work by trying again.
    Never(String),
}

#[derive(Debug, Default, PartialEq)]
pub struct Page {
    pub final_url: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub site: Option<String>,
    pub image: Option<Url>,
    pub text: String,
    /// The publication it shows, if it says.
    pub citation: Citation,
}

/// Saved links come from anywhere, so they must not reach into the user's
/// own network. Names are checked after they are resolved, for every connection.
fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(a) => is_public_v4(a),
        IpAddr::V6(a) => match embedded_v4(a) {
            Some(inner) => is_public_v4(inner),
            // Global unicast, without the documentation range.
            None => a.segments()[0] & 0xe000 == 0x2000 && a.segments()[..2] != [0x2001, 0xdb8],
        },
    }
}

fn is_public_v4(a: Ipv4Addr) -> bool {
    let [x, y, z, _] = a.octets();
    !(a.is_private()
        || a.is_loopback()
        || a.is_link_local()
        || a.is_broadcast()
        || a.is_documentation()
        || x == 0
        || x >= 224
        || (x == 100 && (64..128).contains(&y))
        || (x == 192 && y == 0 && z == 0)
        || (x == 198 && (y == 18 || y == 19)))
}

/// IPv4 addresses can hide in IPv6 ones: mapped, NAT64 and 6to4.
fn embedded_v4(a: Ipv6Addr) -> Option<Ipv4Addr> {
    let s = a.segments();
    let join = |hi: u16, lo: u16| Ipv4Addr::from(u32::from(hi) << 16 | u32::from(lo));
    match s {
        [0x64, 0xff9b, ..] => Some(join(s[6], s[7])),
        [0x2002, ..] => Some(join(s[1], s[2])),
        _ => a.to_ipv4_mapped(),
    }
}

struct PublicOnly;

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let found = tokio::net::lookup_host((name.as_str(), 0)).await?;
            let public: Vec<SocketAddr> = found.filter(|a| is_public(a.ip())).collect();
            if public.is_empty() {
                return Err("the address is not on the public internet".into());
            }
            Ok(Box::new(public.into_iter()) as Addrs)
        })
    }
}

fn allowed(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && match url.host() {
            // An address written as a number is never resolved, so check it here.
            Some(Host::Ipv4(a)) => is_public(a.into()),
            Some(Host::Ipv6(a)) => is_public(a.into()),
            Some(Host::Domain(_)) => true,
            None => false,
        }
}

#[derive(Clone)]
pub struct Fetcher {
    client: Client,
    private: bool,
    /// Where DOIs are looked up (crossref.rs).
    pub(crate) crossref: String,
}

impl Fetcher {
    pub fn new() -> Self {
        let client = Self::builder()
            .dns_resolver(Arc::new(PublicOnly))
            .redirect(redirect::Policy::custom(|attempt| {
                if attempt.previous().len() > 5 {
                    attempt.error("too many redirects")
                } else if !allowed(attempt.url()) {
                    attempt.error("a redirect left the public internet")
                } else {
                    attempt.follow()
                }
            }))
            .build()
            .expect("the HTTP client starts");
        Fetcher { client, private: false, crossref: crate::crossref::CROSSREF.into() }
    }

    /// Reaches private addresses too. For tests with a server on this machine.
    pub fn unguarded() -> Self {
        let client = Self::builder().build().expect("the HTTP client starts");
        Fetcher { client, private: true, crossref: crate::crossref::CROSSREF.into() }
    }

    /// Crossref somewhere else, such as a server in a test.
    pub fn with_crossref(mut self, base: &str) -> Self {
        self.crossref = base.into();
        self
    }

    fn builder() -> reqwest::ClientBuilder {
        Client::builder()
            // A proxy would resolve names itself, out of reach of the check.
            .no_proxy()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .user_agent("Mozilla/5.0 (compatible; Cerebri)")
    }

    async fn get(&self, url: &Url, limit: usize) -> Result<(Response, Vec<u8>), Failure> {
        if !self.private && !allowed(url) {
            return Err(Failure::Never("Only pages on the public internet are fetched.".into()));
        }
        let mut response = self.client.get(url.clone()).send().await.map_err(explain)?;
        match response.status() {
            s if s.is_success() => {}
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                return Err(Failure::Never("The page asked for a login or refused.".into()));
            }
            s if s.is_server_error() || s == StatusCode::TOO_MANY_REQUESTS => {
                return Err(Failure::Later(format!("The site answered {s}.")));
            }
            s => return Err(Failure::Never(format!("The site answered {s}."))),
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(explain)? {
            body.extend_from_slice(&chunk);
            if body.len() > limit {
                return Err(Failure::Never("The page is too large.".into()));
            }
        }
        Ok((response, body))
    }

    /// The body as text, with its type and where it was found in the end.
    async fn text(&self, url: &Url) -> Result<(Url, String, String), Failure> {
        let (response, body) = self.get(url, MAX_PAGE).await?;
        let kind = content_type(&response).unwrap_or("text/html".into());
        let source = decode(&body, &kind);
        Ok((response.url().clone(), kind, source))
    }

    pub async fn page(&self, url: &Url) -> Result<Page, Failure> {
        let (url, kind, source) = self.text(url).await?;
        if kind.starts_with("text/plain") {
            return Ok(Page {
                final_url: url.to_string(),
                text: cut(source, MAX_TEXT),
                citation: citation::from_url(&url),
                ..Page::default()
            });
        }
        if !kind.contains("html") {
            return Err(Failure::Never("This is not a web page.".into()));
        }
        Ok(read(&source, &url))
    }

    pub(crate) async fn html(&self, url: &Url) -> Result<(Url, String), Failure> {
        let (url, kind, source) = self.text(url).await?;
        if !kind.contains("html") {
            return Err(Failure::Never("This is not a web page.".into()));
        }
        Ok((url, source))
    }

    pub(crate) async fn file(&self, url: &Url, limit: usize) -> Result<(String, Vec<u8>), Failure> {
        let (response, body) = self.get(url, limit).await?;
        let kind = content_type(&response).unwrap_or_default();
        let guessed = crate::picture::media_type(&body).map(str::to_owned);
        Ok((if kind.is_empty() { guessed.unwrap_or_default() } else { kind }, body))
    }

    pub async fn image(&self, url: &Url) -> Result<Vec<u8>, Failure> {
        Ok(self.get(url, MAX_IMAGE).await?.1)
    }
}

impl Default for Fetcher {
    fn default() -> Self {
        Self::new()
    }
}

fn content_type(response: &Response) -> Option<String> {
    Some(response.headers().get("content-type")?.to_str().ok()?.to_ascii_lowercase())
}

fn explain(error: reqwest::Error) -> Failure {
    // The cause at the bottom is the useful one.
    let mut cause: &dyn std::error::Error = &error;
    while let Some(next) = cause.source() {
        cause = next;
    }
    let text = cause.to_string();
    if text.contains("public internet") || text.contains("redirect") {
        Failure::Never(format!("Not fetched: {text}."))
    } else if error.is_timeout() {
        Failure::Later("The site took too long.".into())
    } else {
        Failure::Later(format!("The site could not be reached: {text}."))
    }
}

/// Many Chinese pages are in GBK and say so only in their own head.
fn decode(body: &[u8], header: &str) -> String {
    let label = |source: &str| {
        let after = source.split_once("charset=")?.1.trim_start_matches(['"', '\'']);
        let end = after.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'));
        encoding_rs::Encoding::for_label(&after.as_bytes()[..end.unwrap_or(after.len())])
    };
    let head = String::from_utf8_lossy(&body[..body.len().min(4096)]).to_ascii_lowercase();
    let encoding = label(header).or_else(|| label(&head)).unwrap_or(encoding_rs::UTF_8);
    encoding.decode(body).0.into_owned()
}

pub(crate) fn cut(mut text: String, limit: usize) -> String {
    if text.len() > limit {
        text.truncate(text.floor_char_boundary(limit));
    }
    text
}

/// Reads a page. Everything it returns is untrusted text.
pub fn read(source: &str, url: &Url) -> Page {
    let html = Html::parse_document(source);
    let select = |css: &str| Selector::parse(css).expect("the selector is valid");
    let tidy = |text: String| {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        (!text.is_empty()).then(|| cut(text, 2000))
    };
    let meta = |names: &[&str]| {
        names.iter().find_map(|name| {
            let css = select(&format!("meta[property=\"{name}\"], meta[name=\"{name}\"]"));
            html.select(&css).find_map(|m| tidy(m.value().attr("content")?.to_owned()))
        })
    };
    let title = meta(&["og:title", "twitter:title"]).or_else(|| {
        html.select(&select("head > title, title")).find_map(|t| tidy(t.text().collect()))
    });
    let main = ["article", "main", "[role=main]", "body"].iter().find_map(|css| {
        let mut found: Vec<String> = html
            .select(&select(css))
            .map(|element| {
                let mut out = String::new();
                collect(element, &mut out);
                lines(&out)
            })
            .collect();
        found.sort_by_key(String::len);
        // A list of teasers has many short articles; then the whole page is better.
        found.pop().filter(|text| *css == "body" || text.chars().count() > 200)
    });
    Page {
        final_url: url.to_string(),
        title,
        description: meta(&["og:description", "description", "twitter:description"]),
        site: meta(&["og:site_name"])
            .or_else(|| url.host_str().map(|h| h.trim_start_matches("www.").to_owned())),
        image: meta(&["og:image", "twitter:image"]).and_then(|src| url.join(&src).ok()),
        text: cut(main.unwrap_or_default(), MAX_TEXT),
        citation: citation::read(&html, url),
    }
}

const SKIP: [&str; 14] = [
    "script", "style", "noscript", "template", "svg", "nav", "header", "footer", "aside", "form",
    "button", "iframe", "select", "dialog",
];
const INLINE: [&str; 14] = [
    "a", "b", "i", "em", "strong", "span", "code", "small", "sub", "sup", "mark", "u", "abbr",
    "time",
];

fn collect(element: ElementRef, out: &mut String) {
    // A stack and not recursion: a hostile page can nest without end.
    enum Step<'a> {
        Open(ElementRef<'a>),
        Text(&'a str),
        Break,
    }
    let mut stack = vec![Step::Open(element)];
    while let Some(step) = stack.pop() {
        match step {
            Step::Break => out.push('\n'),
            Step::Text(text) => out.push_str(text),
            Step::Open(element) => {
                let name = element.value().name();
                // An article's own header holds its title, so only skip page-level ones.
                if SKIP.contains(&name) && !(name == "header" && inside_article(element)) {
                    continue;
                }
                let block = !INLINE.contains(&name);
                if block {
                    out.push('\n');
                    stack.push(Step::Break);
                }
                let children: Vec<Step> = element
                    .children()
                    .filter_map(|child| match child.value() {
                        Node::Text(text) => Some(Step::Text(text)),
                        Node::Element(_) => ElementRef::wrap(child).map(Step::Open),
                        _ => None,
                    })
                    .collect();
                stack.extend(children.into_iter().rev());
            }
        }
    }
}

fn inside_article(element: ElementRef) -> bool {
    element.ancestors().filter_map(ElementRef::wrap).any(|a| a.value().name() == "article")
}

fn lines(text: &str) -> String {
    text.lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_addresses_are_allowed() {
        for bad in [
            "http://127.0.0.1/",
            "http://2130706433/",
            "http://0x7f.1/",
            "http://10.0.0.8/",
            "http://192.168.1.1/",
            "http://169.254.169.254/latest/meta-data",
            "http://100.64.0.1/",
            "http://[::1]/",
            "http://[fd00::1]/",
            "http://[fe80::1]/",
            "http://[::ffff:10.0.0.1]/",
            "http://[64:ff9b::7f00:1]/",
            "http://[2002:7f00:1::]/",
            "http://0.0.0.0/",
            "file:///etc/passwd",
            "ftp://example.com/",
        ] {
            assert!(!allowed(&Url::parse(bad).unwrap()), "{bad}");
        }
        for good in ["https://example.com/", "http://1.1.1.1/", "http://[2606:4700::1111]/"] {
            assert!(allowed(&Url::parse(good).unwrap()), "{good}");
        }
    }

    #[tokio::test]
    async fn names_that_lead_home_are_refused() {
        let url = Url::parse("http://localhost:9/").unwrap();
        let failure = Fetcher::new().page(&url).await.unwrap_err();
        assert!(
            matches!(failure, Failure::Never(ref why) if why.contains("public internet")),
            "{failure:?}"
        );
    }

    #[test]
    fn reads_title_and_main_text() {
        let long = "The atlas is rebuilt. ".repeat(12);
        let html = format!(
            "<html><head><title> Site | Page </title><meta property='og:title' content='Render text'>
             <meta name=description content='How &amp; why'><meta property='og:image' content='/a.png'></head>
             <body><nav>Menu</nav><article><header><h1>Render</h1></header><p>{long}</p>
             <script>alert(1)</script><p>启动<b>时间</b></p></article><footer>Legal</footer></body></html>"
        );
        let page = read(&html, &Url::parse("https://www.example.com/x/y").unwrap());
        assert_eq!(page.title.as_deref(), Some("Render text"));
        assert_eq!(page.description.as_deref(), Some("How & why"));
        assert_eq!(page.site.as_deref(), Some("example.com"));
        assert_eq!(page.image.unwrap().as_str(), "https://www.example.com/a.png");
        assert!(page.text.starts_with("Render\nThe atlas") && page.text.ends_with("启动时间"));
        assert!(!page.text.contains("alert") && !page.text.contains("Menu"));
    }

    #[test]
    fn old_chinese_pages_are_decoded() {
        let (body, _, _) = encoding_rs::GBK.encode("<meta charset=gbk><title>全文检索</title>");
        let page = read(&decode(&body, "text/html"), &Url::parse("https://a.cn/").unwrap());
        assert_eq!(page.title.as_deref(), Some("全文检索"));
    }
}
