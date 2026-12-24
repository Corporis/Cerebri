//! The interface's side of agents: who is connected, what they may see, and
//! the answers to their questions. No token opens these routes.

use std::convert::Infallible;
use std::path::Path as FilePath;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::http::header::CONTENT_TYPE;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use cerebri_core::{Library, Message, Scope, Settings, Stage};
use cerebri_models::{Provider, keys};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::mpsc::unbounded_channel;
use tokio::task::JoinSet;

use crate::app::App;
use crate::reply::{Failure, Reply};
use crate::ui::card_of;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/agents", get(overview).put(change))
        .route("/agents/key/{provider}", put(save_key).delete(delete_key))
        .route("/agents/log", get(log))
        .route("/private-folders", put(set_private))
        .route("/approvals", get(approvals))
        .route("/approvals/{id}", post(answer))
        .route("/describe", post(describe))
        .route("/sentence", post(sentence))
        .route("/chat", post(chat))
        .route("/chat/prepare", post(prepare))
        .route("/items/{id}/suggestions", post(accept))
        .route("/items/{id}/suggestions/dismiss", post(dismiss))
        .route("/rerun/{stage}", post(rerun))
        .route("/agents/key", delete(async || Failure::not_found()))
}

/// Connects what the settings name. Called at start and after each change.
pub async fn apply(app: &App) -> Result<(), String> {
    let settings = app.library.settings().await.map_err(|e| e.to_string())?;
    // Reading a key can wait for the Keychain's question to the user.
    let model = tokio::task::spawn_blocking(move || cerebri_models::connect(&settings));
    match model.await.map_err(|e| e.to_string())? {
        Ok(model) => {
            app.library.set_model(model);
            Ok(())
        }
        Err(why) => {
            app.library.set_model(None);
            Err(why)
        }
    }
}

async fn overview(State(app): State<App>) -> Reply<Json<Value>> {
    let mut providers = Vec::new();
    for provider in Provider::ALL {
        let ready = provider.ready().await;
        providers.push(json!({
            "id": provider.id(),
            "ready": ready.is_ok(),
            "why_not": ready.err(),
            "has_key": provider.needs_key() && keys::exists(provider),
        }));
    }
    Ok(Json(json!({
        "settings": app.library.settings().await?,
        "usage": app.library.usage().await?,
        "providers": providers,
        "private_folders": app.library.private_folders().await?,
    })))
}

