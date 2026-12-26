//! Still images: PNG (and APNG), JPEG, GIF, BMP and TIFF, decoded and encoded here, WebP
//! decoded, and header-only probing of all of those, HEIC and AVIF.
//!
//! Every size a file states is checked against [`Limits`] before anything is allocated for it,
//! and a damaged file is an error. There is no `unsafe` in this crate.

#![forbid(unsafe_code)]

mod bmp;
mod ccitt;
mod exif;
mod gif;
mod jpeg;
mod jpeg_arithmetic;
mod jpeg_wide;
mod jpeg_write;
mod ops;
mod png;
mod probe;
mod tiff;
mod webp;

pub use exif::{exif_tags, orientation as exif_orientation};
pub use ops::Filter;
pub use probe::{probe, Info};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub code: &'static str,
    pub message: String,
}

impl Error {
    pub fn format(message: impl Into<String>) -> Error {
        Error {
            code: "E_IMAGE_FORMAT",
            message: message.into(),
        }
    }

    pub fn unsupported(message: impl Into<String>) -> Error {
        Error {
            code: "E_IMAGE_UNSUPPORTED",
            message: message.into(),
        }
    }

    pub fn argument(message: impl Into<String>) -> Error {
        Error {
            code: "E_IMAGE_ARGUMENT",
            message: message.into(),
        }
    }

    pub fn limit() -> Error {
        Error {
            code: "E_IMAGE_LIMIT",
            message: "the image is larger than the limits allow".to_owned(),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for Error {}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Width times height of one image.
    pub max_pixels: usize,
    /// The bytes of all the images one call makes.
    pub max_bytes: usize,
    pub max_frames: usize,
    /// The most threads one decode runs on. The pixels are the same on any number.
    pub threads: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_pixels: 1 << 28,
            max_bytes: 1 << 30,
            max_frames: 10_000,
            threads: 8,
        }
    }
}

/// How many threads a decode of `pixels` pixels is worth: one for a small picture and in a
/// browser, which has no threads.
pub(crate) fn workers(limits: &Limits, pixels: usize) -> usize {
    if cfg!(target_arch = "wasm32") || pixels < 1 << 19 {
        return 1;
    }
    let cores = std::thread::available_parallelism().map_or(1, |count| count.get());
    limits.threads.clamp(1, 8).min(cores)
}

/// Runs `each` over the parts of `data` cut every `step` elements, on up to `threads` threads.
/// `each` gets the number of the part and the part.
pub(crate) fn in_parts<T: Send>(
    data: &mut [T],
    step: usize,
    threads: usize,
    each: impl Fn(usize, &mut [T]) + Sync,
) {
    let parts = data.chunks_mut(step.max(1)).enumerate();
    if threads <= 1 {
        parts.for_each(|(at, part)| each(at, part));
        return;
    }
    std::thread::scope(|scope| {
        for (at, part) in parts {
            let each = &each;
            scope.spawn(move || each(at, part));
        }
    });
}

impl Limits {
    /// The bytes of a `width` by `height` image of `bytes_per_pixel`, if it may be made.
    pub fn size(
        &self,
        width: usize,
        height: usize,
        bytes_per_pixel: usize,
    ) -> Result<usize, Error> {
        if width == 0 || height == 0 {
            return Err(Error::format("an image with no width or no height"));
        }
        let pixels = width.checked_mul(height).ok_or_else(Error::limit)?;
        if pixels > self.max_pixels {
            return Err(Error::limit());
        }
        let bytes = pixels
            .checked_mul(bytes_per_pixel)
            .ok_or_else(Error::limit)?;
        if bytes > self.max_bytes {
            return Err(Error::limit());
        }
        Ok(bytes)
    }
}

/// How a pixel's bytes are laid out. 16-bit samples are big-endian.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    Gray8,
    GrayA8,
    Rgb8,
    Rgba8,
    Gray16,
    GrayA16,
    Rgb16,
    Rgba16,
    Cmyk8,
}

