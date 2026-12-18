//! What Cerebri's own interface uses. Not a public API: it may change with any
//! version, and no token opens it.

use std::path::PathBuf;

use axum::extract::multipart::MultipartRejection;
use axum::extract::{Multipart, Path, Query, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use cerebri_core::{Bulk, Edit, Filter, Item, JobView, Kind, NewHighlight, Scope, Shelf, Stage};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::read_form;
use crate::app::App;
use crate::reply::{Failure, Reply};
use crate::{agents, zotero};

const COOKIE: &str = "cerebri_session";

pub fn routes(app: App) -> Router<App> {
    Router::new()
        .route("/overview", get(overview))
        .route("/items", get(find).post(create))
        .route("/items/{id}", get(read).patch(edit).delete(trash))
        .route("/items/{id}/restore", post(restore))
        .route("/items/{id}/original", get(original))
        .route("/items/{id}/thumbnail", get(thumbnail))
        .route("/items/{id}/reveal", post(reveal))
        .route("/items/{id}/open-source", post(open_source))
        .route("/works", get(works))
        .route("/pasteboard-source", get(pasteboard_source))
        .route("/items/{id}/stages/{stage}", post(retry).delete(cancel))
        .route("/items/{id}/view", get(view))
        .route("/items/{id}/snapshot", get(snapshot))
        .route("/items/{id}/pages/{number}", get(page))
        .route("/items/{id}/pages/{number}/image", get(page_image))
        .route("/items/{id}/highlights", post(highlight))
        .route("/highlights", get(highlights))
        .route("/highlights/{id}", axum::routing::patch(change_highlight).delete(remove_highlight))
        .route("/collections", get(collections).post(create_collection))
        .route(
            "/collections/{id}",
            axum::routing::patch(change_collection).delete(remove_collection),
        )
        .route("/bulk", post(bulk))
        .route("/clients", get(clients))
        .route("/import", post(import))
        .route("/export", post(export))
        .route("/backup", post(back_up))
        .route("/days", get(days))
        .route("/folders", get(folders))
        .route("/inbox", get(inbox))
        .route("/tags", get(tags).patch(rename_tag))
        .route("/tokens", get(tokens).post(create_token))
        .route("/tokens/{id}", delete(revoke_token))
        .route("/rebuild-index", post(rebuild))
        .merge(agents::routes())
        .merge(zotero::routes())
        .route_layer(middleware::from_fn_with_state(app, signed_in))
        .route("/session", post(sign_in))
        .fallback(async || Failure::not_found())
}

async fn signed_in(State(app): State<App>, request: Request, next: Next) -> Reply<Response> {
    let secret = request
        .headers()
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split("; "))
        .find_map(|c| c.strip_prefix(COOKIE)?.strip_prefix('='))
        .ok_or_else(Failure::sign_in)?;
    if !app.library.session_is_valid(secret).await? {
        return Err(Failure::sign_in());
    }
    Ok(next.run(request).await)
}

#[derive(Deserialize)]
struct Key {
    key: String,
}

async fn sign_in(State(app): State<App>, Json(body): Json<Key>) -> Reply<Response> {
    if !app.use_key(&body.key) {
        return Err(Failure::sign_in());
    }
    let secret = app.library.create_session().await?;
    let cookie =
        format!("{COOKIE}={secret}; Path=/app; HttpOnly; SameSite=Strict; Max-Age=7776000");
    Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response())
}

fn card(item: &Item, has_thumbnail: bool) -> Value {
    let excerpt =
        |text: &Option<String>| text.as_ref().map(|t| t.chars().take(280).collect::<String>());
    json!({
        "id": item.uid,
        "kind": item.kind,
        "title": item.shown_title(),
        "own_title": item.title,
        "excerpt": excerpt(&item.body)
            .or_else(|| excerpt(&item.page_description))
            .or_else(|| excerpt(&item.page_text))
            .or_else(|| excerpt(&item.doc_text)),
        "archived": item.archived,
        "pages": item.pages,
        "captured_at": item.captured_at,
        "saved_at": item.saved_at,
        "client": item.client,
        "site": item.page_site,
        "url": item.url,
        "tags": item.tags(),
        "folder": item.folder(),
        "daily": item.is_daily_capture(),
        "width": item.width,
        "height": item.height,
        "has_thumbnail": has_thumbnail,
        "trashed": item.trashed_at.is_some(),
        "caption": item.ai_caption,
        "title_by_ai": item.title.is_none() && item.page_title.is_none() && item.ai_title.is_some(),
        "kept_out": item.kept_out,
    })
}

