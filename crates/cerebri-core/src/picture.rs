//! What can be read from an image without a model.

use std::collections::HashMap;
use std::io::{BufRead, Cursor, Seek};

use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, imageops::FilterType};
use serde::Serialize;

pub const HEIC: &str = "image/heic";

const THUMBNAIL: u32 = 720;

/// The type by content, never by file name.
pub fn media_type(head: &[u8]) -> Option<&'static str> {
    if head.starts_with(b"%PDF-") {
        return Some("application/pdf");
    }
    if head.get(4..8) == Some(b"ftyp") {
        let heic = [b"heic", b"heix", b"heim", b"heis", b"hevc", b"mif1", b"msf1"];
        return heic.iter().any(|b| head.get(8..12) == Some(&b[..])).then_some(HEIC);
    }
    let start = String::from_utf8_lossy(head).trim_start().to_ascii_lowercase();
    if start.starts_with("<!doctype html") || start.starts_with("<html") {
        return Some("text/html");
    }
    match image::guess_format(head).ok()? {
        ImageFormat::Png => Some("image/png"),
        ImageFormat::Jpeg => Some("image/jpeg"),
        ImageFormat::WebP => Some("image/webp"),
        ImageFormat::Gif => Some("image/gif"),
        ImageFormat::Tiff => Some("image/tiff"),
        _ => None,
    }
}

pub fn extension(media_type: &str) -> &'static str {
    match media_type {
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/tiff" => "tiff",
        "image/png" => "png",
        HEIC => "heic",
        "application/pdf" => "pdf",
        "text/html" => "html",
        _ => "bin",
    }
}

/// Decodes with limits, upright as a person would see it.
pub fn decode(source: impl BufRead + Seek) -> image::ImageResult<DynamicImage> {
    let mut reader = ImageReader::new(source).with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(40_000);
    limits.max_image_height = Some(40_000);
    limits.max_alloc = Some(1 << 30);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut picture = DynamicImage::from_decoder(decoder)?;
    picture.apply_orientation(orientation);
    Ok(picture)
}

/// The bytes of a small copy and its media type.
pub fn thumbnail(picture: &DynamicImage) -> image::ImageResult<(Vec<u8>, &'static str)> {
    let small = if picture.width() > THUMBNAIL {
        let height = (u64::from(picture.height()) * u64::from(THUMBNAIL)
            / u64::from(picture.width()))
        .max(1) as u32;
        picture.resize_exact(THUMBNAIL, height, FilterType::Triangle)
    } else {
        picture.clone()
    };
    let mut out = Cursor::new(Vec::new());
    let clear = small.color().has_alpha() && small.to_rgba8().pixels().any(|p| p[3] < 255);
    if clear {
        DynamicImage::ImageRgba8(small.to_rgba8()).write_to(&mut out, ImageFormat::Png)?;
        Ok((out.into_inner(), "image/png"))
    } else {
        let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 86);
        small.to_rgb8().write_with_encoder(encoder)?;
        Ok((out.into_inner(), "image/jpeg"))
    }
}

/// The long side models look at; more is paid for and then scaled down.
const FOR_MODEL: u32 = 1568;

/// A JPEG without any of the original's metadata.
pub fn for_model(picture: &DynamicImage) -> image::ImageResult<Vec<u8>> {
    let long = picture.width().max(picture.height());
    let scaled =
        (long > FOR_MODEL).then(|| picture.resize(FOR_MODEL, FOR_MODEL, FilterType::Triangle));
    let mut out = Vec::new();
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88);
    scaled.as_ref().unwrap_or(picture).to_rgb8().write_with_encoder(encoder)?;
    Ok(out)
}

/// Difference hash: stays nearly the same when an image is scaled or recompressed.
pub fn perceptual_hash(picture: &DynamicImage) -> u64 {
    let small = picture.resize_exact(9, 8, FilterType::Triangle).to_luma8();
    let mut hash = 0;
    for y in 0..8 {
        for x in 0..8 {
            hash = hash << 1 | u64::from(small.get_pixel(x, y)[0] < small.get_pixel(x + 1, y)[0]);
        }
    }
    hash
}

