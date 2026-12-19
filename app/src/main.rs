//! Cerebri as a Mac app: a window, a menu bar item, and the service inside.
//! Closing the window leaves the service running, so that captures still arrive.

use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use cerebri_server::{
    App as ServiceApp, Options, PORT, Service, default_data, default_library, hepatis,
};
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::webview::{DownloadEvent, NewWindowResponse, WebviewWindowBuilder};
use tauri::{AppHandle, Manager, RunEvent, Url, WebviewUrl, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_dialog::DialogExt;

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

/// Web addresses go to the browser. Nothing else is ever opened.
fn open_outside(url: &Url) {
    if matches!(url.scheme(), "http" | "https") {
        Command::new("/usr/bin/open").arg(url.as_str()).spawn().ok();
    }
}

fn show(app: &AppHandle) -> Outcome<()> {
    if let Some(window) = app.get_webview_window("main") {
        window.show()?;
        window.unminimize()?;
        window.set_focus()?;
        return Ok(());
    }
    let service = app.state::<ServiceApp>();
    let port = service.port();
    let link: Url = service.sign_in_link().parse()?;
    let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(link))
        .title("Cerebri")
        .inner_size(1180.0, 780.0)
        .min_inner_size(760.0, 480.0)
        // The page has its own handling for files dropped on it.
        .disable_drag_drop_handler()
        .initialization_script("document.documentElement.dataset.shell = 'mac'")
        .on_navigation(move |url| {
            let own = url.host_str() == Some("127.0.0.1") && url.port() == Some(port);
            if !own {
                open_outside(url);
            }
            own
        })
        .on_new_window(|url, _| {
            open_outside(&url);
            NewWindowResponse::Deny
        })
        .on_download(|_, event| {
            if let DownloadEvent::Finished { path: Some(path), success: true, .. } = event {
                Command::new("/usr/bin/open").arg("-R").arg(path).spawn().ok();
            }
            true
        });
    #[cfg(target_os = "macos")]
    let window = window.title_bar_style(tauri::TitleBarStyle::Overlay).hidden_title(true);
    window.build()?;
    Ok(())
}

fn tray(app: &AppHandle) -> Outcome<()> {
    let login = app.autolaunch();
    let open = MenuItem::with_id(app, "open", "Open Cerebri", true, None::<&str>)?;
    let files = MenuItem::with_id(app, "files", "Show Files in Finder", true, None::<&str>)?;
    let at_login = CheckMenuItem::with_id(
        app,
        "login",
        "Open at Login",
        true,
        login.is_enabled().unwrap_or(false),
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(app, "quit", "Quit Cerebri", true, None::<&str>)?;
    let line = || PredefinedMenuItem::separator(app);
    let menu = Menu::with_items(app, &[&open, &files, &line()?, &at_login, &line()?, &quit])?;
    TrayIconBuilder::new()
        // One colour, tinted by the menu bar, as the other Corporis apps are.
        .icon_templated(Image::from_bytes(include_bytes!("../icons/tray.png"))?)
        .tooltip("Cerebri")
        .menu(&menu)
        .on_menu_event(move |app, event| match event.id.as_ref() {
            "open" => report(show(app)),
            "files" => {
                let service = app.state::<ServiceApp>();
                Command::new("/usr/bin/open").arg(service.library.root()).spawn().ok();
            }
            "login" => {
                let login = app.autolaunch();
                let on = login.is_enabled().unwrap_or(false);
                report(if on { login.disable() } else { login.enable() }.map_err(Into::into));
                at_login.set_checked(login.is_enabled().unwrap_or(false)).ok();
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .build(app)?;
    Ok(())
}

fn report(outcome: Outcome<()>) {
    if let Err(error) = outcome {
        eprintln!("cerebri: {error}");
    }
}

/// An agent's question runs out after ten minutes, so it must not wait in a
/// hidden window.
async fn watch_for_questions(app: AppHandle) {
    let mut shown = 0;
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let open = app.state::<ServiceApp>().library.open_approvals().await.unwrap_or_default();
        if open.len() > shown {
            let handle = app.clone();
            app.run_on_main_thread(move || report(show(&handle))).ok();
        }
        shown = open.len();
    }
}

/// Installs `cerebri keep` as a hook of Hepatis (spec/provenance.md). The user
/// chooses where in the system's own save panel, which opens on Hepatis's
/// folder: a sandboxed app may write only what the user chose there. `false`
/// if they changed their mind.
#[tauri::command]
async fn connect_hepatis(app: AppHandle) -> Result<bool, String> {
    let script = hepatis::hook_script(&app.state::<ServiceApp>());
    let folder = hepatis::hooks_folder().ok_or("no home folder")?;
    if !folder.is_dir() {
        return Err("Open Hepatis once first: macOS makes its folder for hooks then.".into());
    }
    let mut panel = app
        .dialog()
        .file()
        .set_title("Connect Hepatis")
        .set_directory(&folder)
        .set_file_name("cerebri")
        .set_can_create_directories(false);
    if let Some(window) = app.get_webview_window("main") {
        panel = panel.set_parent(&window);
    }
    let Some(chosen) = panel.blocking_save_file() else { return Ok(false) };
    let path = chosen.into_path().map_err(|e| e.to_string())?;
    hepatis::write_hook(&path, &script).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(true)
}

fn complain(why: &str) {
    let script = "on run a\ndisplay alert \"Cerebri could not start\" message (item 1 of a) as critical\nend run";
    Command::new("/usr/bin/osascript").args(["-e", script, why]).status().ok();
}

fn setup(app: &AppHandle) -> Outcome<()> {
    let service = tauri::async_runtime::block_on(Service::start(options()?))?;
    app.manage(service.app.clone());
    tauri::async_runtime::spawn(async move {
        if let Err(why) = service.run(std::future::pending()).await {
            complain(&why);
        }
    });
    tray(app)?;
    if !std::env::args().any(|a| a == HIDDEN) {
        show(app)?;
    }
    tauri::async_runtime::spawn(watch_for_questions(app.clone()));
    Ok(())
}

fn main() {
    let login = tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec![HIDDEN]));
    let app = tauri::Builder::default()
        .plugin(login)
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![connect_hepatis])
        .setup(|app| {
            if let Err(why) = setup(app.handle()) {
                complain(&why.to_string());
                std::process::exit(1);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                window.hide().ok();
            }
        })
        .build(tauri::generate_context!())
        .expect("the configuration is valid");
    app.run(|app, event| {
        #[cfg(target_os = "macos")]
        if let RunEvent::Reopen { .. } = event {
            report(show(app));
        }
        #[cfg(not(target_os = "macos"))]
        let _ = (app, event);
    });
}
