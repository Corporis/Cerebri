//! Corporis desktop. Edit Cordis/shared/desktop/tray.rs and run scripts/sync_desktop.py.
//! For tray-icon apps with native menus. Only a completed primary click opens the UI.

use tray_icon::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent, menu::Menu};

pub fn native_menu(
    name: &'static str,
    menu: Menu,
    open: impl Fn() + Send + Sync + 'static,
) -> TrayIconBuilder {
    TrayIconEvent::set_event_handler(Some(move |event| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            open();
        }
    }));
    TrayIconBuilder::new()
        .with_tooltip(name)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_menu_on_right_click(true)
}
