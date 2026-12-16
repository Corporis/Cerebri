//! Prepares text for SQLite FTS5, which cannot split Chinese.
//!
//! A run of Chinese or Japanese becomes overlapping pairs plus its last
//! character; letters and digits become lower-case words, split where the two
//! meet. The query goes through the same steps, so `6.0 ms` finds `6.0ms`.

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub text: String,
    /// Byte range in the source.
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Class {
    Pairs,
    Letter,
    Digit,
    Space,
    Other,
}

fn fold(c: char) -> char {
    // Full-width forms, common in Chinese text, to plain ASCII.
    match c {
        '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
        _ => c,
    }
}

fn class(c: char) -> Class {
    match c {
        '\u{3040}'..='\u{30ff}'
        | '\u{3400}'..='\u{4dbf}'
        | '\u{4e00}'..='\u{9fff}'
        | '\u{ac00}'..='\u{d7af}'
        | '\u{f900}'..='\u{faff}'
        | '\u{20000}'..='\u{323af}' => Class::Pairs,
        c if c.is_numeric() => Class::Digit,
        c if c.is_alphanumeric() => Class::Letter,
        c if c.is_whitespace() => Class::Space,
        _ => Class::Other,
    }
}

/// `open_ended`: the source may go on, so the last character of a final run of
/// two or more is not added on its own.
fn split(source: &str, open_ended: bool) -> Vec<Token> {
    let chars: Vec<(usize, char)> = source.char_indices().map(|(i, c)| (i, fold(c))).collect();
    let end_of = |i: usize| chars.get(i + 1).map_or(source.len(), |c| c.0);
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let kind = class(chars[i].1);
        match kind {
            Class::Space | Class::Other => i += 1,
            Class::Letter | Class::Digit => {
                let first = i;
                while i < chars.len() && class(chars[i].1) == kind {
                    i += 1;
                }
                out.push(Token {
                    text: chars[first..i].iter().flat_map(|c| c.1.to_lowercase()).collect(),
                    start: chars[first].0,
                    end: end_of(i - 1),
                });
            }
            Class::Pairs => {
                // Spaces and line ends inside a run are ignored: recognised
                // text breaks words at the edge of a line.
                let mut run = vec![i];
                i += 1;
                let mut ahead = i;
                while ahead < chars.len() {
                    match class(chars[ahead].1) {
                        Class::Pairs => {
                            run.push(ahead);
                            ahead += 1;
                            i = ahead;
                        }
                        Class::Space => ahead += 1,
                        _ => break,
                    }
                }
                for pair in run.windows(2) {
                    out.push(Token {
                        text: [chars[pair[0]].1, chars[pair[1]].1].iter().collect(),
                        start: chars[pair[0]].0,
                        end: end_of(pair[1]),
                    });
                }
                let last = run[run.len() - 1];
                if run.len() == 1 || !(open_ended && i == chars.len()) {
                    out.push(Token {
                        text: chars[last].1.to_string(),
                        start: chars[last].0,
                        end: end_of(last),
                    });
                }
            }
        }
    }
    out
}

/// What goes into the index.
pub fn prepare(source: &str) -> String {
    let mut out = String::with_capacity(source.len() * 2);
    for token in split(source, false) {
        out.push_str(&token.text);
        out.push(' ');
    }
    out
}

/// One word of a query: tokens that must follow each other.
#[derive(Debug, Clone, PartialEq)]
pub struct Term {
    words: Vec<String>,
    /// The last token may be the beginning of a longer one.
    prefix: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Query {
    pub terms: Vec<Term>,
}

impl Query {
    /// Words only; query.rs reads the rest of the language.
    pub fn parse(source: &str) -> Self {
        let mut terms: Vec<Term> = source.split_whitespace().filter_map(Term::phrase).collect();
        // Results appear while typing, so the last word may be unfinished.
        if let Some(last) = terms.last_mut() {
            last.leave_open();
        }
        Query { terms }
    }

    /// Tokens hold only letters and digits, so quoting them is safe.
    pub fn to_fts(&self) -> Option<String> {
        self.join(" AND ")
    }

