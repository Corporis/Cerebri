//! PDFKit, and ImageIO for HEIC.

use std::ffi::c_void;
use std::io::Cursor;

use cerebri_core::ocr::{Line, Pdf, Sheet};
use image::{DynamicImage, ImageFormat, RgbaImage};
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_core_foundation::{
    CFBoolean, CFData, CFDictionary, CFNumber, CFString, CFType, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo,
    CGRectApplyAffineTransform,
};
use objc2_foundation::{NSData, NSString};
use objc2_image_io::{
    CGImageSource, kCGImageSourceCreateThumbnailFromImageAlways,
    kCGImageSourceCreateThumbnailWithTransform, kCGImageSourceThumbnailMaxPixelSize,
};
use objc2_pdf_kit::{PDFDisplayBox, PDFDocument, PDFDocumentTitleAttribute, PDFPage};
use unicode_normalization::UnicodeNormalization;

/// PDFs often name a character by one that only looks the same, such as the
/// radical U+2F42 for U+6587. A search would then miss it.
fn usual(text: &str) -> String {
    let looks_like = |c: char| matches!(c, '\u{2e80}'..='\u{2fdf}' | '\u{f900}'..='\u{faff}' | '\u{fb00}'..='\u{fb06}');
    let mut out = String::with_capacity(text.len());
    for word in text.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        for c in word.chars() {
            if looks_like(c) { out.extend(std::iter::once(c).nfkc()) } else { out.push(c) }
        }
    }
    out
}

const LONGEST: u32 = 12_000;
const MOST_PAGES: usize = 3_000;

