//! The connection to one `codex app-server`: JSON lines both ways, with any
//! number of threads at a time.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use cerebri_core::page::Failure;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;
use tokio::task::JoinSet;

use crate::{later, says};

/// Who waits for what.
#[derive(Default)]
struct Routes {
    ended: bool,
    /// By the number of the call.
    answers: HashMap<u64, oneshot::Sender<Value>>,
    /// By the id of the thread.
    events: HashMap<String, UnboundedSender<Value>>,
}

pub struct Server {
    /// Nothing to read here but the image of a question.
    folder: TempDir,
    outgoing: UnboundedSender<Value>,
    routes: Arc<Mutex<Routes>>,
    calls: AtomicU64,
    /// Ends with this, and the program with it.
    _work: JoinSet<()>,
}

pub(super) fn ended() -> Failure {
    later(
        "Codex quit before it answered. Try again. If it happens again, run \u{201c}codex\u{201d} in Terminal to see why.",
    )
}

fn locked(routes: &Mutex<Routes>) -> MutexGuard<'_, Routes> {
    routes.lock().expect("not poisoned")
}

impl Server {
    /// `program` is dropped when the connection ends.
    pub fn new(
        folder: TempDir,
        input: impl AsyncWrite + Send + Unpin + 'static,
        output: impl AsyncRead + Send + Unpin + 'static,
        program: impl Send + 'static,
    ) -> Self {
        let (outgoing, lines) = unbounded_channel();
        let routes = Arc::<Mutex<Routes>>::default();
        let mut work = JoinSet::new();
        work.spawn(write(input, lines));
        let (heard, replies) = (routes.clone(), outgoing.clone());
        work.spawn(async move {
            read(output, &heard, &replies).await;
            drop(program);
            // Whoever waits learns of it, since nobody can answer any more.
            *locked(&heard) = Routes { ended: true, ..Routes::default() };
        });
        Server { folder, outgoing, routes, calls: AtomicU64::new(1), _work: work }
    }

    pub fn folder(&self) -> &Path {
        self.folder.path()
    }

    pub fn has_ended(&self) -> bool {
        locked(&self.routes).ended
    }

    pub fn notify(&self, method: &str) {
        let _ = self.outgoing.send(json!({ "method": method }));
    }

    /// A call whose answer does not matter.
    pub fn tell(&self, method: &str, params: Value) {
        let id = self.calls.fetch_add(1, Ordering::Relaxed);
        let _ = self.outgoing.send(json!({ "id": id, "method": method, "params": params }));
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value, Failure> {
        let id = self.calls.fetch_add(1, Ordering::Relaxed);
        let (answer, answered) = oneshot::channel();
        {
            let mut routes = locked(&self.routes);
            if routes.ended {
                return Err(ended());
            }
            routes.answers.insert(id, answer);
        }
        let _ = self.outgoing.send(json!({ "id": id, "method": method, "params": params }));
        let mut message = answered.await.map_err(|_| ended())?;
        match message.get("error") {
            Some(error) => Err(says("Codex", "codex login", error["message"].as_str())),
            None => Ok(message["result"].take()),
        }
    }

    /// What happens in a thread from now on. Ends with the connection.
    pub fn listen(&self, thread: &str) -> UnboundedReceiver<Value> {
        let (event, events) = unbounded_channel();
        let mut routes = locked(&self.routes);
        if !routes.ended {
            routes.events.insert(thread.to_owned(), event);
        }
        events
    }

    /// Codex may forget the thread.
    pub fn leave(&self, thread: &str) {
        locked(&self.routes).events.remove(thread);
        self.tell("thread/unsubscribe", json!({ "threadId": thread }));
    }
}

async fn write(mut input: impl AsyncWrite + Unpin, mut lines: UnboundedReceiver<Value>) {
    while let Some(message) = lines.recv().await {
        // The other side is gone, which the reader notices as well.
        if input.write_all(format!("{message}\n").as_bytes()).await.is_err() {
            return;
        }
    }
}

async fn read(
    output: impl AsyncRead + Unpin,
    routes: &Mutex<Routes>,
    out: &UnboundedSender<Value>,
) {
    let mut lines = BufReader::new(output).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
        let id = message.get("id");
        if message.get("method").is_none() {
            let answer =
                id.and_then(Value::as_u64).and_then(|id| locked(routes).answers.remove(&id));
            if let Some(answer) = answer {
                let _ = answer.send(message);
            }
        } else if let Some(id) = id {
            // Codex asks for something, such as running a command. Never.
            let no = json!({ "code": -32601, "message": "Not available in Cerebri" });
            let _ = out.send(json!({ "id": id, "error": no }));
        } else if let Some(thread) = message["params"]["threadId"].as_str()
            && let Some(event) = locked(routes).events.get(thread)
        {
            let _ = event.send(message.clone());
        }
    }
}
