//! Keys go to the page once. GPUI asks its own input context about every key
//! before the view that has the keyboard gets it. With a web view there, that
//! types arrow keys as control characters, and some characters twice.
#![allow(unsafe_code)]
use std::ptr::{NonNull, null_mut};

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::runtime::{AnyClass, NSObjectProtocol};
use objc2_app_kit::{NSApplication, NSEvent, NSEventMask, NSEventModifierFlags};

/// Hands keys straight to a page that has the keyboard, for as long as the app
/// runs. Those with Command stay with GPUI, which has the menu's shortcuts.
pub fn give_to_pages() {
    let (Some(main), Some(page)) = (MainThreadMarker::new(), AnyClass::get(c"WKWebView")) else {
        eprintln!("cerebri: keys go through the window");
        return;
    };
    let handler = RcBlock::new(move |raw: NonNull<NSEvent>| {
        // SAFETY: AppKit provides a live key-down event during the callback.
        let event = unsafe { raw.as_ref() };
        let first = NSApplication::sharedApplication(main)
            .keyWindow()
            .and_then(|window| window.firstResponder())
            .filter(|view| view.isKindOfClass(page));
        match first {
            Some(view) if !event.modifierFlags().contains(NSEventModifierFlags::Command) => {
                view.keyDown(event);
                null_mut()
            }
            _ => raw.as_ptr(),
        }
    });
    // SAFETY: on the main thread. AppKit copies the block, and keeps it: the
    // monitor is never removed.
    let monitor = unsafe {
        NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &handler)
    };
    std::mem::forget(monitor);
}
