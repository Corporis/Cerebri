//! Models behind an address: Anthropic's API, OpenAI's, and anything that
//! speaks like the latter.

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use cerebri_core::page::Failure;
use cerebri_core::{Answer, Asking, Live, Model, Question};
use reqwest::{Client, RequestBuilder, Response, Url};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedSender;

use crate::{later, read_json};

const MAX_TOKENS: u32 = 8000;

fn client(own_mac: bool) -> Client {
    let builder = Client::builder()
        .timeout(Duration::from_secs(180))
        // A key must not follow to another address.
        .redirect(reqwest::redirect::Policy::none());
    if own_mac { builder.no_proxy() } else { builder }.build().expect("the settings are valid")
}

/// Who was asked: `api.openai.com`, or `127.0.0.1:11434`.
fn host(url: Option<&Url>) -> String {
    let host = url.and_then(Url::host_str).unwrap_or("The model");
    match url.and_then(Url::port) {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

fn on_this_mac(url: Option<&Url>) -> bool {
    url.and_then(Url::host_str).is_some_and(|h| matches!(h, "localhost" | "127.0.0.1" | "[::1]"))
}

fn unreachable(e: reqwest::Error) -> Failure {
    let host = host(e.url());
    later(if e.is_timeout() {
        format!("{host} did not answer within 3 minutes. Try again.")
    } else if !e.is_connect() {
        format!("The connection to {host} broke off before the answer was complete. Try again.")
    } else if on_this_mac(e.url()) {
        format!(
            "Nothing answers at {host}. Start the program that runs your model, such as Ollama, \
             or change the address in Settings."
        )
    } else {
        format!("Could not connect to {host}. Check the internet connection, then try again.")
    })
}

/// What an error status means for the person, with the service's own words.
fn refused(host: &str, status: u16, said: &str) -> Failure {
    let why = match status {
        401 | 403 => format!("{host} did not accept the key. Enter it again in Settings."),
        404 => format!("{host} does not have this model. Check its name and address in Settings."),
        429 => {
            format!("{host} takes no more questions now: a limit is reached or the credit used up.")
        }
        500.. => {
            format!("{host} has a problem of its own (error {status}). Try again in a few minutes.")
        }
        _ => format!("{host} did not accept the question (error {status})."),
    };
    let why = if said.is_empty() { why } else { format!("{why} It says: {said}") };
    match status {
        408 | 409 | 429 | 500.. => Failure::Later(why),
        _ => Failure::Never(why),
    }
}

/// The response, or what the service says is wrong.
async fn open(request: RequestBuilder) -> Result<Response, Failure> {
    let response = request.send().await.map_err(unreachable)?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let host = host(Some(response.url()));
    let body: Value = response.json().await.unwrap_or_default();
    let said = body["error"]["message"].as_str().or(body["error"].as_str()).unwrap_or("");
    let said: String = said.chars().take(300).collect();
    Err(refused(&host, status.as_u16(), &said))
}

async fn send(request: RequestBuilder) -> Result<Value, Failure> {
    Ok(open(request).await?.json().await.unwrap_or_default())
}

/// Reads server-sent events as they come. Both services put JSON in `data`.
async fn events(request: RequestBuilder, mut each: impl FnMut(&Value)) -> Result<(), Failure> {
    let mut response = open(request).await?;
    let mut waiting = Vec::new();
    while let Some(bytes) = response.chunk().await.map_err(unreachable)? {
        waiting.extend_from_slice(&bytes);
        while let Some(end) = waiting.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = waiting.drain(..=end).collect();
            let Some(data) = line.strip_prefix(b"data:") else { continue };
            // The last one is [DONE], which is no JSON.
            let Ok(event) = serde_json::from_slice::<Value>(data) else { continue };
            if let Some(error) = event.get("error").filter(|e| !e.is_null()) {
                let why = error["message"]
                    .as_str()
                    .unwrap_or("The model stopped before the answer was complete. Try again.");
                return Err(later(why.chars().take(300).collect::<String>()));
            }
            each(&event);
        }
    }
    Ok(())
}

/// Adds the pieces up to a body as it comes without streaming.
async fn anthropic_live(
    request: RequestBuilder,
    live: &UnboundedSender<Live>,
) -> Result<Value, Failure> {
    let (mut text, mut stop, mut tokens_in, mut tokens_out) =
        (String::new(), Value::Null, Value::Null, Value::Null);
    events(request, |event| match event["type"].as_str() {
        Some("message_start") => tokens_in = event["message"]["usage"]["input_tokens"].clone(),
        Some("content_block_delta") => {
            if let Some(piece) = event["delta"]["text"].as_str() {
                text.push_str(piece);
                let _ = live.send(Live::Words(piece.to_owned()));
            }
        }
        Some("message_delta") => {
            stop = event["delta"]["stop_reason"].clone();
            tokens_out = event["usage"]["output_tokens"].clone();
        }
        _ => {}
    })
    .await?;
    Ok(json!({
        "stop_reason": stop, "content": [{ "type": "text", "text": text }],
        "usage": { "input_tokens": tokens_in, "output_tokens": tokens_out },
    }))
}

/// The same for OpenAI and what speaks like it.
async fn compatible_live(
    request: RequestBuilder,
    live: &UnboundedSender<Live>,
) -> Result<Value, Failure> {
    let (mut text, mut refusal, mut usage) = (String::new(), Value::Null, Value::Null);
    events(request, |event| {
        let delta = &event["choices"][0]["delta"];
        if let Some(piece) = delta["content"].as_str() {
            text.push_str(piece);
            let _ = live.send(Live::Words(piece.to_owned()));
        }
        if delta["refusal"].is_string() {
            refusal = delta["refusal"].clone();
        }
        if event["usage"].is_object() {
            usage = event["usage"].clone();
        }
    })
    .await?;
    Ok(json!({
        "choices": [{ "message": { "content": text, "refusal": refusal } }], "usage": usage,
    }))
}

pub struct Anthropic {
    http: Client,
    address: String,
    model: String,
    key: String,
}

impl Anthropic {
    pub fn new(model: Option<String>, key: String) -> Self {
        let model = model.unwrap_or_else(|| "claude-haiku-5-5".into());
        let address = "https://api.anthropic.com/v1/messages".into();
        Anthropic { http: client(false), address, model, key }
    }

    async fn run(&self, question: Question) -> Result<Answer, Failure> {
        let mut content = Vec::new();
        if let Some(image) = &question.image {
            let data = STANDARD.encode(image);
            let source = json!({ "type": "base64", "media_type": "image/jpeg", "data": data });
            content.push(json!({ "type": "image", "source": source }));
        }
        content.push(json!({ "type": "text", "text": question.text }));
        let format = json!({ "type": "json_schema", "schema": question.schema });
        let asked = json!({
            "model": self.model,
            "max_tokens": MAX_TOKENS,
            "system": question.instructions,
            "messages": [{ "role": "user", "content": content }],
            "output_config": { "effort": "low", "format": format },
            "stream": question.live.is_some(),
        });
        let request = self
            .http
            .post(&self.address)
            .header("x-api-key", &self.key)
            .header("anthropic-version", "2023-06-01")
            .json(&asked);
        let body = match &question.live {
            Some(live) => anthropic_live(request, live).await?,
            None => send(request).await?,
        };
        match body["stop_reason"].as_str() {
            Some("refusal") => return Err(Failure::Never("The model declined this image.".into())),
            Some("max_tokens") => return Err(later("The model's answer was cut off.")),
            _ => {}
        }
        // Thinking comes first; the answer is the text.
        let blocks = body["content"].as_array().into_iter().flatten();
        let text: String = blocks.filter_map(|b| b["text"].as_str()).collect();
        Ok(Answer {
            value: read_json(&text)?,
            model: self.model.clone(),
            tokens_in: body["usage"]["input_tokens"].as_i64().unwrap_or(0),
            tokens_out: body["usage"]["output_tokens"].as_i64().unwrap_or(0),
        })
    }
}

impl Model for Anthropic {
    fn name(&self) -> &str {
        "anthropic"
    }

    fn ask(&self, question: Question) -> Asking<'_> {
        Box::pin(self.run(question))
    }
}

