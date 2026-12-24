//! The days a question speaks of, in Chinese and English.

use std::sync::LazyLock;

use regex::{Captures, Regex};
use time::{Date, Duration, Month};

/// First and last day, both included.
pub type Days = (Date, Date);
type Reader = fn(&Captures, Date) -> Option<Days>;

const NUMBER: &str = "[0-9]{1,3}|[一二两三四五六七八九十几]";

/// The first that fits counts, so the longer ones come first.
static PATTERNS: LazyLock<Vec<(Regex, Reader)>> = LazyLock::new(|| {
    let all: [(String, Reader); 17] = [
        (r"([0-9]{4})[-/年.]([0-9]{1,2})[-/月.]([0-9]{1,2})[日号]?".into(), |c, _| {
            one(date(int(c, 1)?, int(c, 2)?, int(c, 3)?)?)
        }),
        (r"([0-9]{4})年([0-9]{1,2})月份?".into(), |c, _| month(int(c, 1)?, int(c, 2)?)),
        (r"([0-9]{1,2})月([0-9]{1,2})[日号]?".into(), |c, today| {
            one(past(today, |year| date(year, int(c, 1)?, int(c, 2)?))?)
        }),
        (
            r"\b(jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|may|june?|july?|aug(?:ust)?|sept?(?:ember)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?)\.? ([0-9]{1,2})(?:st|nd|rd|th)?\b"
                .into(),
            |c, today| {
                const NAMES: &str = "janfebmaraprmayjunjulaugsepoctnovdec";
                let number = NAMES.find(&c[1][..3])? as i32 / 3 + 1;
                one(past(today, |year| date(year, number, int(c, 2)?))?)
            },
        ),
        (r"([0-9]{1,2})月份?".into(), |c, today| {
            let first = past(today, |year| date(year, int(c, 1)?, 1))?;
            month(first.year(), i32::from(u8::from(first.month())))
        }),
        (
            format!(r"(?:最近|过去|近|这)的?({NUMBER})[个]?([天日周月年]|星期|礼拜)"),
            |c, today| Some((today - (span(c, 1, 2)? - Duration::DAY), today)),
        ),
        (format!(r"({NUMBER})[个]?([天周月年]|星期|礼拜)[以之]?前"), |c, today| {
            let day = today - span(c, 1, 2)?;
            // "Two weeks ago" is no single day.
            let loose = if matches!(&c[2], "天" | "日") { 0 } else { 3 };
            Some((day - Duration::days(loose), day + Duration::days(loose)))
        }),
        (r"\b(?:last|past) ([0-9]{1,3}) (day|week|month|year)s?\b".into(), |c, today| {
            Some((today - (span(c, 1, 2)? - Duration::DAY), today))
        }),
        (r"\b([0-9]{1,3}) (day|week|month|year)s? ago\b".into(), |c, today| {
            let day = today - span(c, 1, 2)?;
            let loose = if &c[2] == "day" { 0 } else { 3 };
            Some((day - Duration::days(loose), day + Duration::days(loose)))
        }),
        (r"(上上|上|这|本)个?(?:周|星期|礼拜)([一二三四五六日天])".into(), |c, today| {
            one(week(today, &c[1]).0 + Duration::days(weekday(&c[2])?))
        }),
        (r"(上上|上|这|本)个?(?:周末)".into(), |c, today| {
            let (first, last) = week(today, &c[1]);
            Some((first + Duration::days(5), last))
        }),
        (r"(上上|上|这|本)个?(?:周|星期|礼拜)|\b(last|this) week\b".into(), |c, today| {
            Some(week(today, c.get(1).or(c.get(2))?.as_str()))
        }),
        (r"(?:周|星期|礼拜)([一二三四五六日天])".into(), |c, today| {
            one(latest(today, weekday(&c[1])?))
        }),
        (
            r"\b(mon|tues|wednes|thurs|fri|satur|sun)day\b".into(),
            |c, today| {
                let names = ["mon", "tues", "wednes", "thurs", "fri", "satur", "sun"];
                one(latest(today, names.iter().position(|n| *n == &c[1])? as i64))
            },
        ),
        (r"(上|这|本)个?月|\b(last|this) month\b".into(), |c, today| {
            let first = today.replace_day(1).ok()?;
            let within = match c.get(1).or(c.get(2))?.as_str() {
                "上" | "last" => first - Duration::DAY,
                _ => first,
            };
            month(within.year(), i32::from(u8::from(within.month())))
        }),
        (r"(去|今)年|\b(last|this) year\b".into(), |c, today| {
            let before = matches!(c.get(1).or(c.get(2))?.as_str(), "去" | "last");
            let year = today.year() - i32::from(before);
            Some((date(year, 1, 1)?, date(year, 12, 31)?))
        }),
        (
            r"(大前[天日])|(前[天日晚])|(昨[天日晚]|\byesterday\b|\blast night\b)|(今[天日晚早]|\btoday\b|\btonight\b)"
                .into(),
            |c, today| {
                let back = 4 - (1..=4).find(|i| c.get(*i).is_some())?;
                one(today - Duration::days(back as i64))
            },
        ),
    ];
    all.map(|(pattern, read)| (Regex::new(&pattern).expect("a valid pattern"), read)).into()
});

