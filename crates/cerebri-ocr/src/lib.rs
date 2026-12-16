//! Reads the text in images with the engine built into macOS.

#[cfg(target_os = "macos")]
mod vision;

use cerebri_core::ocr::TextRecognizer;

/// The engine of this system, or none.
pub fn system() -> Option<Box<dyn TextRecognizer>> {
    #[cfg(target_os = "macos")]
    return Some(Box::new(vision::Vision::new()));
    #[cfg(not(target_os = "macos"))]
    None
}
