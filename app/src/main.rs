//! Cerebri as a Mac app: a window, a menu bar item, and the service inside.
//! Closing the window leaves the service running, so that captures still arrive.

use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use cerebri_server::{
    App as ServiceApp, Options, PORT, Service, default_data, default_library, hepatis,
};
mod corporis_tray;
mod corporis_window;
mod keys;
mod workspace;

use auto_launch::{AutoLaunchBuilder, MacOSLaunchMode};
use gpui::{App, KeyBinding, Menu, MenuItem, OsAction, actions};
use tray_icon::{
    Icon, TrayIcon,
    menu::{CheckMenuItem, Menu as TrayMenu, MenuEvent, MenuItem as Item, PredefinedMenuItem},
};
use workspace::Windows;

#[derive(Clone, Copy)]
enum Request {
    Open,
    ImportClipboard,
    Settings,
    Login,
    Files,
    Titlebar { settings: bool, zoom: bool },
    Quit,
}
type Sender = async_channel::Sender<Request>;

type Outcome<T> = Result<T, Box<dyn std::error::Error>>;

/// Started at login: no window until it is asked for.
const HIDDEN: &str = "--hidden";

fn folder(variable: &str, usual: Option<PathBuf>) -> Outcome<PathBuf> {
    std::env::var_os(variable).map(PathBuf::from).or(usual).ok_or("no home folder".into())
}

fn options() -> Outcome<Options> {
    let port = std::env::var("CEREBRI_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(PORT);
    // Beside this program in the bundle; agents start it for `mcp`.
    let command_line = std::env::current_exe()?.with_file_name("cerebri");
    Ok(Options {
        library: folder("CEREBRI_LIBRARY", default_library())?,
        data: folder("CEREBRI_DATA", default_data())?,
        port,
        command_line,
    })
}

fn complain(why: &str) {
    let script = "on run a\ndisplay alert \"Cerebri could not start\" message (item 1 of a) as critical\nend run";
    Command::new("/usr/bin/osascript").args(["-e", script, why]).status().ok();
}

struct Tray {
    _icon: TrayIcon,
    login: CheckMenuItem,
}
impl gpui::Global for Tray {}

fn tray(sender: Sender, enabled: bool) -> Outcome<Tray> {
    let login = CheckMenuItem::with_id("login", "Open at Login", true, enabled, None);
    let menu = TrayMenu::with_items(&[
        &Item::with_id("open", "Open Cerebri", true, None),
        &Item::with_id("clipboard", "Import from Clipboard", true, None),
        &Item::with_id("files", "Show Files in Finder", true, None),
        &PredefinedMenuItem::separator(),
        &Item::with_id("settings", "Settings…", true, None),
        &login,
        &PredefinedMenuItem::separator(),
        &Item::with_id("quit", "Quit Cerebri", true, None),
    ])?;
    let primary = sender.clone();
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
        let request = match event.id.as_ref() {
            "open" => Request::Open,
            "clipboard" => Request::ImportClipboard,
            "files" => Request::Files,
            "settings" => Request::Settings,
            "login" => Request::Login,
            "quit" => Request::Quit,
            _ => return,
        };
        let _ = sender.try_send(request);
    })));
    let image = image::load_from_memory(include_bytes!("../icons/tray.png"))?.into_rgba8();
    let icon = Icon::from_rgba(image.to_vec(), image.width(), image.height())?;
    let icon = corporis_tray::native_menu("Cerebri", menu, move || {
        let _ = primary.try_send(Request::Open);
    })
    .with_icon_templated(icon)
    .build()?;
    Ok(Tray { _icon: icon, login })
}

