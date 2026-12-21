//! Corporis desktop. Edit Cordis/shared/desktop/window.rs and run scripts/sync_desktop.py.
//! Settings windows share activation, placement, minimum bounds and native chrome.

use gpui::{
    App, AppContext, Bounds, Context, Render, TitlebarOptions, Window, WindowBackgroundAppearance,
    WindowBounds, WindowHandle, WindowOptions, point, px, size,
};

pub fn activate<V: Render + 'static>(handle: Option<WindowHandle<V>>, cx: &mut App) -> bool {
    if let Some(handle) = handle
        && handle.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        cx.activate(true);
        return true;
    }
    false
}

pub struct SettingsWindow {
    pub title: &'static str,
    pub initial: (f32, f32),
    pub minimum: (f32, f32),
    pub opaque: bool,
    pub traffic_lights: Option<(f32, f32)>,
}

impl SettingsWindow {
    pub fn open<V: Render + 'static>(
        &self,
        cx: &mut App,
        build: impl FnOnce(&mut Window, &mut Context<V>) -> V,
    ) -> gpui::Result<WindowHandle<V>> {
        let handle = cx.open_window(self.options(cx), |window, cx| {
            window.set_window_title(self.title);
            cx.new(|cx| build(window, cx))
        })?;
        // An accessory app does not come forward merely by opening a window.
        #[cfg(not(target_os = "ios"))]
        cx.activate(true);
        Ok(handle)
    }

    fn options(&self, cx: &App) -> WindowOptions {
        let display = cx.primary_display();
        let extent = |(width, height)| {
            let wanted = size(px(width), px(height));
            if cfg!(windows)
                && let Some(display) = &display
            {
                let work = display.visible_bounds().size;
                return size(work.width.min(wanted.width), work.height.min(wanted.height));
            }
            wanted
        };
        let wanted = extent(self.initial);
        let bounds = display
            .as_ref()
            .map(|d| Bounds::centered_at(d.visible_bounds().center(), wanted))
            .unwrap_or_else(|| Bounds::new(point(px(120.0), px(120.0)), wanted));
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(extent(self.minimum)),
            titlebar: Some(TitlebarOptions {
                title: Some(self.title.into()),
                appears_transparent: true,
                traffic_light_position: self.traffic_lights.map(|(x, y)| point(px(x), px(y))),
            }),
            window_background: if self.opaque {
                WindowBackgroundAppearance::Opaque
            } else {
                WindowBackgroundAppearance::Blurred
            },
            focus: true,
            show: true,
            ..Default::default()
        }
    }
}
