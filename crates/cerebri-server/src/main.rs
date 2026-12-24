//! `cerebri`: runs the service, and talks to it from the command line.

use std::path::PathBuf;
use std::process::ExitCode;

use cerebri_core::Library;
use cerebri_server::client::{self, OWN};
use cerebri_server::hepatis::{self, Outcome};
use cerebri_server::{
    Options, PORT, Service, admit, default_data, default_library, link_file, mcp,
};
use clap::{Parser, Subcommand};
use reqwest::Method;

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
    #[arg(long, global = true, default_value_t = PORT, env = "CEREBRI_PORT")]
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
    /// Save files, addresses or texts
    Add {
        #[arg(required = true)]
        what: Vec<String>,
    },
    /// Import one post-copy hook payload from standard input
    PostCopy,
    /// Search, with the same language as the search field
    Search {
        query: String,
        #[arg(long, default_value_t = 20)]
        limit: u32,
        /// Everything, for scripts
        #[arg(long)]
        json: bool,
    },
    /// Show one item as JSON
    Get { id: String },
    /// Show how far the work on an item you added is
    Status { id: String },
    /// Speak MCP on standard input and output, for agents
    Mcp {
        /// Who is asking: claude-code or codex
        #[arg(long = "as", default_value = OWN, value_parser = ["claude-code", "codex", OWN])]
        agent: String,
    },
    /// Add browser bookmarks (HTML) or a Karakeep export (JSON)
    Import { file: PathBuf },
    /// Write everything into a new folder: originals, Markdown and JSON
    Export { folder: PathBuf },
    /// Copy the library into a new folder and check the copy by restoring it
    Backup { folder: PathBuf },
    /// Check a backup by restoring it into a temporary place
    CheckBackup { backup: PathBuf },
    /// Restore a backup into an empty library
    Restore { backup: PathBuf },
    /// Make the search index again from the database
    RebuildIndex,
}

/// Hepatis tries a hook again later when it prints `retry` last and fails.
/// 75 is `EX_TEMPFAIL`.
const TRY_LATER: u8 = 75;

/// Hepatis shows the last line of standard error when a hook fails.
async fn post_copy(service: Result<client::Service, String>) -> ExitCode {
    let mut input = String::new();
    if let Err(e) = std::io::Read::read_to_string(&mut std::io::stdin(), &mut input) {
        eprintln!("cerebri: {e}");
        return ExitCode::FAILURE;
    }
    let outcome = match service {
        Ok(service) => hepatis::post_copy(&service, &input).await,
        // No token yet: Cerebri has never run. It will.
        Err(why) => Outcome::Retry(why),
    };
    match outcome {
        Outcome::Saved(ids) => ids.iter().for_each(|id| println!("{id}")),
        Outcome::Ignored => {}
        Outcome::Retry(why) => {
            eprintln!("cerebri: {why}");
            println!("retry");
            return ExitCode::from(TRY_LATER);
        }
        Outcome::Failed(why) => {
            eprintln!("cerebri: {why}");
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

async fn run(cli: Cli) -> Result<ExitCode, String> {
    let no_home = || "no home folder".to_owned();
    let data = cli.data.or_else(default_data).ok_or_else(no_home)?;
    let library = cli.library.or_else(default_library).ok_or_else(no_home)?;
    let port = cli.port;
    let service = |agent: &str| client::Service::new(&data, port, agent);
    let text = |e: cerebri_core::Error| e.to_string();
    let absolute = |p: PathBuf| std::path::absolute(p).map_err(|e| e.to_string());
    let show = |value: serde_json::Value| println!("{value:#}");
    let done = match cli.command.unwrap_or(Command::Serve) {
        Command::Serve => {
            let command_line = std::env::current_exe().map_err(|e| e.to_string())?;
            let service = Service::start(Options { library, data, port, command_line }).await?;
            println!("Cerebri is running. Open it with this link, which works once:");
            println!("  {}", service.app.sign_in_link());
            println!("Files: {}", service.app.library.root().display());
            service.run(async { drop(tokio::signal::ctrl_c().await) }).await
        }
        Command::Open => {
            let link = std::fs::read_to_string(link_file(&data))
                .map_err(|_| "Cerebri is not running. Start it with: cerebri")?;
            let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
            let status = std::process::Command::new(opener).arg(link.trim()).status();
            status.map_err(|e| e.to_string()).map(|_| ())
        }
        Command::Add { what } => {
            let service = service(OWN)?;
            for thing in what {
                let saved = service.add(&thing).await?;
                println!("{}", saved["id"].as_str().unwrap_or_default());
            }
            Ok(())
        }
        Command::PostCopy => return Ok(post_copy(service(OWN)).await),
        Command::Search { query, limit, json } => {
            let found = service(OWN)?.search(&query, limit).await?;
            if json {
                show(found)
            } else {
                client::print_results(&found)
            }
            Ok(())
        }
        Command::Get { id } => {
            let service = service(OWN)?;
            show(service.json(service.request(Method::GET, &format!("/items/{id}"))).await?);
            Ok(())
        }
        Command::Status { id } => {
            let service = service(OWN)?;
            let path = format!("/items/{id}/status");
            show(service.json(service.request(Method::GET, &path)).await?);
            Ok(())
        }
        Command::Mcp { agent } => {
            admit(&library, &data, &agent).await.map_err(text)?;
            mcp::run(service(&agent)?).await.map_err(|e| e.to_string())
        }
        Command::Import { file } => {
            let source = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
            let library = Library::open_index_only(&library, &data).await.map_err(text)?;
            show(serde_json::json!(library.import(&source).await.map_err(text)?));
            Ok(())
        }
        Command::Export { folder } => {
            let library = Library::open_index_only(&library, &data).await.map_err(text)?;
            show(serde_json::json!(library.export(&absolute(folder)?).await.map_err(text)?));
            Ok(())
        }
        Command::Backup { folder } => {
            let library = Library::open_index_only(&library, &data).await.map_err(text)?;
            show(serde_json::json!(library.back_up(&absolute(folder)?).await.map_err(text)?));
            Ok(())
        }
        Command::CheckBackup { backup } => {
            show(serde_json::json!(Library::check_backup(&backup).await.map_err(text)?));
            Ok(())
        }
        Command::Restore { backup } => {
            let done = Library::restore_backup(&backup, &library, &data).await.map_err(text)?;
            show(serde_json::json!(done));
            Ok(())
        }
        Command::RebuildIndex => {
            let library = Library::open_index_only(&library, &data).await.map_err(text)?;
            println!("{} items", library.rebuild_index().await.map_err(text)?);
            Ok(())
        }
    };
    done.map(|()| ExitCode::SUCCESS)
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_max_level(tracing::Level::WARN)
        .init();
    match run(Cli::parse()).await {
        Ok(code) => code,
        Err(error) => {
            eprintln!("cerebri: {error}");
            ExitCode::FAILURE
        }
    }
}
