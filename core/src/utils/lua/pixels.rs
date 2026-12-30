//! Pixel editing for the Lua sandbox: decode, crop, resize and re-encode pictures.
//!
//! Scripts get an `image` table whose handles stay in memory, like the `docx`
//! and `zip` handles do. Decoding and encoding reuse the `image` crate and the
//! same flatten-onto-white rule the model-facing picture pipeline uses, so a
//! transparent PNG exported as JPEG is never turned black. Every entry point is
//! bounded, because Lua's own memory limit cannot see Rust-side decoder
//! allocations: a hostile or accidental file must not become one.

use std::cell::RefCell;
use std::io::Cursor;

use ::image as codec;
use mlua::{Lua, Table, UserData, UserDataMethods};

use super::host_error;
use super::image as sniff;
use crate::utils::picture;
use crate::utils::workspace::{self, Workspace};

/// Sources and outputs larger than this are refused before decoding.
const MAX_SOURCE_BYTES: u64 = 32 * 1024 * 1024;

/// Longest side a source or output picture may have.
const MAX_SIDE: u32 = 8192;

/// Largest pixel count a source or output picture may have. Wider than an A4
/// page at 400 dpi, small enough that an RGBA decode stays bounded on a phone.
const MAX_PIXELS: u64 = 16_000_000;

/// JPEG quality when the script does not ask for one, matching the picture store.
const DEFAULT_QUALITY: u8 = 85;

/// Install the `image` host table.
pub(crate) fn install(lua: &Lua, globals: &Table, ws: &Workspace) -> mlua::Result<()> {
    let table = lua.create_table()?;

    let ws_open = Workspace::clone(ws);
    table.set(
        "open",
        lua.create_function(move |_, path: String| -> mlua::Result<ImageHandle> {
            ImageHandle::open(&ws_open, &path).map_err(host_error)
        })?,
    )?;

    let ws_size = Workspace::clone(ws);
    table.set(
        "size",
        lua.create_function(move |lua, path: String| -> mlua::Result<Table> {
            let (width, height, format) = measure(&ws_size, &path).map_err(host_error)?;
            size_table(lua, width, height, format)
        })?,
    )?;

    globals.set("image", table)?;
    Ok(())
}

/// A decoded picture plus the workspace it can be saved into.
struct ImageHandle {
    picture: RefCell<codec::DynamicImage>,
    format: &'static str,
    workspace: Workspace,
}

impl ImageHandle {
    fn open(ws: &Workspace, raw: &str) -> Result<Self, String> {
        let loaded = sniff::load(ws, raw)?;
        check_source(&loaded, raw)?;
        let format = codec_format(&loaded);
        let picture = codec::load_from_memory_with_format(&loaded.bytes, format)
            .map_err(|err| format!("Could not decode `{raw}`: {err}"))?;
        Ok(Self {
            picture: RefCell::new(picture),
            format: format_name(format),
            workspace: ws.clone(),
        })
    }
}

impl UserData for ImageHandle {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("size", |lua, this, ()| -> mlua::Result<Table> {
            let picture = this.picture.borrow();
            size_table(lua, picture.width(), picture.height(), this.format)
        });
        methods.add_method(
            "crop",
            |_,
             this,
             (x, y, width, height): (f64, f64, Option<f64>, Option<f64>)|
             -> mlua::Result<ImageHandle> {
                let source = this.picture.borrow();
                let window = crop_window(source.width(), source.height(), x, y, width, height)?;
                let picture = source.crop_imm(window.x, window.y, window.width, window.height);
                Ok(ImageHandle {
                    picture: RefCell::new(picture),
                    format: this.format,
                    workspace: this.workspace.clone(),
                })
            },
        );
        methods.add_method(
            "resize",
            |_,
             this,
             (width, height, options): (Option<f64>, Option<f64>, Option<Table>)|
             -> mlua::Result<ImageHandle> {
                let filter = filter_of(options.as_ref())?;
                let source = this.picture.borrow();
                let (width, height) = target_size(source.width(), source.height(), width, height)?;
                let picture = source.resize_exact(width, height, filter);
                Ok(ImageHandle {
                    picture: RefCell::new(picture),
                    format: this.format,
                    workspace: this.workspace.clone(),
                })
            },
        );
        methods.add_method("save", |_, this, (path, options): (String, Option<Table>)| {
            let format = save_format(&path, options.as_ref())?;
            let quality = quality_of(options.as_ref())?;
            let bytes = encode(&this.picture.borrow(), format, quality).map_err(host_error)?;
            workspace::write_bytes(&this.workspace, &path, &bytes).map_err(host_error)?;
            Ok(path)
        });
    }
}

