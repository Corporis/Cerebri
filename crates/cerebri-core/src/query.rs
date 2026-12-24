//! What can be typed in the search field.
//!
//! Words are joined by "and". `OR`, `NOT` or `-`, brackets and "a phrase" work,
//! and so do filters: `kind:image tag:rust from:2026-12 to:2026-12-16
//! color:#1e90ff type:ui app:oculi`. `panic*` also finds "panicked". Anything that
//! does not fit is taken as words,
//! so there is no such thing as a wrong query.

use sqlx::{QueryBuilder, Sqlite};

use crate::Kind;
use crate::picture::{Lab, parse_hex};
use crate::text::{Query, Term};

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Words(Vec<Term>),
    Kind(Kind),
    Tag(String),
    From(String),
    To(String),
    Color([u8; 3]),
    ContentType(String),
    App(String),
    All(Vec<Node>),
    Any(Vec<Node>),
    Not(Box<Node>),
}

#[derive(Debug, Clone, PartialEq)]
enum Piece {
    Open,
    Close,
    Or,
    Not,
    And,
    /// Plain words, or what was in quotes.
    Text(String, bool),
    Filter(String, String),
}

const FILTERS: [&str; 7] = ["kind", "tag", "from", "to", "color", "type", "app"];

fn pieces(source: &str) -> Vec<Piece> {
    let chars: Vec<char> = source.chars().collect();
    let mut out = Vec::new();
    let mut depth = 0;
    let mut i = 0;
    // Reads to the next space or, in quotes, to the closing quote.
    let value = |mut i: usize, depth: i32| -> (String, usize, bool) {
        if chars.get(i) == Some(&'"') {
            let text: String = chars[i + 1..].iter().take_while(|c| **c != '"').collect();
            return (text.clone(), (i + 2 + text.chars().count()).min(chars.len()), true);
        }
        let mut text = String::new();
        while i < chars.len() && !chars[i].is_whitespace() && !(chars[i] == ')' && depth > 0) {
            text.push(chars[i]);
            i += 1;
        }
        (text, i, false)
    };
    while i < chars.len() {
        match chars[i] {
            c if c.is_whitespace() => i += 1,
            '(' => {
                depth += 1;
                i += 1;
                out.push(Piece::Open);
            }
            ')' if depth > 0 => {
                depth -= 1;
                i += 1;
                out.push(Piece::Close);
            }
            '-' if chars.get(i + 1).is_some_and(|c| !c.is_whitespace() && *c != '-') => {
                i += 1;
                out.push(Piece::Not);
            }
            _ => {
                let (text, end, quoted) = value(i, depth);
                if !quoted {
                    match text.as_str() {
                        "OR" | "|" => out.push(Piece::Or),
                        "AND" => out.push(Piece::And),
                        "NOT" => out.push(Piece::Not),
                        _ => {
                            let filter = text.split_once(':').filter(|(name, _)| {
                                FILTERS.iter().any(|f| f.eq_ignore_ascii_case(name))
                            });
                            if let Some((name, _)) = filter {
                                let (given, end, _) = value(i + name.chars().count() + 1, depth);
                                i = end.max(i + 1);
                                out.push(Piece::Filter(name.to_ascii_lowercase(), given));
                                continue;
                            }
                            out.push(Piece::Text(text, false));
                        }
                    }
                } else {
                    out.push(Piece::Text(text, true));
                }
                i = end.max(i + 1);
            }
        }
    }
    out
}

fn filter(name: &str, value: &str) -> Option<Node> {
    let is_date = |v: &str| {
        matches!(v.len(), 4 | 7 | 10)
            && v.bytes().enumerate().all(|(i, b)| match i {
                4 | 7 => b == b'-',
                _ => b.is_ascii_digit(),
            })
    };
    Some(match name {
        "kind" => Node::Kind(match value.to_ascii_lowercase().as_str() {
            "image" | "images" => Kind::Image,
            "link" | "web" | "page" => Kind::Link,
            "text" | "note" => Kind::Text,
            "pdf" => Kind::Pdf,
            "file" => Kind::File,
            _ => return None,
        }),
        "from" if is_date(value) => Node::From(value.into()),
        "to" if is_date(value) => Node::To(value.into()),
        "color" => Node::Color(named_color(value).or_else(|| parse_hex(value))?),
        "tag" if !value.is_empty() => Node::Tag(value.into()),
        "type" if !value.is_empty() => Node::ContentType(value.to_ascii_lowercase()),
        "app" if !value.is_empty() => Node::App(value.into()),
        _ => return None,
    })
}

