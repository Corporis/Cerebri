//! The interface's side of agents: who is connected, what they may see, and
//! the answers to their questions. No token opens these routes.

use std::path::{Path as FilePath, PathBuf};
use std::{fs, io};

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use cerebri_core::{Scope, Settings, Stage};
use cerebri_models::{Provider, keys};
use rust_embed::RustEmbed;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::App;
use crate::reply::{Failure, Reply};
use crate::ui::card_of;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/agents", get(overview).put(change))
        .route("/agents/key/{provider}", put(save_key).delete(delete_key))
        .route("/agents/connect/{agent}", post(connect))
        .route("/agents/log", get(log))
        .route("/private-folders", put(set_private))
        .route("/approvals", get(approvals))
        .route("/approvals/{id}", post(answer))
        .route("/describe", post(describe))
        .route("/sentence", post(sentence))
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

/// Agents that get a token in a file of their own and the command to add.
pub const AGENTS: [(&str, &str); 2] = [("claude-code", "Claude Code"), ("codex", "Codex")];

pub fn token_file(agent: &str) -> String {
    format!("{agent}.token")
}

/// The skills, the same for every agent.
#[derive(RustEmbed)]
#[folder = "../../plugin/skills"]
struct Skills;

/// Quoted for a shell.
fn quoted(path: &FilePath) -> String {
    format!("'{}'", path.display().to_string().replace('\'', r"'\''"))
}

/// Writes a marketplace with one plugin: the skills and the way to this program.
/// Nothing of the agent's own is touched; the user runs the command themselves.
fn write_plugin(app: &App, id: &str) -> io::Result<PathBuf> {
    let root = app.library.data().join("agents").join(id);
    let plugin = root.join("plugins/cerebri");
    if plugin.exists() {
        fs::remove_dir_all(&plugin)?;
    }
    for name in Skills::iter() {
        let path = plugin.join("skills").join(&*name);
        fs::create_dir_all(path.parent().expect("inside the plugin"))?;
        fs::write(path, Skills::get(&name).expect("listed").data)?;
    }
    let args = [
        "--data",
        &app.library.data().to_string_lossy(),
        "--port",
        &app.port().to_string(),
        "mcp",
        "--as",
        id,
    ]
    .map(str::to_owned);
    let servers = json!({ "cerebri": { "command": app.command_line, "args": args } });
    let about = "Find, describe and organise what is saved in Cerebri on this Mac.";
    let manifest = json!({
        "name": "cerebri", "version": env!("CARGO_PKG_VERSION"), "description": about,
        "author": { "name": "Corporis" }, "license": "MIT",
    });
    let (folder, catalogue, listed) = if id == "codex" {
        let mut entry = json!({ "name": "cerebri", "category": "Productivity" });
        entry["source"] = json!({ "source": "local", "path": "./plugins/cerebri" });
        entry["policy"] = json!({ "installation": "AVAILABLE", "authentication": "ON_INSTALL" });
        (".codex-plugin", ".agents/plugins", json!({ "name": "cerebri", "plugins": [entry] }))
    } else {
        let entry =
            json!({ "name": "cerebri", "source": "./plugins/cerebri", "description": about });
        let owner = json!({ "name": "Corporis" });
        let listed =
            json!({ "name": "cerebri", "owner": owner, "description": about, "plugins": [entry] });
        (".claude-plugin", ".claude-plugin", listed)
    };
    let mut manifest = manifest;
    if id == "codex" {
        manifest["skills"] = json!("./skills/");
        manifest["mcpServers"] = json!("./.mcp.json");
    }
    for (path, value) in [
        (plugin.join(folder).join("plugin.json"), manifest),
        (plugin.join(".mcp.json"), json!({ "mcpServers": servers })),
        (root.join(catalogue).join("marketplace.json"), listed),
    ] {
        fs::create_dir_all(path.parent().expect("has a folder"))?;
        fs::write(path, format!("{value:#}\n"))?;
    }
    Ok(root)
}

async fn connect(State(app): State<App>, Path(agent): Path<String>) -> Reply<Json<Value>> {
    let (id, name) =
        AGENTS.into_iter().find(|(id, _)| *id == agent).ok_or_else(Failure::not_found)?;
    app.library.local_token(&token_file(id), name, &AGENT).await?;
    let root = quoted(&write_plugin(&app, id)?);
    let command = match id {
        "codex" => {
            format!("codex plugin marketplace add {root} && codex plugin add cerebri@cerebri")
        }
        _ => {
            format!("claude plugin marketplace add {root} && claude plugin install cerebri@cerebri")
        }
    };
    Ok(Json(json!({ "command": command })))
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
