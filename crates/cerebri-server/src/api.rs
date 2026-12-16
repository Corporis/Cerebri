//! The public API, spec/api-v1.yaml. Agents and their routes come in phase C.

use axum::extract::multipart::{Field, MultipartRejection};
use axum::extract::rejection::QueryRejection;
use axum::extract::{FromRef, FromRequestParts, Multipart, Path, Query, State};
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::routing::get;
use axum::{Json, Router};
use cerebri_core::{Caller, Filter, Hit, Item, Kind, Library, NewItem, Scope, Shelf, Upload};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::{App, MAX_UPLOAD};
use crate::reply::{Failure, Reply};

pub fn routes() -> Router<App> {
    Router::new()
        .route("/health", get(health))
        .route("/items", get(list).post(create))
        .route("/items/{id}", get(read))
        .route("/items/{id}/status", get(status))
        .route("/search", get(search))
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

fn summary(item: &Item, snippet: Option<&str>) -> Value {
    json!({
        "id": item.uid,
        "kind": item.kind,
        "captured_at": item.captured_at,
        "folder": item.folder(),
        "tags": item.tags(),
        "untrusted": {
            "title": item.shown_title(),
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
    let filter = Filter { daily_only: query.day.is_some(), day: query.day, ..Filter::default() };
    let page = app.library.find(&filter, offset, limit).await?;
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
    if query.content_type.is_some() {
        return Err(Failure::invalid("content_type needs a model, which is not connected yet"));
    }
    let filter = Filter {
        q: query.q,
        kind: query.kind,
        tag: query.tag,
        from: query.from,
        to: query.to,
        color: query.color,
        ..Filter::default()
    };
    let page = app.library.find(&filter, offset, limit).await?;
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
    let item = app.library.item(&id).await?;
    if item.trashed_at.is_some() {
        return Err(Failure::not_found());
    }
    let mut value = summary(&item, None);
    value["saved_at"] = json!(item.saved_at);
    value["client"] = json!(item.client);
    value["note"] = json!(item.note);
    value["width"] = json!(item.width);
    value["height"] = json!(item.height);
    value["colors"] = json!(app.library.colors(&item).await?);
    value["ai"] = Value::Null;
    value["untrusted"]["text_in_image"] = json!(item.image_text);
    value["untrusted"]["text"] = json!(item.body.as_ref().or(item.page_text.as_ref()));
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