fn size_table(lua: &Lua, width: u32, height: u32, format: &'static str) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    table.set("width", width)?;
    table.set("height", height)?;
    table.set("format", format)?;
    Ok(table)
}

/// Header-only size reporting: no pixels are decoded.
fn measure(ws: &Workspace, raw: &str) -> Result<(u32, u32, &'static str), String> {
    let loaded = sniff::load(ws, raw)?;
    check_source(&loaded, raw)?;
    Ok((loaded.width_px, loaded.height_px, format_name(codec_format(&loaded))))
}

fn check_source(image: &sniff::Image, raw: &str) -> Result<(), String> {
    let bytes = image.bytes.len() as u64;
    if bytes > MAX_SOURCE_BYTES {
        return Err(format!("`{raw}` is {bytes} bytes, over the {MAX_SOURCE_BYTES}-byte limit."));
    }
    check_bounds(image.width_px, image.height_px).map_err(|reason| format!("`{raw}`: {reason}"))
}

fn check_bounds(width: u32, height: u32) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Err("a picture must have at least one pixel a side.".to_owned());
    }
    if width > MAX_SIDE || height > MAX_SIDE {
        return Err(format!(
            "the picture is {width}×{height}; each side is limited to {MAX_SIDE} px."
        ));
    }
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(format!("the picture is {width}×{height}; the limit is {MAX_PIXELS} pixels."));
    }
    Ok(())
}

fn codec_format(image: &sniff::Image) -> codec::ImageFormat {
    match image.extension {
        "png" => codec::ImageFormat::Png,
        _ => codec::ImageFormat::Jpeg,
    }
}

fn format_name(format: codec::ImageFormat) -> &'static str {
    match format {
        codec::ImageFormat::Png => "png",
        codec::ImageFormat::Jpeg => "jpeg",
        _ => "unknown",
    }
}

