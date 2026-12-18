//! Zotero in the interface: on or off, a sync now, and one every ten minutes
//! while it is on. No token opens these routes.

use std::time::Duration;

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use cerebri_core::{ZoteroSettings, ZoteroSync};
use serde::Deserialize;

use crate::app::App;
use crate::reply::Reply;

const EVERY: Duration = Duration::from_secs(10 * 60);

pub fn routes() -> Router<App> {
    Router::new().route("/zotero", get(state).put(change)).route("/zotero/sync", post(sync))
}

async fn state(State(app): State<App>) -> Reply<Json<ZoteroSettings>> {
    Ok(Json(app.library.zotero_settings().await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    on: bool,
}

async fn change(State(app): State<App>, Json(change): Json<Change>) -> Reply<Json<ZoteroSettings>> {
    let mut settings = app.library.zotero_settings().await?;
    settings.on = change.on;
    app.library.set_zotero_settings(&settings).await?;
    if change.on {
        tokio::spawn(quietly(app.clone()));
    }
    Ok(Json(settings))
}

async fn sync(State(app): State<App>) -> Reply<Json<ZoteroSync>> {
    Ok(Json(app.library.sync_zotero(&app.zotero).await?))
}

/// A sync nobody waits for. Zotero being closed is no news.
async fn quietly(app: App) {
    if let Err(why) = app.library.sync_zotero(&app.zotero).await {
        tracing::debug!(%why, "Zotero was not synced");
    }
}

/// Runs for as long as the service does.
pub async fn keep_in_step(app: App) {
    loop {
        tokio::time::sleep(EVERY).await;
        if app.library.zotero_settings().await.is_ok_and(|s| s.on) {
            quietly(app.clone()).await;
        }
    }
}
