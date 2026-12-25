//! Corporis desktop. Edit Cordis/shared/desktop/window.rs and run scripts/sync_desktop.py.
//! Settings windows share activation, placement, minimum bounds and native chrome.

use gpui::{
    App, AppContext, Bounds, Context, Entity, Render, Task, TitlebarOptions, Window,
    WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowOptions, point, px, size,
};
use std::{
    cell::{Cell, RefCell},
    future::{Future, poll_fn},
    pin::Pin,
    rc::Rc,
    task::Poll,
};

/// Where the handle of one window is kept. Emptying it while the window is
/// still being opened opens none; it does not close an open one.
pub enum Slot<V> {
    Empty,
    Opening(#[expect(dead_code, reason = "held: dropping it cancels")] Opening<V>),
    Open(WindowHandle<V>),
}

impl<V: 'static> Slot<V> {
    pub fn window(&self) -> Option<WindowHandle<V>> {
        match self {
            Self::Open(window) => Some(*window),
            _ => None,
        }
    }
}

type Request<V> = Rc<RefCell<Option<Task<gpui::Result<WindowHandle<V>>>>>>;

/// A window asked for. Dropped before the window exists, it takes the request
/// back at once: dropping a task that waits for GPUI's would let GPUI's run
/// first. Dropped later it changes nothing.
pub struct Opening<V> {
    request: Request<V>,
    watch: Option<Task<()>>,
}

impl<V> Opening<V> {
    /// Leaves the request to itself.
    #[allow(dead_code, reason = "not every app has a window that nothing takes back")]
    pub fn detach(mut self) {
        self.request = Request::default();
        if let Some(watch) = self.watch.take() {
            watch.detach();
        }
    }
}

impl<V> Drop for Opening<V> {
    fn drop(&mut self) {
        self.request.take();
    }
}

/// Opens a window. GPUI makes it at a later turn of its loop, so `opened`
/// gets the handle: in the very turn the window is made, once it is drawn,
/// so that no window exists that nobody has recorded. It gets the error if
/// there is none.
pub fn open_window<V: Render + 'static>(
    options: WindowOptions,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
    opened: impl FnOnce(gpui::Result<WindowHandle<V>>, &mut App) + 'static,
) -> Opening<V> {
    let opened = Rc::new(Cell::new(Some(opened)));
    let made = opened.clone();
    let request = Rc::new(RefCell::new(Some(cx.open_window(options, move |window, cx| {
        let view = build(window, cx);
        if let Some(handle) = window.window_handle().downcast::<V>()
            && let Some(opened) = made.take()
        {
            // Runs as this update ends, with the window in place.
            cx.defer(move |cx| opened(Ok(handle), cx));
        }
        view
    }))));
    let asked = request.clone();
    let watch = cx.spawn(async move |cx| {
        let answer = poll_fn(|context| match asked.borrow_mut().as_mut() {
            Some(request) => Pin::new(request).poll(context).map(Some),
            None => Poll::Ready(None),
        });
        if let Some(Err(error)) = answer.await
            && let Some(opened) = opened.take()
        {
            cx.update(|cx| opened(Err(error), cx));
        }
    });
    Opening { request, watch: Some(watch) }
}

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
        build: impl FnOnce(&mut Window, &mut Context<V>) -> V + 'static,
        opened: impl FnOnce(gpui::Result<WindowHandle<V>>, &mut App) + 'static,
    ) -> Opening<V> {
        let title = self.title;
        let build = move |window: &mut Window, cx: &mut App| {
            window.set_window_title(title);
            cx.new(|cx| build(window, cx))
        };
        open_window(self.options(cx), cx, build, |handle, cx| {
            // An accessory app does not come forward merely by opening a window.
            #[cfg(not(target_os = "ios"))]
            if handle.is_ok() {
                cx.activate(true);
            }
            opened(handle, cx);
        })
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