/// The rectangle `h:crop` cuts out, in source pixels.
struct Window {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

/// Resolve a crop window. The origin has to lie inside the picture, while a
/// missing or oversized side is clamped to what is left, so asking for the
/// window past the edge simply stops at the edge.
fn crop_window(
    source_width: u32,
    source_height: u32,
    x: f64,
    y: f64,
    width: Option<f64>,
    height: Option<f64>,
) -> mlua::Result<Window> {
    let x = origin(x, "x")?;
    let y = origin(y, "y")?;
    if x >= source_width {
        return Err(mlua::Error::runtime(format!(
            "`x` is {x}; the picture is only {source_width} px wide."
        )));
    }
    if y >= source_height {
        return Err(mlua::Error::runtime(format!(
            "`y` is {y}; the picture is only {source_height} px tall."
        )));
    }
    let width = extent(width, "width", source_width - x)?;
    let height = extent(height, "height", source_height - y)?;
    Ok(Window { x, y, width, height })
}

/// A zero-based pixel offset, rounded and refused when negative.
fn origin(value: f64, name: &str) -> mlua::Result<u32> {
    if !value.is_finite() || value < 0.0 {
        return Err(mlua::Error::runtime(format!(
            "`{name}` must be zero or a positive number of pixels."
        )));
    }
    Ok(value.round() as u32)
}

/// A crop extent: at least one pixel, and never past the room that is left.
fn extent(value: Option<f64>, name: &str, remaining: u32) -> mlua::Result<u32> {
    let Some(value) = value else {
        return Ok(remaining);
    };
    if !value.is_finite() || value < 1.0 {
        return Err(mlua::Error::runtime(format!("`{name}` must be at least 1 pixel.")));
    }
    Ok((value.round() as u32).min(remaining))
}

/// Resolve the output size. Both sides given is an exact stretch (the aspect
/// ratio is deliberately not forced); one side missing scales the other.
fn target_size(
    source_width: u32,
    source_height: u32,
    width: Option<f64>,
    height: Option<f64>,
) -> mlua::Result<(u32, u32)> {
    let (width, height) = match (width, height) {
        (Some(width), Some(height)) => (side(width, "width")?, side(height, "height")?),
        (Some(width), None) => {
            let width = side(width, "width")?;
            (width, scale(source_height, width, source_width))
        }
        (None, Some(height)) => {
            let height = side(height, "height")?;
            (scale(source_width, height, source_height), height)
        }
        (None, None) => {
            return Err(mlua::Error::runtime("Give a width, a height, or both."));
        }
    };
    check_bounds(width, height).map_err(mlua::Error::runtime)?;
    Ok((width, height))
}

fn side(value: f64, name: &str) -> mlua::Result<u32> {
    if !value.is_finite() || value <= 0.0 {
        return Err(mlua::Error::runtime(format!("`{name}` must be a positive number of pixels.")));
    }
    let pixels = value.round();
    if pixels < 1.0 {
        return Err(mlua::Error::runtime(format!("`{name}` must be at least 1 pixel.")));
    }
    if pixels > MAX_SIDE as f64 {
        return Err(mlua::Error::runtime(format!(
            "`{name}` is {pixels}; each side is limited to {MAX_SIDE} px."
        )));
    }
    Ok(pixels as u32)
}

/// Round `value * target / base`, never below one pixel.
fn scale(value: u32, target: u32, base: u32) -> u32 {
    if base == 0 {
        return 1;
    }
    let scaled = (u64::from(value) * u64::from(target) + u64::from(base) / 2) / u64::from(base);
    scaled.max(1) as u32
}

fn filter_of(options: Option<&Table>) -> mlua::Result<codec::imageops::FilterType> {
    let Some(options) = options else {
        return Ok(codec::imageops::FilterType::Lanczos3);
    };
    let Some(name) = options.get::<Option<String>>("filter")? else {
        return Ok(codec::imageops::FilterType::Lanczos3);
    };
    filter_named(&name).ok_or_else(|| {
        mlua::Error::runtime(format!(
            "Unknown filter `{}`; use nearest, bilinear, gaussian, catmull_rom or lanczos3.",
            name.trim()
        ))
    })
}

fn filter_named(name: &str) -> Option<codec::imageops::FilterType> {
    match name.trim().to_ascii_lowercase().as_str() {
        "nearest" => Some(codec::imageops::FilterType::Nearest),
        "bilinear" | "triangle" => Some(codec::imageops::FilterType::Triangle),
        "gaussian" => Some(codec::imageops::FilterType::Gaussian),
        "catmull_rom" | "catmullrom" | "catmull-rom" => {
            Some(codec::imageops::FilterType::CatmullRom)
        }
        "lanczos3" | "lanczos" => Some(codec::imageops::FilterType::Lanczos3),
        _ => None,
    }
}

fn save_format(path: &str, options: Option<&Table>) -> mlua::Result<codec::ImageFormat> {
    if let Some(options) = options
        && let Some(name) = options.get::<Option<String>>("format")?
    {
        return parse_format(&name).ok_or_else(|| {
            mlua::Error::runtime(format!(
                "options.format is `{}`; use \"png\" or \"jpeg\".",
                name.trim()
            ))
        });
    }
    let extension =
        std::path::Path::new(path).extension().and_then(|ext| ext.to_str()).unwrap_or("");
    parse_format(extension).ok_or_else(|| {
        mlua::Error::runtime(format!(
            "Cannot tell the output format from `{path}`; use a .png, .jpg or .jpeg path, or \
             options.format = \"png\" or \"jpeg\"."
        ))
    })
}

fn parse_format(name: &str) -> Option<codec::ImageFormat> {
    match name.trim().to_ascii_lowercase().as_str() {
        "png" => Some(codec::ImageFormat::Png),
        "jpg" | "jpeg" => Some(codec::ImageFormat::Jpeg),
        _ => None,
    }
}

fn quality_of(options: Option<&Table>) -> mlua::Result<u8> {
    let Some(options) = options else {
        return Ok(DEFAULT_QUALITY);
    };
    let Some(quality) = options.get::<Option<i64>>("quality")? else {
        return Ok(DEFAULT_QUALITY);
    };
    if !(1..=100).contains(&quality) {
        return Err(mlua::Error::runtime(format!(
            "options.quality must be 1..100, not {quality}."
        )));
    }
    Ok(quality as u8)
}

fn encode(
    picture: &codec::DynamicImage,
    format: codec::ImageFormat,
    quality: u8,
) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    match format {
        codec::ImageFormat::Png => {
            picture
                .write_to(&mut Cursor::new(&mut bytes), codec::ImageFormat::Png)
                .map_err(|err| format!("Could not encode the picture as PNG: {err}"))?;
        }
        codec::ImageFormat::Jpeg => {
            let flat = picture::flatten(picture);
            codec::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality)
                .encode_image(&flat)
                .map_err(|err| format!("Could not encode the picture as JPEG: {err}"))?;
        }
        _ => return Err("Only PNG and JPEG output is supported.".to_owned()),
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(width: u32, height: u32, rgba: [u8; 4]) -> codec::DynamicImage {
        codec::DynamicImage::ImageRgba8(codec::RgbaImage::from_pixel(
            width,
            height,
            codec::Rgba(rgba),
        ))
    }

