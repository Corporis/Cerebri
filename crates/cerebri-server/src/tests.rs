//! The whole service over HTTP, with files in a temporary folder.

use std::path::Path;
use std::sync::Arc;

use cerebri_core::page::Fetcher;
use cerebri_core::{Library, Scope};
use reqwest::multipart::{Form, Part};
use reqwest::{Client, Response, StatusCode};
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
    let library = Library::open(
        &folder.join("files"),
        &folder.join("data"),
        cerebri_ocr::system(),
        Fetcher::unguarded(),
    )
    .await
    .unwrap();
    let library = Arc::new(library);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = App::new(library.clone(), port).unwrap();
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
    let sample = include_str!("../../../spec/fixtures/new-capture.json");
    let mut item: Value = serde_json::from_str(sample).unwrap();
    if !item["sha256"].is_null() {
        item["sha256"] = Value::Null; // It belongs to another image.
    }
    let response = service.send(&token, &item, Some(MIXED)).await;
    assert_eq!(response.status(), StatusCode::CREATED);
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
        (with("/kind", json!("pdf")), None, 415),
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

    service.library.rename_tag("rust", "Systems").await.unwrap();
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