pub struct Compatible {
    http: Client,
    name: &'static str,
    address: String,
    model: String,
    key: Option<String>,
}

impl Compatible {
    pub fn open_ai(model: Option<String>, key: String) -> Self {
        Compatible {
            http: client(false),
            name: "openai",
            address: "https://api.openai.com/v1/chat/completions".into(),
            model: model.unwrap_or_else(|| "gpt-6-luna".into()),
            key: Some(key),
        }
    }

    /// Only on this Mac: elsewhere images would cross the network unnoticed.
    pub fn at(address: &str, model: String) -> Result<Self, String> {
        let url = Url::parse(address.trim()).map_err(|_| "The address cannot be read.")?;
        let here = matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
        if !here || url.scheme() != "http" {
            return Err("A local model has an address such as http://127.0.0.1:11434/v1.".into());
        }
        let address = format!("{}/chat/completions", url.as_str().trim_end_matches('/'));
        Ok(Compatible { http: client(true), name: "local", address, model, key: None })
    }

    async fn run(&self, question: Question) -> Result<Answer, Failure> {
        let mut content = vec![json!({ "type": "text", "text": question.text })];
        if let Some(image) = &question.image {
            let url = format!("data:image/jpeg;base64,{}", STANDARD.encode(image));
            content.push(json!({ "type": "image_url", "image_url": { "url": url } }));
        }
        let schema = json!({ "name": "answer", "strict": true, "schema": question.schema });
        let mut asked = json!({
            "model": self.model,
            "messages": [
                { "role": "system", "content": question.instructions },
                { "role": "user", "content": content },
            ],
            "response_format": { "type": "json_schema", "json_schema": schema },
        });
        if question.live.is_some() {
            asked["stream"] = json!(true);
            asked["stream_options"] = json!({ "include_usage": true });
        }
        let mut request = self.http.post(&self.address).json(&asked);
        if let Some(key) = &self.key {
            request = request.bearer_auth(key);
        }
        let body = match &question.live {
            Some(live) => compatible_live(request, live).await?,
            None => send(request).await?,
        };
        let message = &body["choices"][0]["message"];
        if message["refusal"].is_string() {
            return Err(Failure::Never("The model declined this image.".into()));
        }
        Ok(Answer {
            value: read_json(message["content"].as_str().unwrap_or(""))?,
            model: self.model.clone(),
            tokens_in: body["usage"]["prompt_tokens"].as_i64().unwrap_or(0),
            tokens_out: body["usage"]["completion_tokens"].as_i64().unwrap_or(0),
        })
    }
}

