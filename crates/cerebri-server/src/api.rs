//! The public API, spec/api-v1.yaml.

use axum::extract::multipart::{Field, MultipartRejection};
use axum::extract::rejection::QueryRejection;
use axum::extract::{FromRef, FromRequestParts, Multipart, Path, Query, State};
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use cerebri_core::{
    Approval, CONTENT_TYPES, Caller, Filter, Hit, INSTRUCTIONS, Intent, Item, Kind, Library,
    NewItem, NewMetadata, NewSource, Scope, Shelf, Understanding, Upload,
};
use serde::Deserialize;
use serde_json::{Value, json};
use time::OffsetDateTime;

use crate::app::{App, MAX_UPLOAD};
use crate::reply::{Failure, Reply};

pub fn routes() -> Router<App> {
    Router::new()
        .route("/health", get(health))
        .route("/items", get(list).post(create))
        .route("/pages/singlefile", post(single_file))
        .route("/items/{id}", get(read))
        .route("/items/{id}/status", get(status))
        .route("/search", get(search))
        .route("/items/{id}/original-requests", post(request_original))
        .route("/items/{id}/suggestions", post(suggest))
        .route("/original-requests/{id}", get(original_request))
        .route("/original-requests/{id}/original", get(original))
        .route("/tasks/claim", post(claim))
        .route("/tasks/{id}/image", get(task_image))
        .route("/tasks/{id}/result", put(finish_task))
        .route("/tasks/{id}/release", post(release_task))
        .fallback(async || Failure::not_found())
}

/// Proof that the caller has a valid token.
struct Client(Caller);

impl<S: Send + Sync> FromRequestParts<S> for Client
where
    App: FromRef<S>,
{
    type Rejection = Failure;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Reply<Self> {
        let secret = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .ok_or_else(Failure::token)?;
        let caller = App::from_ref(state).library.caller(secret).await?;
        caller.map(Client).ok_or_else(Failure::token)
    }
}

impl Client {
    fn needs(&self, scope: Scope) -> Reply<()> {
        if self.0.may(scope) { Ok(()) } else { Err(Failure::scope(scope.name())) }
    }
}

impl Client {
    /// For the list of what agents did. It stays on this machine.
    async fn note(&self, app: &App, action: &str, detail: &str, found: Option<i64>) -> Reply<()> {
        Ok(app.library.log_access(&self.0.name, action, detail, found).await?)
    }
}

/// A JSON body, with the same answer to a wrong one as everywhere else.
struct Body<T>(T);

impl<S: Send + Sync, T: serde::de::DeserializeOwned> axum::extract::FromRequest<S> for Body<T> {
    type Rejection = Failure;

    async fn from_request(request: axum::extract::Request, state: &S) -> Reply<Self> {
        match Json::from_request(request, state).await {
            Ok(Json(body)) => Ok(Body(body)),
            Err(e) => Err(Failure::invalid(e.body_text())),
        }
    }
}

async fn health() -> Json<Value> {
    Json(json!({
        "service": "cerebri",
        "version": env!("CARGO_PKG_VERSION"),
        "api_versions": [1],
        "max_upload_bytes": MAX_UPLOAD,
    }))
}

async fn receive(library: &Library, mut field: Field<'_>) -> Reply<Upload> {
    let name = field.file_name().map(str::to_owned);
    let mut upload = library.upload(MAX_UPLOAD)?;
    while let Some(chunk) = field.chunk().await.map_err(|e| Failure::invalid(e.body_text()))? {
        upload.write(&chunk)?;
    }
    // Waits for the disk.
    Ok(tokio::task::block_in_place(|| upload.finish(name))?)
}

/// Reads `item` and `file`. The interface uses it too.
pub async fn read_form(
    library: &Library,
    form: Result<Multipart, MultipartRejection>,
) -> Reply<(NewItem, Option<Upload>)> {
    let mut form = form.map_err(|e| Failure::invalid(e.body_text()))?;
    let (mut item, mut file) = (None, None);
    while let Some(field) = form.next_field().await.map_err(|e| Failure::invalid(e.body_text()))? {
        match field.name() {
            Some("item") => {
                let text = field.text().await.map_err(|e| Failure::invalid(e.body_text()))?;
                item =
                    Some(serde_json::from_str(&text).map_err(|e| Failure::invalid(e.to_string()))?);
            }
            Some("file") if file.is_none() => file = Some(receive(library, field).await?),
            Some("file") => return Err(Failure::invalid("only one file can be sent")),
            _ => {}
        }
    }
    Ok((item.ok_or_else(|| Failure::invalid("the part named item is missing"))?, file))
}

