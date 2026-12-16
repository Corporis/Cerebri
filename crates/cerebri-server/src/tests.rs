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
    let app = App::new(library.clone(), port, "/usr/local/bin/cerebri".into()).unwrap();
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
    async fn own(
        &self,
        cookie: &str,
        method: reqwest::Method,
        path: &str,
        body: Value,
    ) -> Response {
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
    service.own(&cookie, reqwest::Method::POST, &format!("{path}/suggestions"), accept).await;
    let refuse = json!({ "title": true, "tags": [] });
    let dismiss = format!("{path}/suggestions/dismiss");
    service.own(&cookie, reqwest::Method::POST, &dismiss, refuse).await;
    let item = service.own(&cookie, reqwest::Method::GET, &path, json!({})).await;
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
    let open = service.own(&cookie, reqwest::Method::GET, "/approvals", json!({})).await;
    assert_eq!(body(open).await[0]["reason"], "To compare the colours");
    let answer = format!("/approvals/{}", asked["id"].as_str().unwrap());
    let yes = service.own(&cookie, reqwest::Method::POST, &answer, json!({ "allow": true })).await;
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
    service.own(&cookie, reqwest::Method::POST, &answer, json!({ "allow": false })).await;
    let original = format!("/original-requests/{}/original", no["id"].as_str().unwrap());
    assert_eq!(service.get(&agent, &original).await.status(), StatusCode::CONFLICT);

    let log =
        body(service.own(&cookie, reqwest::Method::GET, "/agents/log", json!({})).await).await;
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
    service.own(&cookie, reqwest::Method::PUT, "/private-folders", hide).await;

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
    let own = service.own(&cookie, reqwest::Method::GET, "/items?q=启动", json!({})).await;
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
