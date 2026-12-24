//! Finds what a question is about: several searches, from strict to loose,
//! merged by how high each ranks an item. No model takes part.

use std::collections::{BTreeMap, HashMap};

use serde_json::{Value, json};

use super::Match;
use super::reading::Reading;
use crate::search::Tally;
use crate::understanding::Conditions;
use crate::{Filter, Library, Result};

/// How many of each search count.
const DEEP: u32 = 24;
/// The usual constant of reciprocal rank fusion: how little the first places
/// weigh more than the next.
const SMOOTH: f64 = 60.0;

/// Counts, so that a model does not have to.
#[derive(Debug, Default, Clone)]
pub struct Counted {
    items: i64,
    by_day: BTreeMap<String, i64>,
    by_kind: BTreeMap<String, i64>,
    by_application: BTreeMap<String, i64>,
}

impl Counted {
    fn new(rows: Vec<Tally>) -> Self {
        let mut all = Counted::default();
        for row in rows {
            let kind = json!(row.kind).as_str().unwrap_or_default().to_owned();
            all.items += row.items;
            *all.by_day.entry(row.day).or_default() += row.items;
            *all.by_kind.entry(kind).or_default() += row.items;
            if let Some(name) = row.application {
                *all.by_application.entry(name).or_default() += row.items;
            }
        }
        all
    }

    pub fn shown(&self) -> Value {
        // The newest days; a library can be years old.
        let days: BTreeMap<_, _> = self.by_day.iter().rev().take(31).collect();
        json!({ "items": self.items, "by_day": days, "by_kind": self.by_kind,
            "by_application": self.by_application })
    }
}

/// English words with any ending, so that "panic" finds "panicked".
pub fn with_endings(wanted: &Conditions) -> Conditions {
    let open = |word: &String| {
        let whole = word.len() > 3 && word.chars().all(|c| c.is_ascii_alphabetic());
        if whole { format!("{word}*") } else { word.clone() }
    };
    let subjects = wanted.subjects.iter().map(|words| words.iter().map(open).collect());
    Conditions { subjects: subjects.collect(), ..wanted.clone() }
}

/// The searches for what is wanted, with how much each says.
fn searches(wanted: &Conditions, typed: &str) -> Vec<(f64, String)> {
    let scope = Conditions { subjects: Vec::new(), color: None, ..wanted.clone() }.query();
    let plain = Conditions { color: None, ..wanted.clone() };
    if wanted.subjects.is_empty() && typed.is_empty() {
        return vec![(1.0, wanted.query())];
    }
    let mut all = vec![(3.0, wanted.query())];
    if wanted.color.is_some() {
        all.push((2.0, plain.query()));
        let color = Conditions { subjects: Vec::new(), ..wanted.clone() };
        all.push((1.0, color.query()));
    }
    if wanted.subjects.len() > 1 {
        all.push((1.0, plain.any_subject().query()));
    }
    if !typed.is_empty() {
        all.push((1.5, format!("({typed}) {scope}")));
    }
    all.retain(|(_, query)| !query.trim().is_empty());
    all
}

fn fuse(lists: Vec<(f64, Vec<Match>)>) -> Vec<Match> {
    let mut all: HashMap<i64, (f64, Match)> = HashMap::new();
    for (weight, list) in lists {
        for (place, found) in list.into_iter().enumerate() {
            let score = weight / (SMOOTH + place as f64);
            let kept = all.entry(found.0.row).or_insert_with(|| (0.0, found));
            kept.0 += score;
        }
    }
    let mut ranked: Vec<(f64, Match)> = all.into_values().collect();
    ranked.sort_by(|a, b| {
        b.0.total_cmp(&a.0).then_with(|| b.1.0.captured_at.cmp(&a.1.0.captured_at))
    });
    ranked.into_iter().map(|(_, found)| found).collect()
}

impl Library {
    async fn look(&self, query: String, limit: u32) -> Result<Vec<Match>> {
        let q = Some(query).filter(|q| !q.is_empty());
        let filter = Filter { q, shared_only: true, ..Filter::default() };
        let page = self.find(&filter, 0, limit).await?;
        Ok(page.hits.into_iter().map(|h| (h.item, h.snippet)).collect())
    }

    pub(super) async fn newest(&self, limit: u32) -> Result<Vec<Match>> {
        self.look(String::new(), limit).await
    }

    /// Everything in the days and of the kind asked about, newest first.
    pub(super) async fn all_of(&self, wanted: &Conditions, limit: u32) -> Result<Vec<Match>> {
        self.look(wanted.query(), limit).await
    }

    /// The best matches first. The days asked about always hold; the kind is
    /// dropped if nothing of it is there.
    pub(super) async fn matches(&self, wanted: &Conditions, typed: &str) -> Result<Vec<Match>> {
        let mut wanted = with_endings(wanted);
        loop {
            let mut lists = Vec::new();
            for (weight, query) in searches(&wanted, typed) {
                lists.push((weight, self.look(query, DEEP).await?));
            }
            let found = fuse(lists);
            if !found.is_empty() || wanted.kind.take().is_none() {
                return Ok(found);
            }
        }
    }

    pub(super) async fn count(&self, reading: &Reading) -> Result<Counted> {
        let wanted = &reading.wanted;
        let kind = wanted.kind.as_ref().and_then(|k| serde_json::from_value(json!(k)).ok());
        let rows = self.tally(kind, wanted.from.as_deref(), wanted.to.as_deref()).await?;
        Ok(Counted::new(rows))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searches_go_from_strict_to_loose() {
        let of = |question: &str| -> Vec<String> {
            let read = Reading::new(question, "2026-12-24");
            searches(&read.wanted, &read.typed).into_iter().map(|(_, q)| q).collect()
        };
        assert_eq!(of("我今天做了什么"), ["from:2026-12-24 to:2026-12-24"]);
        assert_eq!(of("总结一下"), [""]);
        assert_eq!(
            of("昨天电解质的截图"),
            [
                "电解质 kind:image from:2026-12-23 to:2026-12-23",
                "(\"电解\" OR \"解质\") kind:image from:2026-12-23 to:2026-12-23",
            ]
        );
        for query in of("红色的 tokio 报错 截图") {
            assert!(crate::query::parse(&query).is_some(), "{query}");
        }
    }
}