async fn create(
    State(app): State<App>,
    client: Client,
    form: Result<Multipart, MultipartRejection>,
) -> Reply<(StatusCode, Json<Value>)> {
    client.needs(Scope::ItemsWrite)?;
    let (new, file) = read_form(&app.library, form).await?;
    let saved = app.library.save(Some(client.0.token_id), new, file, Shelf::Daily).await?;
    let item = &saved.item;
    let status = if saved.created { StatusCode::CREATED } else { StatusCode::OK };
    Ok((
        status,
        Json(json!({
            "id": item.uid,
            "kind": item.kind,
            "saved_at": item.saved_at,
            "created": saved.created,
            "sha256": item.sha256,
            "folder": item.folder(),
            "status_url": format!("/api/v1/items/{}/status", item.uid),
        })),
    ))
}

/// What the SingleFile extension sends: the page as one file, and its address.
async fn single_file(
    State(app): State<App>,
    client: Client,
    form: Result<Multipart, MultipartRejection>,
) -> Reply<(StatusCode, Json<Value>)> {
    client.needs(Scope::ItemsWrite)?;
    let mut form = form.map_err(|e| Failure::invalid(e.body_text()))?;
    let (mut url, mut file) = (None, None);
    while let Some(field) = form.next_field().await.map_err(|e| Failure::invalid(e.body_text()))? {
        match field.name() {
            Some("url") => {
                url = Some(field.text().await.map_err(|e| Failure::invalid(e.body_text()))?);
            }
            Some("file") => file = Some(receive(&app.library, field).await?),
            _ => {}
        }
    }
    let file = file.ok_or_else(|| Failure::invalid("the part named file is missing"))?;
    // The same file sent twice is one item; a changed page is another.
    let key = format!("singlefile-{}", file.sha256);
    if let Some(before) = app.library.saved_with(client.0.token_id, &key).await? {
        return Ok((StatusCode::OK, Json(json!({ "id": before.uid, "created": false }))));
    }
    let new = NewItem {
        schema_version: 1,
        kind: Kind::Link,
        source: NewSource {
            client: "singlefile".into(),
            captured_at: OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc()),
            intent: Intent::Explicit,
            application: None,
            window_title: None,
            url,
            device: None,
        },
        metadata: NewMetadata::default(),
        text: None,
        sha256: None,
        idempotency_key: key,
    };
    let saved = app.library.save(Some(client.0.token_id), new, Some(file), Shelf::Library).await?;
    Ok((StatusCode::CREATED, Json(json!({ "id": saved.item.uid, "created": saved.created }))))
}

fn summary(item: &Item, snippet: Option<&str>) -> Value {
    json!({
        "id": item.uid,
        "kind": item.kind,
        "captured_at": item.captured_at,
        "folder": item.folder(),
        "tags": item.tags(),
        "untrusted": {
            "title": item.shown_title(),
            "caption": item.ai_caption,
            "snippet": snippet,
            "window_title": item.window_title,
            "url": item.url,
        },
    })
}

#[derive(Deserialize)]
struct Listing {
    day: Option<String>,
    q: Option<String>,
    kind: Option<Kind>,
    content_type: Option<String>,
    tag: Option<String>,
    from: Option<String>,
    to: Option<String>,
    color: Option<String>,
    limit: Option<u32>,
    cursor: Option<String>,
}

impl Listing {
    fn page(&self) -> Reply<(u32, u32)> {
        let limit = self.limit.unwrap_or(20);
        if !(1..=100).contains(&limit) {
            return Err(Failure::invalid("limit must be 1 to 100"));
        }
        let offset = self.cursor.as_deref().map_or(Ok(0), str::parse);
        Ok((offset.map_err(|_| Failure::invalid("this cursor is not valid"))?, limit))
    }
}

