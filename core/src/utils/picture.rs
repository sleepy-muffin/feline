//! Normalising pictures before the model is allowed to look at them.
//!
//! A provider bills by pixels, not by file size, and the prefix cache needs the
//! bytes it saw last time. So every picture is reduced exactly once, on the way
//! into the store: decoded, optionally cropped to a region, shrunk to at most
//! [`MAX_EDGE`] px on the long edge, flattened onto white, and encoded as JPEG.
//! The model is only ever sent the stored derivative, never the original.

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat, RgbImage};

use sha2::{Digest, Sha256};

use std::io::Cursor;

use crate::api::model::Picture;

/// Longest side of the stored derivative. Big enough to read a rendered A4 page
/// and to crop a paragraph out of it, small enough to keep image tokens and the
/// database contained.
pub(crate) const MAX_EDGE: u32 = 1600;

/// JPEG quality of the derivative. Text stays crisp; banding stays invisible.
pub(crate) const JPEG_QUALITY: u8 = 85;

/// The stored derivative is always JPEG, so the media type never varies.
pub(crate) const MEDIA_TYPE: &str = "image/jpeg";

/// A rough token cost for one stored picture. Providers bill by area with a floor
/// per image, not by bytes, so this tracks pixels: a full A4 page at 1600 px costs
/// roughly a thousand tokens, a small crop far less. Deliberately conservative, so
/// compaction starts before a provider's own cap is reached.
pub(crate) fn estimated_tokens(width: u32, height: u32) -> i64 {
    let area = i64::from(width) * i64::from(height);
    (area / 1_500).clamp(120, 2_500)
}

/// Refuse sources larger than this before decoding them: a hostile or accidental
/// 500 MB PNG must not become a decoder allocation.
pub(crate) const MAX_SOURCE_BYTES: u64 = 32 * 1024 * 1024;

/// A rectangle of the source picture, in source pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Region {
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// The derivative plus the metadata needed to store and describe it.
#[derive(Debug)]
pub(crate) struct Normalised {
    pub(crate) data: Vec<u8>,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) sha256: String,
}

/// A picture a tool produced during this step, waiting for its result row to be
/// persisted so it can be stored against that message.
pub(crate) struct CapturedPicture {
    pub(crate) caption: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) sha256: String,
    pub(crate) data: Vec<u8>,
}

/// Decode `raw`, apply an optional crop, shrink to the long-edge bound, and encode
/// the result as JPEG. `source` only names the picture in error messages.
pub(crate) fn normalise(
    raw: &[u8],
    region: Option<Region>,
    source: &str,
) -> Result<Normalised, String> {
    let format = image::guess_format(raw).map_err(|_| {
        format!("`{source}` is not a PNG or JPEG picture; only those two formats are understood.")
    })?;
    if !matches!(format, ImageFormat::Png | ImageFormat::Jpeg) {
        return Err(format!(
            "`{source}` is a {} picture; convert it to PNG or JPEG first.",
            format.extensions_str().first().copied().unwrap_or("unknown")
        ));
    }
    let decoded = image::load_from_memory_with_format(raw, format)
        .map_err(|err| format!("Could not decode `{source}`: {err}"))?;

    let cropped = match region {
        Some(region) => crop(decoded, region, source)?,
        None => decoded,
    };
    let flat = flatten(&shrink(cropped));
    let (width, height) = (flat.width(), flat.height());
    if width == 0 || height == 0 {
        return Err(format!("`{source}` has no pixels left after cropping."));
    }

    let mut data = Vec::new();
    JpegEncoder::new_with_quality(&mut data, JPEG_QUALITY)
        .encode_image(&flat)
        .map_err(|err| format!("Could not encode `{source}` as JPEG: {err}"))?;

    let sha256 = hex_digest(&data);
    Ok(Normalised { data, width, height, sha256 })
}