impl Layout {
    pub const ALL: [Layout; 9] = [
        Layout::Gray8,
        Layout::GrayA8,
        Layout::Rgb8,
        Layout::Rgba8,
        Layout::Gray16,
        Layout::GrayA16,
        Layout::Rgb16,
        Layout::Rgba16,
        Layout::Cmyk8,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Layout::Gray8 => "gray8",
            Layout::GrayA8 => "graya8",
            Layout::Rgb8 => "rgb8",
            Layout::Rgba8 => "rgba8",
            Layout::Gray16 => "gray16",
            Layout::GrayA16 => "graya16",
            Layout::Rgb16 => "rgb16",
            Layout::Rgba16 => "rgba16",
            Layout::Cmyk8 => "cmyk8",
        }
    }

    pub fn from_name(name: &str) -> Option<Layout> {
        Layout::ALL.into_iter().find(|layout| layout.name() == name)
    }

    pub fn channels(self) -> usize {
        match self {
            Layout::Gray8 | Layout::Gray16 => 1,
            Layout::GrayA8 | Layout::GrayA16 => 2,
            Layout::Rgb8 | Layout::Rgb16 => 3,
            Layout::Rgba8 | Layout::Rgba16 | Layout::Cmyk8 => 4,
        }
    }

    /// Bytes in one sample.
    pub fn depth(self) -> usize {
        match self {
            Layout::Gray16 | Layout::GrayA16 | Layout::Rgb16 | Layout::Rgba16 => 2,
            _ => 1,
        }
    }

    pub fn bytes_per_pixel(self) -> usize {
        self.channels() * self.depth()
    }

    pub fn has_alpha(self) -> bool {
        matches!(
            self,
            Layout::GrayA8 | Layout::Rgba8 | Layout::GrayA16 | Layout::Rgba16
        )
    }

    pub(crate) fn of(channels: usize, depth: usize) -> Layout {
        match (channels, depth) {
            (1, 1) => Layout::Gray8,
            (2, 1) => Layout::GrayA8,
            (3, 1) => Layout::Rgb8,
            (1, _) => Layout::Gray16,
            (2, _) => Layout::GrayA16,
            (3, _) => Layout::Rgb16,
            (_, 1) => Layout::Rgba8,
            _ => Layout::Rgba16,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub width: usize,
    pub height: usize,
    pub layout: Layout,
    /// Rows top to bottom, without padding.
    pub data: Vec<u8>,
}

impl Image {
    pub fn new(width: usize, height: usize, layout: Layout, data: Vec<u8>) -> Result<Image, Error> {
        let want = width
            .checked_mul(height)
            .and_then(|n| n.checked_mul(layout.bytes_per_pixel()));
        if width == 0 || height == 0 || want != Some(data.len()) {
            return Err(Error::argument(format!(
                "{} bytes are not a {width} by {height} {} image",
                data.len(),
                layout.name()
            )));
        }
        Ok(Image {
            width,
            height,
            layout,
            data,
        })
    }

    pub fn blank(
        width: usize,
        height: usize,
        layout: Layout,
        limits: &Limits,
    ) -> Result<Image, Error> {
        let size = limits.size(width, height, layout.bytes_per_pixel())?;
        Ok(Image {
            width,
            height,
            layout,
            data: vec![0; size],
        })
    }
}

/// One picture of an animation or a many-paged file, and how long it shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub image: Image,
    pub delay_ms: u32,
}

/// What a file says about its picture besides the pixels.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Metadata {
    /// The gamma of PNG's `gAMA`, or 0.
    pub gamma: f64,
    /// PNG's `sRGB` rendering intent, or -1.
    pub srgb_intent: i32,
    pub icc_name: String,
    pub icc: Vec<u8>,
    /// Dots per inch, or 0.
    pub dpi_x: f64,
    pub dpi_y: f64,
    /// Exif tags by name.
    pub exif: Vec<(String, String)>,
    /// Textual notes: PNG's `tEXt`, `zTXt` and `iTXt`, JPEG and GIF comments.
    pub text: Vec<(String, String)>,
}

fn format_of(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpeg")
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        Some("gif")
    } else if data.starts_with(b"BM") && data.len() > 26 {
        Some("bmp")
    } else if data.starts_with(b"II*\0") || data.starts_with(b"MM\0*") {
        Some("tiff")
    } else if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") {
        Some("webp")
    } else {
        None
    }
}

fn unread(data: &[u8]) -> Error {
    match probe(data, &Limits::default()) {
        Ok(info) => Error::unsupported(format!(
            "{} images are recognised but not decoded",
            info.format
        )),
        Err(_) => Error::unsupported("the bytes are not an image of a kind that is read"),
    }
}

/// The picture: the first frame of an animation, the first page of a TIFF. `orient` turns it as
/// its Exif orientation says.
pub fn decode(data: &[u8], orient: bool, limits: &Limits) -> Result<Image, Error> {
    let image = match format_of(data) {
        Some("png") => png::decode(data, limits)?,
        Some("jpeg") => jpeg::decode(data, limits)?,
        Some("gif") => {
            gif::frames(data, limits, 1)?
                .into_iter()
                .next()
                .ok_or_else(|| Error::format("a GIF with no picture"))?
                .image
        }
        Some("bmp") => bmp::decode(data, limits)?,
        Some("tiff") => tiff::pages(data, limits, 1)?
            .into_iter()
            .next()
            .ok_or_else(|| Error::format("a TIFF with no picture"))?,
        Some("webp") => {
            webp::frames(data, limits, 1)?
                .into_iter()
                .next()
                .ok_or_else(|| Error::format("a WebP with no picture"))?
                .image
        }
        _ => return Err(unread(data)),
    };
    if !orient {
        return Ok(image);
    }
    let turned = match format_of(data) {
        // TIFF's own orientation tag is the same one.
        Some(_) => exif::orientation(data),
        None => 1,
    };
    ops::orient(image, turned, limits)
}

