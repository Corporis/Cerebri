//! What a question looks for, read by rules: its days, the kind of item, a
//! colour and the subjects, each with other words for the same. A model is only
//! asked for better conditions if these find too little.

use std::sync::LazyLock;

use regex::Regex;
use time::Date;

use super::days;
use crate::text::{any_word, content_words};
use crate::understanding::Conditions;

/// Lines of words that mean nearly the same.
static SAME: LazyLock<Vec<Vec<&str>>> = LazyLock::new(|| {
    let lines = include_str!("words.txt").lines().filter(|l| !l.starts_with('#'));
    lines.map(|l| l.split(',').map(str::trim).filter(|w| !w.is_empty()).collect()).collect()
});

/// How something is asked or that it was saved, which says nothing about what.
static ASKING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        "请?(?:帮我|给我|告诉我|替我)|总结|归纳|概括|汇总|梳理|回顾|找一?下|找到|找出|找找|查一?下|看一?下|看看|搜一?下|\
         有没有|有哪些|有什么|是什么|为什么|什么时候|什么|哪一?[个张些条篇]|怎么样?|多少|几[个张条篇]|关于|相关|有关|一下|\
         我(?:都|还)?(?:看|读|存|截|保存|收藏|记|做|干|忙)过?[的了]?|(?:看|读|存|截|保存|收藏|做|干|忙)[过了]|在[看读做忙]|\
         最近|最新|上次|上回|之前|以前|刚才|刚刚|所有|全部|东西|内容|里面|库里|资料|条目|这些|那些|[这那]一?[个张条篇]|\
         \\b(?:please|summari[sz]e|summary|sum up|tell me|look for|looking for|everything|anything|something|saved?|\
         things?|stuff|items?|library|latest|newest|recent|recently|been|doing|done|did|got|any|all|there|has|had|get|give)\\b",
    )
    .expect("a valid pattern")
});

static KINDS: LazyLock<[(Regex, &str); 4]> = LazyLock::new(|| {
    let kind = |pattern: &str| Regex::new(pattern).expect("a valid pattern");
    [
        (
            kind(
                r"截图|截屏|图片|图像|[的张]图(?:$|[\s?？。，,])|\b(?:screenshots?|screen ?captures?|images?|pictures?)\b",
            ),
            "image",
        ),
        (kind(r"链接|网址|\b(?:links?|urls?|bookmarks?)\b"), "link"),
        (kind(r"笔记|便签"), "text"),
        (kind(r"\bpdfs?\b"), "pdf"),
    ]
});

const COLORS: [(&str, &str); 12] = [
    ("红色", "red"),
    ("橙色", "orange"),
    ("黄色", "yellow"),
    ("绿色", "green"),
    ("青色", "teal"),
    ("蓝色", "blue"),
    ("紫色", "purple"),
    ("粉色", "pink"),
    ("棕色", "brown"),
    ("黑色", "black"),
    ("白色", "white"),
    ("灰色", "gray"),
];

const MOST_SUBJECTS: usize = 4;

pub struct Reading {
    pub wanted: Conditions,
    /// Any of the words as they were typed, in the language of the search field.
    pub typed: String,
}

impl Reading {
    pub fn new(question: &str, today: &str) -> Self {
        let mut left = question.to_lowercase();
        let format = time::macros::format_description!("[year]-[month]-[day]");
        let days = Date::parse(today, format).ok().and_then(|t| days::take(&mut left, t));
        let mut wanted = Conditions {
            from: days.map(|d| d.0.to_string()),
            to: days.map(|d| d.1.to_string()),
            ..Conditions::default()
        };
        for (pattern, kind) in KINDS.iter() {
            if wanted.kind.is_none() && pattern.is_match(&left) {
                wanted.kind = Some((*kind).to_owned());
                left = pattern.replace_all(&left, " ").into_owned();
            }
        }
        if let Some((said, name)) = COLORS.iter().find(|(said, _)| left.contains(said)) {
            wanted.color = Some((*name).to_owned());
            left = left.replace(said, " ");
        }
        let left = ASKING.replace_all(&left, " ").into_owned();
        let typed = any_word(&left, super::GUESSED_WORDS);
        wanted.subjects = subjects(left);
        Reading { wanted, typed }
    }

