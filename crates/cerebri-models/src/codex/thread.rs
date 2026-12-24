//! One question to Codex. Each has a thread of its own and knows nothing of the
//! others.

use std::sync::Arc;
use std::time::Duration;

use cerebri_core::page::Failure;
use cerebri_core::{Answer, Live, Question};
use serde_json::{Value, json};
use tempfile::NamedTempFile;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::Instant;

use super::server::{Server, ended};
use crate::{later, read_json, says};

/// Codex connects to the model when a thread opens. After this long it has.
const CONNECTED: Duration = Duration::from_secs(5);

pub struct Thread {
    pub instructions: String,
    server: Arc<Server>,
    id: String,
    model: String,
    opened: Instant,
    events: UnboundedReceiver<Value>,
    /// The turn that runs.
    turn: Option<String>,
}

/// Also when nobody waits for the answer any more: the program goes on, and is
/// ready for the next question.
impl Drop for Thread {
    fn drop(&mut self) {
        if let Some(turn) = self.turn.take() {
            self.server.tell("turn/interrupt", json!({ "threadId": self.id, "turnId": turn }));
        }
        self.server.leave(&self.id);
    }
}

impl Thread {
    pub async fn open(
        server: Arc<Server>,
        model: String,
        config: &Value,
        instructions: String,
    ) -> Result<Self, Failure> {
        let settings = json!({
            "model": model,
            "cwd": server.folder(),
            "approvalPolicy": "never",
            "sandbox": "read-only",
            "ephemeral": true,
            "baseInstructions": instructions,
            "config": config,
        });
        let started = server.call("thread/start", settings).await?;
        let id =
            started["thread"]["id"].as_str().ok_or_else(|| says("Codex", "codex login", None))?;
        let events = server.listen(id);
        let id = id.to_owned();
        Ok(Thread { instructions, server, id, model, opened: Instant::now(), events, turn: None })
    }

    pub async fn ask(mut self, question: &Question) -> Result<Answer, Failure> {
        if self.opened.elapsed() < CONNECTED {
            tell(question, Live::Starting);
        }
        // Deleted when the answer is there, or not wanted any more.
        let image = question.image.as_deref().map(|i| self.image(i)).transpose()?;
        let image = image.iter().map(|i| json!({ "type": "localImage", "path": i.path() }));
        let text = json!({ "type": "text", "text": question.text });
        let turn = json!({
            "threadId": self.id,
            "effort": "low",
            "input": image.chain([text]).collect::<Vec<_>>(),
            "outputSchema": question.schema,
        });
        let started = self.server.call("turn/start", turn).await?;
        self.turn = started["turn"]["id"].as_str().map(str::to_owned);
        self.answer(question).await
    }

    fn image(&self, jpeg: &[u8]) -> Result<NamedTempFile, Failure> {
        let file = tempfile::Builder::new().suffix(".jpg").tempfile_in(self.server.folder());
        let file = file.map_err(later)?;
        std::fs::write(file.path(), jpeg).map_err(later)?;
        Ok(file)
    }

    async fn answer(&mut self, question: &Question) -> Result<Answer, Failure> {
        let (mut text, mut tokens_in, mut tokens_out) = (None, 0, 0);
        loop {
            let event = self.events.recv().await.ok_or_else(ended)?;
            let params = &event["params"];
            match event["method"].as_str().unwrap_or_default() {
                // The question goes out only now.
                "item/started" if params["item"]["type"] == "userMessage" => {
                    tell(question, Live::Started);
                }
                "item/agentMessage/delta" => {
                    if let Some(piece) = params["delta"].as_str() {
                        tell(question, Live::Words(piece.to_owned()));
                    }
                }
                "item/completed" if params["item"]["type"] == "agentMessage" => {
                    text = params["item"]["text"].as_str().map(str::to_owned);
                }
                "thread/tokenUsage/updated" => {
                    let total = &params["tokenUsage"]["total"];
                    tokens_in = total["inputTokens"].as_i64().unwrap_or(0);
                    tokens_out = total["outputTokens"].as_i64().unwrap_or(0);
                }
                "turn/completed" => {
                    self.turn = None;
                    let turn = &params["turn"];
                    if turn["status"] == "completed" {
                        break;
                    }
                    return Err(says("Codex", "codex login", turn["error"]["message"].as_str()));
                }
                _ => {}
            }
        }
        let value = read_json(&text.ok_or_else(|| says("Codex", "codex login", None))?)?;
        Ok(Answer { value, model: self.model.clone(), tokens_in, tokens_out })
    }
}

fn tell(question: &Question, what: Live) {
    if let Some(live) = &question.live {
        // Nobody listens any more; the whole answer comes anyway.
        let _ = live.send(what);
    }
}
