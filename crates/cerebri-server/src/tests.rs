//! The whole service over HTTP, with files in a temporary folder.

use std::path::Path;
use std::sync::Arc;

use cerebri_core::page::Fetcher;
use cerebri_core::{Library, Scope};
use reqwest::multipart::{Form, Part};
use reqwest::{Client, Method, Response, StatusCode};
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::app::App;

const MIXED: &[u8] = include_bytes!("../../cerebri-ocr/tests/mixed.png");

struct Service {
    base: String,
    http: Client,
    library: Arc<Library>,
    app: App,
    server: tokio::task::JoinHandle<()>,
}

async fn start(folder: &Path) -> Service {
    start_with(folder, None).await
}

/// With Zotero's local API somewhere else.
async fn start_with(folder: &Path, zotero: Option<url::Url>) -> Service {
    start_with_crossref(folder, zotero, None).await
}

/// And Crossref.
async fn start_with_crossref(
    folder: &Path,
    zotero: Option<url::Url>,
    crossref: Option<&str>,
) -> Service {
    // Tests never reach the real Crossref.
    let fetcher =
        Fetcher::unguarded().with_crossref(crossref.unwrap_or("http://127.0.0.1:9/works/"));
    let library =
        Library::open(&folder.join("files"), &folder.join("data"), cerebri_ocr::system(), fetcher)
            .await
            .unwrap();
    let library = Arc::new(library);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut app = App::new(library.clone(), port, "/usr/local/bin/cerebri".into()).unwrap();
    if let Some(zotero) = zotero {
        app.zotero = zotero;
    }
    let router = app.clone().router();
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let http = Client::builder().no_proxy().build().unwrap();
    Service { base: format!("http://127.0.0.1:{port}"), http, library, app, server }
}

impl Service {
    async fn token(&self, scopes: &[Scope]) -> String {
        self.library.create_token("test", scopes).await.unwrap()
    }

    async fn send(&self, token: &str, item: &Value, file: Option<&[u8]>) -> Response {
        let mut form = Form::new().text("item", item.to_string());
        if let Some(bytes) = file {
            form = form.part("file", Part::bytes(bytes.to_vec()).file_name("../x.png"));
        }
        let url = format!("{}/api/v1/items", self.base);
        self.http.post(url).bearer_auth(token).multipart(form).send().await.unwrap()
    }

    async fn get(&self, token: &str, path: &str) -> Response {
        let url = format!("{}/api/v1{path}", self.base);
        self.http.get(url).bearer_auth(token).send().await.unwrap()
    }

    async fn finish_jobs(&self) {
        while self.library.run_one().await.unwrap() {}
    }

    /// Signs in as a browser would and returns its cookie.
    async fn cookie(&self) -> String {
        let link = self.app.sign_in_link();
        let key = link.split_once("#key=").unwrap().1;
        let response = self.session(key).await;
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        let cookie = response.headers()["set-cookie"].to_str().unwrap();
        assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"));
        cookie.split(';').next().unwrap().to_owned()
    }

    async fn session(&self, key: &str) -> Response {
        let url = format!("{}/app/session", self.base);
        self.http.post(url).json(&json!({ "key": key })).send().await.unwrap()
    }
}

fn capture(key: &str, at: &str) -> Value {
    json!({
        "schema_version": 1,
        "kind": "image",
        "source": { "client": "oculi", "captured_at": at, "intent": "explicit" },
        "metadata": { "title": null, "tags": [] },
        "idempotency_key": key,
    })
}

async fn body(response: Response) -> Value {
    response.json().await.unwrap()
}

/// Kept for scripts/check.py, which compares it with spec/api-v1.yaml.
fn keep(schema: &str, name: &str, value: &Value) {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/contract");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(format!("{schema}.{name}.json")), value.to_string()).unwrap();
}

const EVENING: &str = "2026-12-16T23:50:05+08:00";