impl Model for Compatible {
    fn name(&self) -> &str {
        self.name
    }

    fn ask(&self, question: Question) -> Asking<'_> {
        Box::pin(self.run(question))
    }
}

#[cfg(test)]
mod tests {
    use axum::http::{HeaderMap, StatusCode};
    use axum::response::IntoResponse;
    use axum::{Json, Router, routing::post};

    use super::*;

    #[tokio::test]
    async fn an_error_names_who_failed_and_what_helps() {
        let told = |failure: Failure| match failure {
            Failure::Later(why) | Failure::Never(why) => why,
        };
        let nobody = send(client(true).get("http://127.0.0.1:9/v1/chat")).await.unwrap_err();
        let why = told(nobody);
        assert!(why.starts_with("Nothing answers at 127.0.0.1:9.") && why.contains("Ollama"));

        assert!(matches!(refused("api.openai.com", 401, ""), Failure::Never(_)));
        assert!(matches!(refused("api.openai.com", 503, ""), Failure::Later(_)));
        assert!(told(refused("api.openai.com", 401, "")).contains("did not accept the key"));
        assert!(told(refused("api.openai.com", 429, "No quota.")).ends_with("It says: No quota."));
    }

    fn question() -> Question {
        Question {
            instructions: "i".into(),
            text: "t".into(),
            image: Some(vec![1, 2, 3]),
            schema: json!({ "type": "object" }),
            live: None,
        }
    }

    async fn serve(router: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        address
    }

    #[tokio::test]
    async fn anthropic_is_asked_as_documented() {
        let answer = async |headers: HeaderMap, Json(body): Json<Value>| {
            assert_eq!(headers["x-api-key"], "secret");
            assert_eq!(body["output_config"]["format"]["type"], "json_schema");
            assert_eq!(body["messages"][0]["content"][0]["source"]["data"], "AQID");
            Json(json!({
                "stop_reason": "end_turn",
                "content": [{ "type": "thinking", "thinking": "" }, { "type": "text", "text": "{\"a\":1}" }],
                "usage": { "input_tokens": 5, "output_tokens": 7 },
            }))
        };
        let mut model = Anthropic::new(None, "secret".into());
        model.address = serve(Router::new().route("/", post(answer))).await;
        let answer = model.ask(question()).await.unwrap();
        assert_eq!((answer.value["a"].as_i64(), answer.tokens_out), (Some(1), 7));
    }