    /// Nothing in particular is looked for, but the library or some days of it.
    pub fn is_overview(&self) -> bool {
        self.wanted.subjects.is_empty() && self.typed.is_empty() && self.wanted.color.is_none()
    }
}

/// Each idea once, with other words for it.
fn subjects(mut left: String) -> Vec<Vec<String>> {
    let mut found: Vec<(usize, Vec<String>)> = Vec::new();
    for line in SAME.iter() {
        // The longest, since it says most.
        let said = line.iter().filter_map(|w| Some((place(&left, w)?, *w)));
        let Some((at, word)) = said.max_by_key(|(_, w)| w.len()) else { continue };
        let others = line.iter().filter(|w| **w != word);
        found.push((at, std::iter::once(&word).chain(others).map(|w| (*w).to_owned()).collect()));
        left.replace_range(at..at + word.len(), &" ".repeat(word.len()));
    }
    found.extend(content_words(&left).into_iter().map(|(at, word)| (at, vec![word])));
    found.sort_by_key(|(at, _)| *at);
    found.into_iter().map(|(_, words)| words).take(MOST_SUBJECTS).collect()
}

/// Where the word is; an English one only as a whole word.
fn place(text: &str, word: &str) -> Option<usize> {
    let letter = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric());
    text.match_indices(word).map(|(at, _)| at).find(|at| {
        !word.is_ascii()
            || !(letter(text[..*at].chars().next_back())
                || letter(text[at + word.len()..].chars().next()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(question: &str) -> Reading {
        Reading::new(question, "2026-12-24")
    }

    #[test]
    fn a_question_about_a_day_is_an_overview() {
        for question in [
            "我今天做了什么",
            "我今天都做了什么？",
            "What did I do today?",
            "总结一下我今天存的截图",
            "今天看了哪些东西",
        ] {
            let read = read(question);
            assert!(read.is_overview(), "{question}: {:?} {}", read.wanted.subjects, read.typed);
            assert_eq!(read.wanted.from.as_deref(), Some("2026-12-24"), "{question}");
        }
        assert!(read("总结一下").is_overview());
    }

    #[test]
    fn subjects_come_with_other_words_for_them() {
        for (question, first, other, kind) in [
            ("哪个benchmark的截图", "benchmark", "跑分", Some("image")),
            ("有没有跑分的图", "跑分", "benchmark", Some("image")),
            ("总结一下我看的文献", "文献", "sciencedirect", None),
            ("上周的报错截图在哪", "报错", "error", Some("image")),
            ("which paper was it", "paper", "文献", None),
        ] {
            let read = read(question).wanted;
            assert_eq!(read.subjects.len(), 1, "{question}: {:?}", read.subjects);
            assert_eq!(read.subjects[0][0], first, "{question}");
            assert!(read.subjects[0].iter().any(|w| w == other), "{question}");
            assert_eq!(read.kind.as_deref(), kind, "{question}");
        }
    }

    #[test]
    fn other_words_stay_as_they_were_typed() {
        let subjects = |q: &str| -> Vec<String> {
            read(q).wanted.subjects.iter().map(|s| s[0].clone()).collect()
        };
        assert_eq!(subjects("关于电解质的论文"), ["电解质", "论文"]);
        assert_eq!(subjects("tokio runtime 的报错"), ["tokio", "runtime", "报错"]);
        assert_eq!(subjects("流程图在哪里"), ["流程图"]);
        assert_eq!(read("红色的海报").wanted.color.as_deref(), Some("red"));
        // Not a word of its own.
        assert_eq!(subjects("catalyst"), ["catalyst"]);
    }
}