#[tokio::test(flavor = "multi_thread")]
async fn a_capture_is_stored_once_in_the_folder_of_its_day() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let token = service.token(&[Scope::ItemsWrite]).await;

    let first = service.send(&token, &capture("capture-1", EVENING), Some(MIXED)).await;
    assert_eq!(first.status(), StatusCode::CREATED);
    let first = body(first).await;
    keep("SavedItem", "created", &first);
    assert_eq!(first["folder"], "Daily captures/2026-12-16");
    let day = folder.path().join("files/Daily captures/2026-12-16");
    // On disk and untouched before any job has run.
    assert_eq!(std::fs::read(day.join("23-50-05 Capture.png")).unwrap(), MIXED);

    let again = service.send(&token, &capture("capture-1", EVENING), Some(MIXED)).await;
    assert_eq!(again.status(), StatusCode::OK);
    let again = body(again).await;
    keep("SavedItem", "again", &again);
    assert_eq!((&again["id"], &again["created"]), (&first["id"], &json!(false)));

    let other = capture("capture-1", "2026-12-16T23:51:00+08:00");
    let reused = service.send(&token, &other, Some(MIXED)).await;
    assert_eq!(reused.status(), StatusCode::CONFLICT);
    let reused = body(reused).await;
    keep("Error", "reused", &reused);
    assert_eq!(reused["error"]["code"], "idempotency_key_reused");

    // The same second, a different key: both are kept.
    let second = service.send(&token, &capture("capture-2", EVENING), Some(MIXED)).await;
    assert_eq!(second.status(), StatusCode::CREATED);
    assert!(day.join("23-50-05 Capture 2.png").is_file());
    assert_eq!(std::fs::read_dir(&day).unwrap().count(), 2);
    assert_eq!(std::fs::read_dir(folder.path().join("files/.incoming")).unwrap().count(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_published_sample_is_accepted() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let token = service.token(&[Scope::ItemsWrite]).await;
    for sample in [
        include_str!("../../../spec/fixtures/new-capture.json"),
        include_str!("../../../spec/fixtures/new-capture-with-source.json"),
    ] {
        let mut item: Value = serde_json::from_str(sample).unwrap();
        if !item["sha256"].is_null() {
            item["sha256"] = Value::Null; // It belongs to another image.
        }
        let response = service.send(&token, &item, Some(MIXED)).await;
        assert_eq!(response.status(), StatusCode::CREATED);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_capture_keeps_where_it_came_from() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let token = service.token(&[Scope::ItemsWrite, Scope::ItemsRead]).await;
    let with_source = |key: &str, source: Value| {
        let mut item = capture(key, EVENING);
        for (name, value) in source.as_object().unwrap() {
            item["source"][name] = value.clone();
        }
        item
    };
    let read = async |item: &Value| {
        let saved = body(service.send(&token, item, Some(MIXED)).await).await;
        let id = saved["id"].as_str().unwrap().to_owned();
        body(service.get(&token, &format!("/items/{id}")).await).await
    };

    let page = with_source(
        "from-a-page",
        json!({
            "url": "https://example.org/paper",
            "anchor": { "exact": "attention is all", "prefix": "the ", "suffix": null },
            "observed_by": { "url": "app_script", "anchor": "app_script" },
        }),
    );
    let item = read(&page).await;
    keep("Item", "with-source", &item);
    let found = &item["untrusted"]["provenance"];
    assert_eq!(
        (&found["level"], &found["by"], &found["confirmed"]),
        (&json!("captured"), &json!("client"), &json!(false))
    );
    assert_eq!(found["open_url"], "https://example.org/paper#:~:text=the-,attention%20is%20all");
    assert_eq!(found["work"], Value::Null);

    let reader = with_source(
        "from-a-reader",
        json!({
            "document": "zotero://open-pdf/library/items/ABCD1234",
            "page": 3,
            "observed_by": { "document": "accessibility", "page": "app_script" },
        }),
    );
    let found = &read(&reader).await["untrusted"]["provenance"];
    assert_eq!((&found["level"], &found["page"]), (&json!("captured"), &json!(3)));
    assert_eq!(found["open_url"], "zotero://open-pdf/library/items/ABCD1234?page=4");

    // A client that does not say how it saw the address only hints at it.
    let hinted = with_source("hinted-only", json!({ "url": "https://example.org/other" }));
    assert_eq!(read(&hinted).await["untrusted"]["provenance"]["level"], "matched");
    let nothing = read(&capture("nothing-said", EVENING)).await;
    assert_eq!(nothing["untrusted"]["provenance"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn many_senders_at_once_make_one_item() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let token = service.token(&[Scope::ItemsWrite, Scope::ItemsRead]).await;
    let item = capture("same-key-for-all", EVENING);
    let sends = (0..8).map(|_| service.send(&token, &item, Some(MIXED)));
    let mut created = 0;
    for response in futures(sends).await {
        created += usize::from(response.status() == StatusCode::CREATED);
        assert!(response.status().is_success());
    }
    assert_eq!(created, 1);
    let day = folder.path().join("files/Daily captures/2026-12-16");
    assert_eq!(std::fs::read_dir(day).unwrap().count(), 1);
}

async fn futures<F: Future>(all: impl Iterator<Item = F>) -> Vec<F::Output> {
    let mut running: Vec<_> = all.map(Box::pin).collect();
    let mut done: Vec<Option<F::Output>> = running.iter().map(|_| None).collect();
    std::future::poll_fn(|cx| {
        for (future, slot) in running.iter_mut().zip(&mut done) {
            if slot.is_none()
                && let std::task::Poll::Ready(value) = future.as_mut().poll(cx)
            {
                *slot = Some(value);
            }
        }
        if done.iter().all(Option::is_some) {
            std::task::Poll::Ready(())
        } else {
            std::task::Poll::Pending
        }
    })
    .await;
    done.into_iter().flatten().collect()
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn text_in_a_capture_is_found_after_a_restart() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let token = service.token(&[Scope::ItemsWrite, Scope::ItemsRead]).await;
    let saved = body(service.send(&token, &capture("capture-1", EVENING), Some(MIXED)).await).await;
    let id = saved["id"].as_str().unwrap().to_owned();

    // Stopped before the work was done.
    service.server.abort();
    drop(service);
    let service = start(folder.path()).await;
    service.finish_jobs().await;

    let status = body(service.get(&token, &format!("/items/{id}/status")).await).await;
    keep("ItemStatus", "done", &status);
    assert!(status["stages"].as_array().unwrap().iter().all(|s| s["state"] == "done"), "{status}");

    for query in ["检索", "时间", "报", "6.0ms", "6.0 ms", "PERFORM", "启动 cargo"] {
        let response = service
            .http
            .get(format!("{}/api/v1/search", service.base))
            .query(&[("q", query)])
            .bearer_auth(&token)
            .send()
            .await
            .unwrap();
        let found = body(response).await;
        assert_eq!(found["results"][0]["id"], id.as_str(), "{query}: {found}");
        assert_eq!(found["results"][0]["matched_in"], json!(["text_in_image"]), "{query}");
        assert!(found["results"][0]["untrusted"]["snippet"].is_string());
        keep("SearchPage", "found", &found);
    }
    for query in ["q=索检", "q=missing", "q=%22*", "color=%2300ff00"] {
        let found = body(service.get(&token, &format!("/search?{query}")).await).await;
        assert_eq!(found["results"], json!([]), "{query}");
    }
    let blue = body(service.get(&token, "/search?color=%23007aff").await).await;
    assert_eq!(blue["results"][0]["matched_in"], json!(["color"]));

    let item = body(service.get(&token, &format!("/items/{id}")).await).await;
    keep("Item", "image", &item);
    assert_eq!((&item["width"], &item["height"]), (&json!(900), &json!(420)));
    let list = body(service.get(&token, "/items?day=2026-12-16").await).await;
    keep("ItemPage", "day", &list);
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn tokens_open_only_what_they_name() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let write = service.token(&[Scope::ItemsWrite]).await;
    let other = service.token(&[Scope::ItemsWrite]).await;
    let saved = body(service.send(&write, &capture("capture-1", EVENING), Some(MIXED)).await).await;
    let id = saved["id"].as_str().unwrap();

    let health = service.http.get(format!("{}/api/v1/health", service.base)).send().await.unwrap();
    keep("Health", "now", &body(health).await);
    assert_eq!(service.get("wrong", "/items").await.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(service.get(&write, "/items").await.status(), StatusCode::FORBIDDEN);
    assert_eq!(service.get(&write, "/search?q=a").await.status(), StatusCode::FORBIDDEN);
    assert_eq!(service.get(&write, &format!("/items/{id}")).await.status(), StatusCode::FORBIDDEN);
    // One client cannot ask about another's items.
    let status = format!("/items/{id}/status");
    assert_eq!(service.get(&write, &status).await.status(), StatusCode::OK);
    assert_eq!(service.get(&other, &status).await.status(), StatusCode::NOT_FOUND);
    // No token opens the interface.
    let inside = format!("{}/app/tokens", service.base);
    let response = service.http.get(inside).bearer_auth(&write).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    for token in service.library.tokens().await.unwrap() {
        service.library.revoke_token(&token.id).await.unwrap();
    }
    assert_eq!(service.get(&write, &status).await.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test(flavor = "multi_thread")]
async fn web_pages_elsewhere_cannot_reach_the_service() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let cookie = service.cookie().await;
    let overview = format!("{}/app/overview?today=2026-12-16", service.base);
    for (name, value, expected) in [
        ("accept", "*/*", StatusCode::OK),
        ("host", "evil.example:80", StatusCode::FORBIDDEN),
        ("origin", "https://evil.example", StatusCode::FORBIDDEN),
        ("origin", "http://localhost:3000", StatusCode::FORBIDDEN),
        ("origin", "null", StatusCode::FORBIDDEN),
        ("sec-fetch-site", "same-site", StatusCode::FORBIDDEN),
    ] {
        let request = service.http.get(&overview).header("cookie", &cookie).header(name, value);
        assert_eq!(request.send().await.unwrap().status(), expected, "{name}: {value}");
    }
    assert_eq!(
        service.http.get(&overview).send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_sign_in_link_works_once() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let link = service.app.sign_in_link();
    let old = link.split_once("#key=").unwrap().1;
    service.cookie().await;
    assert_eq!(service.session(old).await.status(), StatusCode::UNAUTHORIZED);
    let file = crate::app::link_file(service.library.data());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), service.app.sign_in_link());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(file).unwrap().permissions().mode() & 0o777, 0o600);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_requests_save_nothing() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let token = service.token(&[Scope::ItemsWrite]).await;
    let good = capture("capture-1", EVENING);
    let with = |pointer: &str, value: Value| {
        let mut item = good.clone();
        let (parent, key) = pointer.rsplit_once('/').unwrap();
        item.pointer_mut(parent).unwrap()[key] = value;
        item
    };
    for (item, file, expected) in [
        (with("/schema_version", json!(2)), Some(MIXED), 400),
        (with("/idempotency_key", json!("short")), Some(MIXED), 400),
        (with("/source/captured_at", json!("2026-12-16T21:30:05")), Some(MIXED), 400),
        (with("/sha256", json!("0".repeat(64))), Some(MIXED), 400),
        (with("/kind", json!("link")), None, 400),
        (with("/kind", json!("text")), None, 400),
        (with("/kind", json!("pdf")), None, 400),
        (with("/source/document", json!("https://example.org/a.pdf")), Some(MIXED), 400),
        (with("/source/page", json!(3)), Some(MIXED), 400),
        (with("/source/page", json!(-1)), Some(MIXED), 400),
        (with("/source/url", json!("javascript:alert(1)")), Some(MIXED), 400),
        (with("/source/anchor", json!({ "exact": " " })), Some(MIXED), 400),
        (
            with("/source/anchor", json!({ "exact": "a", "prefix": "x".repeat(61) })),
            Some(MIXED),
            400,
        ),
        (with("/source/observed_by", json!({ "device": "user" })), Some(MIXED), 400),
        (with("/source/observed_by", json!({ "url": "guess" })), Some(MIXED), 400),
        (good.clone(), None, 400),
        (good.clone(), Some(b"%PDF-1.7 not an image".as_slice()), 415),
    ] {
        let response = service.send(&token, &item, file).await;
        assert_eq!(response.status().as_u16(), expected, "{item}");
        keep("Error", "bad-request", &body(response).await);
    }
    let files = folder.path().join("files");
    assert!(!files.join("Daily captures").exists());
    assert_eq!(std::fs::read_dir(files.join(".incoming")).unwrap().count(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_image_that_cannot_be_read_is_still_kept() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let token = service.token(&[Scope::ItemsWrite, Scope::ItemsRead]).await;
    let broken = &MIXED[..200];
    let saved =
        body(service.send(&token, &capture("capture-1", EVENING), Some(broken)).await).await;
    let id = saved["id"].as_str().unwrap();
    service.finish_jobs().await;
    let status = body(service.get(&token, &format!("/items/{id}/status")).await).await;
    let failed = |s: &Value| s["state"] == "failed" && s["error"].is_string();
    assert!(status["stages"].as_array().unwrap().iter().any(failed), "{status}");
    assert_eq!(service.get(&token, &format!("/items/{id}")).await.status(), StatusCode::OK);
    let item = service.library.item(id).await.unwrap();
    let path = service.library.original(&item).await.unwrap();
    assert_eq!(std::fs::read(path).unwrap(), broken);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_is_saved_first_and_read_later() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let token = service.token(&[Scope::ItemsWrite, Scope::ItemsRead]).await;
    let site = axum::Router::new()
        .route(
            "/a",
            axum::routing::get(async || {
                axum::response::Html(
                    "<title>渲染笔记</title><body><p>图集重建花了 6 毫秒</p></body>",
                )
            }),
        )
        .route("/private", axum::routing::get(async || StatusCode::FORBIDDEN));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, site).await.unwrap() });

    let link = |key: &str, path: &str| {
        let mut item = capture(key, EVENING);
        item["kind"] = json!("link");
        item["source"]["url"] = json!(format!("http://127.0.0.1:{port}{path}"));
        item
    };
    let page = body(service.send(&token, &link("link-key-1", "/a"), None).await).await;
    let locked = body(service.send(&token, &link("link-key-2", "/private"), None).await).await;
    // There before it was fetched, and found by its address.
    let found = body(service.get(&token, "/search?q=private").await).await;
    assert_eq!(found["results"][0]["id"], locked["id"]);

    service.finish_jobs().await;
    let found = body(service.get(&token, "/search?q=%E5%9B%BE%E9%9B%86").await).await;
    assert_eq!(found["results"][0]["id"], page["id"]);
    assert_eq!(found["results"][0]["untrusted"]["title"], "渲染笔记");
    let id = locked["id"].as_str().unwrap();
    let status = body(service.get(&token, &format!("/items/{id}/status")).await).await;
    assert_eq!(status["stages"][0]["state"], "failed");
}

#[tokio::test(flavor = "multi_thread")]
async fn pages_of_one_paper_share_its_work() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let token = service.token(&[Scope::ItemsWrite, Scope::ItemsRead]).await;
    const PAPER: &str = r#"<title>A paper</title>
        <meta name="citation_title" content="Attention Is All You Need">
        <meta name="citation_author" content="Vaswani, Ashish">
        <meta name="citation_publication_date" content="2017/06/12">
        <meta name="citation_doi" content="10.5555/3295222.3295349">"#;
    let site = axum::Router::new()
        .route("/abstract", axum::routing::get(async || axum::response::Html(PAPER)))
        .route("/full", axum::routing::get(async || axum::response::Html(PAPER)))
        .route("/blog", axum::routing::get(async || axum::response::Html("<title>Notes</title>")));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, site).await.unwrap() });
    let address = |path: &str| format!("http://127.0.0.1:{port}{path}");

    let link = |key: &str, path: &str| {
        let mut item = capture(key, EVENING);
        item["kind"] = json!("link");
        item["source"]["url"] = json!(address(path));
        item
    };
    let shot = |key: &str, url: String| {
        let mut item = capture(key, EVENING);
        item["source"]["url"] = json!(url);
        item["source"]["observed_by"] = json!({ "url": "app_script" });
        item
    };
    let mut ids = Vec::new();
    for (item, file) in [
        (link("abstract-page", "/abstract"), None),
        (link("full-text-page", "/full"), None),
        (shot("shot-of-the-paper", address("/abstract")), Some(MIXED)),
        (shot("shot-of-a-blog", address("/blog")), Some(MIXED)),
        (shot("shot-of-arxiv", "https://arxiv.org/abs/1706.03762v7".into()), Some(MIXED)),
    ] {
        let saved = body(service.send(&token, &item, file).await).await;
        ids.push(saved["id"].as_str().unwrap().to_owned());
    }
    service.finish_jobs().await;
    let mut found = Vec::new();
    for id in &ids {
        let item = body(service.get(&token, &format!("/items/{id}")).await).await;
        found.push(item["untrusted"]["provenance"].clone());
    }

    let work = &found[0]["work"];
    assert_eq!(work["doi"], "10.5555/3295222.3295349");
    assert_eq!(
        (&work["title"], &work["year"]),
        (&json!("Attention Is All You Need"), &json!(2017))
    );
    assert_eq!(work["authors"], json!(["Vaswani, Ashish"]));
    assert_eq!((&found[0]["level"], &found[0]["by"]), (&json!("matched"), &json!("page_meta")));
    assert_eq!(found[1]["work"]["id"], work["id"]);
    assert_eq!(found[2]["work"]["id"], work["id"]);
    // A page that names no paper leaves the capture as the client saw it.
    assert_eq!((&found[3]["level"], &found[3]["work"]), (&json!("captured"), &Value::Null));
    // arXiv is known from the address, without a fetch.
    assert_eq!(found[4]["work"]["arxiv"], "1706.03762");
    let status = body(service.get(&token, &format!("/items/{}/status", ids[3])).await).await;
    let source = status["stages"].as_array().unwrap().iter().find(|s| s["stage"] == "source");
    assert_eq!(source.unwrap()["state"], "skipped");
}

