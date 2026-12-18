//! A DOI's title, authors and year from Crossref's public API, for a work
//! whose page did not say (spec/provenance.md). The answer is untrusted text.

use serde::Deserialize;
use url::Url;

use crate::citation::{Citation, find_doi};
use crate::page::{Failure, Fetcher};

pub(crate) const CROSSREF: &str = "https://api.crossref.org/works/";
const MOST_ANSWER: usize = 2 << 20;

#[derive(Deserialize)]
struct Answer {
    message: Message,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Message {
    #[serde(rename = "DOI")]
    doi: Option<String>,
    title: Vec<String>,
    author: Vec<Author>,
    issued: Option<Issued>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Author {
    given: Option<String>,
    family: Option<String>,
    name: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Issued {
    #[serde(rename = "date-parts")]
    parts: Vec<Vec<Option<i64>>>,
}

/// Reads Crossref's answer for one DOI.
pub(crate) fn read(bytes: &[u8]) -> Option<Citation> {
    let message = serde_json::from_slice::<Answer>(bytes).ok()?.message;
    let tidy = |t: &str| {
        Some(t.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|t| !t.is_empty())
    };
    let authors = message
        .author
        .iter()
        .filter_map(|a| match (&a.family, &a.given, &a.name) {
            (Some(family), Some(given), _) => tidy(&format!("{family}, {given}")),
            (Some(family), None, _) => tidy(family),
            (None, _, Some(name)) => tidy(name),
            _ => None,
        })
        .take(100)
        .collect();
    let year = message.issued.and_then(|i| i.parts.first()?.first().copied().flatten());
    Some(Citation {
        doi: message.doi.as_deref().and_then(find_doi),
        arxiv: None,
        title: message.title.first().and_then(|t| tidy(t)).map(|t| t.chars().take(1000).collect()),
        authors,
        year: year.filter(|y| (1000..3000).contains(y)),
    })
}

/// A DOI in a path: what a URL cannot hold is escaped, the slashes stay.
fn path_of(doi: &str) -> String {
    let mut out = String::new();
    for byte in doi.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/()".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

impl Fetcher {
    /// What Crossref knows of `doi`, or `None` if it does not know it.
    pub(crate) async fn crossref(&self, doi: &str) -> Result<Option<Citation>, Failure> {
        let url = Url::parse(&self.crossref)
            .and_then(|base| base.join(&path_of(doi)))
            .map_err(|e| Failure::Never(e.to_string()))?;
        match self.file(&url, MOST_ANSWER).await {
            Ok((_, bytes)) => Ok(read(&bytes)),
            Err(Failure::Never(_)) => Ok(None),
            Err(later) => Err(later),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossref_gives_title_authors_and_year() {
        let answer = br#"{"status":"ok","message":{"DOI":"10.1021/ACS.CHEMREV.0C00001",
            "title":["  Antifouling\n polymers "],"issued":{"date-parts":[[2020,3,1]]},
            "author":[{"given":"Ana","family":"Lee","sequence":"first"},{"name":"Polymer Consortium"}]}}"#;
        let found = read(answer).unwrap();
        assert_eq!(found.doi.as_deref(), Some("10.1021/acs.chemrev.0c00001"));
        assert_eq!(found.title.as_deref(), Some("Antifouling polymers"));
        assert_eq!(found.authors, ["Lee, Ana", "Polymer Consortium"]);
        assert_eq!(found.year, Some(2020));
        assert_eq!(read(b"<html>"), None);
        let bare = read(br#"{"message":{"issued":{"date-parts":[[null]]}}}"#).unwrap();
        assert_eq!((bare.title, bare.year), (None, None));
    }

    #[test]
    fn a_doi_keeps_its_slashes_in_the_path() {
        assert_eq!(path_of("10.1002/(sici)1097-4636"), "10.1002/(sici)1097-4636");
        assert_eq!(path_of("10.1000/a b#c?"), "10.1000/a%20b%23c%3F");
    }
}
