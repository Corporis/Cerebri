//! `codex app-server` over its standard input and output.
//! <https://developers.openai.com/codex/app-server.md>

use std::process::Stdio;
use std::time::Duration;

use cerebri_core::page::Failure;
use cerebri_core::{Answer, Asking, Model, Question};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

use crate::{later, output, program, read_json};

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

pub struct Codex {
    pub model: Option<String>,
}

pub async fn ready() -> Result<(), &'static str> {
    if program("codex").is_none() {
        return Err("Codex is not installed");
    }
    match output("codex", &["login", "status"]).await {
        Some(text) if text.contains("ChatGPT") => Ok(()),
        _ => Err("Sign in to Codex with ChatGPT first"),
    }
}

impl Model for Codex {
    fn name(&self) -> &str {
        "codex"
    }

    fn ask(&self, question: Question) -> Asking<'_> {
        Box::pin(async move {
            let limit = Duration::from_secs(180);
            match tokio::time::timeout(limit, self.run(question)).await {
                Ok(done) => done,
                Err(_) => Err(later("Codex did not answer in time.")),
            }
        })
    }
}

struct Session {
    /// Ends the program when dropped.
    _child: Child,
    input: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
    sent: u64,
}

impl Session {
    async fn write(&mut self, message: Value) -> Result<(), Failure> {
        let line = format!("{message}\n");
        self.input.write_all(line.as_bytes()).await.map_err(later)
    }

    async fn next(&mut self) -> Result<Value, Failure> {
        loop {
            let line = self.lines.next_line().await.map_err(later)?;
            let line = line.ok_or_else(|| later("Codex ended early."))?;
            let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
            // Codex asks for something, such as running a command. Never.
            if let (Some(id), Some(_)) = (message.get("id"), message.get("method")) {
                let no = json!({ "code": -32601, "message": "Not available in Cerebri" });
                self.write(json!({ "id": id, "error": no })).await?;
                continue;
            }
            return Ok(message);
        }
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value, Failure> {
        self.sent += 1;
        let id = self.sent;
        self.write(json!({ "id": id, "method": method, "params": params })).await?;
        loop {
            let mut message = self.next().await?;
            if message["id"] == id {
                return match message.get("error") {
                    Some(error) => Err(later(format!(
                        "Codex: {}",
                        error["message"].as_str().unwrap_or("error")
                    ))),
                    None => Ok(message["result"].take()),
                };
            }
        }
    }
}

impl Codex {
    async fn run(&self, question: Question) -> Result<Answer, Failure> {
        let codex = program("codex").ok_or(Failure::Never("Codex is not installed.".into()))?;
        // Nothing to read here but the image itself.
        let folder = tempfile::tempdir().map_err(later)?;
        let mut command = Command::new(codex);
        command.args(["app-server", "-c", "web_search=\"disabled\""]);
        for feature in OFF {
            command.args(["--disable", feature]);
        }
        // The tools the person connected to Codex are not for this.
        let servers = output(
            "codex",
            &["--disable", "plugins", "--disable", "apps", "mcp", "list", "--json"],
        )
        .await
        .unwrap_or_default();
        let servers: Value = serde_json::from_str(&servers).unwrap_or_default();
        let on = servers.as_array().into_iter().flatten().filter(|s| s["enabled"] != false);
        for name in on.filter_map(|s| s["name"].as_str()) {
            command.args(["-c", &format!("mcp_servers.{name}.enabled=false")]);
        }
        let mut child = command
            .current_dir(folder.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(later)?;
        let input = child.stdin.take().expect("piped");
        let lines = BufReader::new(child.stdout.take().expect("piped")).lines();
        let mut session = Session { _child: child, input, lines, sent: 0 };

        let version = env!("CARGO_PKG_VERSION");
        let client = json!({ "name": "cerebri", "title": "Cerebri", "version": version });
        session.call("initialize", json!({ "clientInfo": client })).await?;
        session.write(json!({ "method": "initialized" })).await?;
        let model = match &self.model {
            Some(model) => model.clone(),
            None => small_model(&session.call("model/list", json!({})).await?)?,
        };
        let thread = json!({
            "model": model,
            "cwd": folder.path(),
            "approvalPolicy": "never",
            "sandbox": "read-only",
            "ephemeral": true,
            "baseInstructions": question.instructions,
        });
        let thread = session.call("thread/start", thread).await?;
        let mut input = Vec::new();
        if let Some(image) = &question.image {
            let file = folder.path().join("image.jpg");
            tokio::fs::write(&file, image).await.map_err(later)?;
            input.push(json!({ "type": "localImage", "path": file }));
        }
        input.push(json!({ "type": "text", "text": question.text }));
        let turn = json!({
            "threadId": thread["thread"]["id"],
            "effort": "low",
            "input": input,
            "outputSchema": question.schema,
        });
        session.call("turn/start", turn).await?;

        let (mut text, mut tokens_in, mut tokens_out) = (None, 0, 0);
        loop {
            let message = session.next().await?;
            let params = &message["params"];
            match message["method"].as_str() {
                Some("item/completed") if params["item"]["type"] == "agentMessage" => {
                    text = params["item"]["text"].as_str().map(str::to_owned);
                }
                Some("thread/tokenUsage/updated") => {
                    let total = &params["tokenUsage"]["total"];
                    tokens_in = total["inputTokens"].as_i64().unwrap_or(0);
                    tokens_out = total["outputTokens"].as_i64().unwrap_or(0);
                }
                Some("turn/completed") if params["turn"]["status"] == "completed" => break,
                Some("turn/completed") => {
                    let why = params["turn"]["error"]["message"].as_str().unwrap_or("no answer");
                    return Err(later(format!("Codex: {why}")));
                }
                _ => {}
            }
        }
        let value = read_json(&text.ok_or_else(|| later("Codex gave no answer."))?)?;
        Ok(Answer { value, model, tokens_in, tokens_out })
    }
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
    id.ok_or(Failure::Never("This plan offers no model that sees images.".into()))
}
