//! Reads what macOS can read for us: text in images, HEIC, and PDF. The only
//! crate with unsafe code.

#[cfg(target_os = "macos")]
mod pages;
#[cfg(target_os = "macos")]
mod vision;

use cerebri_core::ocr::Reader;

/// The engine of this system, or none.
pub fn system() -> Option<Box<dyn Reader>> {
    #[cfg(target_os = "macos")]
    return Some(Box::new(vision::Vision::new()));
    #[cfg(not(target_os = "macos"))]
    None
}
