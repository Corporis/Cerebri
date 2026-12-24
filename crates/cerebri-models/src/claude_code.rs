//! The installed, unmodified `claude` program in print mode.
//! <https://code.claude.com/docs/en/headless.md>

use std::process::Stdio;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use cerebri_core::page::Failure;
use cerebri_core::{Answer, Asking, Model, Question};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use crate::{later, not_installed, output, program, says};

/// Off unless this is set. Anthropic forbids third-party apps to route requests
/// through plan credentials for their users, and allows people to use their own
/// sign-in in Claude Code; which applies here is not settled (spec/indexing.md).
/// The skills do the same work from inside Claude Code without the question.
pub const CLAUDE_CODE_SWITCH: &str = "CEREBRI_RUN_CLAUDE_CODE";

pub struct ClaudeCode {
    pub model: Option<String>,
}

pub async fn ready() -> Result<(), &'static str> {
    if std::env::var_os(CLAUDE_CODE_SWITCH).is_none() {
        return Err("Off: see CEREBRI_RUN_CLAUDE_CODE");
    }
    if program("claude").is_none() {
        return Err("Claude Code is not installed");
    }
    output("claude", &["auth", "status"]).await.map(|_| ()).ok_or("Sign in to Claude Code first")
}

impl Model for ClaudeCode {
    fn name(&self) -> &str {
        "claude_code"
    }

    fn ask(&self, question: Question) -> Asking<'_> {
        Box::pin(async move {
            ready().await.map_err(later)?;
            match tokio::time::timeout(Duration::from_secs(180), self.run(question)).await {
                Ok(done) => done,
                Err(_) => Err(later(
                    "Claude Code took longer than 3 minutes, so Cerebri stopped waiting. Try again.",
                )),
            }
        })
    }
}

impl ClaudeCode {
    async fn run(&self, question: Question) -> Result<Answer, Failure> {
        let folder = tempfile::tempdir().map_err(later)?;
        let mut content = Vec::new();
        if let Some(image) = &question.image {
            let data = STANDARD.encode(image);
            let source = json!({ "type": "base64", "media_type": "image/jpeg", "data": data });
            content.push(json!({ "type": "image", "source": source }));
        }
        content.push(json!({ "type": "text", "text": question.text }));
        let message = json!({ "type": "user", "message": { "role": "user", "content": content } });
        let claude = program("claude").ok_or(not_installed("Claude Code"))?;
        let mut child = tokio::process::Command::new(claude)
            .args(["-p", "--model", self.model.as_deref().unwrap_or("haiku")])
            .args(["--input-format", "stream-json", "--output-format", "stream-json", "--verbose"])
            .args(["--system-prompt", &question.instructions])
            .args(["--json-schema", &question.schema.to_string()])
            // With no tools, text in an image has nothing to act on.
            .args(["--tools", "", "--strict-mcp-config", "--setting-sources", ""])
            .arg("--no-session-persistence")
            .env_remove("CLAUDECODE")
            .current_dir(folder.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(later)?;
        let mut input = child.stdin.take().expect("piped");
        input.write_all(format!("{message}\n").as_bytes()).await.map_err(later)?;
        drop(input);
        let done = child.wait_with_output().await.map_err(later)?;
        let text = String::from_utf8_lossy(&done.stdout);
        let last = text.lines().rev().find_map(|l| serde_json::from_str::<Value>(l).ok());
        let mut last = last.ok_or_else(|| says("Claude Code", "claude", None))?;
        if last["subtype"] != "success" || last["is_error"] == true {
            return Err(says("Claude Code", "claude", last["result"].as_str()));
        }
        let count = |name: &str| last["usage"][name].as_i64().unwrap_or(0);
        let tokens_in = count("input_tokens")
            + count("cache_creation_input_tokens")
            + count("cache_read_input_tokens");
        let tokens_out = count("output_tokens");
        let used = last["modelUsage"].as_object().and_then(|m| m.keys().next().cloned());
        Ok(Answer {
            value: last["structured_output"].take(),
            model: used.unwrap_or_else(|| "haiku".into()),
            tokens_in,
            tokens_out,
        })
    }
}