pub async fn card_of(app: &App, item: &Item) -> Value {
    card(item, tokio::fs::try_exists(app.library.thumbnail(item)).await.unwrap_or(false))
}

#[derive(Deserialize)]
struct Finding {
    q: Option<String>,
    kind: Option<Kind>,
    day: Option<String>,
    from: Option<String>,
    to: Option<String>,
    tag: Option<String>,
    client: Option<String>,
    color: Option<String>,
    archived: Option<bool>,
    folder: Option<String>,
    collection: Option<String>,
    work: Option<String>,
    #[serde(default)]
    daily: bool,
    #[serde(default)]
    trashed: bool,
    #[serde(default)]
    offset: u32,
}

async fn find(State(app): State<App>, Query(f): Query<Finding>) -> Reply<Json<Value>> {
    let filter = Filter {
        q: f.q,
        kind: f.kind,
        day: f.day,
        from: f.from,
        to: f.to,
        tag: f.tag,
        client: f.client,
        color: f.color,
        archived: f.archived,
        folder: f.folder,
        collection: f.collection,
        work: f.work,
        daily_only: f.daily,
        trashed: f.trashed,
        ..Filter::default()
    };
    let page = app.library.find(&filter, f.offset, 60).await?;
    let mut items = Vec::new();
    for hit in &page.hits {
        let mut value = card_of(&app, &hit.item).await;
        value["matched_in"] = json!(hit.matched_in);
        value["snippet"] = json!(hit.snippet);
        items.push(value);
    }
    Ok(Json(json!({ "items": items, "next": page.next })))
}

#[derive(Deserialize)]
struct Creating {
    /// Also if the address is there already.
    #[serde(default)]
    again: bool,
}

async fn create(
    State(app): State<App>,
    Query(how): Query<Creating>,
    form: Result<Multipart, MultipartRejection>,
) -> Reply<(StatusCode, Json<Value>)> {
    let (new, file) = read_form(&app.library, form).await?;
    if let (Kind::Link, Some(url), false) = (new.kind, &new.source.url, how.again)
        && let Some(before) = app.library.saved_before(url).await?
    {
        return Err(Failure::already_saved(&before.uid));
    }
    let saved = app.library.save(None, new, file, Shelf::Library).await?;
    Ok((StatusCode::CREATED, Json(card_of(&app, &saved.item).await)))
}

async fn read(State(app): State<App>, Path(id): Path<String>) -> Reply<Json<Value>> {
    let item = app.library.item(&id).await?;
    let mut value = card_of(&app, &item).await;
    let mut alike = Vec::new();
    for other in app.library.alike(&item).await? {
        let mut card = card_of(&app, &other).await;
        card["identical"] = json!(other.sha256 == item.sha256);
        alike.push(card);
    }
    value["note"] = json!(item.note);
    value["text"] = json!(item.reading());
    value["sheets"] = json!(app.library.sheets(&item).await?);
    value["snapshot_at"] = json!(item.snapshot_at);
    value["highlights"] = json!(app.library.highlights(&item).await?);
    value["provenance"] = json!(app.library.provenance(&item).await?);
    value["collections"] = json!(app.library.collections_of(&item).await?);
    value["lines"] = json!(app.library.lines(&item).await?);
    value["colors"] = json!(app.library.colors(&item).await?);
    let described = app.library.described(&item).await?;
    let mut related = Vec::new();
    for relation in described.iter().flat_map(|d| &d.result.related) {
        if let Ok(other) = app.library.item(&relation.item_id).await
            && other.trashed_at.is_none()
        {
            let mut card = card_of(&app, &other).await;
            card["reason"] = json!(relation.reason);
            related.push(card);
        }
    }
    for other in app.library.related(&item, 6).await? {
        if related.iter().chain(&alike).all(|c| c["id"] != other.uid.as_str()) {
            related.push(card_of(&app, &other).await);
        }
    }
    related.truncate(8);
    value["related"] = json!(related);
    value["ai"] = json!(described);
    value["private"] = json!(item.private);
    value["alike"] = json!(alike);
    value["stages"] = json!(app.library.jobs(&item).await?);
    value["bytes"] = json!(item.bytes);
    value["media_type"] = json!(item.media_type);
    value["file_name"] = json!(item.file_name());
    value["application"] = json!(item.application);
    value["window_title"] = json!(item.window_title);
    value["device"] = json!(item.device);
    Ok(Json(value))
}