fn png(width: usize, height: usize, paint: impl FnOnce(&CGContext)) -> Result<Vec<u8>, String> {
    let mut pixels = vec![0_u8; width * height * 4];
    {
        let space = CGColorSpace::new_device_rgb().ok_or("no colour space")?;
        // SAFETY: the buffer has the size that is given and outlives the context.
        let context = unsafe {
            CGBitmapContextCreate(
                pixels.as_mut_ptr().cast::<c_void>(),
                width,
                height,
                8,
                width * 4,
                Some(&space),
                CGImageAlphaInfo::PremultipliedLast.0,
            )
        };
        paint(&*context.ok_or("the page is too large to draw")?);
    }
    for p in pixels.as_chunks_mut::<4>().0.iter_mut().filter(|p| p[3] > 0 && p[3] < 255) {
        let alpha = u32::from(p[3]);
        for v in &mut p[..3] {
            *v = (u32::from(*v) * 255 / alpha).min(255) as u8;
        }
    }
    let image = RgbaImage::from_raw(width as u32, height as u32, pixels).ok_or("no pixels")?;
    let image = DynamicImage::ImageRgba8(image);
    let opaque = image.as_rgba8().is_some_and(|i| i.pixels().all(|p| p[3] == 255));
    let image = if opaque { DynamicImage::ImageRgb8(image.to_rgb8()) } else { image };
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

pub fn convert(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let wrong = "The image could not be read.";
    let data = CFData::from_bytes(bytes);
    // SAFETY: plain calls with live arguments; the keys have values of the types
    // that the documentation names.
    let picture = unsafe {
        let source = CGImageSource::with_data(&data, None).ok_or(wrong)?;
        let most = CFNumber::new_i64(i64::from(LONGEST));
        let options = CFDictionary::<CFString, CFType>::from_slices(
            &[
                kCGImageSourceCreateThumbnailFromImageAlways,
                // Turns it upright, as the camera noted.
                kCGImageSourceCreateThumbnailWithTransform,
                kCGImageSourceThumbnailMaxPixelSize,
            ],
            &[CFBoolean::new(true).as_ref(), CFBoolean::new(true).as_ref(), most.as_ref()],
        );
        let main = source.primary_image_index();
        source.thumbnail_at_index(main, Some(options.as_opaque())).ok_or(wrong)?
    };
    let (width, height) = (CGImage::width(Some(&picture)), CGImage::height(Some(&picture)));
    let area = CGRect::new(CGPoint::ZERO, CGSize::new(width as f64, height as f64));
    png(width, height, |context| CGContext::draw_image(Some(context), area, Some(&picture)))
}

fn open(bytes: &[u8]) -> Result<Retained<PDFDocument>, String> {
    let data = NSData::with_bytes(bytes);
    // SAFETY: plain calls on objects we hold. The same is true below.
    unsafe {
        let document = PDFDocument::initWithData(PDFDocument::alloc(), &data)
            .ok_or("The PDF could not be read.")?;
        if document.isLocked() {
            return Err("The PDF is protected by a password.".into());
        }
        Ok(document)
    }
}

const BOX: PDFDisplayBox = PDFDisplayBox::CropBox;

/// The size as a person sees it, after any rotation.
fn upright(page: &PDFPage) -> CGSize {
    let size = unsafe { page.boundsForBox(BOX) }.size;
    if unsafe { page.rotation() } % 180 == 0 { size } else { CGSize::new(size.height, size.width) }
}

pub fn read(bytes: &[u8]) -> Result<Pdf, String> {
    let document = open(bytes)?;
    let title = unsafe {
        let all = document.documentAttributes();
        all.and_then(|all| all.objectForKey(PDFDocumentTitleAttribute))
            .and_then(|t| t.downcast::<NSString>().ok())
    };
    let title = title.map(|t| t.to_string().trim().to_owned()).filter(|t| !t.is_empty());
    let count = unsafe { document.pageCount() };
    if count > MOST_PAGES {
        return Err(format!("The PDF has more than {MOST_PAGES} pages."));
    }
    let mut sheets = Vec::with_capacity(count);
    for index in 0..count {
        let Some(page) = (unsafe { document.pageAtIndex(index) }) else { continue };
        let size = upright(&page);
        let (width, height) = (size.width.max(1.0), size.height.max(1.0));
        let mut lines = Vec::new();
        unsafe {
            let turn = page.transformForBox(BOX);
            let everything = page
                .selectionForRange(objc2_foundation::NSRange::new(0, page.numberOfCharacters()));
            for line in everything.iter().flat_map(|all| all.selectionsByLine()) {
                let text = line.string().map(|s| s.to_string()).unwrap_or_default();
                let text = usual(&text);
                if text.is_empty() {
                    continue;
                }
                let area = CGRectApplyAffineTransform(line.boundsForPage(&page), turn);
                lines.push(Line {
                    text,
                    confidence: 1.0,
                    x: area.origin.x / width,
                    // A PDF measures from the bottom.
                    y: 1.0 - (area.origin.y + area.size.height) / height,
                    width: area.size.width / width,
                    height: area.size.height / height,
                });
            }
        }
        sheets.push(Sheet { width, height, lines });
    }
    Ok(Pdf { title, sheets })
}

pub fn draw(bytes: &[u8], page: usize, width: u32) -> Result<Vec<u8>, String> {
    let document = open(bytes)?;
    let missing = "There is no such page.";
    let page = unsafe { (page < document.pageCount()).then(|| document.pageAtIndex(page)) };
    let page = page.flatten().ok_or(missing)?;
    let size = upright(&page);
    if !(size.width >= 1.0 && size.height >= 1.0) {
        return Err(missing.into());
    }
    let scale = (f64::from(width.min(LONGEST)) / size.width).min(f64::from(LONGEST) / size.height);
    let wide = (size.width * scale).round().max(1.0);
    let high = (size.height * scale).round().max(1.0);
    png(wide as usize, high as usize, |canvas| {
        let context = Some(canvas);
        CGContext::set_rgb_fill_color(context, 1.0, 1.0, 1.0, 1.0);
        CGContext::fill_rect(context, CGRect::new(CGPoint::ZERO, CGSize::new(wide, high)));
        CGContext::scale_ctm(context, wide / size.width, high / size.height);
        unsafe { page.drawWithBox_toContext(BOX, canvas) };
    })
}
