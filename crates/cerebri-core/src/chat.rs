//! A conversation about the library. Rules read what a question looks for,
//! searches here find it and choose the parts that matter, and a model answers
//! from those. Only if they are not enough does it say what to look for instead.
//! It never gets an id, or an item that is kept from agents.

mod answer;
mod days;
mod finding;
mod reading;

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use self::answer::{Said, instructions, schema, written};
use self::finding::{Counted, with_endings};
use self::reading::Reading;
use crate::text::{Query, passages};
use crate::understanding::{Conditions, Live, Question, cut, with_weekday};
use crate::{Error, Item, Library, Result};

const LONGEST_QUESTION: usize = 4000;
/// How much of the conversation goes along.
const EARLIER_TURNS: usize = 6;
const EARLIER_CHARS: usize = 1500;
const GUESSED_WORDS: usize = 24;
const GIVEN: usize = 12;
const ITEM_CHARS: usize = 1500;
/// A question about whole days gets more items and less of each.
const GIVEN_IN_OVERVIEW: usize = 40;
const OVERVIEW_CHARS: usize = 24_000;
/// Images that nobody described yet, and that are, before the answer.
const DESCRIBED_FIRST: usize = 3;
const OPEN_ITEM_CHARS: usize = 12_000;
const LONGEST_ANSWER: usize = 8000;

/// One question and its answer, as the interface kept them.
#[derive(Debug, Clone, Deserialize)]
pub struct Turn {
    pub question: String,
    pub answer: String,
    /// The items the answer named.
    #[serde(default)]
    pub items: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct Message {
    pub text: String,
    /// The day where the user is.
    pub today: String,
    #[serde(default)]
    pub earlier: Vec<Turn>,
    /// The item on screen.
    #[serde(default)]
    pub open_item: Option<String>,
}

#[derive(Debug)]
pub struct Reply {
    pub answer: String,
    pub items: Vec<Item>,
    /// The item on screen is kept from agents, so the answer is without it.
    pub open_item_kept_out: bool,
}

/// What happens while the user waits.
#[derive(Debug, Serialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum Progress {
    /// On this Mac, for these words and days as the question was read.
    Searching { words: String, from: Option<String>, to: Option<String> },
    /// The model looks at images that have no description yet.
    Describing { items: usize },
    /// The model has these many items before it.
    Reading { items: usize },
    /// The model cannot read yet, since its program has to start or to connect.
    /// Reading comes again after it.
    Starting,
    /// The model wants another search, for these words.
    LookingFor { words: String },
    /// The next piece of the answer.
    Words { text: String },
}

/// What a model gets to read of an item. The window it was saved from often
/// holds the only name it has, as that of a paper.
fn shown(number: usize, item: &Item, snippet: Option<&str>, about: &Query, most: usize) -> Value {
    let text = [&item.image_text, &item.body, &item.page_text, &item.doc_text];
    let text = text.into_iter().flatten().map(|t| t.as_str()).collect::<Vec<_>>().join("\n");
    let part = |t: &Option<String>| t.as_deref().map(|t| passages(t, about, most));
    json!({
        "number": number, "title": item.shown_title(), "kind": item.kind,
        "saved_at": item.captured_at.get(..16).map(|t| t.replace('T', " ")),
        "site": item.page_site, "address": item.url, "tags": item.tags(), "note": item.note,
        "saved_from": { "application": item.application, "window": item.window_title },
        "highlights": part(&item.marked), "description": item.ai_caption,
        "seen_in_image": part(&item.ai_words), "match": snippet,
        "text": passages(&text, about, most),
    })
}

