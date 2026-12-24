//! `codex app-server` over its standard input and output.
//! <https://developers.openai.com/codex/app-server.md>
//!
//! One program answers all questions, also several at a time. It starts with the
//! first and ends when none came for a while.

mod server;
mod thread;

use std::pin::Pin;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use cerebri_core::page::Failure;
use cerebri_core::{Answer, Asking, Live, Model, Question};
use serde_json::{Value, json};
use tokio::process::Command;
use tokio::sync::{Mutex, MutexGuard};

use self::server::Server;
use self::thread::Thread;
use crate::{later, not_installed, output, program};

/// Everything that lets the model do something other than answer.
const OFF: [&str; 16] = [
    "apps",
    "browser_use",
    "browser_use_external",
    "code_mode_host",
    "computer_use",
    "goals",
    "hooks",
    "image_generation",
    "in_app_browser",
    "multi_agent",
    "plugins",
    "shell_tool",
    "skill_search",
    "tool_suggest",
    "unified_exec",
    "view_image",
];

/// Starting and connecting takes seconds. Waiting takes some memory only.
const KEPT: Duration = Duration::from_secs(15 * 60);
/// Then a new one, so that nothing piles up in it.
const MOST_QUESTIONS: u32 = 50;
const LONGEST: Duration = Duration::from_secs(180);

pub async fn ready() -> Result<(), &'static str> {
    if program("codex").is_none() {
        return Err("Codex is not installed");
    }
    match output("codex", &["login", "status"]).await {
        Some(text) if text.contains("ChatGPT") => Ok(()),
        _ => Err("Sign in to Codex with ChatGPT first"),
    }
}

type Launch = Box<dyn Fn() -> Result<Server, Failure> + Send + Sync>;

pub struct Codex(Arc<Inner>);

struct Inner {
    /// What the user chose.
    model: Option<String>,
    launch: Launch,
    /// Held while the program starts, so that everybody waits for the same one.
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The model that was found if the user chose none. Asking can take seconds.
    found: Option<String>,
    running: Option<Running>,
    /// Goes up with each use.
    uses: u64,
}

struct Running {
    server: Arc<Server>,
    model: String,
    /// Switches off the tools the person connected to Codex.
    config: Value,
    /// Opened before their questions are known, so that these need not wait for
    /// the connection to the model.
    ready: Vec<Thread>,
    questions: u32,
}

impl Model for Codex {
    fn name(&self) -> &str {
        "codex"
    }

    fn ask(&self, question: Question) -> Asking<'_> {
        Box::pin(self.0.ask(question))
    }

    fn prepare(&self, instructions: Vec<String>) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            // If it cannot start, the question itself says why.
            let _ = self.0.prepare(instructions).await;
        })
    }
}

impl Codex {
    pub fn new(model: Option<String>) -> Self {
        Self::with(model, Box::new(launch))
    }

    fn with(model: Option<String>, launch: Launch) -> Self {
        Codex(Arc::new(Inner { model, launch, state: Mutex::default() }))
    }
}

impl Inner {
    async fn ask(self: &Arc<Self>, question: Question) -> Result<Answer, Failure> {
        let asking = async { self.thread(&question).await?.ask(&question).await };
        let answer = tokio::time::timeout(LONGEST, asking).await;
        let answer = answer.unwrap_or_else(|_| {
            Err(later("Codex took too long, so Cerebri stopped waiting. Try again."))
        });
        if answer.is_err() {
            // It is not known what is wrong. The plan may have lost the model.
            // Other questions keep the program until they are answered.
            let mut state = self.state.lock().await;
            (state.running, state.found) = (None, None);
        }
        answer
    }

    /// One that is ready, or a new one.
    async fn thread(self: &Arc<Self>, question: &Question) -> Result<Thread, Failure> {
        let starting = || question.live.as_ref().map(|live| live.send(Live::Starting));
        let mut state = match self.state.try_lock() {
            Ok(state) => state,
            Err(_) => {
                starting();
                self.state.lock().await
            }
        };
        if !state.running.as_ref().is_some_and(Running::is_usable) {
            starting();
        }
        let running = self.running(&mut state).await?;
        running.questions += 1;
        let ready = running.ready.iter().position(|t| t.instructions == question.instructions);
        let Some(ready) = ready else { return running.open(question.instructions.clone()).await };
        let thread = running.ready.swap_remove(ready);
        // Another for the next question of this kind.
        let (inner, instructions) = (self.clone(), vec![question.instructions.clone()]);
        tokio::spawn(async move { inner.prepare(instructions).await });
        Ok(thread)
    }