fn named_color(name: &str) -> Option<[u8; 3]> {
    let hex = match name.to_ascii_lowercase().as_str() {
        "red" => "#d93025",
        "orange" => "#ee7a2d",
        "yellow" => "#f5c542",
        "green" => "#3c9a55",
        "teal" => "#1f9aa0",
        "blue" => "#2f6fe0",
        "purple" => "#7d4cc8",
        "pink" => "#ea6ba6",
        "brown" => "#8a5a34",
        "black" => "#101012",
        "white" => "#fcfcfc",
        "gray" | "grey" => "#8c8c90",
        _ => return None,
    };
    parse_hex(hex)
}

struct Reader {
    pieces: std::iter::Peekable<std::vec::IntoIter<Piece>>,
}

impl Reader {
    fn any(&mut self) -> Option<Node> {
        let mut nodes = Vec::new();
        nodes.extend(self.all());
        while self.pieces.next_if_eq(&Piece::Or).is_some() {
            nodes.extend(self.all());
        }
        match nodes.len() {
            0 => None,
            1 => nodes.pop(),
            _ => Some(Node::Any(nodes)),
        }
    }

    fn all(&mut self) -> Option<Node> {
        let mut nodes: Vec<Node> = Vec::new();
        while let Some(piece) = self.pieces.peek() {
            match piece {
                Piece::Or | Piece::Close => break,
                Piece::And => {
                    self.pieces.next();
                }
                _ => match (nodes.last_mut(), self.one()) {
                    // Neighbouring words are one full-text query.
                    (Some(Node::Words(before)), Some(Node::Words(more))) => before.extend(more),
                    (_, Some(node)) => nodes.push(node),
                    (_, None) => {}
                },
            }
        }
        match nodes.len() {
            0 => None,
            1 => nodes.pop(),
            _ => Some(Node::All(nodes)),
        }
    }

    fn one(&mut self) -> Option<Node> {
        match self.pieces.next()? {
            Piece::Not => match self.pieces.peek() {
                None | Some(Piece::Or | Piece::Close | Piece::And) => None,
                _ => self.one().map(|n| Node::Not(Box::new(n))),
            },
            Piece::Open => {
                let inside = self.any();
                self.pieces.next_if_eq(&Piece::Close);
                inside
            }
            Piece::Text(text, quoted) => words(&text, quoted),
            Piece::Filter(name, value) => {
                filter(&name, &value).or_else(|| words(&format!("{name} {value}"), false))
            }
            Piece::Or | Piece::And | Piece::Close => None,
        }
    }
}

fn words(text: &str, quoted: bool) -> Option<Node> {
    let terms = if quoted {
        Term::phrase(text).into_iter().collect()
    } else {
        let term = |word: &str| {
            let mut term = Term::phrase(word)?;
            if word.ends_with('*') {
                term.leave_open();
            }
            Some(term)
        };
        text.split_whitespace().filter_map(term).collect::<Vec<_>>()
    };
    (!terms.is_empty()).then_some(Node::Words(terms))
}

/// `None` if there is nothing to look for.
pub fn parse(source: &str) -> Option<Node> {
    let mut reader = Reader { pieces: pieces(source).into_iter().peekable() };
    let mut node = reader.any()?;
    // Results appear while typing, so a word at the very end may be unfinished.
    let typing = source.ends_with(|c: char| c != '"' && c != ')');
    if typing {
        node.leave_open();
    }
    Some(node)
}

impl Node {
    fn leave_open(&mut self) {
        match self {
            Node::Words(terms) => {
                if let Some(last) = terms.last_mut() {
                    last.leave_open();
                }
            }
            Node::All(nodes) | Node::Any(nodes) => {
                if let Some(last) = nodes.last_mut() {
                    last.leave_open();
                }
            }
            Node::Not(node) => node.leave_open(),
            _ => {}
        }
    }

    /// Every word that a result may hold, for ranking and for marking.
    pub fn wanted(&self) -> Query {
        fn collect(node: &Node, out: &mut Vec<Term>) {
            match node {
                Node::Words(terms) => out.extend(terms.iter().cloned()),
                Node::All(nodes) | Node::Any(nodes) => nodes.iter().for_each(|n| collect(n, out)),
                _ => {}
            }
        }
        let mut terms = Vec::new();
        collect(self, &mut terms);
        Query { terms }
    }

    pub fn has_color(&self) -> bool {
        match self {
            Node::Color(_) => true,
            Node::All(nodes) | Node::Any(nodes) => nodes.iter().any(Node::has_color),
            _ => false,
        }
    }

