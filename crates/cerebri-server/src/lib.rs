//! The local service and its web interface, for the command line and the app.

mod agents;
mod api;
mod app;
pub mod client;
pub mod hepatis;
pub mod mcp;
mod pasteboard;
mod reply;
#[cfg(test)]
mod tests;
mod ui;
mod zotero;

use std::path::PathBuf;
use std::sync::Arc;

use cerebri_core::Library;
use cerebri_core::page::Fetcher;
use tokio::net::TcpListener;

pub use agents::admit;
pub use app::{App, link_file};

pub const PORT: u16 = 4690;

pub fn default_library() -> Option<PathBuf> {
    Some(std::env::home_dir()?.join("Pictures/Cerebri"))
}

pub fn default_data() -> Option<PathBuf> {
    let home = std::env::home_dir()?;
    Some(home.join(if cfg!(target_os = "macos") {
        "Library/Application Support/Cerebri"
    } else {
        ".local/share/cerebri"
    }))
}

pub struct Options {
    pub library: PathBuf,
    pub data: PathBuf,
    pub port: u16,
    /// The program agents start for `mcp`.
    pub command_line: PathBuf,
}

/// A service that has its port and its files, and is ready to run.
pub struct Service {
    pub app: App,
    listener: TcpListener,
}

impl Service {
    pub async fn start(options: Options) -> Result<Self, String> {
        let text = |e: cerebri_core::Error| e.to_string();
        // Take the port first: a second copy must not touch the first one's files.
        let listener = TcpListener::bind(("127.0.0.1", options.port))
            .await
            .map_err(|e| format!("port {}: {e}. Is Cerebri already running?", options.port))?;
        let library =
            Library::open(&options.library, &options.data, cerebri_ocr::system(), Fetcher::new());
        let library = Arc::new(library.await.map_err(text)?);
        let own = agents::token_file(client::OWN);
        library.local_token(&own, "Command line", &client::OWN_SCOPES).await.map_err(text)?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let app =
            App::new(library.clone(), port, options.command_line).map_err(|e| e.to_string())?;
        if let Err(why) = agents::apply(&app).await {
            tracing::warn!(%why, "the model in the settings is not available");
        }
        for _ in 0..2 {
            tokio::spawn(library.clone().work());
        }
        tokio::spawn(zotero::keep_in_step(app.clone()));
        Ok(Service { app, listener })
    }

    /// Runs until `stop` is done.
    pub async fn run(self, stop: impl Future<Output = ()> + Send + 'static) -> Result<(), String> {
        axum::serve(self.listener, self.app.router())
            .with_graceful_shutdown(stop)
            .await
            .map_err(|e| e.to_string())
    }
}
