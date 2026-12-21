//! The parts every route shares: state, the checks at the door, static files.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{HeaderMap, HeaderValue, Uri, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use cerebri_core::{Library, write_private};
use rust_embed::RustEmbed;

use crate::reply::Failure;
use crate::{api, ui};
use url::Url;

pub const MAX_UPLOAD: u64 = 100 << 20;

#[derive(Clone)]
pub struct App {
    pub library: Arc<Library>,
    port: u16,
    /// What agents start for `mcp`.
    pub command_line: PathBuf,
    /// Good for one sign-in, then replaced.
    key: Arc<Mutex<String>>,
    /// Zotero's local API.
    pub zotero: Url,
}

#[derive(RustEmbed)]
#[folder = "../../web/dist"]
struct Assets;

pub fn link_file(data: &Path) -> PathBuf {
    data.join("sign-in-link")
}

pub(crate) fn new_key() -> String {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).expect("the system gives random bytes");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl App {
    pub fn new(library: Arc<Library>, port: u16, command_line: PathBuf) -> io::Result<Self> {
        let zotero = Url::parse(cerebri_core::ZOTERO_LOCAL_API).expect("the address is valid");
        let app = App { library, port, command_line, key: Arc::new(Mutex::new(new_key())), zotero };
        app.write_link()?;
        Ok(app)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn sign_in_link(&self) -> String {
        // After the #, so that it never reaches a log.
        format!("http://127.0.0.1:{}/#key={}", self.port, self.key.lock().expect("not poisoned"))
    }

    /// For `cerebri open`. Only this user can read it.
    fn write_link(&self) -> io::Result<()> {
        write_private(&link_file(self.library.data()), self.sign_in_link().as_bytes())
    }

    pub fn use_key(&self, given: &str) -> bool {
        {
            let mut key = self.key.lock().expect("not poisoned");
            if *key != given {
                return false;
            }
            *key = new_key();
        }
        if let Err(error) = self.write_link() {
            tracing::warn!(%error, "the sign-in link could not be written");
        }
        true
    }

    pub fn router(self) -> Router {
        Router::new()
            .nest("/api/v1", api::routes())
            .nest("/app", ui::routes(self.clone()))
            .fallback(assets)
            .layer(DefaultBodyLimit::max(MAX_UPLOAD as usize + (4 << 20)))
            .layer(middleware::from_fn_with_state(self.clone(), door))
            .with_state(self)
    }

    fn is_own_host(&self, host: &str) -> bool {
        ["127.0.0.1", "localhost", "[::1]"].iter().any(|h| {
            host.strip_prefix(h).and_then(|r| r.strip_prefix(':')) == Some(&self.port.to_string())
        })
    }
}

/// Web pages elsewhere can make a browser send requests here. Refuse them by
/// name, by origin and by what the browser says about the sender.
fn is_welcome(app: &App, headers: &HeaderMap, uri: &Uri) -> bool {
    let text = |name| headers.get(name).and_then(|v: &HeaderValue| v.to_str().ok());
    if !text(header::HOST).is_some_and(|h| app.is_own_host(h)) {
        return false;
    }
    // A browser extension carries a token and no cookie, so the token decides.
    let extension = text(header::ORIGIN).is_some_and(|o| {
        ["chrome-extension://", "moz-extension://", "safari-web-extension://"]
            .iter()
            .any(|scheme| o.starts_with(scheme))
    });
    if extension {
        return uri.path().starts_with("/api/");
    }
    if headers.contains_key(header::ORIGIN)
        && !text(header::ORIGIN)
            .and_then(|o| o.strip_prefix("http://"))
            .is_some_and(|h| app.is_own_host(h))
    {
        return false;
    }
    // Following a link to the start page is fine; reading data is not.
    let is_data = uri.path().starts_with("/app/") || uri.path().starts_with("/api/");
    let sender = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok());
    !(is_data && matches!(sender, Some("cross-site" | "same-site")))
}

async fn door(State(app): State<App>, request: Request, next: Next) -> Response {
    let mut response = if is_welcome(&app, request.headers(), request.uri()) {
        next.run(request).await
    } else {
        Failure::host_refused().into_response()
    };
    let headers = response.headers_mut();
    for (name, value) in [
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("cross-origin-resource-policy", "same-origin"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    // A saved page brings a stricter one of its own.
    headers.entry(header::CONTENT_SECURITY_POLICY).or_insert(HeaderValue::from_static(
        "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
         img-src 'self' blob:; connect-src 'self'; font-src 'self'; frame-src 'self'; \
         base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
    ));
    headers.entry(header::CACHE_CONTROL).or_insert(HeaderValue::from_static("no-store"));
    response
}

async fn assets(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    match Assets::get(path) {
        Some(file) => {
            let kind = file.metadata.mimetype().to_owned();
            ([(header::CONTENT_TYPE, kind)], file.data.into_owned()).into_response()
        }
        None => Failure::not_found().into_response(),
    }
}