async fn change(State(app): State<App>, Json(new): Json<Settings>) -> Reply<StatusCode> {
    let before = app.library.settings().await?;
    if let Some(provider) = &new.provider
        && before.provider != new.provider
    {
        let provider = Provider::from_id(provider).ok_or_else(Failure::not_found)?;
        provider.ready().await.map_err(Failure::invalid)?;
    }
    app.library.set_settings(&new).await?;
    if let Err(why) = apply(&app).await {
        app.library.set_settings(&before).await?;
        apply(&app).await.ok();
        return Err(Failure::invalid(why));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Key {
    key: String,
}

fn with_key(id: &str) -> Reply<Provider> {
    Provider::from_id(id).filter(|p| p.needs_key()).ok_or_else(Failure::not_found)
}

async fn save_key(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(body): Json<Key>,
) -> Reply<StatusCode> {
    let provider = with_key(&id)?;
    let key = body.key.trim().to_owned();
    if key.is_empty() || key.len() > 500 || key.contains(char::is_whitespace) {
        return Err(Failure::invalid("This does not look like an API key."));
    }
    let saved = tokio::task::spawn_blocking(move || keys::save(provider, &key)).await;
    saved.map_err(|e| Failure::invalid(e.to_string()))?.map_err(Failure::invalid)?;
    apply(&app).await.ok();
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_key(State(app): State<App>, Path(id): Path<String>) -> Reply<StatusCode> {
    let provider = with_key(&id)?;
    let mut settings = app.library.settings().await?;
    if settings.provider.as_deref() == Some(provider.id()) {
        settings.provider = None;
        app.library.set_settings(&settings).await?;
        apply(&app).await.ok();
    }
    tokio::task::spawn_blocking(move || keys::delete(provider)).await.ok();
    Ok(StatusCode::NO_CONTENT)
}

/// Everything an agent needs to search, ask and work. It cannot add items.
const AGENT: [Scope; 4] =
    [Scope::ItemsRead, Scope::OriginalsRequest, Scope::SuggestionsWrite, Scope::TasksWork];

/// Agents that have a token in a file of their own.
const AGENTS: [(&str, &str); 2] = [("claude-code", "Claude Code"), ("codex", "Codex")];

pub fn token_file(agent: &str) -> String {
    format!("{agent}.token")
}

/// Lets in an agent that the person added to that agent's own settings
/// (`codex mcp add`): its token is made the first time it starts `mcp`. One
/// that was revoked stays out, since its file is still there.
pub async fn admit(root: &FilePath, data: &FilePath, agent: &str) -> cerebri_core::Result<()> {
    let Some((id, name)) = AGENTS.into_iter().find(|(id, _)| *id == agent) else {
        return Ok(());
    };
    let file = token_file(id);
    if data.join("agents").join(&file).exists() || !data.join("cerebri.db").exists() {
        return Ok(());
    }
    Library::open_index_only(root, data).await?.local_token(&file, name, &AGENT).await
}

async fn log(State(app): State<App>) -> Reply<Json<Value>> {
    Ok(Json(json!(app.library.access_log().await?)))
}

#[derive(Deserialize)]
struct Private {
    path: String,
    private: bool,
}

async fn set_private(State(app): State<App>, Json(p): Json<Private>) -> Reply<StatusCode> {
    app.library.set_private_folder(&p.path, p.private).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn approvals(State(app): State<App>) -> Reply<Json<Value>> {
    let mut out = Vec::new();
    for approval in app.library.open_approvals().await? {
        let item = app.library.item(&approval.item_id).await?;
        let mut value = json!(approval);
        value["expires_at"] = json!(approval.expires_at());
        value["item"] = card_of(&app, &item).await;
        out.push(value);
    }
    Ok(Json(json!(out)))
}

#[derive(Deserialize)]
struct Allow {
    allow: bool,
}

async fn answer(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(body): Json<Allow>,
) -> Reply<StatusCode> {
    app.library.answer_approval(&id, body.allow).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Items {
    ids: Vec<String>,
}

async fn describe(State(app): State<App>, Json(body): Json<Items>) -> Reply<StatusCode> {
    app.library.describe(&body.ids).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Sentence {
    text: String,
    today: String,
}

async fn sentence(State(app): State<App>, Json(s): Json<Sentence>) -> Reply<Json<Value>> {
    Ok(Json(json!({ "query": app.library.parse_sentence(&s.text, &s.today).await? })))
}

/// One JSON object to a line: what is being done, pieces of the answer, and at
/// the end the whole answer or the problem.
async fn chat(State(app): State<App>, Json(message): Json<Message>) -> Response {
    let (lines, waiting) = unbounded_channel::<Value>();
    // Ends with the response: whoever stops listening stops the model.
    let mut work = JoinSet::new();
    work.spawn(async move {
        let (tell, mut progress) = unbounded_channel();
        let answering = async {
            let said = app.library.chat(&message, &tell).await;
            drop(tell);
            said
        };
        let telling = async {
            while let Some(step) = progress.recv().await {
                let _ = lines.send(json!(step));
            }
        };
        let last = match tokio::join!(answering, telling).0 {
            Ok(said) => {
                let items: Vec<&str> = said.items.iter().map(|item| item.uid.as_str()).collect();
                json!({ "step": "done", "answer": said.answer, "items": items,
                    "open_item_kept_out": said.open_item_kept_out })
            }
            Err(error) => json!({ "step": "failed", "message": Failure::from(error).message() }),
        };
        let _ = lines.send(last);
    });
    let stream = futures_util::stream::unfold((waiting, work), async |(mut waiting, work)| {
        let line = waiting.recv().await?;
        Some((Ok::<_, Infallible>(format!("{line}\n")), (waiting, work)))
    });
    ([(CONTENT_TYPE, "application/x-ndjson")], Body::from_stream(stream)).into_response()
}

/// The chat box is open. A program that has to start can do so now.
async fn prepare(State(app): State<App>) -> StatusCode {
    tokio::spawn(async move { app.library.prepare_model().await });
    StatusCode::NO_CONTENT
}

#[derive(Deserialize)]
#[serde(default)]
#[derive(Default)]
struct Chosen {
    title: bool,
    tags: Vec<String>,
}

async fn accept(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(c): Json<Chosen>,
) -> Reply<StatusCode> {
    app.library.accept(&id, c.title, &c.tags).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn dismiss(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(c): Json<Chosen>,
) -> Reply<StatusCode> {
    app.library.dismiss(&id, c.title, &c.tags).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn rerun(State(app): State<App>, Path(stage): Path<Stage>) -> Reply<Json<Value>> {
    // Models cost something, so those are chosen one by one.
    if stage == Stage::Understanding {
        return Err(Failure::not_found());
    }
    Ok(Json(json!({ "items": app.library.rerun(stage).await? })))
}