async fn list(
    State(app): State<App>,
    client: Client,
    query: Result<Query<Listing>, QueryRejection>,
) -> Reply<Json<Value>> {
    client.needs(Scope::ItemsRead)?;
    let Query(query) = query.map_err(|e| Failure::invalid(e.body_text()))?;
    let (offset, limit) = query.page()?;
    let filter = Filter {
        daily_only: query.day.is_some(),
        day: query.day,
        shared_only: true,
        ..Filter::default()
    };
    let page = app.library.find(&filter, offset, limit).await?;
    client.note(&app, "list", "", Some(page.hits.len() as i64)).await?;
    let items: Vec<Value> = page.hits.iter().map(|hit| summary(&hit.item, None)).collect();
    Ok(Json(json!({ "items": items, "next_cursor": page.next.map(|n| n.to_string()) })))
}

async fn search(
    State(app): State<App>,
    client: Client,
    query: Result<Query<Listing>, QueryRejection>,
) -> Reply<Json<Value>> {
    client.needs(Scope::ItemsRead)?;
    let Query(query) = query.map_err(|e| Failure::invalid(e.body_text()))?;
    let (offset, limit) = query.page()?;
    if query.content_type.as_deref().is_some_and(|t| !CONTENT_TYPES.contains(&t)) {
        return Err(Failure::invalid("this content_type is not known"));
    }
    let filter = Filter {
        q: query.q,
        kind: query.kind,
        tag: query.tag,
        from: query.from,
        to: query.to,
        color: query.color,
        content_type: query.content_type,
        shared_only: true,
        ..Filter::default()
    };
    let page = app.library.find(&filter, offset, limit).await?;
    let asked = filter.q.as_deref().unwrap_or("(filters only)");
    client.note(&app, "search", asked, Some(page.hits.len() as i64)).await?;
    let result = |hit: &Hit| {
        let mut value = summary(&hit.item, hit.snippet.as_deref());
        value["matched_in"] = json!(hit.matched_in);
        value
    };
    let results: Vec<Value> = page.hits.iter().map(result).collect();
    Ok(Json(json!({ "results": results, "next_cursor": page.next.map(|n| n.to_string()) })))
}

async fn read(
    State(app): State<App>,
    client: Client,
    Path(id): Path<String>,
) -> Reply<Json<Value>> {
    client.needs(Scope::ItemsRead)?;
    let item = app.library.shared_item(&id).await?;
    client.note(&app, "read", &item.shown_title(), None).await?;
    let mut value = summary(&item, None);
    value["saved_at"] = json!(item.saved_at);
    value["client"] = json!(item.client);
    value["note"] = json!(item.note);
    value["width"] = json!(item.width);
    value["height"] = json!(item.height);
    value["colors"] = json!(app.library.colors(&item).await?);
    value["ai"] = json!(app.library.described(&item).await?.map(|d| d.result));
    value["untrusted"]["text_in_image"] = json!(item.image_text);
    value["untrusted"]["text"] = json!(item.reading());
    value["untrusted"]["highlights"] = json!(app.library.highlights(&item).await?);
    Ok(Json(value))
}

async fn status(
    State(app): State<App>,
    client: Client,
    Path(id): Path<String>,
) -> Reply<Json<Value>> {
    client.needs(Scope::ItemsWrite)?;
    let item = app.library.item(&id).await?;
    if !app.library.added_by(&item, client.0.token_id).await? {
        return Err(Failure::not_found());
    }
    Ok(Json(json!({ "id": item.uid, "stages": app.library.jobs(&item).await? })))
}

