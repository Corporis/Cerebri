//! `cerebri`: the local service and its web interface.

mod api;
mod app;
mod reply;
#[cfg(test)]
mod tests;
mod ui;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use cerebri_core::Library;
use cerebri_core::page::Fetcher;
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(version, about = "Keeps captures, images, pages and notes, and finds them again.")]
struct Cli {
    /// The folder with your files [default: ~/Pictures/Cerebri]
    #[arg(long, global = true, env = "CEREBRI_LIBRARY")]
    library: Option<PathBuf>,
    /// The folder with the database [default: ~/Library/Application Support/Cerebri]
    #[arg(long, global = true, env = "CEREBRI_DATA")]
    data: Option<PathBuf>,
    /// The port of the service, on this machine only
    #[arg(long, global = true, default_value_t = 4690, env = "CEREBRI_PORT")]
    port: u16,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the service (the default)
    Serve,
    /// Open the running service in your browser, signed in
    Open,
    /// Make the search index again from the database
    RebuildIndex,
}

fn folders(cli: &Cli) -> Result<(PathBuf, PathBuf), String> {
    let home = std::env::home_dir().ok_or("no home folder")?;
    let data = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Cerebri")
    } else {
        home.join(".local/share/cerebri")
    };
    Ok((
        cli.library.clone().unwrap_or_else(|| home.join("Pictures/Cerebri")),
        cli.data.clone().unwrap_or(data),
    ))
}

async fn run(cli: Cli) -> Result<(), String> {
    let (root, data) = folders(&cli)?;
    let text = |e: cerebri_core::Error| e.to_string();
    match cli.command.unwrap_or(Command::Serve) {
        Command::Serve => {
            let port = cli.port;
            // Take the port first: a second copy must not touch the first one's files.
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
                .await
                .map_err(|e| format!("port {port}: {e}. Is Cerebri already running?"))?;
            let library = Library::open(&root, &data, cerebri_ocr::system(), Fetcher::new())
                .await
                .map_err(text)?;
            let library = Arc::new(library);
            for _ in 0..2 {
                tokio::spawn(library.clone().work());
            }
            let port = listener.local_addr().map_err(|e| e.to_string())?.port();
            let app = app::App::new(library.clone(), port).map_err(|e| e.to_string())?;
            println!("Cerebri is running. Open it with this link, which works once:");
            println!("  {}", app.sign_in_link());
            println!("Files: {}", library.root().display());
            axum::serve(listener, app.router())
                .with_graceful_shutdown(stop())
                .await
                .map_err(|e| e.to_string())
        }
        Command::Open => {
            let link = std::fs::read_to_string(app::link_file(&data))
                .map_err(|_| "Cerebri is not running. Start it with: cerebri")?;
            let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
            let status = std::process::Command::new(opener).arg(link.trim()).status();
            status.map_err(|e| e.to_string()).map(|_| ())
        }
        Command::RebuildIndex => {
            let library = Library::open_index_only(&root, &data).await.map_err(text)?;
            println!("{} items", library.rebuild_index().await.map_err(text)?);
            Ok(())
        }
    }
}

async fn stop() {
    tokio::signal::ctrl_c().await.ok();
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_max_level(tracing::Level::WARN)
        .init();
    match run(Cli::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("cerebri: {error}");
            ExitCode::FAILURE
        }
    }
}