    #[tokio::test]
    async fn refusals_and_errors_are_told_apart() {
        let refuse = async || Json(json!({ "stop_reason": "refusal", "content": [] }));
        let mut model = Anthropic::new(None, "k".into());
        model.address = serve(Router::new().route("/", post(refuse))).await;
        assert!(matches!(model.ask(question()).await, Err(Failure::Never(_))));

        for (status, again) in [(401, false), (429, true), (529, true)] {
            let fail = async move || (StatusCode::from_u16(status).unwrap(), Json(json!({})));
            let address = serve(Router::new().route("/chat/completions", post(fail))).await;
            let model = Compatible::at(&address, "m".into()).unwrap();
            let failure = model.ask(question()).await.unwrap_err();
            assert_eq!(matches!(failure, Failure::Later(_)), again, "{status}");
        }
    }

    #[tokio::test]
    async fn an_answer_comes_in_pieces_when_someone_listens() {
        // Cut in the middle of a character and of a line.
        async fn stream(text: &str) -> axum::response::Response {
            let bytes = text.as_bytes().to_vec();
            let parts: Vec<_> = bytes.chunks(7).map(|c| Ok::<_, String>(c.to_vec())).collect();
            axum::body::Body::from_stream(futures_util::stream::iter(parts)).into_response()
        }
        let (live, mut pieces) = tokio::sync::mpsc::unbounded_channel();
        let live = Question { live: Some(live), ..question() };
        let mut heard = move || {
            let mut all = String::new();
            while let Ok(Live::Words(piece)) = pieces.try_recv() {
                all.push_str(&piece);
            }
            all
        };

        let answer = async |Json(body): Json<Value>| {
            assert_eq!(body["stream"], true);
            stream(concat!(
                "event: message_start\n",
                "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5}}}\n\n",
                "data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"{\\\"a\\\":\"}}\n\n",
                "data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"\\\"图\\\"}\"}}\n\n",
                "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":7}}\n\n",
            ))
            .await
        };
        let mut model = Anthropic::new(None, "k".into());
        model.address = serve(Router::new().route("/", post(answer))).await;
        let answer = model.ask(live.clone()).await.unwrap();
        assert_eq!(
            (answer.value["a"].as_str(), answer.tokens_in, answer.tokens_out),
            (Some("图"), 5, 7)
        );
        assert_eq!(heard(), "{\"a\":\"图\"}");

        let answer = async |Json(body): Json<Value>| {
            assert_eq!(body["stream_options"]["include_usage"], true);
            stream(concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"{\\\"a\\\":\"}}]}\r\n\r\n",
                "data: {\"choices\":[{\"delta\":{\"content\":\"1}\"}}],\"usage\":null}\r\n\r\n",
                "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":2}}\r\n\r\n",
                "data: [DONE]\r\n\r\n",
            ))
            .await
        };
        let address = serve(Router::new().route("/chat/completions", post(answer))).await;
        let model = Compatible::at(&address, "m".into()).unwrap();
        let answer = model.ask(live.clone()).await.unwrap();
        assert_eq!((answer.value["a"].as_i64(), answer.tokens_in), (Some(1), 3));
        assert_eq!(heard(), "{\"a\":1}");

        let fail =
            async || stream("data: {\"type\":\"error\",\"error\":{\"message\":\"busy\"}}\n").await;
        model_fails(fail, live).await;
    }

    async fn model_fails<H, T>(handler: H, question: Question)
    where
        H: axum::handler::Handler<T, ()>,
        T: 'static,
    {
        let mut model = Anthropic::new(None, "k".into());
        model.address = serve(Router::new().route("/", post(handler))).await;
        assert!(matches!(model.ask(question).await, Err(Failure::Later(why)) if why == "busy"));
    }

    #[test]
    fn local_means_this_mac() {
        for address in ["http://192.168.1.5:1/v1", "https://example.com/v1", "file:///x", "x"] {
            assert!(Compatible::at(address, "m".into()).is_err(), "{address}");
        }
        assert!(Compatible::at("http://localhost:1234/v1/", "m".into()).is_ok());
    }
}