/// Flat images all hash alike, which says nothing about them.
pub fn look_alike(a: u64, b: u64) -> bool {
    let telling = |h: u64| (6..=58).contains(&h.count_ones());
    telling(a) && telling(b) && (a ^ b).count_ones() <= 5
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lab {
    pub l: f32,
    pub a: f32,
    pub b: f32,
}

impl Lab {
    /// OKLab, where distance follows what the eye sees.
    pub fn from_rgb([r, g, b]: [u8; 3]) -> Self {
        let linear = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        let (r, g, b) = (linear(r), linear(g), linear(b));
        let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
        let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
        let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
        Lab {
            l: 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
            a: 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
            b: 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
        }
    }

    pub fn distance(self, other: Self) -> f32 {
        ((self.l - other.l).powi(2) + (self.a - other.a).powi(2) + (self.b - other.b).powi(2))
            .sqrt()
    }
}

pub fn parse_hex(hex: &str) -> Option<[u8; 3]> {
    let digits = hex.strip_prefix('#').filter(|d| d.len() == 6 && d.is_ascii())?;
    let part = |i: usize| u8::from_str_radix(&digits[i..i + 2], 16).ok();
    Some([part(0)?, part(2)?, part(4)?])
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Color {
    pub hex: String,
    pub share: f32,
    #[serde(skip)]
    pub lab: Lab,
}

/// Up to six dominant colours, largest first.
pub fn colors(picture: &DynamicImage) -> Vec<Color> {
    let small = picture.resize_exact(64, 64, FilterType::Nearest).to_rgba8();
    let mut bins: HashMap<[u8; 3], ([u32; 3], u32)> = HashMap::new();
    let mut total = 0;
    for p in small.pixels().filter(|p| p[3] >= 128) {
        let bin = bins.entry([p[0] >> 4, p[1] >> 4, p[2] >> 4]).or_default();
        for i in 0..3 {
            bin.0[i] += u32::from(p[i]);
        }
        bin.1 += 1;
        total += 1;
    }
    let mut bins: Vec<([u8; 3], u32)> =
        bins.into_values().map(|(sum, n)| (sum.map(|v| (v / n) as u8), n)).collect();
    bins.sort_by_key(|(rgb, n)| (std::cmp::Reverse(*n), *rgb));
    let mut groups: Vec<([u8; 3], Lab, u32)> = Vec::new();
    for (rgb, n) in bins {
        let lab = Lab::from_rgb(rgb);
        match groups.iter_mut().find(|g| g.1.distance(lab) < 0.09) {
            Some(group) => group.2 += n,
            None => groups.push((rgb, lab, n)),
        }
    }
    groups.sort_by_key(|g| std::cmp::Reverse(g.2));
    groups
        .into_iter()
        .take(6)
        .map(|([r, g, b], lab, n)| Color {
            hex: format!("#{r:02x}{g:02x}{b:02x}"),
            share: n as f32 / total as f32,
            lab,
        })
        .filter(|c| c.share >= 0.01)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    fn scene(width: u32, height: u32) -> DynamicImage {
        DynamicImage::ImageRgb8(RgbImage::from_fn(width, height, |x, y| {
            let (u, v) = (x * 100 / width, y * 100 / height);
            if (20..45).contains(&u) && v > 30 {
                Rgb([0, 122, 255])
            } else if u > 70 && v < 50 {
                Rgb([230, 90, 60])
            } else {
                Rgb([245, 245, 247])
            }
        }))
    }

    #[test]
    fn a_scaled_copy_looks_alike_and_another_image_does_not() {
        let hash = perceptual_hash(&scene(1200, 800));
        let other = perceptual_hash(&scene(1200, 800).fliph());
        assert!(look_alike(hash, perceptual_hash(&scene(600, 400))));
        assert!(!look_alike(hash, other));
        assert!(!look_alike(0, 0), "flat images say nothing");
    }

    #[test]
    fn dominant_colors_come_first() {
        let found = colors(&scene(800, 800));
        assert_eq!(found[0].hex, "#f5f5f7");
        assert!(found.iter().any(|c| c.hex == "#007aff"));
        assert!(found.iter().map(|c| c.share).sum::<f32>() <= 1.001);
        assert_eq!(parse_hex("#007aff"), Some([0, 122, 255]));
        assert_eq!(parse_hex("#07f"), None);
    }

    #[test]
    fn thumbnails_are_small_and_readable() {
        let (bytes, kind) = thumbnail(&scene(3000, 2000)).unwrap();
        assert_eq!((kind, media_type(&bytes)), ("image/jpeg", Some("image/jpeg")));
        assert_eq!(decode(Cursor::new(bytes)).unwrap().width(), THUMBNAIL);
        assert_eq!(media_type(b"MZ nothing known"), None);
    }
}
