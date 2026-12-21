//! GPUI owns the windows, traffic lights and window actions. Each Wry child
//! extends behind the transparent title bar so there is just one toolbar.
use super::{Command, Request, Sender, ServiceApp, complain, corporis_window};
use gpui::{App, Context, Window, WindowHandle, div, prelude::*};
use url::Url;
use wry::{
    WebView, WebViewBuilder,
    dpi::{LogicalPosition, LogicalSize},
};

#[derive(Default)]
pub struct Windows {
    library: Option<WindowHandle<Page>>,
    settings: Option<WindowHandle<Page>>,
}

impl Windows {
    pub fn show(&mut self, settings: bool, app: &ServiceApp, sender: Sender, cx: &mut App) {
        let slot = if settings { &mut self.settings } else { &mut self.library };
        if corporis_window::activate(*slot, cx) {
            return;
        }
        let options = corporis_window::SettingsWindow {
            title: if settings { "Cerebri Settings" } else { "Cerebri" },
            initial: if settings { (780., 580.) } else { (1180., 780.) },
            minimum: if settings { (680., 420.) } else { (760., 480.) },
            opaque: false,
            traffic_lights: Some((14., 18.)),
        };
        match options.open(cx, |window, _| {
            let web = match build(window, settings, app, sender) {
                Ok(view) => Some(view),
                Err(err) => {
                    eprintln!("cerebri: {err}");
                    None
                }
            };
            Page { web }
        }) {
            Ok(handle) => *slot = Some(handle),
            Err(err) => complain(&err.to_string()),
        }
    }

    pub fn titlebar(&self, settings: bool, zoom: bool, cx: &mut App) {
        if let Some(handle) = if settings { self.settings } else { self.library } {
            let _ = handle.update(cx, |_, window, _| {
                if zoom { window.zoom_window() } else { window.start_window_move() }
            });
        }
    }
}

struct Page {
    web: Option<WebView>,
}

fn bounds(window: &Window) -> wry::Rect {
    let size = window.viewport_size();
    wry::Rect {
        position: LogicalPosition::new(0., 0.).into(),
        size: LogicalSize::new(f32::from(size.width), f32::from(size.height)).into(),
    }
}

fn outside(address: &str) {
    if let Ok(url) = Url::parse(address)
        && matches!(url.scheme(), "http" | "https")
    {
        let _ = Command::new("/usr/bin/open").arg(url.as_str()).spawn();
    }
}

fn build(
    window: &Window,
    settings: bool,
    app: &ServiceApp,
    sender: Sender,
) -> wry::Result<WebView> {
    let port = app.port();
    let mut link = app.sign_in_link();
    if settings {
        link.push_str("&to=/settings");
    }
    let authority = format!("127.0.0.1:{port}");
    WebViewBuilder::new()
        .with_bounds(bounds(window))
        .with_transparent(true)
        .with_url(link)
        .with_initialization_script_for_main_only(
            format!("window.cerebriShell='{}'", if settings { "settings" } else { "library" }),
            true,
        )
        .with_navigation_handler(move |address| {
            let own = Url::parse(&address).is_ok_and(|url| {
                url.scheme() == "http"
                    && url.host_str() == Some("127.0.0.1")
                    && url.port() == Some(port)
            });
            if !own {
                outside(&address);
            }
            own
        })
        .with_new_window_req_handler(|url, _| {
            outside(&url);
            wry::NewWindowResponse::Deny
        })
        .with_download_completed_handler(|_, path, success| {
            if success && let Some(path) = path {
                let _ = Command::new("/usr/bin/open").arg("-R").arg(path).spawn();
            }
        })
        .with_ipc_handler(move |message| {
            let uri = message.uri();
            if uri.path() != "/"
                || uri.scheme_str() != Some("http")
                || uri.authority().map(|a| a.as_str()) != Some(authority.as_str())
            {
                return;
            }
            let request = match message.body().as_str() {
                "settings" => Request::Settings,
                "drag" => Request::Titlebar { settings, zoom: false },
                "zoom" => Request::Titlebar { settings, zoom: true },
                _ => return,
            };
            let _ = sender.try_send(request);
        })
        .build_as_child(window)
}

impl Render for Page {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        if let Some(web) = &self.web {
            let _ = web.set_bounds(bounds(window));
        }
        div().size_full().when(self.web.is_none(), |view| {
            view.child("Could not open the page. Close this window and try again.")
        })
    }
}