    #[test]
    fn a_stretch_is_exact_and_a_missing_side_scales() {
        assert_eq!(target_size(32, 16, Some(64.0), Some(16.0)).expect("stretch"), (64, 16));
        assert_eq!(target_size(32, 16, Some(8.0), None).expect("from width"), (8, 4));
        assert_eq!(target_size(32, 16, None, Some(32.0)).expect("from height"), (64, 32));

        assert!(target_size(32, 16, None, None).is_err(), "one side is required");
        assert!(target_size(32, 16, Some(0.0), None).is_err(), "zero is refused");
        assert!(target_size(32, 16, Some(f64::NAN), None).is_err(), "NaN is refused");
        assert!(target_size(32, 16, Some(f64::INFINITY), None).is_err(), "infinity is refused");
    }

    #[test]
    fn a_crop_window_stops_at_the_edges() {
        let window = crop_window(32, 16, 4.0, 2.0, Some(8.0), Some(4.0)).expect("exact window");
        assert_eq!((window.x, window.y, window.width, window.height), (4, 2, 8, 4));

        let open = crop_window(32, 16, 4.0, 2.0, None, None).expect("to the edges");
        assert_eq!((open.x, open.y, open.width, open.height), (4, 2, 28, 14));

        let clamped = crop_window(32, 16, 30.0, 0.0, Some(100.0), Some(100.0)).expect("clamped");
        assert_eq!((clamped.x, clamped.width, clamped.height), (30, 2, 16));

        let rounded = crop_window(32, 16, 3.6, 1.2, None, Some(2.0)).expect("rounded");
        assert_eq!((rounded.x, rounded.y, rounded.width, rounded.height), (4, 1, 28, 2));

        assert!(crop_window(32, 16, 32.0, 0.0, None, None).is_err(), "x past the edge");
        assert!(crop_window(32, 16, 0.0, 16.0, None, None).is_err(), "y past the edge");
        assert!(crop_window(32, 16, -1.0, 0.0, None, None).is_err(), "negative origin");
        assert!(crop_window(32, 16, f64::NAN, 0.0, None, None).is_err(), "NaN origin");
        assert!(crop_window(32, 16, 0.0, 0.0, Some(0.0), None).is_err(), "zero width");
        assert!(crop_window(32, 16, 0.0, 0.0, None, Some(-2.0)).is_err(), "negative height");
    }

