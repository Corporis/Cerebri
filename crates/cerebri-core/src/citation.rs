//! What a page says about the publication it shows: its DOI or arXiv id, title,
//! authors and year, from its own metadata or its address (spec/provenance.md).
//! Everything here is untrusted text.

use scraper::{Html, Selector};
use url::Url;

const MOST_AUTHORS: usize = 100;
const MOST_TITLE: usize = 1000;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Citation {
    /// Lower case, without `doi:` or a resolver in front.
    pub doi: Option<String>,
    /// Without its version.
    pub arxiv: Option<String>,
    pub title: Option<String>,
    pub authors: Vec<String>,
    pub year: Option<i64>,
}

impl Citation {
    /// Names a publication: a DOI or an arXiv id.
    pub fn names_a_work(&self) -> bool {
        self.doi.is_some() || self.arxiv.is_some()
    }

    /// arXiv gives every preprint a DOI, `10.48550/arXiv.<id>`; the id is
    /// taken from it, so that a page naming one and a library naming the
    /// other find the same work.
    pub fn completed(mut self) -> Self {
        if self.arxiv.is_none() {
            let id = self.doi.as_deref().and_then(|d| d.strip_prefix("10.48550/arxiv."));
            self.arxiv = id.and_then(arxiv_id);
        }
        self
    }
}

