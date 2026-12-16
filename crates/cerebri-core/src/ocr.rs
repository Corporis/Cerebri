//! The place where a text recognition engine plugs in.

use serde::{Deserialize, Serialize};

/// One line of text. The box is in parts of the image, from its top left.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub text: String,
    /// Kept, but not used to drop lines: correct ones often score 0.3.
    pub confidence: f32,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

pub trait TextRecognizer: Send + Sync {
    fn engine(&self) -> &str;
    fn version(&self) -> &str;
    fn languages(&self) -> &[&str];
    /// Takes the bytes of an image file. Blocks.
    fn recognize(&self, image: &[u8]) -> Result<Vec<Line>, String>;
}