    #[test]
    fn bounds_stop_oversized_pictures() {
        assert!(check_bounds(32, 16).is_ok());
        assert!(check_bounds(4000, 4000).is_ok(), "16 MP is the cap and is allowed");
        assert!(check_bounds(5000, 4000).is_err(), "20 MP is over the cap");
        assert!(check_bounds(MAX_SIDE + 1, 1).is_err(), "a long side is over the cap");
        assert!(check_bounds(0, 10).is_err(), "zero is refused");
    }

    #[test]
    fn filters_are_named_with_aliases() {
        use codec::imageops::FilterType;
        assert_eq!(filter_named("nearest"), Some(FilterType::Nearest));
        assert_eq!(filter_named("bilinear"), Some(FilterType::Triangle));
        assert_eq!(filter_named("Triangle"), Some(FilterType::Triangle));
        assert_eq!(filter_named("gaussian"), Some(FilterType::Gaussian));
        assert_eq!(filter_named("catmull_rom"), Some(FilterType::CatmullRom));
        assert_eq!(filter_named("lanczos3"), Some(FilterType::Lanczos3));
        assert_eq!(filter_named("lanczos"), Some(FilterType::Lanczos3));
        assert_eq!(filter_named("cubic"), None);
    }

    #[test]
    fn formats_come_from_the_name() {
        assert_eq!(parse_format("png"), Some(codec::ImageFormat::Png));
        assert_eq!(parse_format("PNG"), Some(codec::ImageFormat::Png));
        assert_eq!(parse_format("jpg"), Some(codec::ImageFormat::Jpeg));
        assert_eq!(parse_format("jpeg"), Some(codec::ImageFormat::Jpeg));
        assert_eq!(parse_format("webp"), None);
    }

    #[test]
    fn png_keeps_alpha_and_jpeg_flattens_it_white() {
        let clear = solid(8, 8, [0, 0, 0, 0]);

        let png = encode(&clear, codec::ImageFormat::Png, DEFAULT_QUALITY).expect("encode png");
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']), "png signature");
        let decoded = codec::load_from_memory_with_format(&png, codec::ImageFormat::Png)
            .expect("decode png")
            .to_rgba8();
        assert_eq!(decoded.get_pixel(4, 4)[3], 0, "png keeps transparency");

        let jpeg = encode(&clear, codec::ImageFormat::Jpeg, DEFAULT_QUALITY).expect("encode jpeg");
        assert!(jpeg.starts_with(&[0xFF, 0xD8]), "jpeg signature");
        let decoded = codec::load_from_memory_with_format(&jpeg, codec::ImageFormat::Jpeg)
            .expect("decode jpeg")
            .to_rgb8();
        let pixel = decoded.get_pixel(4, 4);
        for channel in pixel.0 {
            assert!(channel > 240, "transparent pixels turn white, got {pixel:?}");
        }
    }

    #[test]
    fn a_resize_keeps_the_encoded_size() {
        let picture = solid(32, 16, [10, 120, 200, 255]);
        let up = picture.resize_exact(64, 32, codec::imageops::FilterType::Lanczos3);
        assert_eq!((up.width(), up.height()), (64, 32));
        let down = up.resize_exact(8, 4, codec::imageops::FilterType::Lanczos3);
        assert_eq!((down.width(), down.height()), (8, 4));
        let png = encode(&down, codec::ImageFormat::Png, DEFAULT_QUALITY).expect("encode png");
        let reader = codec::ImageReader::new(Cursor::new(png))
            .with_guessed_format()
            .expect("guess png")
            .into_dimensions()
            .expect("png dimensions");
        assert_eq!(reader, (8, 4));
    }
}