    async fn prepare(self: &Arc<Self>, instructions: Vec<String>) -> Result<(), Failure> {
        let mut state = self.state.lock().await;
        let running = self.running(&mut state).await?;
        for instructions in instructions {
            if running.ready.iter().all(|t| t.instructions != instructions) {
                let thread = running.open(instructions).await?;
                running.ready.push(thread);
            }
        }
        Ok(())
    }

    /// The program, started if need be.
    async fn running<'a>(
        self: &Arc<Self>,
        state: &'a mut MutexGuard<'_, State>,
    ) -> Result<&'a mut Running, Failure> {
        state.uses += 1;
        self.end_after(state.uses);
        let running = match state.running.take().filter(Running::is_usable) {
            Some(running) => running,
            None => {
                let known = self.model.clone().or_else(|| state.found.clone());
                Running::start((self.launch)()?, known).await?
            }
        };
        state.found = Some(running.model.clone());
        Ok(state.running.insert(running))
    }

    /// Ends the program unless it is used again.
    fn end_after(self: &Arc<Self>, uses: u64) {
        let inner = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::time::sleep(KEPT).await;
            let Some(inner) = inner.upgrade() else { return };
            let mut state = inner.state.lock().await;
            if state.uses == uses {
                state.running = None;
            }
        });
    }
}

impl Running {
    async fn start(server: Server, model: Option<String>) -> Result<Self, Failure> {
        let version = env!("CARGO_PKG_VERSION");
        let client = json!({ "name": "cerebri", "title": "Cerebri", "version": version });
        server.call("initialize", json!({ "clientInfo": client })).await?;
        server.notify("initialized");
        let config = no_tools(&server.call("config/read", json!({})).await?);
        let model = match model {
            Some(model) => model,
            None => small_model(&server.call("model/list", json!({})).await?)?,
        };
        Ok(Running { server: Arc::new(server), model, config, ready: Vec::new(), questions: 0 })
    }

    fn is_usable(&self) -> bool {
        self.questions < MOST_QUESTIONS && !self.server.has_ended()
    }

    async fn open(&self, instructions: String) -> Result<Thread, Failure> {
        Thread::open(self.server.clone(), self.model.clone(), &self.config, instructions).await
    }
}

fn launch() -> Result<Server, Failure> {
    let codex = program("codex").ok_or(not_installed("Codex"))?;
    let folder = tempfile::tempdir().map_err(later)?;
    let mut child = Command::new(codex)
        .args(["app-server", "-c", "web_search=\"disabled\""])
        .args(OFF.iter().flat_map(|feature| ["--disable", feature]))
        .current_dir(folder.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(later)?;
    let input = child.stdin.take().expect("piped");
    let output = child.stdout.take().expect("piped");
    Ok(Server::new(folder, input, output, child))
}

/// Settings for a thread without the servers of the person's own Codex.
fn no_tools(read: &Value) -> Value {
    let servers = read["config"]["mcp_servers"].as_object().into_iter().flatten();
    servers.map(|(name, _)| (format!("mcp_servers.{name}.enabled"), json!(false))).collect()
}

/// The newest Luna, which is small, quick and sees images. Otherwise what the
/// plan offers first.
fn small_model(list: &Value) -> Result<String, Failure> {
    let models: Vec<&Value> = list["data"].as_array().into_iter().flatten().collect();
    let sees = |m: &&&Value| {
        m["inputModalities"].as_array().is_none_or(|all| all.iter().any(|i| i == "image"))
    };
    let found = models
        .iter()
        .filter(sees)
        .find(|m| m["id"].as_str().is_some_and(|id| id.contains("luna")))
        .or_else(|| models.iter().find(sees));
    let id = found.and_then(|m| m["id"].as_str()).map(str::to_owned);
    id.ok_or(Failure::Never("Your ChatGPT plan offers Codex no model that sees images. Choose another model in Settings.".into()))
}

#[cfg(test)]
mod tests;