impl Library {
    /// An item that a model may read, or none.
    async fn if_shared(&self, uid: &str) -> Result<Option<Item>> {
        match self.shared_item(uid).await {
            Ok(item) => Ok(Some(item)),
            Err(Error::NotFound) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// What the question may be about before anything is searched for: the item
    /// on screen, and those the last answer named.
    async fn near(&self, message: &Message) -> Result<Found> {
        let mut near = Found::default();
        if let Some(uid) = &message.open_item {
            near.add(self.if_shared(uid).await?.map(|i| (i, None)));
            near.open = !near.items.is_empty();
        }
        if let Some(last) = message.earlier.last() {
            for uid in last.items.iter().take(GIVEN / 2) {
                near.add(self.if_shared(uid).await?.map(|i| (i, None)));
            }
        }
        Ok(near)
    }

    /// Answers a question from the library. Sends the conversation, and what
    /// the index holds about the items that fit.
    pub async fn chat(&self, message: &Message, tell: &UnboundedSender<Progress>) -> Result<Reply> {
        let asked = Asked::new(message, tell)?;
        let reading = Reading::new(asked.text, &message.today);
        let near = self.near(message).await?;
        let open_item_kept_out = message.open_item.is_some() && !near.open;

        let wanted = &reading.wanted;
        let (from, to) = (wanted.from.clone(), wanted.to.clone());
        asked.tell(Progress::Searching { words: wanted.subject_names(), from, to });
        let mut found = self.first_found(&reading, near.clone()).await?;
        let overview = found.counted.is_some();
        self.describe_missing(&asked, &mut found).await?;
        let mut said = self.say(&asked, &found, !overview).await?;

        if let Some(mut wanted) = said.look_for.take() {
            asked.tell(Progress::LookingFor { words: wanted.subject_names() });
            if wanted.from.is_none() && wanted.to.is_none() {
                (wanted.from, wanted.to) = (reading.wanted.from.clone(), reading.wanted.to.clone());
            }
            // The better search first; the first one may still hold something.
            let better = self.matches(&wanted, "").await?;
            found = Found { about: about(&wanted, ""), ..near }.with(better).with(found.items);
            if found.items.is_empty() && wanted.from.is_none() && wanted.to.is_none() {
                found = found.with(self.newest(GIVEN as u32).await?);
                found.only_newest = true;
            }
            self.describe_missing(&asked, &mut found).await?;
            said = self.say(&asked, &found, false).await?;
        }
        let answer = cut(&said.reply, LONGEST_ANSWER);
        if answer.is_empty() {
            return Err(unusable());
        }
        Ok(Reply { answer, items: found.named(&said.sources), open_item_kept_out })
    }

    /// What the rules find, without a model.
    async fn first_found(&self, reading: &Reading, near: Found) -> Result<Found> {
        let wanted = &reading.wanted;
        if !reading.is_overview() {
            let matches = self.matches(wanted, &reading.typed).await?;
            return Ok(Found { about: about(wanted, &reading.typed), ..near }.with(matches));
        }
        // "Sum it up" goes on about what was there before.
        if !near.items.is_empty() && wanted.from.is_none() && wanted.kind.is_none() {
            return Ok(near);
        }
        let all = self.all_of(wanted, GIVEN_IN_OVERVIEW as u32).await?;
        let counted = Some(self.count(reading).await?);
        Ok(Found { counted, ..near }.with(all))
    }

    /// An image is found and answered about by its description, so the first few
    /// without one get it now. It stays in the index: no image is looked at twice.
    async fn describe_missing(&self, asked: &Asked<'_>, found: &mut Found) -> Result<()> {
        let settings = self.settings().await?;
        let missing = |item: &Item| item.ai_words.is_none() && settings.may_send(item);
        let rows = found.items.iter().filter(|(item, _)| missing(item)).map(|(item, _)| item.row);
        let rows: Vec<i64> = rows.take(DESCRIBED_FIRST).collect();
        if rows.is_empty() || !self.model_is_ready().await? {
            return Ok(());
        }
        asked.tell(Progress::Describing { items: rows.len() });
        let describe = async |place: usize| match rows.get(place) {
            Some(row) => self.describe_now(*row).await,
            None => Ok(()),
        };
        let done = tokio::join!(describe(0), describe(1), describe(2));
        for (item, _) in found.items.iter_mut().filter(|(item, _)| rows.contains(&item.row)) {
            *item = self.item(&item.uid).await?;
        }
        done.0.and(done.1).and(done.2)
    }

    /// The item on screen, to look at itself.
    async fn open_image(&self, found: &Found) -> Result<Option<Vec<u8>>> {
        let open = found.items.first().filter(|_| found.open).map(|(item, _)| item);
        match open {
            Some(item) if self.settings().await?.may_send(item) => self.image_for_model(item).await,
            _ => Ok(None),
        }
    }

    /// Asks the model once, and passes the reply on while it is written.
    async fn say(&self, asked: &Asked<'_>, found: &Found, may_look: bool) -> Result<Said> {
        let reading = || Progress::Reading { items: found.items.len() };
        asked.tell(reading());
        let (live, mut pieces) = unbounded_channel::<Live>();
        let asking = self.ask_model(Question {
            instructions: instructions(may_look),
            text: asked.with(found).to_string(),
            image: self.open_image(found).await?,
            schema: schema(may_look, found.items.is_empty()),
            live: Some(live),
        });
        let listening = asked.pass_on(&mut pieces, reading);
        let (answer, ()) = tokio::join!(asking, listening);
        serde_json::from_value(answer?.value).map_err(|_| unusable())
    }

    /// The user is about to ask, so that the answer can start sooner.
    pub async fn prepare_model(&self) {
        if let Some(model) = self.model() {
            model.prepare(vec![instructions(true), instructions(false)]).await;
        }
    }
}

fn unusable() -> Error {
    Error::Conflict("The model's answer was empty or not in a form Cerebri can read. Ask again, or choose another model in Settings.".into())
}

/// What stays the same if the model is asked twice.
struct Asked<'a> {
    text: &'a str,
    today: String,
    earlier: Vec<Value>,
    tell: &'a UnboundedSender<Progress>,
}

impl<'a> Asked<'a> {
    fn new(message: &'a Message, tell: &'a UnboundedSender<Progress>) -> Result<Self> {
        let text = message.text.trim();
        if text.is_empty() || text.chars().count() > LONGEST_QUESTION {
            return Err(Error::Invalid(format!(
                "A question has 1 to {LONGEST_QUESTION} characters."
            )));
        }
        let skipped = message.earlier.len().saturating_sub(EARLIER_TURNS);
        let short = |t: &str| cut(t, EARLIER_CHARS);
        let earlier = message.earlier[skipped..].iter();
        let earlier = earlier
            .map(|t| json!({ "question": short(&t.question), "answer": short(&t.answer) }))
            .collect();
        Ok(Asked { text, today: with_weekday(&message.today), earlier, tell })
    }