async fn edit(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(change): Json<Edit>,
) -> Reply<Json<Value>> {
    let item = app.library.edit(&id, change).await?;
    Ok(Json(card_of(&app, &item).await))
}

async fn trash(State(app): State<App>, Path(id): Path<String>) -> Reply<StatusCode> {
    app.library.trash(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn restore(State(app): State<App>, Path(id): Path<String>) -> Reply<StatusCode> {
    app.library.restore(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn send(path: PathBuf, kind: String, cache: &'static str) -> Reply<Response> {
    let bytes = match tokio::fs::read(path).await {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Failure::not_found()),
        other => other?,
    };
    Ok(([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, cache.into())], bytes)
        .into_response())
}

async fn original(State(app): State<App>, Path(id): Path<String>) -> Reply<Response> {
    let item = app.library.item(&id).await?;
    let path = app.library.original(&item).await?;
    let name = item.file_name().unwrap_or("file").to_owned();
    let kind = item.media_type.unwrap_or_default();
    let mut response = send(path, kind.clone(), "private, max-age=3600").await?;
    if !kind.starts_with("image/") {
        // A saved file must never run as a page of Cerebri.
        let name: String = url::form_urlencoded::byte_serialize(name.as_bytes()).collect();
        let name = name.replace('+', "%20");
        let save = format!("attachment; filename*=UTF-8''{name}");
        let headers = response.headers_mut();
        headers.insert(header::CONTENT_TYPE, "application/octet-stream".parse().expect("valid"));
        headers.insert(header::CONTENT_DISPOSITION, save.parse().expect("percent-encoded"));
    }
    Ok(response)
}

fn picture(bytes: Vec<u8>, kind: String) -> Response {
    let headers =
        [(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, "private, max-age=3600".into())];
    (headers, bytes).into_response()
}

/// An image in a form every browser shows.
async fn view(State(app): State<App>, Path(id): Path<String>) -> Reply<Response> {
    let item = app.library.item(&id).await?;
    if item.kind != Kind::Image {
        return Err(Failure::not_found());
    }
    let (bytes, kind) = app.library.view(&item).await?;
    Ok(picture(bytes, kind))
}

/// A page from somewhere else. It may show what it carries and nothing more:
/// no scripts, no requests, and an origin of its own.
const SEALED: &str = "default-src 'none'; img-src data:; font-src data:; \
    style-src 'unsafe-inline' data:; form-action 'none'; base-uri 'none'; \
    frame-ancestors 'self'; sandbox allow-popups allow-popups-to-escape-sandbox";

async fn snapshot(State(app): State<App>, Path(id): Path<String>) -> Reply<Response> {
    let html = app.library.snapshot(&app.library.item(&id).await?).await?;
    let headers = [
        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
        (header::CONTENT_SECURITY_POLICY, SEALED),
    ];
    Ok((headers, html).into_response())
}

async fn page(
    State(app): State<App>,
    Path((id, number)): Path<(String, u32)>,
) -> Reply<Json<Value>> {
    let item = app.library.item(&id).await?;
    Ok(Json(json!(app.library.sheet_lines(&item, number).await?)))
}

#[derive(Deserialize)]
struct Width {
    width: u32,
}

async fn page_image(
    State(app): State<App>,
    Path((id, number)): Path<(String, u32)>,
    Query(q): Query<Width>,
) -> Reply<Response> {
    let item = app.library.item(&id).await?;
    Ok(picture(app.library.sheet_image(&item, number, q.width).await?, "image/png".into()))
}

async fn highlight(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(new): Json<NewHighlight>,
) -> Reply<(StatusCode, Json<Value>)> {
    Ok((StatusCode::CREATED, Json(json!(app.library.highlight(&id, new).await?))))
}

async fn highlights(State(app): State<App>) -> Reply<Json<Value>> {
    let mut out = Vec::new();
    for marked in app.library.all_highlights().await? {
        let mut value = json!(marked.highlight);
        value["item"] = card_of(&app, &marked.item).await;
        out.push(value);
    }
    Ok(Json(json!(out)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HighlightChange {
    color: Option<String>,
    note: Option<String>,
}

async fn change_highlight(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(change): Json<HighlightChange>,
) -> Reply<StatusCode> {
    app.library.change_highlight(&id, change.color, change.note).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove_highlight(State(app): State<App>, Path(id): Path<String>) -> Reply<StatusCode> {
    app.library.remove_highlight(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn collections(State(app): State<App>) -> Reply<Json<Value>> {
    Ok(Json(json!(app.library.collections().await?)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CollectionChange {
    name: Option<String>,
    query: Option<String>,
}

async fn create_collection(
    State(app): State<App>,
    Json(new): Json<CollectionChange>,
) -> Reply<(StatusCode, Json<Value>)> {
    let name = new.name.unwrap_or_default();
    let made = app.library.create_collection(&name, new.query.as_deref()).await?;
    Ok((StatusCode::CREATED, Json(json!(made))))
}

async fn change_collection(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(new): Json<CollectionChange>,
) -> Reply<StatusCode> {
    app.library.change_collection(&id, new.name.as_deref(), new.query.as_deref()).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove_collection(State(app): State<App>, Path(id): Path<String>) -> Reply<StatusCode> {
    app.library.remove_collection(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Many {
    ids: Vec<String>,
    action: Bulk,
}

async fn bulk(State(app): State<App>, Json(many): Json<Many>) -> Reply<StatusCode> {
    app.library.bulk(&many.ids, &many.action).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn clients(State(app): State<App>) -> Reply<Json<Value>> {
    Ok(Json(json!(app.library.clients().await?)))
}

async fn import(State(app): State<App>, body: String) -> Reply<Json<Value>> {
    Ok(Json(json!(app.library.import(&body).await?)))
}

/// Asks with the system's own dialog, since a page cannot name a folder.
/// `None` if the user changed their mind.
async fn choose_folder(prompt: &str) -> Reply<Option<PathBuf>> {
    let script =
        "on run a\nactivate\nPOSIX path of (choose folder with prompt (item 1 of a))\nend run";
    let chosen = tokio::process::Command::new("/usr/bin/osascript")
        .args(["-e", script, prompt])
        .output()
        .await?;
    let path = String::from_utf8_lossy(&chosen.stdout).trim().to_owned();
    Ok((chosen.status.success() && !path.is_empty()).then(|| path.into()))
}

async fn export(State(app): State<App>) -> Reply<Response> {
    let Some(folder) = choose_folder("Where should the export go?").await? else {
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    Ok(Json(json!(app.library.export(&folder).await?)).into_response())
}

async fn back_up(State(app): State<App>) -> Reply<Response> {
    let Some(folder) = choose_folder("Where should the backup go? Another disk is best.").await?
    else {
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    Ok(Json(json!(app.library.back_up(&folder).await?)).into_response())
}

async fn thumbnail(State(app): State<App>, Path(id): Path<String>) -> Reply<Response> {
    let item = app.library.item(&id).await?;
    // A thumbnail is a JPEG or, with clear parts, a PNG. Browsers tell them apart.
    let path = app.library.thumbnail(&item);
    let kind = match tokio::fs::read(&path).await {
        Ok(bytes) if bytes.starts_with(b"\x89PNG") => "image/png",
        _ => "image/jpeg",
    };
    send(path, kind.into(), "private, max-age=300").await
}

/// Shows the file in Finder.
async fn reveal(State(app): State<App>, Path(id): Path<String>) -> Reply<StatusCode> {
    let item = app.library.item(&id).await?;
    let path = app.library.original(&item).await?;
    if cfg!(target_os = "macos") {
        tokio::process::Command::new("/usr/bin/open").arg("-R").arg(path).status().await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Opens the original at its place: a page in the browser, a PDF in Zotero or
/// the reader the user chose. Only links Cerebri made from a checked source.
async fn open_source(State(app): State<App>, Path(id): Path<String>) -> Reply<StatusCode> {
    let item = app.library.item(&id).await?;
    let link = app.library.provenance(&item).await?.and_then(|p| p.open_url);
    let link = link.and_then(|l| url::Url::parse(&l).ok());
    // A file could be an app or a script; only a PDF is opened.
    let is_pdf = |l: &url::Url| l.path().to_ascii_lowercase().ends_with(".pdf");
    let link = link.filter(|l| match l.scheme() {
        "http" | "https" | "zotero" => true,
        "file" => is_pdf(l),
        _ => false,
    });
    let link = link.ok_or_else(Failure::not_found)?;
    if cfg!(target_os = "macos") {
        tokio::process::Command::new("/usr/bin/open").arg(link.as_str()).status().await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Where the thing being pasted came from, read off the pasteboard on this Mac.
async fn pasteboard_source() -> Json<Value> {
    Json(json!({ "source": crate::pasteboard::source() }))
}

async fn works(State(app): State<App>) -> Reply<Json<Value>> {
    let works: Vec<Value> = app
        .library
        .works()
        .await?
        .into_iter()
        .map(|w| json!({ "work": w.work, "items": w.items, "csl": w.work.csl() }))
        .collect();
    Ok(Json(json!(works)))
}

async fn retry(
    State(app): State<App>,
    Path((id, stage)): Path<(String, Stage)>,
) -> Reply<StatusCode> {
    let item = app.library.item(&id).await?;
    app.library.retry(&item, stage).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn cancel(
    State(app): State<App>,
    Path((id, stage)): Path<(String, Stage)>,
) -> Reply<StatusCode> {
    let item = app.library.item(&id).await?;
    app.library.cancel(&item, stage).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn days(State(app): State<App>) -> Reply<Json<Value>> {
    Ok(Json(json!(app.library.days().await?)))
}

async fn folders(State(app): State<App>) -> Reply<Json<Value>> {
    Ok(Json(json!(app.library.folders().await?)))
}

async fn inbox(State(app): State<App>) -> Reply<Json<Value>> {
    let mut out = Vec::new();
    for item in app.library.inbox().await? {
        let stages: Vec<JobView> = app.library.jobs(&item).await?;
        let mut value = card_of(&app, &item).await;
        value["stages"] = json!(stages);
        out.push(value);
    }
    Ok(Json(json!(out)))
}

#[derive(Deserialize)]
struct Today {
    today: String,
}

async fn overview(State(app): State<App>, Query(q): Query<Today>) -> Reply<Json<Value>> {
    let mut value = json!(app.library.overview(&q.today).await?);
    value["approvals"] = json!(app.library.open_approvals().await?.len());
    value["root"] = json!(app.library.root());
    value["version"] = json!(env!("CARGO_PKG_VERSION"));
    Ok(Json(value))
}

async fn tags(State(app): State<App>) -> Reply<Json<Value>> {
    Ok(Json(json!(app.library.all_tags().await?)))
}

#[derive(Deserialize)]
struct Rename {
    from: String,
    to: String,
    #[serde(default)]
    merge: bool,
}

async fn rename_tag(State(app): State<App>, Json(r): Json<Rename>) -> Reply<StatusCode> {
    app.library.rename_tag(&r.from, &r.to, r.merge).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn tokens(State(app): State<App>) -> Reply<Json<Value>> {
    Ok(Json(json!(app.library.tokens().await?)))
}

#[derive(Deserialize)]
struct NewToken {
    name: String,
    scopes: Vec<Scope>,
}

async fn create_token(
    State(app): State<App>,
    Json(new): Json<NewToken>,
) -> Reply<(StatusCode, Json<Value>)> {
    let secret = app.library.create_token(&new.name, &new.scopes).await?;
    Ok((StatusCode::CREATED, Json(json!({ "token": secret }))))
}

async fn revoke_token(State(app): State<App>, Path(id): Path<String>) -> Reply<StatusCode> {
    app.library.revoke_token(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn rebuild(State(app): State<App>) -> Reply<Json<Value>> {
    Ok(Json(json!({ "items": app.library.rebuild_index().await? })))
}
