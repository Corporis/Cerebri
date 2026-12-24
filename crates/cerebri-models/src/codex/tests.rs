use std::sync::Mutex as Shared;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use super::*;

/// Stands in for `codex app-server`, and keeps what it was asked.
#[derive(Clone, Default)]
struct Fake {
    launched: Arc<Shared<u32>>,
    asked: Arc<Shared<Vec<Value>>>,
}

impl Fake {
    fn codex(&self) -> Codex {
        let fake = self.clone();
        let launch = move || {
            *fake.launched.lock().unwrap() += 1;
            let (ours, theirs) = tokio::io::duplex(1 << 16);
            let (output, input) = tokio::io::split(ours);
            tokio::spawn(fake.clone().serve(theirs));
            Ok(Server::new(tempfile::tempdir().unwrap(), input, output, ()))
        };
        Codex::with(None, Box::new(launch))
    }

    fn launched(&self) -> u32 {
        *self.launched.lock().unwrap()
    }

    fn count(&self, method: &str) -> usize {
        self.asked.lock().unwrap().iter().filter(|m| m["method"] == method).count()
    }

    /// Echoes a question. `wait` is never answered, `end` ends the program.
    async fn serve(self, stream: tokio::io::DuplexStream) {
        let (input, mut output) = tokio::io::split(stream);
        let mut lines = BufReader::new(input).lines();
        let mut threads = 0;
        while let Ok(Some(line)) = lines.next_line().await {
            let message: Value = serde_json::from_str(&line).unwrap();
            self.asked.lock().unwrap().push(message.clone());
            let Some(method) = message["method"].as_str() else { continue };
            let thread = &message["params"]["threadId"];
            let text = message["params"]["input"][0]["text"].as_str().unwrap_or_default();
            let result = match method {
                "initialized" => continue,
                "model/list" => json!({ "data": [{ "id": "x-luna" }] }),
                "config/read" => json!({ "config": { "mcp_servers": { "a": {} } } }),
                "thread/start" => {
                    threads += 1;
                    json!({ "thread": { "id": format!("t{threads}") } })
                }
                "turn/start" if text == "end" => return,
                "turn/start" => json!({ "turn": { "id": "turn" } }),
                _ => json!({}),
            };
            let mut say = vec![json!({ "id": message["id"], "result": result })];
            if method == "turn/start" && text != "wait" {
                let event = |method: &str, mut params: Value| {
                    params["threadId"] = thread.clone();
                    json!({ "method": method, "params": params })
                };
                let answer = json!({ "said": text }).to_string();
                say.extend([
                    json!({ "id": 7, "method": "item/commandExecution/requestApproval", "params": {} }),
                    event("item/started", json!({ "item": { "type": "userMessage" } })),
                    event("item/agentMessage/delta", json!({ "delta": answer })),
                    event("item/completed", json!({ "item": { "type": "agentMessage", "text": answer } })),
                    event("turn/completed", json!({ "turn": { "status": "completed" } })),
                ]);
            }
            for message in say {
                output.write_all(format!("{message}\n").as_bytes()).await.unwrap();
            }
        }
    }
}

fn question(text: &str) -> (Question, UnboundedReceiver<Live>) {
    let (live, heard): (UnboundedSender<Live>, _) = unbounded_channel();
    let question = Question {
        instructions: "Answer.".into(),
        text: text.into(),
        image: None,
        schema: json!({}),
        live: Some(live),
    };
    (question, heard)
}

async fn ask(codex: &Codex, text: &str) -> Result<Value, Failure> {
    codex.ask(question(text).0).await.map(|a| a.value["said"].clone())
}

/// Lets what runs beside go on. The clock of these tests stands still otherwise.
async fn moment() {
    tokio::time::sleep(Duration::from_millis(10)).await;
}