    /// What the model gets to read.
    fn with(&self, found: &Found) -> Value {
        json!({
            "today": self.today, "earlier": self.earlier, "items": found.shown(),
            "open_item_number": found.open.then_some(1), "question": self.text,
            "only_the_newest": found.only_newest,
            "counted": found.counted.as_ref().map(Counted::shown),
        })
    }

    /// Tells what the provider does, and the reply while it is written.
    async fn pass_on(&self, pieces: &mut UnboundedReceiver<Live>, reading: impl Fn() -> Progress) {
        let (mut raw, mut told, mut starting) = (String::new(), 0, false);
        while let Some(piece) = pieces.recv().await {
            match piece {
                Live::Starting if !starting => {
                    starting = true;
                    self.tell(Progress::Starting);
                }
                Live::Started if starting => {
                    starting = false;
                    self.tell(reading());
                }
                Live::Starting | Live::Started => {}
                Live::Words(words) => {
                    raw.push_str(&words);
                    let reply = written(&raw).unwrap_or_default();
                    if let Some(new) = reply.get(told..).filter(|new| !new.is_empty()) {
                        self.tell(Progress::Words { text: new.to_owned() });
                        told = reply.len();
                    }
                }
            }
        }
    }

    fn tell(&self, progress: Progress) {
        // Nobody listens any more; the answer is dropped with the request.
        let _ = self.tell.send(progress);
    }
}

/// Every word that was looked for, to choose the parts of a text by.
fn about(wanted: &Conditions, typed: &str) -> Query {
    let all = format!("{} OR {typed}", with_endings(wanted).any_subject().query());
    crate::query::parse(&all).map(|node| node.wanted()).unwrap_or_default()
}

type Match = (Item, Option<String>);

/// The items a model gets, by number.
#[derive(Clone, Default)]
struct Found {
    /// The first is the one on screen.
    open: bool,
    /// No search found anything; these are the newest items instead.
    only_newest: bool,
    /// The question is about whole days or the library: how much there is.
    counted: Option<Counted>,
    about: Query,
    items: Vec<Match>,
}

impl Found {
    fn add(&mut self, more: impl IntoIterator<Item = Match>) {
        let most = if self.counted.is_some() { GIVEN_IN_OVERVIEW } else { GIVEN };
        for (item, snippet) in more {
            if self.items.len() < most && self.items.iter().all(|(i, _)| i.row != item.row) {
                self.items.push((item, snippet));
            }
        }
    }

    fn with(mut self, more: impl IntoIterator<Item = Match>) -> Self {
        self.add(more);
        self
    }

    /// The items with these numbers, each once. A model may make up numbers.
    fn named(&self, numbers: &[i64]) -> Vec<Item> {
        let mut seen = HashSet::new();
        let places = numbers.iter().filter_map(|n| usize::try_from(*n).ok()?.checked_sub(1));
        places
            .filter(|n| seen.insert(*n))
            .filter_map(|n| self.items.get(n).map(|(item, _)| item.clone()))
            .collect()
    }

    fn shown(&self) -> Vec<Value> {
        let each = match self.counted {
            Some(_) => (OVERVIEW_CHARS / self.items.len().max(1)).clamp(300, ITEM_CHARS),
            None => ITEM_CHARS,
        };
        let numbered = self.items.iter().enumerate();
        numbered
            .map(|(i, (item, snippet))| {
                let chars = if self.open && i == 0 { OPEN_ITEM_CHARS } else { each };
                shown(i + 1, item, snippet.as_deref(), &self.about, chars)
            })
            .collect()
    }
}
