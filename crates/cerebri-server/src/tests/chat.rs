//! Questions about the library, answered by a stand-in for a model.

use std::sync::Mutex;

use super::*;

/// Keeps what it was sent, and answers in turn what it was given to say.
#[derive(Default)]
struct Listener {
    asked: Mutex<Vec<Value>>,
    answers: Mutex<Vec<Value>>,
    described: std::sync::atomic::AtomicUsize,
}

impl Listener {
    fn will_say(&self, answers: &[Value]) {
        *self.answers.lock().unwrap() = answers.iter().rev().cloned().collect();
    }
}

impl cerebri_core::Model for Listener {
    fn name(&self) -> &str {
        "listener"
    }

    fn ask(&self, question: cerebri_core::Question) -> cerebri_core::Asking<'_> {
        Box::pin(async move {
            if question.schema["properties"].get("caption").is_some() {
                // An image to describe, not a question.
                assert!(question.image.is_some());
                let words = json!(["benchmark", "跑分"]);
                let value = json!({ "title": "Throughput of three servers",
                    "caption": "A bar chart.", "search_aliases": words,
                    "key_points": [{ "text": "Server B reaches 42 GB/s.", "from": "image" }] });
                self.described.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let model = "l-1".into();
                return Ok(cerebri_core::Answer { value, model, tokens_in: 10, tokens_out: 2 });
            }
            self.asked.lock().unwrap().push(serde_json::from_str(&question.text).unwrap());
            let mut value = self.answers.lock().unwrap().pop().expect("no more questions");
            let may_look = question.schema["properties"].get("look_for").is_some();
            assert_eq!(may_look, value.get("look_for").is_some());
            let live = question.live.expect("a chat is live");
            if question.text.contains("cold") {
                live.send(cerebri_core::Live::Starting).unwrap();
                live.send(cerebri_core::Live::Starting).unwrap();
                live.send(cerebri_core::Live::Started).unwrap();
            }
            for piece in value.to_string().chars().collect::<Vec<_>>().chunks(5) {
                live.send(cerebri_core::Live::Words(piece.iter().collect())).unwrap();
            }
            Ok(cerebri_core::Answer {
                value: value.take(),
                model: "l-1".into(),
                tokens_in: 10,
                tokens_out: 2,
            })
        })
    }
}

fn ask(text: &str) -> Value {
    json!({ "text": text, "today": "2026-12-16", "earlier": [], "open_item": null })
}

fn enough() -> Value {
    json!({ "look_for": null, "reply": " It takes\n12 ms. ", "sources": [1, 1, 99, -1] })
}

fn look(subjects: Value) -> Value {
    json!({ "look_for": { "subjects": subjects, "without": [], "kind": null, "from": null,
        "to": null, "color": null }, "reply": "", "sources": [] })
}

fn found() -> Value {
    json!({ "reply": "Found.", "sources": [1] })
}

impl Service {
    async fn note(&self, me: &str, key: &str, text: &str) -> String {
        let mut item = thing("text", key);
        item["text"] = json!(text);
        let saved = self.upload(me, item, None).await;
        assert!(saved.status().is_success(), "{}", saved.text().await.unwrap());
        let first = text.split(' ').next().unwrap();
        self.found(me, &format!("q={first}")).await[0].clone()
    }