/// Takes the days out of the question, which is in lower case.
pub fn take(question: &mut String, today: Date) -> Option<Days> {
    for (pattern, read) in PATTERNS.iter() {
        let Some(found) = pattern.captures(question) else { continue };
        let Some(days) = read(&found, today) else { continue };
        let place = found.get_match().range();
        question.replace_range(place, " ");
        return Some(days);
    }
    None
}

fn one(day: Date) -> Option<Days> {
    Some((day, day))
}

fn int(c: &Captures, at: usize) -> Option<i32> {
    c[at].parse().ok()
}

fn date(year: i32, month: i32, day: i32) -> Option<Date> {
    let month = Month::try_from(u8::try_from(month).ok()?).ok()?;
    Date::from_calendar_date(year, month, u8::try_from(day).ok()?).ok()
}

/// The last time this day came, without a year.
fn past(today: Date, day: impl Fn(i32) -> Option<Date>) -> Option<Date> {
    day(today.year()).filter(|d| *d <= today).or_else(|| day(today.year() - 1))
}

fn month(year: i32, number: i32) -> Option<Days> {
    let first = date(year, number, 1)?;
    let next = if number == 12 { date(year + 1, 1, 1)? } else { date(year, number + 1, 1)? };
    Some((first, next - Duration::DAY))
}

/// Weeks start on Monday.
fn week(today: Date, which: &str) -> Days {
    let back = match which {
        "上上" => 2,
        "上" | "last" => 1,
        _ => 0,
    };
    let monday = Duration::days(i64::from(today.weekday().number_days_from_monday()));
    let first = today - monday - Duration::weeks(back);
    (first, first + Duration::days(6))
}

fn weekday(name: &str) -> Option<i64> {
    let place = "一二三四五六日".chars().position(|c| name.starts_with(c));
    place.map(|p| p as i64).or((name == "天").then_some(6))
}

fn latest(today: Date, weekday: i64) -> Date {
    let now = i64::from(today.weekday().number_days_from_monday());
    today - Duration::days((now - weekday).rem_euclid(7))
}

fn span(c: &Captures, number: usize, unit: usize) -> Option<Duration> {
    let count = match &c[number] {
        "几" => 5,
        "两" => 2,
        text => match "一二三四五六七八九十".chars().position(|n| text.starts_with(n)) {
            Some(place) => place as i64 + 1,
            None => text.parse().ok()?,
        },
    };
    Some(Duration::days(
        count.max(1)
            * match &c[unit] {
                "天" | "日" | "day" => 1,
                "月" | "month" => 30,
                "年" | "year" => 365,
                _ => 7,
            },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_are_read_as_people_say_them() {
        // A Thursday.
        let today = date(2026, 12, 24).unwrap();
        for (said, from, to) in [
            ("我今天做了什么", "2026-12-24", "2026-12-24"),
            ("昨晚的图", "2026-12-23", "2026-12-23"),
            ("前天", "2026-12-22", "2026-12-22"),
            ("大前天", "2026-12-21", "2026-12-21"),
            ("上周看的论文", "2026-12-14", "2026-12-20"),
            ("上周三的截图", "2026-12-16", "2026-12-16"),
            ("上上周", "2026-12-07", "2026-12-13"),
            ("这周", "2026-12-21", "2026-12-27"),
            ("周五存的", "2026-12-18", "2026-12-18"),
            ("最近三天", "2026-12-22", "2026-12-24"),
            ("最近一周", "2026-12-18", "2026-12-24"),
            ("3天前", "2026-12-21", "2026-12-21"),
            ("上个月", "2026-11-01", "2026-11-30"),
            ("12月", "2026-12-01", "2026-12-31"),
            ("12月20号", "2026-12-20", "2026-12-20"),
            ("12月30日", "2025-12-30", "2025-12-30"),
            ("2026年2月", "2026-02-01", "2026-02-28"),
            ("2026-11-05", "2026-11-05", "2026-11-05"),
            ("去年", "2025-01-01", "2025-12-31"),
            ("what did i do yesterday", "2026-12-23", "2026-12-23"),
            ("last week", "2026-12-14", "2026-12-20"),
            ("past 7 days", "2026-12-18", "2026-12-24"),
            ("on monday", "2026-12-21", "2026-12-21"),
            ("dec 20", "2026-12-20", "2026-12-20"),
        ] {
            let days = take(&mut said.to_owned(), today).expect(said);
            assert_eq!(
                (days.0.to_string(), days.1.to_string()),
                (from.into(), to.into()),
                "{said}"
            );
        }
        for none in ["哪个benchmark的截图", "周期表", "天气", "marching 12", "上海", "13月40日"]
        {
            assert_eq!(take(&mut none.to_owned(), today), None, "{none}");
        }
    }

    #[test]
    fn what_is_left_is_the_rest_of_the_question() {
        let mut question = "上周三的截图".to_owned();
        take(&mut question, date(2026, 12, 24).unwrap());
        assert_eq!(question.trim(), "的截图");
    }
}