/// The first DOI in a text: `10.`, four to nine digits, `/`, then anything up
/// to a space, a quote or an angle bracket, without trailing punctuation.
pub fn find_doi(text: &str) -> Option<String> {
    let text = &percent_decoded(text);
    let mut from = 0;
    while let Some(at) = text[from..].find("10.").map(|i| i + from) {
        from = at + 3;
        let rest = &text[at + 3..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if !(4..=9).contains(&digits) || rest.as_bytes().get(digits) != Some(&b'/') {
            continue;
        }
        let tail = &rest[digits + 1..];
        let end =
            tail.find(|c: char| c.is_whitespace() || "\"'<>".contains(c)).unwrap_or(tail.len());
        let suffix = tail[..end].trim_end_matches(['.', ',', ';', ':', ')', ']', '}']);
        if suffix.is_empty() {
            continue;
        }
        let doi = format!("10.{}/{suffix}", &rest[..digits]);
        return Some(doi.to_lowercase());
    }
    None
}

fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%'
            && let (Some(hi), Some(lo)) =
                (bytes.get(i + 1).and_then(|b| hex(*b)), bytes.get(i + 2).and_then(|b| hex(*b)))
        {
            out.push((hi * 16 + lo) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

/// An arXiv id, new (`2101.00001`) or old (`hep-th/9901001`), without its version.
pub fn arxiv_id(text: &str) -> Option<String> {
    let text = text.trim().trim_start_matches("arXiv:").trim_start_matches("arxiv:");
    let text = text.strip_suffix(".pdf").unwrap_or(text);
    let bare = match text.rfind('v') {
        Some(at)
            if at > 0
                && text[at + 1..].bytes().all(|b| b.is_ascii_digit())
                && at + 1 < text.len() =>
        {
            &text[..at]
        }
        _ => text,
    };
    // Four digits after the month until 2014, five since 2015.
    let new_style = bare.split_once('.').is_some_and(|(month, number)| {
        let digits = |t: &str| t.bytes().all(|b| b.is_ascii_digit());
        let wanted = if month < "1501" { 4 } else { 5 };
        month.len() == 4 && digits(month) && number.len() == wanted && digits(number)
    });
    let old_style = bare.split_once('/').is_some_and(|(field, number)| {
        !field.is_empty()
            && field.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-' || b == b'.')
            && number.len() == 7
            && number.bytes().all(|b| b.is_ascii_digit())
    });
    (new_style || old_style).then(|| bare.to_owned())
}

/// What the address alone says, without fetching anything.
pub fn from_url(url: &Url) -> Citation {
    let mut found = Citation::default();
    let host = url.host_str().unwrap_or("").trim_start_matches("www.");
    let path = url.path();
    if host == "arxiv.org" || host == "export.arxiv.org" {
        for prefix in ["/abs/", "/pdf/", "/html/"] {
            if let Some(rest) = path.strip_prefix(prefix) {
                found.arxiv = arxiv_id(rest.trim_end_matches('/'));
            }
        }
    }
    // doi.org/10..., or a publisher's /doi/10... and /doi/full/10...
    if host == "doi.org" || host == "dx.doi.org" || path.contains("/doi/") {
        found.doi = find_doi(path);
    }
    found.completed()
}

fn tidy(text: &str, most: usize) -> Option<String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!text.is_empty()).then(|| text.chars().take(most).collect())
}

/// The first run of exactly four digits that is a year: `2017/06/12`,
/// `12 June 2017`, `15/07/2021`.
pub(crate) fn year_in(text: &str) -> Option<i64> {
    text.split(|c: char| !c.is_ascii_digit())
        .filter(|run| run.len() == 4)
        .find_map(|run| run.parse().ok().filter(|y| (1000..3000).contains(y)))
}

/// Reads the citation tags that journals, preprint servers and libraries put in
/// a page for Google Scholar and Zotero, then the address.
pub fn read(html: &Html, url: &Url) -> Citation {
    let tags = Selector::parse("meta[content]").expect("the selector is valid");
    let mut pairs: Vec<(String, &str)> = Vec::new();
    for tag in html.select(&tags) {
        let value = tag.value();
        let name = value.attr("name").or_else(|| value.attr("property")).unwrap_or("");
        pairs.push((name.to_ascii_lowercase(), value.attr("content").unwrap_or("")));
    }
    let first = |names: &[&str]| {
        names.iter().find_map(|name| pairs.iter().find(|(n, _)| n == name).map(|(_, c)| *c))
    };
    let all = |name: &str| -> Vec<&str> {
        pairs.iter().filter(|(n, _)| n == name).map(|(_, c)| *c).collect()
    };

    let doi_names =
        ["citation_doi", "prism.doi", "bepress_citation_doi", "dc.identifier", "dc.identifier.doi"];
    let doi = doi_names.iter().flat_map(|name| all(name)).find_map(find_doi);
    let arxiv = first(&["citation_arxiv_id"]).and_then(arxiv_id);
    let title = first(&["citation_title", "dc.title"]).and_then(|t| tidy(t, MOST_TITLE));
    let mut authors: Vec<String> =
        all("citation_author").into_iter().filter_map(|a| tidy(a, 200)).collect();
    if authors.is_empty() {
        authors = all("dc.creator").into_iter().filter_map(|a| tidy(a, 200)).collect();
    }
    authors.truncate(MOST_AUTHORS);
    let dates = [
        "citation_publication_date",
        "citation_date",
        "citation_online_date",
        "prism.publicationdate",
        "dc.date",
    ];
    let year = dates.iter().find_map(|name| first(&[name]).and_then(year_in));

    let address = from_url(url);
    Citation { doi: doi.or(address.doi), arxiv: arxiv.or(address.arxiv), title, authors, year }
        .completed()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(head: &str, url: &str) -> Citation {
        let html = Html::parse_document(&format!("<html><head>{head}</head><body></body></html>"));
        read(&html, &Url::parse(url).unwrap())
    }

    #[test]
    fn dois_are_found_in_text_and_tidied() {
        assert_eq!(
            find_doi("doi:10.1038/S41586-021-03819-2.").as_deref(),
            Some("10.1038/s41586-021-03819-2")
        );
        assert_eq!(
            find_doi("https://doi.org/10.1145/3292500.3330701").as_deref(),
            Some("10.1145/3292500.3330701")
        );
        assert_eq!(
            find_doi("(see 10.1002/anie.202012345)").as_deref(),
            Some("10.1002/anie.202012345")
        );
        assert_eq!(
            find_doi("/doi/10.1021%2Facs.jctc.0c00001").as_deref(),
            Some("10.1021/acs.jctc.0c00001")
        );
        assert_eq!(find_doi("version 10.2 of 10.12/x"), None);
        assert_eq!(find_doi("10.1234/"), None);
    }

    #[test]
    fn arxiv_ids_lose_their_version() {
        assert_eq!(arxiv_id("2101.00001v3").as_deref(), Some("2101.00001"));
        assert_eq!(arxiv_id("arXiv:1706.03762").as_deref(), Some("1706.03762"));
        assert_eq!(arxiv_id("hep-th/9901001v2.pdf").as_deref(), Some("hep-th/9901001"));
        assert_eq!(arxiv_id("math.AG/0601001").as_deref(), Some("math.AG/0601001"));
        assert_eq!(arxiv_id("1706.0376"), None);
        assert_eq!(arxiv_id("0704.0001").as_deref(), Some("0704.0001"));
        assert_eq!(arxiv_id("0704.00001"), None);
        assert_eq!(arxiv_id("v2"), None);
    }

    #[test]
    fn addresses_name_works_without_a_fetch() {
        let url = |u: &str| from_url(&Url::parse(u).unwrap());
        assert_eq!(url("https://arxiv.org/abs/1706.03762v7").arxiv.as_deref(), Some("1706.03762"));
        assert_eq!(url("https://arxiv.org/pdf/1706.03762").arxiv.as_deref(), Some("1706.03762"));
        let acs = url("https://pubs.acs.org/doi/full/10.1021/acs.jctc.0c00001");
        assert_eq!(acs.doi.as_deref(), Some("10.1021/acs.jctc.0c00001"));
        assert_eq!(
            url("https://doi.org/10.1038/nature14539").doi.as_deref(),
            Some("10.1038/nature14539")
        );
        assert!(!url("https://example.org/blog/10.1234/x").names_a_work());
    }

    #[test]
    fn years_are_found_in_any_date() {
        assert_eq!(year_in("2017/06/12"), Some(2017));
        assert_eq!(year_in("12 June 2017"), Some(2017));
        assert_eq!(year_in("15/07/2021"), Some(2021));
        assert_eq!(year_in("Spring 12345"), None);
        assert_eq!(year_in("n.d."), None);
    }

    #[test]
    fn an_arxiv_doi_names_the_preprint() {
        let found =
            Citation { doi: Some("10.48550/arxiv.1706.03762".into()), ..Citation::default() };
        assert_eq!(found.completed().arxiv.as_deref(), Some("1706.03762"));
        let doi = from_url(&Url::parse("https://doi.org/10.48550/arXiv.1706.03762").unwrap());
        assert_eq!(doi.arxiv.as_deref(), Some("1706.03762"));
    }

    #[test]
    fn a_journal_page_gives_its_citation() {
        let found = page(
            r#"<meta name="citation_title" content="  Highly accurate
                 protein structure prediction ">
               <meta name="citation_author" content="Jumper, John">
               <meta name="citation_author" content="Evans, Richard">
               <meta name="citation_publication_date" content="2021/07/15">
               <meta name="citation_doi" content="doi:10.1038/s41586-021-03819-2">"#,
            "https://www.nature.com/articles/s41586-021-03819-2",
        );
        assert_eq!(found.doi.as_deref(), Some("10.1038/s41586-021-03819-2"));
        assert_eq!(found.title.as_deref(), Some("Highly accurate protein structure prediction"));
        assert_eq!(found.authors, ["Jumper, John", "Evans, Richard"]);
        assert_eq!(found.year, Some(2021));
    }

    #[test]
    fn dublin_core_and_preprints_count_too() {
        let found = page(
            r#"<meta name="DC.Identifier" content="urn:isbn:123">
               <meta name="DC.Identifier" content="https://doi.org/10.48550/arXiv.1706.03762">
               <meta name="DC.Creator" content="Vaswani, Ashish">
               <meta name="citation_arxiv_id" content="1706.03762v5">"#,
            "https://example.org/paper",
        );
        assert_eq!(found.doi.as_deref(), Some("10.48550/arxiv.1706.03762"));
        assert_eq!(found.arxiv.as_deref(), Some("1706.03762"));
        assert_eq!(found.authors, ["Vaswani, Ashish"]);
        let blog =
            page(r#"<meta name="description" content="10.1234/abcd">"#, "https://example.org/");
        assert_eq!(blog, Citation::default());
    }
}