fn approval(a: &Approval) -> Json<Value> {
    Json(json!({
        "id": a.id, "item_id": a.item_id, "state": a.state, "expires_at": a.expires_at(),
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reason {
    reason: String,
}

async fn request_original(
    State(app): State<App>,
    client: Client,
    Path(id): Path<String>,
    Body(body): Body<Reason>,
) -> Reply<(StatusCode, Json<Value>)> {
    client.needs(Scope::OriginalsRequest)?;
    let found = app.library.request_original(&client.0, &id, &body.reason).await?;
    client.note(&app, "ask for original", &body.reason, None).await?;
    Ok((StatusCode::ACCEPTED, approval(&found)))
}

async fn original_request(
    State(app): State<App>,
    client: Client,
    Path(id): Path<String>,
) -> Reply<Json<Value>> {
    client.needs(Scope::OriginalsRequest)?;
    Ok(approval(&app.library.approval(&client.0, &id).await?))
}

async fn image(app: &App, item: &Item) -> Reply<Response> {
    let (bytes, kind) = app.library.view(item).await?;
    Ok(([(header::CONTENT_TYPE, kind)], bytes).into_response())
}

async fn original(
    State(app): State<App>,
    client: Client,
    Path(id): Path<String>,
) -> Reply<Response> {
    client.needs(Scope::OriginalsRequest)?;
    let item = app.library.use_approval(&client.0, &id).await?;
    client.note(&app, "see original", &item.shown_title(), None).await?;
    image(&app, &item).await
}

async fn suggest(
    State(app): State<App>,
    client: Client,
    Path(id): Path<String>,
    Body(result): Body<Understanding>,
) -> Reply<(StatusCode, Json<Value>)> {
    client.needs(Scope::SuggestionsWrite)?;
    let stored = app.library.suggest(&client.0, &id, result).await?;
    client.note(&app, "suggest", &app.library.item(&id).await?.shown_title(), None).await?;
    Ok((StatusCode::CREATED, Json(json!({ "item_id": id, "stored": stored }))))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Claiming {
    #[serde(default = "ten")]
    limit: u32,
}

fn ten() -> u32 {
    10
}

async fn claim(
    State(app): State<App>,
    client: Client,
    Body(body): Body<Claiming>,
) -> Reply<Json<Value>> {
    client.needs(Scope::TasksWork)?;
    if !(1..=10).contains(&body.limit) {
        return Err(Failure::invalid("limit must be 1 to 10"));
    }
    let (tasks, waiting) = app.library.claim_tasks(&client.0, body.limit).await?;
    if !tasks.is_empty() {
        client.note(&app, "take work", "", Some(tasks.len() as i64)).await?;
    }
    let tasks: Vec<Value> = tasks
        .iter()
        .map(|task| {
            let mut item = summary(&task.item, None);
            item["untrusted"]["text_in_image"] = json!(task.item.image_text);
            item["untrusted"]["text"] = json!(task.item.reading());
            json!({
                "id": task.item.uid,
                "claim_id": task.claim,
                "claim_expires_at": task.expires_at,
                "item": item,
                "image_allowed": task.image_allowed,
                "known_tags": task.known_tags,
            })
        })
        .collect();
    Ok(Json(json!({ "tasks": tasks, "waiting": waiting, "instructions": INSTRUCTIONS })))
}

/// The header `Cerebri-Claim`.
struct Claim(String);

impl<S: Send + Sync> FromRequestParts<S> for Claim {
    type Rejection = Failure;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Reply<Self> {
        let claim = parts.headers.get("cerebri-claim").and_then(|v| v.to_str().ok());
        claim
            .map(|c| Claim(c.to_owned()))
            .ok_or_else(|| Failure::invalid("the header Cerebri-Claim is missing"))
    }
}

async fn task_image(
    State(app): State<App>,
    client: Client,
    Claim(claim): Claim,
    Path(id): Path<String>,
) -> Reply<Response> {
    client.needs(Scope::TasksWork)?;
    let item = app.library.task_image(&client.0, &id, &claim).await?;
    client.note(&app, "see new capture", &item.shown_title(), None).await?;
    image(&app, &item).await
}

async fn finish_task(
    State(app): State<App>,
    client: Client,
    Claim(claim): Claim,
    Path(id): Path<String>,
    Body(result): Body<Understanding>,
) -> Reply<Json<Value>> {
    client.needs(Scope::TasksWork)?;
    let stored = app.library.finish_task(&client.0, &id, &claim, result).await?;
    client.note(&app, "describe", &app.library.item(&id).await?.shown_title(), None).await?;
    Ok(Json(json!({ "item_id": id, "stored": stored })))
}

async fn release_task(
    State(app): State<App>,
    client: Client,
    Claim(claim): Claim,
    Path(id): Path<String>,
    Body(body): Body<Reason>,
) -> Reply<StatusCode> {
    client.needs(Scope::TasksWork)?;
    let length = body.reason.chars().count();
    if !(1..=300).contains(&length) {
        return Err(Failure::invalid("reason must have 1 to 300 characters"));
    }
    app.library.release_task(&client.0, &id, &claim, &body.reason).await?;
    Ok(StatusCode::NO_CONTENT)
}