/// Every frame of a GIF, an animated PNG or an animated WebP as it shows, every page of a TIFF, or the one picture.
pub fn frames(data: &[u8], limits: &Limits) -> Result<Vec<Frame>, Error> {
    match format_of(data) {
        Some("gif") => gif::frames(data, limits, limits.max_frames),
        Some("png") => png::frames(data, limits),
        Some("webp") => webp::frames(data, limits, limits.max_frames),
        Some("tiff") => Ok(tiff::pages(data, limits, limits.max_frames)?
            .into_iter()
            .map(|image| Frame { image, delay_ms: 0 })
            .collect()),
        _ => Ok(vec![Frame {
            image: decode(data, false, limits)?,
            delay_ms: 0,
        }]),
    }
}

pub fn metadata(data: &[u8], limits: &Limits) -> Result<Metadata, Error> {
    let mut out = Metadata {
        srgb_intent: -1,
        ..Metadata::default()
    };
    match format_of(data) {
        Some("png") => png::metadata(data, limits, &mut out)?,
        Some("jpeg") => jpeg::metadata(data, limits, &mut out)?,
        Some("gif") => gif::metadata(data, &mut out),
        Some("bmp") => bmp::metadata(data, &mut out),
        Some("tiff") => {}
        Some("webp") => webp::metadata(data, &mut out),
        _ => return Err(unread(data)),
    }
    out.exif = exif::exif_tags(data);
    Ok(out)
}

/// A lossless WebP.
pub fn encode_webp(image: &Image, limits: &Limits) -> Result<Vec<u8>, Error> {
    webp::encode::encode(image, limits)
}

pub fn encode_png(image: &Image, level: u32) -> Result<Vec<u8>, Error> {
    png::encode(image, level)
}

/// A baseline JPEG. `quality` is 1 to 100; `subsample` halves the colour both ways.
pub fn encode_jpeg(image: &Image, quality: u32, subsample: bool) -> Result<Vec<u8>, Error> {
    jpeg_write::encode(image, quality, subsample)
}

/// One frame or an animation. `loops` 0 repeats for ever.
pub fn encode_gif(frames: &[Frame], loops: u16, limits: &Limits) -> Result<Vec<u8>, Error> {
    gif::encode(frames, loops, limits)
}

pub fn encode_bmp(image: &Image, limits: &Limits) -> Result<Vec<u8>, Error> {
    bmp::encode(image, limits)
}

/// Each image as a page; `deflate` compresses them.
pub fn encode_tiff(pages: &[Image], deflate: bool) -> Result<Vec<u8>, Error> {
    tiff::encode(pages, deflate)
}

pub fn convert(image: &Image, layout: Layout, limits: &Limits) -> Result<Image, Error> {
    ops::convert(image, layout, limits)
}

pub fn crop(
    image: &Image,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    limits: &Limits,
) -> Result<Image, Error> {
    ops::crop(image, x, y, width, height, limits)
}

pub fn resize(
    image: &Image,
    width: usize,
    height: usize,
    filter: Filter,
    limits: &Limits,
) -> Result<Image, Error> {
    ops::resize(image, width, height, filter, limits)
}

/// The alpha channel as a gray image of the same depth; all opaque for a layout without one.
pub fn alpha(image: &Image, limits: &Limits) -> Result<Image, Error> {
    let layout = Layout::of(1, image.layout.depth());
    let mut out = Image::blank(image.width, image.height, layout, limits)?;
    if image.layout.has_alpha() {
        let (step, depth) = (image.layout.bytes_per_pixel(), image.layout.depth());
        for (to, from) in out
            .data
            .chunks_exact_mut(depth)
            .zip(image.data.chunks_exact(step))
        {
            to.copy_from_slice(&from[step - depth..]);
        }
    } else {
        out.data.fill(255);
    }
    Ok(out)
}

/// The picture as Exif orientation 1 to 8 says it is to be shown.
pub fn orient(image: &Image, orientation: u16, limits: &Limits) -> Result<Image, Error> {
    ops::orient(image.clone(), orientation, limits)
}

/// `degrees` clockwise: 0, 90, 180 or 270.
pub fn rotate(image: &Image, degrees: u32, limits: &Limits) -> Result<Image, Error> {
    ops::rotate(image, degrees, limits)
}

pub fn flip(image: &Image, horizontal: bool, limits: &Limits) -> Result<Image, Error> {
    ops::flip(image, horizontal, limits)
}
