//! What the system must read for us: text in images, HEIC and PDF. The place
//! where another system plugs in.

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

/// A page of a PDF, with the text it carries itself.
#[derive(Debug, Clone, PartialEq)]
pub struct Sheet {
    /// In points, upright.
    pub width: f64,
    pub height: f64,
    /// Empty for a scan.
    pub lines: Vec<Line>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pdf {
    pub title: Option<String>,
    pub sheets: Vec<Sheet>,
}

/// Every call blocks.
pub trait Reader: Send + Sync {
    fn engine(&self) -> &str;
    fn version(&self) -> &str;
    fn languages(&self) -> &[&str];
    /// Takes the bytes of an image file.
    fn recognize(&self, image: &[u8]) -> Result<Vec<Line>, String>;

    /// Upright PNG bytes of an image that only the system can decode.
    fn convert(&self, _image: &[u8]) -> Result<Vec<u8>, String> {
        Err("This system cannot read HEIC images.".into())
    }

    fn pdf(&self, _pdf: &[u8]) -> Result<Pdf, String> {
        Err("This system cannot read PDF files.".into())
    }

    /// PNG bytes of one page, counted from 0.
    fn pdf_page(&self, _pdf: &[u8], _page: usize, _width: u32) -> Result<Vec<u8>, String> {
        Err("This system cannot read PDF files.".into())
    }
}
