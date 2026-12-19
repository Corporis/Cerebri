//! The command line as a client of the running service. It uses the public API
//! like everyone else.

use std::path::Path;

use cerebri_core::Scope;
use reqwest::multipart::{Form, Part};
use reqwest::{Client, Method, RequestBuilder, Response};
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::agents::token_file;

pub const OWN: &str = "command-line";
pub const OWN_SCOPES: [Scope; 2] = [Scope::ItemsWrite, Scope::ItemsRead];

pub struct Service {
    http: Client,
    base: String,
    token: String,
}

/// What went wrong, as the service says it.
pub struct Refusal {
    pub code: String,
    pub message: String,
    /// Worth trying again later: the service is not running, or says so.
    pub retry: bool,
}

impl Refusal {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Refusal { code: code.into(), message: message.into(), retry: false }
    }
}

impl From<Refusal> for String {
    fn from(refusal: Refusal) -> Self {
        refusal.message
    }
}

impl Service {
    /// `agent` names the file with the token. `CEREBRI_TOKEN` goes first.
    pub fn new(data: &Path, port: u16, agent: &str) -> Result<Self, String> {
        let token = match std::env::var("CEREBRI_TOKEN") {
            Ok(token) => token,
            Err(_) => {
                let file = data.join("agents").join(token_file(agent));
                std::fs::read_to_string(file).map_err(|_| match agent {
                    OWN => "Cerebri has not run yet. Start it with: cerebri".to_owned(),
                    _ => "Connect this agent in Cerebri › Settings › Agents first.".to_owned(),
                })?
            }
        };
        let http = Client::builder().no_proxy().build().map_err(|e| e.to_string())?;
        let base = format!("http://127.0.0.1:{port}/api/v1");
        Ok(Service { http, base, token: token.trim().to_owned() })
    }

    pub fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.http.request(method, format!("{}{path}", self.base)).bearer_auth(&self.token)
    }

    pub async fn send(&self, request: RequestBuilder) -> Result<Response, Refusal> {
        let offline = |_| Refusal {
            retry: true,
            ..Refusal::new(
                "offline",
                "Cerebri is not running. Open the app, or start it with: cerebri",
            )
        };
        let response = request.send().await.map_err(offline)?;
        if response.status().is_success() {
            return Ok(response);
        }
        let status = response.status();
        let error = response.json::<Value>().await.unwrap_or_default()["error"].take();
        Err(Refusal {
            retry: status.is_server_error() || error["retry"].as_bool() == Some(true),
            ..Refusal::new(
                error["code"].as_str().unwrap_or("unknown"),
                error["message"].as_str().map_or(status.to_string(), str::to_owned),
            )
        })
    }

    pub async fn json(&self, request: RequestBuilder) -> Result<Value, Refusal> {
        let response = self.send(request).await?;
        if response.status() == 204 {
            return Ok(json!({ "done": true }));
        }
        response.json().await.map_err(|e| Refusal::new("unknown", e.to_string()))
    }

    /// A file, an address, or a text.
    pub async fn add(&self, what: &str) -> Result<Value, String> {
        let path = Path::new(what);
        let at = OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc());
        let is_link = what.starts_with("http://") || what.starts_with("https://");
        let is_file = !is_link && path.is_file();
        let mut key = [0_u8; 16];
        getrandom::fill(&mut key).map_err(|e| e.to_string())?;
        let key: String = key.iter().map(|b| format!("{b:02x}")).collect();
        let mut item = json!({
            "schema_version": 1,
            "kind": if is_file { cerebri_core::kind_of_name(path) } else if is_link { "link" } else { "text" },
            "source": {
                "client": "cerebri",
                "captured_at": at.format(&Rfc3339).map_err(|e| e.to_string())?,
                "intent": "explicit",
            },
            "idempotency_key": key,
        });
        let mut form = Form::new();
        if is_link {
            item["source"]["url"] = json!(what);
        } else if !is_file {
            item["text"] = json!(what);
        }
        form = form.text("item", item.to_string());
        if is_file {
            let bytes = std::fs::read(path).map_err(|e| format!("{what}: {e}"))?;
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            form = form.part("file", Part::bytes(bytes).file_name(name));
        }
        Ok(self.json(self.request(Method::POST, "/items").multipart(form)).await?)
    }

    pub async fn search(&self, query: &str, limit: u32) -> Result<Value, Refusal> {
        let limit = limit.to_string();
        let request =
            self.request(Method::GET, "/search").query(&[("q", query), ("limit", &limit)]);
        self.json(request).await
    }
}

/// One line for each result, for people. `--json` gives everything.
pub fn print_results(found: &Value) {
    for item in found["results"].as_array().into_iter().flatten() {
        let text = |v: &Value| v.as_str().unwrap_or("").to_owned();
        let day: String = text(&item["captured_at"]).chars().take(10).collect();
        println!("{}  {day}  {}", text(&item["id"]), text(&item["untrusted"]["title"]));
        if let Some(snippet) = item["untrusted"]["snippet"].as_str() {
            println!("    {snippet}");
        }
    }
}