/// Re-check a derivative at the storage boundary. `Db::add_picture` calls this, so
/// no caller, now or later, can smuggle a source picture into the store: the bytes
/// must be a JPEG, within the long-edge bound, with a header that agrees with the
/// metadata stored beside it and a digest that matches the bytes. It reads the
/// header only; it never decodes the pixels.
pub(crate) fn verify(picture: &Picture) -> Result<(), String> {
    let format = image::guess_format(&picture.data)
        .map_err(|_| "the picture to store is not a PNG or JPEG image".to_owned())?;
    if format != ImageFormat::Jpeg {
        return Err(format!(
            "the picture to store is {} but only JPEG derivatives may be stored; ingest it \
             through `normalise` first",
            format.extensions_str().first().copied().unwrap_or("unknown")
        ));
    }

    let reader = image::ImageReader::new(Cursor::new(picture.data.as_slice()))
        .with_guessed_format()
        .map_err(|err| format!("the picture to store cannot be read: {err}"))?;
    let (width, height) = reader
        .into_dimensions()
        .map_err(|err| format!("the picture to store has no readable header: {err}"))?;
    if width.max(height) > MAX_EDGE {
        return Err(format!(
            "the picture to store is {width}×{height}, over the {MAX_EDGE} px long-edge bound; \
             ingest it through `normalise` first"
        ));
    }
    if (width, height) != (picture.width, picture.height) {
        return Err(format!(
            "the picture to store is {width}×{height} but its row records {}×{}",
            picture.width, picture.height
        ));
    }

    let digest = hex_digest(&picture.data);
    if digest != picture.sha256 {
        return Err("the picture to store does not match its recorded sha256".to_owned());
    }
    Ok(())
}

/// Crop `region` out of `picture`, clamping it to the picture's own bounds so a
/// slightly oversized region still yields the overlapping part instead of an
/// error the model cannot act on.
fn crop(picture: DynamicImage, region: Region, source: &str) -> Result<DynamicImage, String> {
    let (width, height) = (picture.width(), picture.height());
    if width == 0 || height == 0 {
        return Err(format!("`{source}` has no pixels."));
    }
    let x = region.x.min(width - 1);
    let y = region.y.min(height - 1);
    let crop_width = region.width.clamp(1, width - x);
    let crop_height = region.height.clamp(1, height - y);
    Ok(picture.crop_imm(x, y, crop_width, crop_height))
}

/// Shrink so the longest side fits [`MAX_EDGE`], preserving the aspect ratio.
fn shrink(picture: DynamicImage) -> DynamicImage {
    let longest = picture.width().max(picture.height());
    if longest <= MAX_EDGE {
        return picture;
    }
    let scale = MAX_EDGE as f32 / longest as f32;
    let width = ((picture.width() as f32 * scale).round() as u32).max(1);
    let height = ((picture.height() as f32 * scale).round() as u32).max(1);
    picture.resize_exact(width, height, FilterType::Lanczos3)
}

/// Composite onto white. JPEG has no alpha channel, and dropping it outright
/// would turn transparent regions black.
pub(crate) fn flatten(picture: &DynamicImage) -> RgbImage {
    let source = picture.to_rgba8();
    let mut flat = RgbImage::new(source.width(), source.height());
    for (pixel, output) in source.pixels().zip(flat.pixels_mut()) {
        let alpha = u32::from(pixel[3]);
        for channel in 0..3 {
            let blended = u32::from(pixel[channel]) * alpha + 255 * (255 - alpha);
            output[channel] = (blended / 255) as u8;
        }
    }
    flat
}

