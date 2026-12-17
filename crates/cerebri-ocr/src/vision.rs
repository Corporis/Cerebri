//! Apple Vision.

use cerebri_core::ocr::{Line, Pdf, Reader};
use objc2::rc::autoreleasepool;
use objc2::{AnyThread, ClassType};
use objc2_foundation::{NSArray, NSData, NSDictionary, NSProcessInfo, NSString};
use objc2_vision::{
    VNImageRequestHandler, VNRecognizeTextRequest, VNRequest, VNRequestTextRecognitionLevel,
};

use crate::pages;

const LANGUAGES: [&str; 2] = ["zh-Hans", "en-US"];

pub struct Vision {
    version: String,
}

impl Vision {
    pub fn new() -> Self {
        // The engine changes with the system, so its version is the system's.
        let version = NSProcessInfo::processInfo().operatingSystemVersionString().to_string();
        Vision { version }
    }
}

impl Reader for Vision {
    fn engine(&self) -> &str {
        "apple-vision"
    }

    fn version(&self) -> &str {
        &self.version
    }

    fn languages(&self) -> &[&str] {
        &LANGUAGES
    }

    fn recognize(&self, image: &[u8]) -> Result<Vec<Line>, String> {
        autoreleasepool(|_| {
            let data = NSData::with_bytes(image);
            let request = VNRecognizeTextRequest::new();
            let languages = NSArray::from_retained_slice(&LANGUAGES.map(NSString::from_str));
            request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
            request.setRecognitionLanguages(&languages);
            request.setUsesLanguageCorrection(true);
            let handler = VNImageRequestHandler::initWithData_options(
                VNImageRequestHandler::alloc(),
                &data,
                &NSDictionary::new(),
            );
            let request_ref: &VNRequest = request.as_super().as_super();
            handler
                .performRequests_error(&NSArray::from_slice(&[request_ref]))
                .map_err(|e| e.localizedDescription().to_string())?;
            let mut lines = Vec::new();
            for found in request.results().iter().flat_map(|all| all.iter()) {
                let Some(best) = found.topCandidates(1).firstObject() else { continue };
                // SAFETY: a plain getter on an observation that we hold.
                let area = unsafe { found.boundingBox() };
                lines.push(Line {
                    text: best.string().to_string(),
                    confidence: best.confidence(),
                    x: area.origin.x,
                    // Vision measures from the bottom.
                    y: 1.0 - area.origin.y - area.size.height,
                    width: area.size.width,
                    height: area.size.height,
                });
            }
            Ok(lines)
        })
    }

    fn convert(&self, image: &[u8]) -> Result<Vec<u8>, String> {
        autoreleasepool(|_| pages::convert(image))
    }

    fn pdf(&self, pdf: &[u8]) -> Result<Pdf, String> {
        autoreleasepool(|_| pages::read(pdf))
    }

    fn pdf_page(&self, pdf: &[u8], page: usize, width: u32) -> Result<Vec<u8>, String> {
        autoreleasepool(|_| pages::draw(pdf, page, width))
    }
}