    /// Any of the words, for ranking.
    pub fn to_fts_any(&self) -> Option<String> {
        self.join(" OR ")
    }

    fn join(&self, with: &str) -> Option<String> {
        if self.terms.is_empty() {
            return None;
        }
        let parts: Vec<String> = self
            .terms
            .iter()
            .map(|t| format!("\"{}\"{}", t.words.join(" "), if t.prefix { " *" } else { "" }))
            .collect();
        Some(parts.join(with))
    }

    /// Byte range of the first match in `source`.
    pub fn find(&self, source: &str) -> Option<(usize, usize)> {
        let tokens = split(source, false);
        self.terms.iter().filter_map(|term| term.find(&tokens)).min()
    }

    /// A short piece of `source` around the first match, on one line.
    pub fn snippet(&self, source: &str) -> Option<String> {
        let (start, end) = self.find(source)?;
        let before: Vec<(usize, char)> = source[..start].char_indices().rev().take(40).collect();
        let from = before.last().map_or(start, |c| c.0);
        let to = source[end..].char_indices().nth(90).map_or(source.len(), |c| end + c.0);
        let middle = source[from..to].split_whitespace().collect::<Vec<_>>().join(" ");
        let (head, tail) =
            (if from > 0 { "…" } else { "" }, if to < source.len() { "…" } else { "" });
        Some(format!("{head}{middle}{tail}"))
    }
}

impl Term {
    /// Tokens that follow each other. `None` if there are only signs.
    pub fn phrase(source: &str) -> Option<Self> {
        let tokens = split(source, true);
        let last = &tokens.last()?.text;
        let lone = last.chars().count() == 1 && last.chars().all(|c| class(c) == Class::Pairs);
        Some(Term { prefix: lone, words: tokens.into_iter().map(|t| t.text).collect() })
    }

    pub fn leave_open(&mut self) {
        self.prefix = true;
    }

    fn find(&self, tokens: &[Token]) -> Option<(usize, usize)> {
        let n = self.words.len();
        tokens.windows(n).find_map(|run| {
            let all = self.words.iter().zip(run).enumerate().all(|(i, (word, token))| {
                if self.prefix && i == n - 1 {
                    token.text.starts_with(word.as_str())
                } else {
                    token.text == *word
                }
            });
            all.then(|| (run[0].start, run[n - 1].end))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chinese_becomes_pairs_and_the_last_character() {
        assert_eq!(prepare("启动时间 6.0ms"), "启动 动时 时间 间 6 0 ms ");
        assert_eq!(prepare("图"), "图 ");
        assert_eq!(prepare("ＧＰＵ渲染"), "gpu 渲染 染 ");
    }

    #[test]
    fn a_word_broken_at_the_end_of_a_line_is_whole() {
        assert!(prepare("全文检\n索").contains("检索"));
        assert!(!prepare("检。索").contains("检索"));
    }

    #[test]
    fn queries_match_the_same_text() {
        assert_eq!(Query::parse("时间").to_fts().unwrap(), "\"时间\" *");
        assert_eq!(Query::parse("间 x").to_fts().unwrap(), "\"间\" * AND \"x\" *");
        assert_eq!(Query::parse("时间ms").to_fts().unwrap(), "\"时间 间 ms\" *");
        assert_eq!(Query::parse(" \" * ").to_fts(), None);
    }

    #[test]
    fn find_gives_places_in_the_source() {
        let text = "启动时间 6.0ms, Frame";
        let at = |q: &str| Query::parse(q).find(text).map(|(a, b)| &text[a..b]);
        assert_eq!(at("时间"), Some("时间"));
        assert_eq!(at("间"), Some("间"));
        assert_eq!(at("6.0"), Some("6.0"));
        assert_eq!(at("fra"), Some("Frame"));
        assert_eq!(at("间时"), None);
    }

    #[test]
    fn snippets_never_split_a_character() {
        let long = "汉".repeat(200) + "目标" + &"字".repeat(200);
        let piece = Query::parse("目标").snippet(&long).unwrap();
        assert!(piece.starts_with('…') && piece.ends_with('…') && piece.contains("目标"));
    }
}
