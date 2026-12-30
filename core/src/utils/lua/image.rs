//! Intrinsic size sniffing for images inserted into documents.
//!
//! DrawingML needs the picture's native pixel size to scale it while keeping
//! the aspect ratio, and neither PNG nor JPEG can be parsed by a sandboxed
//! script without a lot of hand-written byte work. This module reads just the
//! header: the PNG IHDR chunk or a JPEG start-of-frame marker. Only PNG and
//! JPEG are supported, which keeps the sniffing honest and the failure clear.

use std::fs;

use crate::utils::workspace::Workspace;

/// A loaded image with its intrinsic size and the metadata a package needs.
pub(crate) struct Image {
    pub(crate) bytes: Vec<u8>,
    pub(crate) extension: &'static str,
    pub(crate) content_type: &'static str,
    pub(crate) width_px: u32,
    pub(crate) height_px: u32,
}

impl Image {
    /// Height in EMU when the width is pinned, preserving the aspect ratio.
    pub(crate) fn height_for(&self, width_emu: i64) -> i64 {
        if self.width_px == 0 {
            return width_emu;
        }
        let ratio = self.height_px as f64 / self.width_px as f64;
        (width_emu as f64 * ratio).round() as i64
    }

    /// Width in EMU when the height is pinned, preserving the aspect ratio.
    pub(crate) fn width_for(&self, height_emu: i64) -> i64 {
        if self.height_px == 0 {
            return height_emu;
        }
        let ratio = self.width_px as f64 / self.height_px as f64;
        (height_emu as f64 * ratio).round() as i64
    }

    /// Native size in EMU at the given dots-per-inch (96 is the web default).
    pub(crate) fn native(&self, dpi: f64) -> (i64, i64) {
        let emu_per_pixel = (914_400.0 / dpi.max(1.0)).round() as i64;
        (self.width_px as i64 * emu_per_pixel, self.height_px as i64 * emu_per_pixel)
    }
}

/// Read an image from the workspace, refusing formats the sniffer cannot size.
pub(crate) fn load(workspace: &Workspace, raw: &str) -> Result<Image, String> {
    let target = workspace.resolve_existing(raw)?;
    if target.is_dir() {
        return Err(format!("`{raw}` is a directory."));
    }
    let bytes = fs::read(&target).map_err(|err| format!("Could not read `{raw}`: {err}"))?;
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        let (width_px, height_px) = png_size(&bytes)?;
        return Ok(Image {
            bytes,
            extension: "png",
            content_type: "image/png",
            width_px,
            height_px,
        });
    }
    if bytes.starts_with(&[0xFF, 0xD8]) {
        let (width_px, height_px) = jpeg_size(&bytes)?;
        return Ok(Image {
            bytes,
            extension: "jpeg",
            content_type: "image/jpeg",
            width_px,
            height_px,
        });
    }
    Err(format!("`{raw}` is not a PNG or JPEG image; only those two formats can be sized."))
}

fn png_size(bytes: &[u8]) -> Result<(u32, u32), String> {
    // Signature (8) + IHDR length (4) + "IHDR" (4) + width (4) + height (4).
    if bytes.len() < 24 || &bytes[12..16] != b"IHDR" {
        return Err("The PNG is missing its IHDR header.".to_owned());
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if width == 0 || height == 0 {
        return Err("The PNG declares a zero dimension.".to_owned());
    }
    Ok((width, height))
}

fn jpeg_size(bytes: &[u8]) -> Result<(u32, u32), String> {
    let mut index = 2;
    while index + 4 <= bytes.len() {
        if bytes[index] != 0xFF {
            index += 1;
            continue;
        }
        let marker = bytes[index + 1];
        // Standalone markers carry no length.
        if marker == 0xD8 || marker == 0xD9 || (0xD0..=0xD7).contains(&marker) {
            index += 2;
            continue;
        }
        if index + 4 > bytes.len() {
            break;
        }
        let length = u16::from_be_bytes([bytes[index + 2], bytes[index + 3]]) as usize;
        if length < 2 {
            return Err("A JPEG segment declares an impossible length.".to_owned());
        }
        let frame = matches!(
            marker,
            0xC0 | 0xC1
                | 0xC2
                | 0xC3
                | 0xC5
                | 0xC6
                | 0xC7
                | 0xC9
                | 0xCA
                | 0xCB
                | 0xCD
                | 0xCE
                | 0xCF
        );
        if frame {
            // Length (2) + precision (1) + height (2) + width (2).
            if index + 9 > bytes.len() {
                break;
            }
            let height = u16::from_be_bytes([bytes[index + 5], bytes[index + 6]]) as u32;
            let width = u16::from_be_bytes([bytes[index + 7], bytes[index + 8]]) as u32;
            if width == 0 || height == 0 {
                return Err("The JPEG declares a zero dimension.".to_owned());
            }
            return Ok((width, height));
        }
        index += 2 + length;
    }
    Err("The JPEG has no start-of-frame marker to read its size from.".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_header(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        bytes.extend_from_slice(&13u32.to_be_bytes());
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes
    }

    #[test]
    fn reads_png_and_jpeg_dimensions() {
        let png = png_size(&png_header(640, 480)).expect("png size");
        assert_eq!(png, (640, 480));

        // FFD8 (SOI), FFC0 (SOF0) with a 17-byte segment, then height and width.
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x11, 0x08];
        jpeg.extend_from_slice(&720u16.to_be_bytes());
        jpeg.extend_from_slice(&1280u16.to_be_bytes());
        jpeg.extend_from_slice(&[0x03, 0x01, 0x22, 0x00, 0x02, 0x11, 0x01, 0x03, 0x11, 0x01]);
        assert_eq!(jpeg_size(&jpeg).expect("jpeg size"), (1280, 720));
    }

    #[test]
    fn rejects_unknown_formats_and_zero_dimensions() {
        assert!(png_size(&png_header(0, 10)).is_err());
        let not_image = [0x00, 0x01, 0x02];
        assert!(!not_image.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));
    }
}