fn hex_digest(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut text = String::with_capacity(digest.len() * 2);
    for byte in digest {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::model::Picture;

    fn stored(data: Vec<u8>, width: u32, height: u32, sha256: &str) -> Picture {
        Picture {
            id: 0,
            message_id: 1,
            caption: "page.png".to_owned(),
            width,
            height,
            sha256: sha256.to_owned(),
            data,
        }
    }

    fn png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(width, height, image::Rgba(rgba));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut std::io::Cursor::new(&mut bytes), ImageFormat::Png)
            .expect("encode png");
        bytes
    }

    fn size_of(data: &[u8]) -> (u32, u32) {
        let picture =
            image::load_from_memory_with_format(data, ImageFormat::Jpeg).expect("decode jpeg");
        (picture.width(), picture.height())
    }

    #[test]
    fn a_large_picture_is_shrunk_to_the_long_edge() {
        let raw = png(3200, 800, [10, 20, 30, 255]);
        let normalised = normalise(&raw, None, "wide.png").expect("normalise");
        assert_eq!(normalised.width, MAX_EDGE);
        assert_eq!(normalised.height, 400);
        assert_eq!(size_of(&normalised.data), (MAX_EDGE, 400));
    }

    #[test]
    fn transparency_is_flattened_onto_white() {
        let raw = png(32, 32, [0, 0, 0, 0]);
        let normalised = normalise(&raw, None, "clear.png").expect("normalise");
        let decoded = image::load_from_memory_with_format(&normalised.data, ImageFormat::Jpeg)
            .expect("decode jpeg")
            .to_rgb8();
        let pixel = decoded.get_pixel(16, 16);
        for channel in pixel.0 {
            assert!(channel > 240, "transparent pixels must turn white, got {pixel:?}");
        }
    }

    #[test]
    fn a_region_crops_and_clamps_to_the_picture() {
        let raw = png(40, 20, [1, 2, 3, 255]);
        let region = Region { x: 30, y: 10, width: 100, height: 100 };
        let normalised = normalise(&raw, Some(region), "small.png").expect("normalise");
        assert_eq!((normalised.width, normalised.height), (10, 10));
    }

    #[test]
    fn other_formats_are_refused_by_name() {
        let raw = png(8, 8, [0, 0, 0, 255]);
        let gif = b"GIF89a\x08\x00\x08\x00\x00\x00\x00;".to_vec();
        let err = normalise(&gif, None, "anim.gif").expect_err("gif must be refused");
        assert!(err.contains("anim.gif"), "{err}");
        let err = normalise(b"not an image", None, "notes.txt").expect_err("garbage refused");
        assert!(err.contains("PNG or JPEG"), "{err}");
        assert!(normalise(&raw, None, "ok.png").is_ok());
    }

    #[test]
    fn a_derivative_from_normalise_verifies() {
        let normalised =
            normalise(&png(3200, 800, [10, 20, 30, 255]), None, "wide.png").expect("normalise");
        let row = stored(normalised.data, normalised.width, normalised.height, &normalised.sha256);
        assert_eq!(verify(&row), Ok(()));
    }

    #[test]
    fn a_source_picture_is_refused_at_the_storage_boundary() {
        let source = png(3200, 800, [10, 20, 30, 255]);
        let err =
            verify(&stored(source, 3200, 800, "digest")).expect_err("a PNG source is refused");
        assert!(err.contains("JPEG"), "{err}");
    }

    #[test]
    fn a_jpeg_over_the_long_edge_is_refused() {
        let big = RgbImage::from_pixel(1_700, 100, image::Rgb([0, 0, 0]));
        let mut data = Vec::new();
        JpegEncoder::new_with_quality(&mut data, JPEG_QUALITY)
            .encode_image(&big)
            .expect("encode jpeg");
        let digest = hex_digest(&data);
        let err = verify(&stored(data, 1_700, 100, &digest)).expect_err("over the bound");
        assert!(err.contains("1600"), "{err}");
    }

    #[test]
    fn metadata_that_disagrees_with_the_pixels_is_refused() {
        let normalised =
            normalise(&png(64, 32, [1, 2, 3, 255]), None, "small.png").expect("normalise");
        let digest = normalised.sha256;
        let lying = stored(normalised.data.clone(), 640, 320, &digest);
        let err = verify(&lying).expect_err("lying dimensions are refused");
        assert!(err.contains("64×32"), "{err}");

        let tampered = stored(normalised.data, normalised.width, normalised.height, &digest[1..]);
        let err = verify(&tampered).expect_err("a wrong digest is refused");
        assert!(err.contains("sha256"), "{err}");
    }

    #[test]
    fn the_same_bytes_give_the_same_digest() {
        let raw = png(64, 64, [90, 40, 10, 255]);
        let first = normalise(&raw, None, "a.png").expect("normalise");
        let second = normalise(&raw, None, "b.png").expect("normalise");
        assert_eq!(first.sha256, second.sha256);
        assert_eq!(first.data, second.data);
        assert_eq!(first.sha256.len(), 64);
    }
}
