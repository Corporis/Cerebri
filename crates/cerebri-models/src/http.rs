//! Models behind an address: Anthropic's API, OpenAI's, and anything that
//! speaks like the latter.

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use cerebri_core::page::Failure;
use cerebri_core::{Answer, Asking, Model, Question};
use reqwest::{Client, RequestBuilder, Url};
use serde_json::{Value, json};

use crate::{later, read_json};

const MAX_TOKENS: u32 = 8000;

fn client(own_mac: bool) -> Client {
    let builder = Client::builder()
        .timeout(Duration::from_secs(180))
        // A key must not follow to another address.
        .redirect(reqwest::redirect::Policy::none());
    if own_mac { builder.no_proxy() } else { builder }.build().expect("the settings are valid")
}

async fn send(request: RequestBuilder) -> Result<Value, Failure> {
    let failed =
        |e: reqwest::Error| later(format!("The model could not be reached: {}", e.without_url()));
    let response = request.send().await.map_err(failed)?;
    let status = response.status();
    let body: Value = response.json().await.unwrap_or_default();
    if status.is_success() {
        return Ok(body);
    }
    let said = body["error"]["message"].as_str().or(body["error"].as_str()).unwrap_or("");
    let said: String = said.chars().take(300).collect();
    let why = format!("The model answered {}. {said}", status.as_u16());
    match status.as_u16() {
        408 | 409 | 429 | 500.. => Err(Failure::Later(why)),
        _ => Err(Failure::Never(why)),
    }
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
        let request = self
            .http
            .post(&self.address)
            .header("x-api-key", &self.key)
            .header("anthropic-version", "2023-06-01")
            .json(&json!({
                "model": self.model,
                "max_tokens": MAX_TOKENS,
                "system": question.instructions,
                "messages": [{ "role": "user", "content": content }],
                "output_config": { "effort": "low", "format": format },
            }));
        let body = send(request).await?;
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
        let mut request = self.http.post(&self.address).json(&json!({
            "model": self.model,
            "messages": [
                { "role": "system", "content": question.instructions },
                { "role": "user", "content": content },
            ],
            "response_format": { "type": "json_schema", "json_schema": schema },
        }));
        if let Some(key) = &self.key {
            request = request.bearer_auth(key);
        }
        let body = send(request).await?;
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
    use axum::{Json, Router, routing::post};

    use super::*;

    fn question() -> Question {
        Question {
            instructions: "i".into(),
            text: "t".into(),
            image: Some(vec![1, 2, 3]),
            schema: json!({ "type": "object" }),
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

    #[test]
    fn local_means_this_mac() {
        for address in ["http://192.168.1.5:1/v1", "https://example.com/v1", "file:///x", "x"] {
            assert!(Compatible::at(address, "m".into()).is_err(), "{address}");
        }
        assert!(Compatible::at("http://localhost:1234/v1/", "m".into()).is_ok());
    }
}