/// Zotero's local API as it answered on a Mac with Zotero 10, cut down.
fn zotero_site() -> axum::Router {
    use axum::extract::Path as Key;
    let annotation = |key: &str, kind: &str, text: &str, comment: &str, parent: &str, page: u32| {
        json!({ "key": key, "version": 0, "data": {
            "key": key, "version": 0, "itemType": "annotation", "parentItem": parent,
            "annotationType": kind, "annotationText": text, "annotationComment": comment,
            "annotationColor": "#ffd400", "annotationPageLabel": (page + 1).to_string(),
            "annotationPosition": json!({ "pageIndex": page, "rects": [[1.0, 2.0, 3.0, 4.0]] }).to_string(),
            "tags": [{ "tag": "review" }], "relations": {},
            "dateAdded": "2026-09-08T08:45:41Z", "dateModified": "2026-09-08T08:45:41Z" } })
    };
    let annotations = json!([
        annotation(
            "HIGHLT01",
            "highlight",
            "zwitterionic polymers resist fouling",
            "Key claim",
            "ATTACH01",
            9
        ),
        annotation("DRAWING1", "ink", "", "", "ATTACH01", 2),
        annotation("NOTEONLY", "note", "", "Read the methods again", "ATTACH02", 0),
        json!({ "key": "TOOLONG1", "data": { "key": "TOOLONG1", "itemType": "annotation",
            "parentItem": "ATTACH02", "annotationType": "highlight", "annotationText": "words",
            "tags": [{ "tag": "t".repeat(101) }] } }),
    ]);
    let items = json!({
        "ATTACH01": { "key": "ATTACH01", "itemType": "attachment", "parentItem": "PAPER001",
            "contentType": "application/pdf", "linkMode": "imported_url" },
        "ATTACH02": { "key": "ATTACH02", "itemType": "attachment",
            "contentType": "application/pdf", "linkMode": "imported_file" },
        "PAPER001": { "key": "PAPER001", "itemType": "journalArticle", "title": "Antifouling polymers",
            "creators": [{ "creatorType": "author", "firstName": "Ana", "lastName": "Lee" },
                         { "creatorType": "author", "name": "Polymer Consortium" }],
            "date": "2020-03-01", "DOI": "10.1021/ACS.CHEMREV.0C00001",
            "url": "https://pubs.acs.org/doi/10.1021/acs.chemrev.0c00001", "extra": "" },
    });
    axum::Router::new()
        .route(
            "/api/users/0/items",
            axum::routing::get(async move || {
                ([("Total-Results", "4")], axum::Json(annotations.clone()))
            }),
        )
        .route(
            "/api/users/0/items/{key}",
            axum::routing::get(async move |Key(key): Key<String>| match items.get(&key) {
                Some(data) => Ok(axum::Json(json!({ "key": key, "data": data }))),
                None => Err(StatusCode::NOT_FOUND),
            }),
        )
}