    /// Every line, and the words put together.
    async fn chat(&self, me: &str, question: Value) -> (Vec<Value>, String) {
        let response = self.own(me, Method::POST, "/chat", question).await;
        assert_eq!(response.status(), StatusCode::OK);
        let text = response.text().await.unwrap();
        let lines: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        let words = lines.iter().filter(|l| l["step"] == "words");
        let words = words.map(|l| l["text"].as_str().unwrap()).collect();
        (lines.into_iter().filter(|l| l["step"] != "words").collect(), words)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_question_is_answered_from_what_agents_may_see() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let me = service.cookie().await;
    let atlas = service.note(&me, "chat-key-1", "atlasone rebuild takes 12 ms").await;
    let secret = service.note(&me, "chat-key-2", "secretword rebuild takes 99 ms").await;
    let path = format!("/items/{secret}");
    let edit = json!({ "private": true });
    assert!(service.own(&me, Method::PATCH, &path, edit).await.status().is_success());

    // Without a model nothing can be asked.
    let (lines, _) = service.chat(&me, ask("How long?")).await;
    assert_eq!(lines.last().unwrap()["message"], "Connect a model in Settings first.");

    let model = Arc::new(Listener::default());
    service.library.set_model(Some(model.clone()));
    for wrong in [ask(" "), ask(&"a".repeat(5000))] {
        assert_eq!(service.chat(&me, wrong).await.0[0]["step"], "failed");
    }
    assert!(model.asked.lock().unwrap().is_empty());

    // The words of the question are enough: the model is asked once.
    model.will_say(&[enough()]);
    let (lines, words) = service.chat(&me, ask("How long does the rebuild take?")).await;
    assert_eq!(words, " It takes\n12 ms. ");
    let steps: Vec<_> = lines.iter().map(|l| l["step"].as_str().unwrap()).collect();
    assert_eq!(steps, ["searching", "reading", "done"]);
    assert_eq!(lines[1]["items"], 1);
    let done = &lines[2];
    assert_eq!(done["answer"], "It takes\n12 ms.");
    // Only items it was given, each once.
    assert_eq!(done["items"].as_array().unwrap().len(), 1, "{done}");
    assert_eq!(done["items"][0], json!(atlas));
    assert_eq!(done["open_item_kept_out"], false);

    // They are not, and only one of two subjects is there.
    model.will_say(&[look(json!([["atlasone"], ["nowhere"]])), found()]);
    let (lines, words) = service.chat(&me, ask("图集要多久？")).await;
    assert_eq!(words, "Found.");
    assert_eq!(lines[1]["items"], 0);
    assert_eq!(lines[2], json!({ "step": "looking_for", "words": "atlasone, nowhere" }));
    assert_eq!(lines[3]["items"], 1);
    assert_eq!(lines[4]["items"][0], json!(atlas));

    // Nothing in particular: the newest, and the model is not asked what to look for.
    model.will_say(&[found()]);
    assert_eq!(service.chat(&me, ask("最近存了什么？")).await.0[1]["items"], 1);
    assert_eq!(service.library.usage().await.unwrap().calls, 4);

    // The program of the model has to start first.
    model.will_say(&[enough()]);
    let (lines, _) = service.chat(&me, ask("Is atlasone cold?")).await;
    let steps: Vec<_> = lines.iter().map(|l| l["step"].as_str().unwrap()).collect();
    assert_eq!(steps, ["searching", "reading", "starting", "reading", "done"]);

    // A question that goes on: the items stay, and one that is open is kept out.
    let mut more = ask("And in words?");
    more["earlier"] = json!([{ "question": "How long?", "answer": "12 ms.", "items": [&atlas, &secret, "gone"] }]);
    more["open_item"] = json!(secret);
    model.will_say(&[enough()]);
    let (lines, _) = service.chat(&me, more).await;
    assert_eq!(lines.last().unwrap()["open_item_kept_out"], true);

    let asked = model.asked.lock().unwrap();
    let last = asked.last().unwrap();
    assert_eq!(last["earlier"][0]["answer"], "12 ms.");
    assert_eq!(last["items"].as_array().unwrap().len(), 1);
    assert_eq!(last["items"][0]["text"], "atlasone rebuild takes 12 ms");
    let all = json!(*asked).to_string();
    assert!(!all.contains("secretword") && !all.contains("99 ms"), "{all}");
    assert!(!all.contains(&atlas), "ids stay here");
}

/// "Sum up the papers I read", with one figure that has no words of its own.
#[tokio::test(flavor = "multi_thread")]
async fn a_question_that_finds_nothing_gets_the_newest_items() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let me = service.cookie().await;
    let secret = service.note(&me, "newest-key-1", "secretword is kept out").await;
    let path = format!("/items/{secret}");
    let edit = json!({ "private": true });
    assert!(service.own(&me, Method::PATCH, &path, edit).await.status().is_success());
    let mut figure = thing("text", "newest-key-2");
    figure["text"] = json!("O=S=O");
    figure["source"]["window_title"] = json!("Polymer electrolytes");
    assert!(service.upload(&me, figure, None).await.status().is_success());