#[tokio::test(start_paused = true)]
async fn a_prepared_question_does_not_wait() {
    let fake = Fake::default();
    let codex = fake.codex();
    // At the same time, as when somebody clicks and types at once.
    tokio::join!(codex.prepare(vec!["Answer.".into()]), codex.prepare(vec!["Answer.".into()]));
    assert_eq!((fake.launched(), fake.count("thread/start")), (1, 1));

    tokio::time::sleep(Duration::from_secs(6)).await;
    let (first, mut heard) = question("one");
    assert_eq!(codex.ask(first).await.unwrap().value["said"], "one");
    assert_eq!(heard.recv().await, Some(Live::Started));
    assert_eq!(heard.recv().await, Some(Live::Words(r#"{"said":"one"}"#.into())));

    // The next thread is there, and still young.
    moment().await;
    assert_eq!((fake.count("thread/start"), fake.count("thread/unsubscribe")), (2, 1));
    let (second, mut heard) = question("two");
    codex.ask(second).await.unwrap();
    assert_eq!(heard.recv().await, Some(Live::Starting));
    assert_eq!(fake.launched(), 1);

    let asked = fake.asked.lock().unwrap();
    let thread = asked.iter().find(|m| m["method"] == "thread/start").unwrap();
    assert_eq!(thread["params"]["config"], json!({ "mcp_servers.a.enabled": false }));
    // Codex wanted to run a command.
    assert!(asked.iter().any(|m| m["id"] == 7 && m["error"].is_object()));
}

#[tokio::test(start_paused = true)]
async fn questions_do_not_wait_for_each_other_and_stopping_one_keeps_the_program() {
    let fake = Fake::default();
    let codex = fake.codex();
    let (long, _heard) = question("wait");
    let stopped = tokio::time::timeout(Duration::from_secs(1), async {
        tokio::join!(codex.ask(long), async {
            assert_eq!(ask(&codex, "short").await.unwrap(), "short");
        })
    });
    assert!(stopped.await.is_err());
    moment().await;
    assert_eq!(fake.count("turn/interrupt"), 1);
    assert_eq!(ask(&codex, "again").await.unwrap(), "again");
    assert_eq!(fake.launched(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_program_that_ended_or_hangs_is_replaced() {
    let fake = Fake::default();
    let codex = fake.codex();
    assert!(ask(&codex, "end").await.is_err());
    assert_eq!(ask(&codex, "one").await.unwrap(), "one");
    assert_eq!(fake.launched(), 2);
    assert!(ask(&codex, "wait").await.is_err());
    assert_eq!(ask(&codex, "two").await.unwrap(), "two");
    assert_eq!(fake.launched(), 3);
}

#[tokio::test(start_paused = true)]
async fn the_program_ends_when_nobody_asks() {
    let fake = Fake::default();
    let codex = fake.codex();
    ask(&codex, "one").await.unwrap();
    tokio::time::sleep(KEPT - Duration::from_secs(60)).await;
    ask(&codex, "two").await.unwrap();
    tokio::time::sleep(KEPT - Duration::from_secs(60)).await;
    assert!(codex.0.state.lock().await.running.is_some());
    tokio::time::sleep(Duration::from_secs(120)).await;
    assert!(codex.0.state.lock().await.running.is_none());
}

#[test]
fn every_server_of_the_person_is_switched_off() {
    let read = json!({ "config": { "mcp_servers": { "a": { "enabled": true }, "b-c": {} } } });
    let off = json!({ "mcp_servers.a.enabled": false, "mcp_servers.b-c.enabled": false });
    assert_eq!(no_tools(&read), off);
    assert_eq!(no_tools(&json!({ "config": {} })), json!({}));
}

#[test]
fn a_small_model_is_chosen() {
    let list = json!({ "data": [{ "id": "big" }, { "id": "x-luna" }] });
    assert_eq!(small_model(&list).unwrap(), "x-luna");
    assert_eq!(small_model(&json!({ "data": [{ "id": "big" }] })).unwrap(), "big");
    assert!(small_model(&json!({ "data": [] })).is_err());
}