actions!(
    cerebri,
    [ImportClipboard, Quit, Settings, Close, Cut, Copy, Paste, SelectAll, Undo, Redo]
);
fn menus(cx: &mut App, sender: Sender) {
    let import = sender.clone();
    cx.on_action(move |_: &ImportClipboard, _| {
        let _ = import.try_send(Request::ImportClipboard);
    });
    cx.on_action(move |_: &Settings, _| {
        let _ = sender.try_send(Request::Settings);
    });
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Close, cx| {
        if let Some(window) = cx.active_window() {
            // The window dispatching the shortcut is still borrowed by GPUI.
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, window, _| window.remove_window());
            });
        }
    });
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-,", Settings, None),
        KeyBinding::new("cmd-w", Close, None),
        KeyBinding::new("cmd-c", Copy, None),
        KeyBinding::new("cmd-v", Paste, None),
        KeyBinding::new("cmd-x", Cut, None),
        KeyBinding::new("cmd-a", SelectAll, None),
        KeyBinding::new("cmd-z", Undo, None),
        KeyBinding::new("cmd-shift-z", Redo, None),
    ]);
    cx.set_menus(vec![
        Menu::new("Cerebri").items([
            MenuItem::action("Settings…", Settings),
            MenuItem::separator(),
            MenuItem::action("Quit Cerebri", Quit),
        ]),
        Menu::new("File").items([
            MenuItem::action("Import from Clipboard", ImportClipboard),
            MenuItem::separator(),
            MenuItem::action("Close Window", Close),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", Undo, OsAction::Undo),
            MenuItem::os_action("Redo", Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", Cut, OsAction::Cut),
            MenuItem::os_action("Copy", Copy, OsAction::Copy),
            MenuItem::os_action("Paste", Paste, OsAction::Paste),
            MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
        ]),
    ]);
}

async fn watch_for_questions(app: ServiceApp, sender: Sender) {
    let mut shown = 0;
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let open = app.library.open_approvals().await.unwrap_or_default();
        if open.len() > shown && sender.send(Request::Open).await.is_err() {
            break;
        }
        shown = open.len();
    }
}

fn run() -> Outcome<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let service = runtime.block_on(Service::start(options()?))?;
    let app = service.app.clone();
    if let Some(home) = std::env::home_dir()
        && let Err(error) =
            hepatis::install_hook(&home, app.library.data(), &app.command_line, app.port())
    {
        eprintln!("Could not install post-copy hook: {error}");
    }
    let login = AutoLaunchBuilder::new()
        .set_app_name("Cerebri")
        .set_app_path(&std::env::current_exe()?.to_string_lossy())
        .set_macos_launch_mode(MacOSLaunchMode::LaunchAgent)
        .set_args(&[HIDDEN])
        .build()?;
    let (sender, receiver) = async_channel::unbounded();
    runtime.spawn(watch_for_questions(app.clone(), sender.clone()));
    runtime.spawn(async move {
        if let Err(why) = service.run(std::future::pending()).await {
            complain(&why);
        }
    });
    let application = gpui_platform::application().with_quit_mode(gpui::QuitMode::Explicit);
    let reopen = sender.clone();
    application.on_reopen(move |_| {
        let _ = reopen.try_send(Request::Open);
    });
    let tasks = runtime.handle().clone();
    application.run(move |cx| {
        match tray(sender.clone(), login.is_enabled().unwrap_or(false)) {
            Ok(tray) => cx.set_global(tray),
            Err(err) => {
                complain(&err.to_string());
                cx.quit();
                return;
            }
        }
        menus(cx, sender.clone());
        keys::give_to_pages();
        if !std::env::args().any(|a| a == HIDDEN) {
            let _ = sender.try_send(Request::Open);
        }
        Windows::install(cx);
        cx.spawn(async move |cx| {
            while let Ok(request) = receiver.recv().await {
                cx.update(|cx| match request {
                    Request::Open | Request::Settings => Windows::show(
                        matches!(request, Request::Settings),
                        app.clone(),
                        sender.clone(),
                        cx,
                    ),
                    Request::Titlebar { settings, zoom } => Windows::titlebar(settings, zoom, cx),
                    Request::ImportClipboard => {
                        let app = app.clone();
                        tasks.spawn(async move {
                            let message = match app.import_clipboard().await {
                                Ok(()) => "Saved the first clipboard item.".to_owned(),
                                Err(why) => why,
                            };
                            let _ = tokio::process::Command::new("/usr/bin/osascript")
                                .args([
                                    "-e",
                                    r#"on run args
display notification (item 1 of args) with title "Cerebri"
end run"#,
                                    "--",
                                    &message,
                                ])
                                .status()
                                .await;
                        });
                    }
                    Request::Files => {
                        let _ = Command::new("/usr/bin/open").arg(app.library.root()).spawn();
                    }
                    Request::Login => {
                        let result = if login.is_enabled().unwrap_or(false) {
                            login.disable()
                        } else {
                            login.enable()
                        };
                        if let Err(error) = result {
                            eprintln!("cerebri: {error}");
                        }
                        cx.global::<Tray>().login.set_checked(login.is_enabled().unwrap_or(false));
                    }
                    Request::Quit => cx.quit(),
                });
            }
        })
        .detach();
    });
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        complain(&error.to_string());
        std::process::exit(1);
    }
}