#[tokio::test(flavor = "multi_thread")]
async fn zotero_annotations_come_in_once_with_their_paper() {
    let site = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let zotero = format!("http://{}/api/users/0/", site.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(site, zotero_site()).await.unwrap() });
    let folder = TempDir::new().unwrap();
    let service = start_with(folder.path(), Some(url::Url::parse(&zotero).unwrap())).await;
    let cookie = service.cookie().await;
    let sync = async || {
        let url = format!("{}/app/zotero/sync", service.base);
        let response = service.http.post(url).header("cookie", &cookie).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        body(response).await
    };

    assert_eq!(sync().await, json!({ "added": 2, "known": 0, "skipped": 2 }));
    assert_eq!(sync().await, json!({ "added": 0, "known": 2, "skipped": 2 }));

    let page = service.library.find(&cerebri_core::Filter::default(), 0, 10).await.unwrap();
    assert_eq!(page.hits.len(), 2);
    let highlight = page
        .hits
        .iter()
        .find(|h| h.item.body.as_deref() == Some("zwitterionic polymers resist fouling"));
    let highlight = &highlight.unwrap().item;
    assert_eq!(
        (highlight.note.as_deref(), highlight.tags()),
        (Some("Key claim"), vec!["review".to_owned()])
    );
    let found = service.library.provenance(highlight).await.unwrap().unwrap();
    assert_eq!(
        (found.level, found.by.as_str(), found.page),
        (cerebri_core::Level::Synced, "zotero", Some(9))
    );
    assert_eq!(
        found.open_url.as_deref(),
        Some("zotero://open-pdf/library/items/ATTACH01?annotation=HIGHLT01&page=10")
    );
    let work = found.work.unwrap();
    assert_eq!(
        (work.doi.as_deref(), work.zotero_key.as_deref()),
        (Some("10.1021/acs.chemrev.0c00001"), Some("PAPER001"))
    );
    assert_eq!(work.authors, ["Lee, Ana", "Polymer Consortium"]);
    assert_eq!((work.title.as_deref(), work.year), (Some("Antifouling polymers"), Some(2020)));
    // Zotero said what it is; the publisher's page is not fetched for it.
    let stages = service.library.jobs(highlight).await.unwrap();
    assert!(stages.iter().all(|s| s.stage != cerebri_core::Stage::Source), "{stages:?}");

    // A note without a paper above it keeps its place, and no work.
    let note = page.hits.iter().find(|h| h.item.body.as_deref() == Some("Read the methods again"));
    let found = service.library.provenance(&note.unwrap().item).await.unwrap().unwrap();
    assert_eq!((found.level, found.work), (cerebri_core::Level::Synced, None));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paper_lists_its_items_and_its_metadata() {
    let site = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let zotero = format!("http://{}/api/users/0/", site.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(site, zotero_site()).await.unwrap() });
    let folder = TempDir::new().unwrap();
    let service = start_with(folder.path(), Some(url::Url::parse(&zotero).unwrap())).await;
    let token = service.token(&[Scope::ItemsWrite]).await;
    let cookie = service.cookie().await;
    let app = |path: &str| format!("{}/app{path}", service.base);
    service.http.post(app("/zotero/sync")).header("cookie", &cookie).send().await.unwrap();
    // A capture of the same paper's page, by its address alone.
    let mut shot = capture("shot-of-the-paper", EVENING);
    shot["source"]["url"] = json!("https://doi.org/10.1021/acs.chemrev.0c00001");
    shot["source"]["observed_by"] = json!({ "url": "app_script" });
    service.send(&token, &shot, Some(MIXED)).await;
    // And one that names an app as where it came from.
    let mut odd = capture("names-an-app", EVENING);
    odd["source"]["document"] = json!("file:///Applications/Calculator.app");
    let odd = body(service.send(&token, &odd, Some(MIXED)).await).await;
    service.finish_jobs().await;

    let works =
        body(service.http.get(app("/works")).header("cookie", &cookie).send().await.unwrap()).await;
    assert_eq!(works.as_array().unwrap().len(), 1, "{works}");
    assert_eq!(works[0]["items"], 2);
    assert_eq!(works[0]["csl"]["DOI"], "10.1021/acs.chemrev.0c00001");
    assert_eq!(works[0]["csl"]["author"][0], json!({ "family": "Lee", "given": "Ana" }));
    let id = works[0]["work"]["id"].as_str().unwrap();
    let items = app(&format!("/items?work={id}"));
    let items = body(service.http.get(items).header("cookie", &cookie).send().await.unwrap()).await;
    assert_eq!(items["items"].as_array().unwrap().len(), 2);

    let one = items["items"][0]["id"].as_str().unwrap();
    let read = service.http.get(app(&format!("/items/{one}"))).header("cookie", &cookie);
    assert_eq!(body(read.send().await.unwrap()).await["provenance"]["work"]["id"], id);
    let odd = odd["id"].as_str().unwrap();
    let opened =
        service.http.post(app(&format!("/items/{odd}/open-source"))).header("cookie", &cookie);
    assert_eq!(opened.send().await.unwrap().status(), StatusCode::NOT_FOUND);

    let exported = service.library.export(folder.path()).await.unwrap();
    let library = std::fs::read(exported.folder.join("library.json")).unwrap();
    let library: Value = serde_json::from_slice(&library).unwrap();
    assert_eq!(library["works"][0]["DOI"], "10.1021/acs.chemrev.0c00001");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_signed_in_page_asks_where_a_paste_came_from() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let url = format!("{}/app/pasteboard-source", service.base);
    let stranger = service.http.get(&url).send().await.unwrap();
    assert_eq!(stranger.status(), StatusCode::UNAUTHORIZED);
    let cookie = service.cookie().await;
    let answer = body(service.http.get(&url).header("cookie", &cookie).send().await.unwrap()).await;
    // What it holds depends on this Mac's pasteboard; its shape does not.
    assert!(answer.as_object().unwrap().contains_key("source"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_doi_alone_gets_its_title_from_crossref() {
    use axum::extract::Path as Doi;
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen = asked.clone();
    let crossref = axum::Router::new().route(
        "/works/{*doi}",
        axum::routing::get(async move |Doi(doi): Doi<String>| {
            seen.lock().unwrap().push(doi.clone());
            axum::Json(json!({ "message": { "DOI": doi, "title": ["Antifouling polymers"],
                "author": [{ "given": "Ana", "family": "Lee" }],
                "issued": { "date-parts": [[2020, 3]] } } }))
        }),
    );
    let site = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/works/", site.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(site, crossref).await.unwrap() });
    let folder = TempDir::new().unwrap();
    let service = start_with_crossref(folder.path(), None, Some(&base)).await;
    let token = service.token(&[Scope::ItemsWrite, Scope::ItemsRead]).await;

    let shot = |key: &str| {
        let mut item = capture(key, EVENING);
        item["source"]["url"] = json!("https://doi.org/10.1021/acs.chemrev.0c00001");
        item["source"]["observed_by"] = json!({ "url": "app_script" });
        item
    };
    let first = body(service.send(&token, &shot("first-shot"), Some(MIXED)).await).await;
    service.finish_jobs().await;
    service.send(&token, &shot("second-shot"), Some(MIXED)).await;
    service.finish_jobs().await;

    let id = first["id"].as_str().unwrap();
    let work = &body(service.get(&token, &format!("/items/{id}")).await).await["untrusted"]["provenance"]
        ["work"];
    assert_eq!((&work["title"], &work["year"]), (&json!("Antifouling polymers"), &json!(2020)));
    assert_eq!(work["authors"], json!(["Lee, Ana"]));
    // Asked once: the second capture found the work complete.
    assert_eq!(*asked.lock().unwrap(), ["10.1021/acs.chemrev.0c00001"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_closed_zotero_is_said_plainly() {
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let zotero = format!("http://{}/api/users/0/", closed.local_addr().unwrap());
    drop(closed);
    let folder = TempDir::new().unwrap();
    let service = start_with(folder.path(), Some(url::Url::parse(&zotero).unwrap())).await;
    let cookie = service.cookie().await;
    let url = format!("{}/app/zotero", service.base);
    let state = body(service.http.get(&url).header("cookie", &cookie).send().await.unwrap()).await;
    assert_eq!(state["on"], false);
    let turned = service.http.put(&url).header("cookie", &cookie).json(&json!({ "on": true }));
    assert_eq!(body(turned.send().await.unwrap()).await["on"], true);

    let response =
        service.http.post(format!("{url}/sync")).header("cookie", &cookie).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(body(response).await["error"]["message"], "Zotero is not open.");
    let state = body(service.http.get(&url).header("cookie", &cookie).send().await.unwrap()).await;
    assert_eq!(state["last_error"], "Zotero is not open.");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_users_words_stay_and_are_found() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let token = service.token(&[Scope::ItemsWrite, Scope::ItemsRead]).await;
    let saved = body(service.send(&token, &capture("capture-1", EVENING), Some(MIXED)).await).await;
    let url = format!("{}/app/items/{}", service.base, saved["id"].as_str().unwrap());
    let cookie = service.cookie().await;
    let edit =
        json!({ "title": "帧时间", "note": "Split the upload", "tags": ["Rust", "rust", "性能"] });
    let edited =
        service.http.patch(&url).header("cookie", &cookie).json(&edit).send().await.unwrap();
    assert_eq!(body(edited).await["tags"], json!(["Rust", "性能"]));

    // Processing, repeating it and rebuilding the index change none of it.
    service.finish_jobs().await;
    let again = format!("{url}/stages/text");
    let response = service.http.post(again).header("cookie", &cookie).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    service.finish_jobs().await;
    assert_eq!(service.library.rebuild_index().await.unwrap(), 1);
    for (query, place) in [("upload", "note"), ("帧时", "title"), ("性能", "tags")] {
        let found = body(service.get(&token, &format!("/search?q={query}")).await).await;
        let places = found["results"][0]["matched_in"].as_array().unwrap();
        assert!(places.contains(&json!(place)), "{query}: {found}");
    }
    let tagged = body(service.get(&token, "/search?tag=RUST").await).await;
    assert_eq!(tagged["results"].as_array().unwrap().len(), 1);

    service.library.rename_tag("rust", "Systems", false).await.unwrap();
    let found = body(service.get(&token, "/search?q=systems").await).await;
    assert_eq!(found["results"].as_array().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_trash_gives_everything_back() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let token = service.token(&[Scope::ItemsWrite, Scope::ItemsRead]).await;
    let saved = body(service.send(&token, &capture("capture-1", EVENING), Some(MIXED)).await).await;
    let id = saved["id"].as_str().unwrap();
    let files = folder.path().join("files");
    let place = files.join("Daily captures/2026-12-16/23-50-05 Capture.png");

    service.library.trash(id).await.unwrap();
    assert!(!place.exists());
    assert_eq!(service.get(&token, &format!("/items/{id}")).await.status(), StatusCode::NOT_FOUND);
    // Something else took the name in the meantime.
    std::fs::write(&place, b"mine").unwrap();
    service.library.restore(id).await.unwrap();
    assert_eq!(std::fs::read(&place).unwrap(), b"mine");
    let item = service.library.item(id).await.unwrap();
    let back = service.library.original(&item).await.unwrap();
    assert_eq!(std::fs::read(&back).unwrap(), MIXED);

    // Renamed and moved in Finder, then deleted there.
    std::fs::rename(&back, files.join("renamed.png")).unwrap();
    let found = service.library.original(&item).await.unwrap();
    assert!(found.ends_with("renamed.png"));
    std::fs::remove_file(found).unwrap();
    assert!(service.library.original(&item).await.is_err());
    assert_eq!(service.get(&token, &format!("/items/{id}")).await.status(), StatusCode::OK);
}

// --- Agents -----------------------------------------------------------------

const AGENT: [Scope; 4] =
    [Scope::ItemsRead, Scope::OriginalsRequest, Scope::SuggestionsWrite, Scope::TasksWork];

fn understood() -> Value {
    json!({
        "schema_version": 1, "model": "claude-haiku-5-5", "title": "Orange poster",
        "caption": "A poster with brown bars.", "content_type": "design",
        "tags": ["poster", "color"], "search_aliases": ["海报", "暖色"],
        "key_points": [{ "text": "Bars rise", "from": "image" }],
    })
}

impl Service {
    async fn post(&self, token: &str, path: &str, body: Value) -> Response {
        let url = format!("{}/api/v1{path}", self.base);
        self.http.post(url).bearer_auth(token).json(&body).send().await.unwrap()
    }

    /// As the signed-in user.
    async fn own(&self, cookie: &str, method: Method, path: &str, body: Value) -> Response {
        let url = format!("{}/app{path}", self.base);
        self.http.request(method, url).header("cookie", cookie).json(&body).send().await.unwrap()
    }

    async fn with_claim(&self, method: &str, token: &str, task: &Value, what: &str) -> Response {
        let id = task["id"].as_str().unwrap();
        let url = format!("{}/api/v1/tasks/{id}/{what}", self.base);
        let claim = task["claim_id"].as_str().unwrap();
        let request = self.http.request(method.parse().unwrap(), url);
        let request = request.bearer_auth(token).header("cerebri-claim", claim);
        let request = if method == "PUT" { request.json(&understood()) } else { request };
        request.send().await.unwrap()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_works_through_the_queue_without_touching_what_the_user_wrote() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let writer = service.token(&[Scope::ItemsWrite]).await;
    // Before any agent is connected nothing is queued for one.
    service.send(&writer, &capture("before-agents", EVENING), Some(MIXED)).await;
    let agent = service.token(&AGENT).await;
    let mut automatic = capture("automatic-1", EVENING);
    automatic["source"]["intent"] = json!("automatic");
    service.send(&writer, &automatic, Some(MIXED)).await;
    let mut chosen = capture("on-purpose", EVENING);
    chosen["metadata"]["tags"] = json!(["mine"]);
    let id = body(service.send(&writer, &chosen, Some(MIXED)).await).await["id"].clone();

    // The text is read first, because it helps the agent.
    let early = body(service.post(&agent, "/tasks/claim", json!({})).await).await;
    assert_eq!(early["tasks"], json!([]));
    service.finish_jobs().await;
    let work = body(service.post(&agent, "/tasks/claim", json!({ "limit": 5 })).await).await;
    keep("TaskList", "one", &work);
    let tasks = work["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 1, "only what was saved on purpose");
    let task = &tasks[0];
    assert_eq!(task["id"], id);
    assert!(task["item"]["untrusted"]["text_in_image"].as_str().unwrap().contains("启动时间"));

    // Images need a permission of their own.
    let image = service.with_claim("GET", &agent, task, "image").await;
    assert_eq!(image.status(), StatusCode::FORBIDDEN);
    let image = body(image).await;
    keep("Error", "images-off", &image);
    assert_eq!(image["error"]["code"], "images_off");

    // Hidden from others while it is held.
    let other = service.token(&AGENT).await;
    let nothing = body(service.post(&other, "/tasks/claim", json!({})).await).await;
    assert_eq!(nothing["tasks"], json!([]));
    let stolen = service.with_claim("PUT", &other, task, "result").await;
    assert_eq!(body(stolen).await["error"]["code"], "claim_expired");

    let done = service.with_claim("PUT", &agent, task, "result").await;
    assert_eq!(done.status(), StatusCode::OK);
    let done = body(done).await;
    keep("SuggestionReceipt", "done", &done);
    assert_eq!(done["stored"], 3);
    let twice = service.with_claim("PUT", &agent, task, "result").await;
    assert_eq!(twice.status(), StatusCode::OK);

    let path = format!("/items/{}", id.as_str().unwrap());
    let item = body(service.get(&agent, &path).await).await;
    keep("Item", "with-ai", &item);
    assert_eq!(item["tags"], json!(["mine"]), "suggestions are not the user's tags");
    assert_eq!(item["ai"]["content_type"], "design");
    // Found by a word only the agent wrote.
    let found = body(service.get(&agent, "/search?q=暖色").await).await;
    assert_eq!(found["results"][0]["matched_in"], json!(["caption"]));
    let typed = body(service.get(&agent, "/search?q=type:design").await).await;
    assert_eq!(typed["results"].as_array().unwrap().len(), 1);

    let cookie = service.cookie().await;
    let accept = json!({ "title": false, "tags": ["poster"] });
    service.own(&cookie, Method::POST, &format!("{path}/suggestions"), accept).await;
    let refuse = json!({ "title": true, "tags": [] });
    let dismiss = format!("{path}/suggestions/dismiss");
    service.own(&cookie, Method::POST, &dismiss, refuse).await;
    let item = service.own(&cookie, Method::GET, &path, json!({})).await;
    let item = body(item).await;
    assert_eq!(item["tags"], json!(["mine", "poster"]));
    assert_eq!(item["ai"]["suggestions"], json!({ "title": null, "tags": ["color"] }));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_original_is_seen_once_and_only_after_the_user_agrees() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let writer = service.token(&[Scope::ItemsWrite]).await;
    let agent = service.token(&AGENT).await;
    let id = body(service.send(&writer, &capture("capture-1", EVENING), Some(MIXED)).await).await;
    let path = format!("/items/{}/original-requests", id["id"].as_str().unwrap());

    let refused = service.post(&writer, &path, json!({ "reason": "x" })).await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    let asked = service.post(&agent, &path, json!({ "reason": "To compare the colours" })).await;
    assert_eq!(asked.status(), StatusCode::ACCEPTED);
    let asked = body(asked).await;
    keep("Approval", "pending", &asked);
    let request = format!("/original-requests/{}", asked["id"].as_str().unwrap());
    let original = format!("{request}/original");
    let early = body(service.get(&agent, &original).await).await;
    assert_eq!(early["error"]["code"], "approval_pending");

    let cookie = service.cookie().await;
    let open = service.own(&cookie, Method::GET, "/approvals", json!({})).await;
    assert_eq!(body(open).await[0]["reason"], "To compare the colours");
    let answer = format!("/approvals/{}", asked["id"].as_str().unwrap());
    let yes = service.own(&cookie, Method::POST, &answer, json!({ "allow": true })).await;
    assert_eq!(yes.status(), StatusCode::NO_CONTENT);
    let stranger = service.token(&AGENT).await;
    assert_eq!(service.get(&stranger, &original).await.status(), StatusCode::NOT_FOUND);
    let seen = service.get(&agent, &original).await;
    assert_eq!(seen.headers()["cache-control"], "no-store");
    assert_eq!(&seen.bytes().await.unwrap()[..], MIXED);
    let again = body(service.get(&agent, &original).await).await;
    keep("Error", "approval-closed", &again);
    assert_eq!(again["error"]["code"], "approval_closed");

    let no = body(service.post(&agent, &path, json!({ "reason": "Again" })).await).await;
    let answer = format!("/approvals/{}", no["id"].as_str().unwrap());
    service.own(&cookie, Method::POST, &answer, json!({ "allow": false })).await;
    let original = format!("/original-requests/{}/original", no["id"].as_str().unwrap());
    assert_eq!(service.get(&agent, &original).await.status(), StatusCode::CONFLICT);

    let log = body(service.own(&cookie, Method::GET, "/agents/log", json!({})).await).await;
    let actions: Vec<&str> =
        log.as_array().unwrap().iter().map(|l| l["action"].as_str().unwrap()).collect();
    assert_eq!(actions, ["ask for original", "see original", "ask for original"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_kept_from_agents_does_not_exist_for_them() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let writer = service.token(&[Scope::ItemsWrite]).await;
    let agent = service.token(&AGENT).await;
    let mut item = capture("secret-thing", EVENING);
    item["metadata"]["tags"] = json!(["passport"]);
    let id = body(service.send(&writer, &item, Some(MIXED)).await).await;
    let id = id["id"].as_str().unwrap().to_owned();
    let mut open = capture("open-thing", "2026-12-15T10:00:00+08:00");
    open["metadata"]["title"] = json!("Open");
    service.send(&writer, &open, Some(MIXED)).await;
    service.finish_jobs().await;

    let cookie = service.cookie().await;
    let hide = json!({ "path": "Daily captures/2026-12-16", "private": true });
    service.own(&cookie, Method::PUT, "/private-folders", hide).await;

    let found = body(service.get(&agent, "/search?q=启动").await).await;
    assert_eq!(found["results"].as_array().unwrap().len(), 1);
    let recent = body(service.get(&agent, "/items").await).await;
    assert_eq!(recent["items"].as_array().unwrap().len(), 1);
    let missing = service.get(&agent, "/items/0000000000").await;
    let hidden = service.get(&agent, &format!("/items/{id}")).await;
    assert_eq!((missing.status(), body(missing).await), (hidden.status(), body(hidden).await));
    for (path, sent) in [
        (format!("/items/{id}/suggestions"), understood()),
        (format!("/items/{id}/original-requests"), json!({ "reason": "x" })),
    ] {
        assert_eq!(service.post(&agent, &path, sent).await.status(), StatusCode::NOT_FOUND);
    }
    let work = body(service.post(&agent, "/tasks/claim", json!({})).await).await;
    assert_eq!((work["tasks"].as_array().unwrap().len(), &work["waiting"]), (1, &json!(0)));
    assert!(!work.to_string().contains("passport"), "known tags give nothing away");
    // The user still finds it.
    let own = service.own(&cookie, Method::GET, "/items?q=启动", json!({})).await;
    assert_eq!(body(own).await["items"].as_array().unwrap().len(), 2);
}

struct Pretend;

impl cerebri_core::Model for Pretend {
    fn name(&self) -> &str {
        "pretend"
    }

    fn ask(&self, question: cerebri_core::Question) -> cerebri_core::Asking<'_> {
        Box::pin(async move {
            let value = if question.image.is_some() {
                let mut value = understood();
                for name in ["schema_version", "model"] {
                    value.as_object_mut().unwrap().remove(name);
                }
                value
            } else {
                json!({ "subjects": [["海报", "poster"]], "without": [], "kind": null,
                    "from": null, "to": null, "color": "orange" })
            };
            Ok(cerebri_core::Answer { value, model: "p-1".into(), tokens_in: 10, tokens_out: 2 })
        })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connected_model_describes_what_was_chosen_until_the_limit() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let writer = service.token(&[Scope::ItemsWrite]).await;
    let settings = cerebri_core::Settings {
        provider: Some("codex".into()),
        monthly_limit: Some(1),
        ..Default::default()
    };
    service.library.set_settings(&settings).await.unwrap();
    service.library.set_model(Some(Arc::new(Pretend)));
    for key in ["capture-1", "capture-2"] {
        service.send(&writer, &capture(key, EVENING), Some(MIXED)).await;
    }
    service.finish_jobs().await;
    assert_eq!(service.library.usage().await.unwrap().calls, 1);
    assert_eq!(service.library.overview("2026-12-16").await.unwrap().for_agents, 1);
    assert!(service.library.parse_sentence("橙色海报", "2026-12-16").await.is_err());

    let more = cerebri_core::Settings { monthly_limit: None, ..settings };
    service.library.set_settings(&more).await.unwrap();
    service.finish_jobs().await;
    assert_eq!(service.library.usage().await.unwrap().calls, 2);
    let query = service.library.parse_sentence("橙色海报", "2026-12-16").await.unwrap();
    assert_eq!(query, "(海报 OR poster) color:orange");
}

// --- Reading and organising ---------------------------------------------------

const REPORT: &[u8] = include_bytes!("../../cerebri-ocr/tests/report.pdf");
const SCAN: &[u8] = include_bytes!("../../cerebri-ocr/tests/scan.pdf");
const HEIC: &[u8] = include_bytes!("../../cerebri-ocr/tests/mixed.heic");

impl Service {
    async fn upload(&self, cookie: &str, item: Value, file: Option<(&str, Vec<u8>)>) -> Response {
        let mut form = Form::new().text("item", item.to_string());
        if let Some((name, bytes)) = file {
            form = form.part("file", Part::bytes(bytes).file_name(name.to_owned()));
        }
        let url = format!("{}/app/items", self.base);
        self.http.post(url).header("cookie", cookie).multipart(form).send().await.unwrap()
    }

    async fn found(&self, cookie: &str, query: &str) -> Vec<String> {
        let path = format!("/items?{query}");
        let found = body(self.own(cookie, Method::GET, &path, Value::Null).await).await;
        let items = found["items"].as_array().unwrap().iter();
        items.map(|i| i["id"].as_str().unwrap().to_owned()).collect()
    }
}

fn thing(kind: &str, key: &str) -> Value {
    let mut item = capture(key, EVENING);
    item["kind"] = json!(kind);
    item
}

fn id(value: &Value) -> String {
    value["id"].as_str().unwrap().to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn pdf_heic_and_other_files_are_kept_and_found_by_their_text() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let me = service.cookie().await;
    let mut ids = Vec::new();
    for (kind, name, bytes) in [
        ("pdf", "report.pdf", REPORT.to_vec()),
        ("pdf", "scan.pdf", SCAN.to_vec()),
        ("image", "photo.heic", HEIC.to_vec()),
        ("file", "notes.csv", "城市,温度\nOslo,-4".into()),
        ("file", "evil.html", b"<!doctype html><script>1</script>".to_vec()),
        ("file", "blob.bin", vec![0, 159, 146, 150]),
    ] {
        let saved =
            service.upload(&me, thing(kind, &format!("key-{name}")), Some((name, bytes))).await;
        assert_eq!(saved.status(), StatusCode::CREATED, "{name}");
        ids.push(id(&body(saved).await));
    }
    service.finish_jobs().await;
    let month = folder.path().join("files/Library/2026/12");
    assert_eq!(std::fs::read(month.join("report.pdf")).unwrap(), REPORT);
    assert!(month.join("notes.csv").is_file() && month.join("photo.heic").is_file());

    for (words, at) in [("Revenue", 0), ("温度", 3)] {
        assert_eq!(service.found(&me, &format!("q={words}")).await, [ids[at].clone()], "{words}");
    }
    // Words in pictures: the scan and the photo show the same sample.
    let mut seen = service.found(&me, "q=Performance").await;
    seen.sort();
    assert_eq!(seen, [ids[1].clone(), ids[2].clone()]);

    let report =
        body(service.own(&me, Method::GET, &format!("/items/{}", ids[0]), Value::Null).await).await;
    assert_eq!(report["title"], "Quarterly Report");
    assert_eq!(report["sheets"], json!([[400.0, 300.0], [300.0, 400.0]]));
    assert!(report["has_thumbnail"].as_bool().unwrap());
    let failed = |v: &Value| v["stages"].as_array().unwrap().iter().any(|s| s["state"] == "failed");
    assert!(!failed(&report), "{report}");
    let page = format!("/items/{}/pages/1", ids[0]);
    assert!(
        body(service.own(&me, Method::GET, &page, Value::Null).await).await[0]["text"]
            == "Second page"
    );
    let image =
        service.own(&me, Method::GET, &format!("{page}/image?width=300"), Value::Null).await;
    assert!(image.bytes().await.unwrap().starts_with(b"\x89PNG"));
    let view = service.own(&me, Method::GET, &format!("/items/{}/view", ids[2]), Value::Null).await;
    assert_eq!(view.headers()["content-type"], "image/png");

    // A saved page never opens as a page of this origin.
    let evil =
        service.own(&me, Method::GET, &format!("/items/{}/original", ids[4]), Value::Null).await;
    assert_eq!(evil.headers()["content-type"], "application/octet-stream");
    assert!(evil.headers()["content-disposition"].to_str().unwrap().starts_with("attachment"));

    let wrong =
        service.upload(&me, thing("pdf", "key-wrong"), Some(("a.pdf", MIXED.to_vec()))).await;
    assert_eq!(wrong.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_is_kept_whole_and_highlights_survive_a_new_copy() {
    use axum::response::{Html, IntoResponse};
    use axum::routing::get;
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let me = service.cookie().await;
    let site = axum::Router::new()
        .route("/post", get(async || {
            Html("<html><head><title>Atlas</title><link rel=stylesheet href=/s.css><script src=/x.js></script></head>
              <body onload=\"steal()\"><article><h1>Atlas</h1><p>The atlas is rebuilt every time a glyph is missing, which
              takes long and is seen by the reader as a short stop. 图集重建 takes 12 ms. A second sentence makes this long enough
              to count as the main text of the page, and a third one does no harm to anyone here at all.</p>
              <img data-src=\"/a.png\" src=\"data:image/gif;base64,R0\"><a href=\"/next\">next</a><a href=\"javascript:bad()\">bad</a>
              <iframe src=\"http://evil.example\"></iframe></article></body></html>")
        }))
        .route("/s.css", get(async || ([("content-type", "text/css")], "@import '/t.css'; body{background:url(a.png)} </style><script>no()</script>")))
        .route("/t.css", get(async || ([("content-type", "text/css")], "p{color:red}")))
        .route("/a.png", get(async || ([("content-type", "image/png")], MIXED).into_response()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/post", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, site).await.unwrap() });

    let mut link = thing("link", "key-page-1");
    link["source"]["url"] = json!(format!("{address}?utm_source=x"));
    let saved = id(&body(service.upload(&me, link.clone(), None).await).await);
    service.finish_jobs().await;
    let page =
        service.own(&me, Method::GET, &format!("/items/{saved}/snapshot"), Value::Null).await;
    let policy = page.headers()["content-security-policy"].to_str().unwrap().to_owned();
    assert!(policy.contains("sandbox") && !policy.contains("script"), "{policy}");
    let html = page.text().await.unwrap();
    assert!(html.contains("图集重建") && html.contains("data:image/png;base64,"), "{html}");
    assert!(html.contains("data:text/css;base64,") && html.contains("/next\""));
    for bad in ["<script src", "</style><script", "onload", "javascript:", "<iframe"] {
        assert!(!html.contains(bad), "{bad} in {html}");
    }

    // The same address again offers the one that is there.
    link["source"]["url"] = json!(format!("{address}#part"));
    let again = service.upload(&me, link, None).await;
    assert_eq!(again.status(), StatusCode::CONFLICT);
    let again = body(again).await;
    assert_eq!(
        (&again["error"]["code"], &again["error"]["item_id"]),
        (&json!("already_saved"), &json!(saved))
    );

    let mark = json!({ "color": "green", "quote": "图集重建", "before": "stop. ", "after": " takes", "start": 5 });
    let made = service.own(&me, Method::POST, &format!("/items/{saved}/highlights"), mark).await;
    assert_eq!(made.status(), StatusCode::CREATED);
    let mark = id(&body(made).await);
    service
        .own(&me, Method::PATCH, &format!("/highlights/{mark}"), json!({ "note": "慢的原因" }))
        .await;
    assert_eq!(service.found(&me, "q=原因").await, std::slice::from_ref(&saved));
    service.own(&me, Method::POST, &format!("/items/{saved}/stages/page"), Value::Null).await;
    service.finish_jobs().await;
    let item =
        body(service.own(&me, Method::GET, &format!("/items/{saved}"), Value::Null).await).await;
    assert_eq!(item["highlights"][0]["note"], "慢的原因");
    let all = body(service.own(&me, Method::GET, "/highlights", Value::Null).await).await;
    assert_eq!(all[0]["item"]["id"], json!(saved));
    service.own(&me, Method::DELETE, &format!("/highlights/{mark}"), Value::Null).await;
    assert!(service.found(&me, "q=原因").await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_singlefile_upload_is_the_page_and_nothing_is_fetched() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let token = service.token(&[Scope::ItemsWrite]).await;
    let page = "<!DOCTYPE html><html><title>Behind a login</title><body><main>只有登录后才能看到的内容</main>";
    let send = |origin: &'static str| {
        let form = Form::new()
            .text("url", "http://127.0.0.1:9/private")
            .part("file", Part::bytes(page.as_bytes().to_vec()).file_name("page.html"));
        let url = format!("{}/api/v1/pages/singlefile", service.base);
        service.http.post(url).bearer_auth(&token).header("origin", origin).multipart(form).send()
    };
    let first = send("chrome-extension://abcdef").await.unwrap();
    assert_eq!(first.status(), StatusCode::CREATED);
    let first = body(first).await;
    keep("SavedPage", "created", &first);
    assert_eq!(body(send("chrome-extension://abcdef").await.unwrap()).await["created"], false);
    assert_eq!(send("https://evil.example").await.unwrap().status(), StatusCode::FORBIDDEN);
    service.finish_jobs().await;
    let me = service.cookie().await;
    assert_eq!(service.found(&me, "q=登录").await, [id(&first)]);
    let kept = service
        .own(&me, Method::GET, &format!("/items/{}/snapshot", id(&first)), Value::Null)
        .await;
    assert_eq!(kept.text().await.unwrap(), page);
    // An extension has no way into the interface.
    let url = format!("{}/app/days", service.base);
    let peek =
        service.http.get(url).header("cookie", &me).header("origin", "chrome-extension://abcdef");
    assert_eq!(peek.send().await.unwrap().status(), StatusCode::FORBIDDEN);
}

#[tokio::test(flavor = "multi_thread")]
async fn collections_archive_and_tags_put_things_in_order() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let me = service.cookie().await;
    let mut ids = Vec::new();
    for (n, text) in ["渲染 atlas", "recipe", "渲染 again"].iter().enumerate() {
        let mut note = thing("text", &format!("key-note-{n}"));
        note["text"] = json!(text);
        ids.push(id(&body(service.upload(&me, note, None).await).await));
    }
    let make = async |what: Value| service.own(&me, Method::POST, "/collections", what).await;
    let plain = id(&body(make(json!({ "name": "Reading" })).await).await);
    let smart = id(&body(make(json!({ "name": "Rendering", "query": "渲染" })).await).await);
    assert_eq!(make(json!({ "name": "reading" })).await.status(), StatusCode::CONFLICT);
    assert_eq!(
        make(json!({ "name": "x", "query": " ( " })).await.status(),
        StatusCode::BAD_REQUEST
    );
    let bulk = async |ids: &[String], action: Value| {
        service
            .own(&me, Method::POST, "/bulk", json!({ "ids": ids, "action": action }))
            .await
            .status()
    };
    let ok = StatusCode::NO_CONTENT;
    assert_eq!(bulk(&ids[..2], json!({ "collect": plain })).await, ok);
    assert_eq!(bulk(&ids[..2], json!({ "collect": smart })).await, StatusCode::CONFLICT);
    assert_eq!(service.found(&me, &format!("collection={plain}")).await.len(), 2);
    let rendering = format!("collection={smart}");
    assert_eq!(service.found(&me, &rendering).await, [ids[2].clone(), ids[0].clone()]);
    assert_eq!(bulk(&ids[..1], json!({ "take_out": plain })).await, ok);
    assert_eq!(service.found(&me, &format!("collection={plain}")).await, [ids[1].clone()]);

    assert_eq!(bulk(&ids[..1], json!({ "archive": true })).await, ok);
    assert_eq!(service.found(&me, "archived=false").await.len(), 2);
    assert_eq!(service.found(&me, "q=atlas").await, [ids[0].clone()], "a search still finds it");

    assert_eq!(bulk(&ids, json!({ "add_tags": ["gpu"] })).await, ok);
    assert_eq!(bulk(&ids[..1], json!({ "add_tags": ["GPU", "text"] })).await, ok);
    let rename = async |merge: bool| {
        let what = json!({ "from": "gpu", "to": "text", "merge": merge });
        service.own(&me, Method::PATCH, "/tags", what).await
    };
    assert_eq!(body(rename(false).await).await["error"]["code"], "tag_exists");
    assert_eq!(rename(true).await.status(), ok);
    let tags = body(service.own(&me, Method::GET, "/tags", Value::Null).await).await;
    assert_eq!(tags, json!([{ "name": "text", "count": 3 }]));
    assert_eq!(service.found(&me, "q=tag:text").await.len(), 3);
    assert_eq!(bulk(&ids[..2], json!("trash")).await, ok);
    assert_eq!(service.found(&me, "trashed=true").await.len(), 2);
    let gone =
        service.own(&me, Method::DELETE, &format!("/collections/{plain}"), Value::Null).await;
    assert_eq!(gone.status(), ok);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_library_goes_out_and_comes_back_whole() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let library = &service.library;
    let karakeep = json!({ "bookmarks": [
        { "createdAt": 1_700_000_000, "title": "Atlas", "tags": ["gpu"], "note": "n", "archived": true,
          "content": { "type": "link", "url": "http://127.0.0.1:9/a" } },
        { "createdAt": 1_700_000_001, "title": null, "tags": [],
          "content": { "type": "text", "text": "第一条笔记" } },
        { "createdAt": 1_700_000_002, "title": "gone", "tags": [], "content": null },
    ] })
    .to_string();
    let first = library.import(&karakeep).await.unwrap();
    assert_eq!((first.saved, first.already, first.skipped), (2, 0, 1));
    let second = library.import(&karakeep).await.unwrap();
    assert_eq!((second.saved, second.already, second.skipped), (0, 2, 1));
    let me = service.cookie().await;
    service.upload(&me, capture("key-image", EVENING), Some(("a.png", MIXED.to_vec()))).await;
    let token = service.token(&[Scope::ItemsWrite]).await;
    let form = Form::new()
        .text("url", "https://example.com/")
        .part("file", Part::bytes(b"<html><body>kept</body>".to_vec()));
    let url = format!("{}/api/v1/pages/singlefile", service.base);
    service.http.post(url).bearer_auth(token).multipart(form).send().await.unwrap();
    while library.run_one().await.unwrap() {}

    let out = folder.path().join("out");
    let exported = library.export(&out).await.unwrap();
    assert_eq!((exported.items, exported.files, exported.missing.len()), (4, 2, 0));
    let all: Value =
        serde_json::from_slice(&std::fs::read(exported.folder.join("library.json")).unwrap())
            .unwrap();
    let image = &all["items"][2];
    let copy = exported.folder.join(image["file"].as_str().unwrap());
    assert_eq!(std::fs::read(copy).unwrap(), MIXED);
    assert_eq!(std::fs::read_dir(exported.folder.join("markdown")).unwrap().count(), 4);

    let backup = library.back_up(&out).await.unwrap();
    assert_eq!((backup.items, backup.files), (4, 2));
    assert!(library.back_up(library.root()).await.is_err(), "not into itself");
    let (root, data) = (folder.path().join("new/files"), folder.path().join("new/data"));
    Library::restore_backup(&backup.folder, &root, &data).await.unwrap();
    assert!(
        Library::restore_backup(&backup.folder, &root, &data).await.is_err(),
        "never over a library"
    );
    let again = Library::open_index_only(&root, &data).await.unwrap();
    let filter = cerebri_core::Filter { q: Some("Performance".into()), ..Default::default() };
    let hit = again.find(&filter, 0, 10).await.unwrap().hits.remove(0);
    assert_eq!(std::fs::read(again.original(&hit.item).await.unwrap()).unwrap(), MIXED);

    // One changed byte is noticed.
    let victim = backup.folder.join("files").join(hit.item.path.unwrap());
    let mut bytes = std::fs::read(&victim).unwrap();
    bytes[100] ^= 1;
    std::fs::write(&victim, bytes).unwrap();
    let why = Library::check_backup(&backup.folder).await.unwrap_err().to_string();
    assert!(why.contains("damaged"), "{why}");
}
