//! The proof spec/architecture.md asks for. Slow, so run it by hand:
//! cargo test --release -p cerebri-core --test ten_thousand -- --ignored --nocapture

use std::time::{Duration, Instant};

use cerebri_core::page::Fetcher;
use cerebri_core::{Filter, Library, NewItem, Shelf};
use serde_json::json;

const WORDS: [&str; 24] = [
    "渲染",
    "性能",
    "图集",
    "重建",
    "截图",
    "搜索",
    "收藏",
    "归档",
    "网页",
    "标签",
    "布局",
    "登录",
    "按钮",
    "对齐",
    "数据库",
    "迁移",
    "frame",
    "render",
    "index",
    "query",
    "cargo",
    "release",
    "tokio",
    "layout",
];

#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes a while; see the top of the file"]
async fn searches_stay_fast_with_ten_thousand_items() {
    let folder = tempfile::tempdir().unwrap();
    let (files, data) = (folder.path().join("files"), folder.path().join("data"));
    let library = Library::open(&files, &data, None, Fetcher::unguarded()).await.unwrap();
    let mut seed = 7_u64;
    let mut next = |below: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) as usize % below
    };
    let start = Instant::now();
    for n in 0..10_000 {
        let mut text = String::new();
        for _ in 0..150 {
            text.push_str(WORDS[next(WORDS.len())]);
            text.push_str(["", " ", "，"][next(3)]);
        }
        if n % 1000 == 0 {
            text.push_str("罕见的赭石");
        }
        let item: NewItem = serde_json::from_value(json!({
            "schema_version": 1, "kind": "text", "text": text,
            "source": { "client": "test", "captured_at": "2026-12-16T12:00:00+08:00" },
            "idempotency_key": format!("item-{n:08}"),
        }))
        .unwrap();
        library.save(None, item, None, Shelf::Library).await.unwrap();
    }
    println!("saving 10,000 one by one: {:?}", start.elapsed());

    for (q, expected) in [
        ("赭石", Some(10)), // rare
        ("渲染", None),     // in nearly every item
        ("渲染 性能 frame", None),
        ("数", None), // one character, by prefix
        ("ren", None),
        ("没有这个词", Some(0)),
    ] {
        let filter = Filter { q: Some(q.into()), ..Filter::default() };
        let mut times = Vec::new();
        let mut found = 0;
        for _ in 0..20 {
            let start = Instant::now();
            found = library.find(&filter, 0, 60).await.unwrap().hits.len();
            times.push(start.elapsed());
        }
        times.sort();
        println!("{q}: {found} shown, middle {:?}, slowest {:?}", times[10], times[19]);
        assert!(expected.is_none_or(|n| n == found), "{q} gave {found}");
        assert!(times[10] < Duration::from_millis(200), "{q} is too slow");
    }
    let start = Instant::now();
    assert_eq!(library.rebuild_index().await.unwrap(), 10_000);
    println!("rebuilding the index: {:?}", start.elapsed());
}