    let model = Arc::new(Listener::default());
    service.library.set_model(Some(model.clone()));
    model.will_say(&[look(json!([["文献", "paper"]])), found()]);
    let (lines, _) = service.chat(&me, ask("总结一下我看的文献")).await;
    assert_eq!((&lines[1]["items"], &lines[3]["items"]), (&json!(0), &json!(1)), "{lines:?}");

    let asked = model.asked.lock().unwrap();
    assert_eq!(
        (&asked[0]["only_the_newest"], &asked[1]["only_the_newest"]),
        (&json!(false), &json!(true))
    );
    let window = &asked[1]["items"][0]["saved_from"]["window"];
    assert_eq!(window, "Polymer electrolytes");
    assert!(!json!(*asked).to_string().contains("secretword"));
}

/// "Which benchmark was it": an image that nobody described yet.
#[tokio::test(flavor = "multi_thread")]
async fn an_image_is_described_once_and_then_found_by_what_it_shows() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let me = service.cookie().await;
    let writer = service.token(&[Scope::ItemsWrite]).await;
    service.send(&writer, &capture("shot-key-1", EVENING), Some(MIXED)).await;
    service.finish_jobs().await;
    let model = Arc::new(Listener::default());
    service.library.set_model(Some(model.clone()));
    let described = || model.described.load(std::sync::atomic::Ordering::SeqCst);

    model.will_say(&[json!({ "reply": "A chart.", "sources": [1] })]);
    let (lines, _) = service.chat(&me, ask("我今天做了什么")).await;
    let steps: Vec<_> = lines.iter().map(|l| l["step"].as_str().unwrap()).collect();
    assert_eq!(steps, ["searching", "describing", "reading", "done"], "{lines:?}");
    assert_eq!((&lines[0]["from"], &lines[0]["words"]), (&json!("2026-12-16"), &json!("")));
    let ids = lines[3]["items"][0].as_str().unwrap();
    let only = async |ids: &str| {
        let path = format!("/items?ids={ids}");
        body(service.own(&me, axum::http::Method::GET, &path, json!(null)).await).await
    };
    assert_eq!(only(ids).await["items"].as_array().unwrap().len(), 1);
    assert_eq!(only("0123").await["items"], json!([]));
    {
        let asked = model.asked.lock().unwrap();
        assert_eq!(asked[0]["counted"]["items"], 1);
        assert_eq!(asked[0]["counted"]["by_day"]["2026-12-16"], 1);
        assert!(asked[0]["items"][0]["seen_in_image"].as_str().unwrap().contains("42 GB/s"));
        assert_eq!(asked[0]["items"][0]["saved_at"], "2026-12-16 23:50");
    }

    // Found by a word that only the description has, in the other language.
    model.will_say(&[json!({ "look_for": null, "reply": "This one.", "sources": [1] })]);
    let (lines, _) = service.chat(&me, ask("哪个跑分的截图")).await;
    assert_eq!(lines[1]["items"], 1, "{lines:?}");
    assert_eq!(lines.last().unwrap()["items"].as_array().unwrap().len(), 1);
    // The library has nothing left to describe.
    service.finish_jobs().await;
    assert_eq!(described(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn every_image_gets_a_description_unless_only_chosen_ones_may() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let writer = service.token(&[Scope::ItemsWrite]).await;
    let mut passing = capture("shot-key-1", EVENING);
    passing["source"]["intent"] = json!("automatic");
    service.send(&writer, &passing, Some(MIXED)).await;
    service.finish_jobs().await;
    let model = Arc::new(Listener::default());
    let described = || model.described.load(std::sync::atomic::Ordering::SeqCst);
    let settings = |only_chosen| cerebri_core::Settings { only_chosen, ..Default::default() };

    service.library.set_settings(&settings(true)).await.unwrap();
    service.library.set_model(Some(model.clone()));
    service.finish_jobs().await;
    assert_eq!(described(), 0);
    service.library.set_settings(&settings(false)).await.unwrap();
    service.finish_jobs().await;
    assert_eq!(described(), 1);
}

/// Questions as people ask them, and what has to be among the first three. The
/// rules alone, without a model.
#[tokio::test(flavor = "multi_thread")]
async fn rules_find_what_a_question_is_about() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let me = service.cookie().await;
    let library = [
        ("bench", "2026-12-16", "Tokio vs smol: throughput 1.2M req/s, p99 3 ms", "Safari"),
        ("paper", "2026-12-14", "Fig. 3", "Pathway towards polymer electrolytes - ScienceDirect"),
        ("crash", "2026-12-16", "thread main panicked: index out of bounds", "Terminal"),
        ("cat", "2026-12-10", "一只橘猫趴在键盘上", "Photos"),
        ("invoice", "2026-11-20", "发票 No. 8841 合计 320 元", "Mail"),
        ("meeting", "2026-12-15", "组会：下周交初稿，讨论离子电导率", "Notes"),
        ("recipe", "2026-12-05", "Tomato soup: 6 tomatoes, basil", "Safari"),
        (
            "diagram",
            "2026-12-16",
            "Request flow: client, gateway, queue, worker",
            "draw.io diagram",
        ),
        ("price", "2026-12-09", "Pro plan costs $20 a month", "Pricing"),
        ("calendar", "2026-12-12", "12:00 dentist, 15:00 seminar", "Calendar"),
    ];
    for (name, day, text, window) in library {
        let mut item = thing("text", &format!("library-{name}"));
        item["text"] = json!(text);
        item["metadata"]["title"] = json!(name);
        item["source"]["captured_at"] = json!(format!("{day}T10:00:00+08:00"));
        item["source"]["window_title"] = json!(window);
        assert!(service.upload(&me, item, None).await.status().is_success());
    }
    let model = Arc::new(Listener::default());
    service.library.set_model(Some(model.clone()));
    let mut missed = Vec::new();
    for (question, wanted) in [
        ("哪个benchmark的截图", "bench"),
        ("上次那个性能对比", "bench"),
        ("which throughput numbers did I save?", "bench"),
        ("总结一下我看的文献", "paper"),
        ("关于电解质 electrolytes 的论文", "paper"),
        ("今天的报错是什么", "crash"),
        ("the panic from today", "crash"),
        ("有没有猫的照片", "cat"),
        ("cat picture", "cat"),
        ("上个月的发票", "invoice"),
        ("show me the invoice", "invoice"),
        ("昨天开会说了什么", "meeting"),
        ("离子电导率", "meeting"),
        ("那个番茄汤 tomato 的菜谱", "recipe"),
        ("那张流程图", "diagram"),
        ("多少钱一个月，价格", "price"),
        ("周六的日程", "calendar"),
    ] {
        model.will_say(&[enough()]);
        let _ = service.chat(&me, ask(question)).await;
        model.answers.lock().unwrap().clear();
        let asked = model.asked.lock().unwrap();
        let items = asked.last().unwrap()["items"].as_array().unwrap();
        let first: Vec<_> = items.iter().take(3).map(|i| i["title"].clone()).collect();
        if !first.contains(&json!(wanted)) {
            missed.push(format!("{question}: {first:?}"));
        }
    }
    assert!(missed.is_empty(), "{missed:#?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_monthly_limit_also_stops_the_chat() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let me = service.cookie().await;
    let model = Arc::new(Listener::default());
    service.library.set_model(Some(model.clone()));
    let settings = cerebri_core::Settings { monthly_limit: Some(0), ..Default::default() };
    service.library.set_settings(&settings).await.unwrap();
    let (lines, _) = service.chat(&me, ask("How long?")).await;
    assert_eq!(
        lines.last().unwrap()["message"],
        "The monthly limit you set is reached. Raise it in Settings, or wait until next month."
    );
    assert!(model.asked.lock().unwrap().is_empty());
}