    /// A condition on the tables named in `ITEM_COLUMNS`.
    pub fn push_sql(&self, sql: &mut QueryBuilder<Sqlite>) {
        match self {
            Node::Words(terms) => {
                let fts = Query { terms: terms.clone() }.to_fts().unwrap_or_default();
                sql.push("i.id IN (SELECT rowid FROM search WHERE search MATCH ");
                sql.push_bind(fts).push(")");
            }
            Node::Kind(kind) => {
                sql.push("i.kind = ").push_bind(*kind);
            }
            Node::Tag(tag) => push_tag(sql, tag),
            // A month or a year also works, so only that much of the day counts.
            Node::From(day) => {
                sql.push("i.day >= ").push_bind(day.clone());
            }
            Node::To(day) => {
                sql.push("substr(i.day, 1, ").push_bind(day.len() as i64);
                sql.push(") <= ").push_bind(day.clone());
            }
            Node::Color(rgb) => {
                sql.push("i.id IN (SELECT item_id FROM colors WHERE share >= 0.04 AND ");
                push_distance(sql, *rgb);
                // A name such as "orange" covers more than one picked colour.
                sql.push(" < 0.0225)");
            }
            Node::ContentType(kind) => {
                sql.push("ai.content_type = ").push_bind(kind.clone());
            }
            Node::App(name) => {
                sql.push("(i.client = ").push_bind(name.clone());
                sql.push(" COLLATE NOCASE OR i.application = ").push_bind(name.clone());
                sql.push(" COLLATE NOCASE)");
            }
            Node::All(nodes) | Node::Any(nodes) => {
                let and = matches!(self, Node::All(_));
                for (i, node) in nodes.iter().enumerate() {
                    sql.push(if i == 0 {
                        "("
                    } else if and {
                        " AND "
                    } else {
                        " OR "
                    });
                    node.push_sql(sql);
                }
                sql.push(")");
            }
            Node::Not(node) => {
                // Not "unknown": an item without a type is not of that type.
                sql.push("coalesce(NOT ");
                node.push_sql(sql);
                sql.push(", 1)");
            }
        }
    }
}

/// How far a row of `colors` is from a colour, squared.
pub(crate) fn push_distance(sql: &mut QueryBuilder<Sqlite>, rgb: [u8; 3]) {
    let c = Lab::from_rgb(rgb);
    for (i, (column, v)) in [("l", c.l), ("a", c.a), ("b", c.b)].into_iter().enumerate() {
        sql.push(if i == 0 { "" } else { " + " });
        sql.push(format!("({column} - ")).push_bind(v);
        sql.push(format!(") * ({column} - ")).push_bind(v).push(")");
    }
}

pub(crate) fn push_tag(sql: &mut QueryBuilder<Sqlite>, tag: &str) {
    sql.push(
        "i.id IN (SELECT x.item_id FROM item_tags x JOIN tags g ON g.id = x.tag_id WHERE g.name = ",
    );
    sql.push_bind(tag.to_owned()).push(")");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sql(source: &str) -> String {
        let mut sql = QueryBuilder::new("");
        parse(source).unwrap().push_sql(&mut sql);
        sql.sql().as_str().to_owned()
    }

    #[test]
    fn words_alone_stay_one_full_text_query() {
        let node = parse("渲染 性能 6.0 ms").unwrap();
        assert!(matches!(&node, Node::Words(terms) if terms.len() == 4));
        assert_eq!(node.wanted().to_fts().unwrap().matches(" AND ").count(), 3);
    }

    #[test]
    fn a_star_leaves_the_end_of_a_word_open() {
        let found = parse("(panic* OR \"cat\") x:1 \"y\"").unwrap().wanted().to_fts().unwrap();
        assert!(found.contains("\"panic\" *") && !found.contains("\"cat\" *"), "{found}");
    }

    #[test]
    fn signs_inside_words_are_not_operators() {
        for text in ["foo(bar)", "a-b", "http://example.com/x?y=1", "https:", "--", "note:x"] {
            let node = parse(text);
            assert!(matches!(node, None | Some(Node::Words(_))), "{text}: {node:?}");
        }
    }

    #[test]
    fn filters_brackets_and_operators() {
        let node = parse("(海报 OR poster) color:orange from:2026-12-07 -tag:\"old one\"").unwrap();
        let Node::All(nodes) = node else { panic!("{node:?}") };
        assert!(matches!(&nodes[0], Node::Any(both) if both.len() == 2));
        assert!(matches!(nodes[1], Node::Color(_)));
        assert_eq!(nodes[2], Node::From("2026-12-07".into()));
        assert_eq!(nodes[3], Node::Not(Box::new(Node::Tag("old one".into()))));
        assert!(sql("a OR (b kind:pdf)").contains(" OR (i.id IN"));
    }

    #[test]
    fn unfinished_queries_are_fine() {
        for text in
            ["(", ")", "OR", "a OR", "NOT", "-", "(a", "tag:", "tag:\"", "\"", "from:x", "((("]
        {
            parse(text);
        }
        assert_eq!(parse("kind:"), parse("kind"));
        assert!(matches!(parse("(a"), Some(Node::Words(_))));
    }
}
