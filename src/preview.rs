use crate::{encoding::Encoding, i18n};
pub(crate) mod git;
mod office;
mod tools;
mod video;

pub(crate) use tools::doctor;
pub(crate) use video::{VideoFrame, VideoSeek, open_player};

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Cursor, Read, Seek, SeekFrom};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

use base64::Engine as _;
use image::{DynamicImage, ImageDecoder, ImageEncoder as _, ImageFormat, ImageReader, Limits};

const MIB: u64 = 1024 * 1024;
const THUMBNAIL_SIZE: u32 = 160;
const STILL_IMAGE_SIZE: u32 = 1280;
const PREVIEW_TIME: Duration = Duration::from_secs(8);
const TEXT_LIMIT: usize = 32 * 1024;

pub(crate) struct Preview {
    pub heading: String,
    pub lines: Vec<String>,
    pub thumbnail: Option<Thumbnail>,
    still_image: bool,
    pub page: Option<Page>,
    pub video: Option<VideoFrame>,
}

pub(crate) struct Page {
    pub number: usize,
    pub count: Option<usize>,
}

pub(crate) struct Thumbnail {
    pub width: u32,
    pub height: u32,
    pub rgb: Arc<[u8]>,
    pub kitty_png: Option<Arc<str>>,
}

impl Preview {
    pub(crate) fn text(heading: String, lines: Vec<String>) -> Self {
        Self {
            heading,
            lines,
            ..Self::new("")
        }
    }

    fn new(heading: &str) -> Self {
        Self {
            heading: heading.into(),
            lines: Vec::new(),
            thumbnail: None,
            still_image: false,
            page: None,
            video: None,
        }
    }

    pub(crate) fn is_still_image(&self) -> bool {
        self.still_image && self.thumbnail.is_some()
    }
}

pub(crate) fn open_local(path: &Path) -> io::Result<File> {
    if !fs::metadata(path)?.is_file() {
        return Err(invalid(i18n::tr("preview requires a regular file")));
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(invalid(i18n::tr("preview requires a regular file")));
    }
    Ok(file)
}

pub(crate) fn render(
    file: File,
    display_path: &Path,
    page: usize,
    seek: VideoSeek,
    cancel: &AtomicBool,
) -> io::Result<Preview> {
    let budget = Budget {
        cancel,
        deadline: Instant::now() + PREVIEW_TIME,
    };
    let length = file.metadata()?.len();
    let mut file = BufReader::new(file);
    budget.check()?;
    let prefix = file.fill_buf()?;
    let extension = display_path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if let Ok(
        format @ (ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif),
    ) = image::guess_format(prefix)
    {
        let input = LimitedFile::new(file, length, 48 * MIB, &budget)?;
        return still_image(BufReader::new(input), format, &budget);
    }
    if prefix.starts_with(b"%PDF-") || extension == "pdf" {
        if !prefix[..prefix.len().min(1024)]
            .windows(5)
            .any(|header| header == b"%PDF-")
        {
            return Err(invalid(i18n::tr("invalid PDF header")));
        }
        let input = LimitedFile::new(file, length, 160 * MIB, &budget)?;
        return tools::pdf(input, page, &budget);
    }
    if let Some(kind) = office::Kind::from_extension(&extension) {
        let input = LimitedFile::new(file, length, 24 * MIB, &budget)?;
        return office::preview(input, kind, &budget);
    }
    if let Some(kind) = video::Container::detect(prefix, &extension) {
        return video::render(file.into_inner(), kind, seek, &budget);
    }
    let mut bytes = Vec::new();
    file.take(TEXT_LIMIT as u64).read_to_end(&mut bytes)?;
    let text = preview_text(&bytes, length > bytes.len() as u64);
    let mut preview = Preview::new(if text.is_some() {
        i18n::tr("Text preview")
    } else {
        i18n::tr("File preview")
    });
    preview.lines.push(i18n::format("{0} bytes", &[&length]));
    if let Some(text) = text {
        preview.lines.extend(text_lines(&text));
    }
    Ok(preview)
}

fn preview_text(mut bytes: &[u8], truncated: bool) -> Option<std::borrow::Cow<'_, str>> {
    let mut encoding = Encoding::detect(bytes);
    if encoding == Encoding::Utf8 {
        // A partial final scalar is not evidence for a legacy encoding.
        if truncated
            && let Err(err) = std::str::from_utf8(bytes)
            && err.error_len().is_none()
        {
            bytes = &bytes[..err.valid_up_to()];
        }
        encoding = Encoding::guess_without_bom(bytes);
    }
    let text = if truncated {
        encoding.display(bytes, 0)
    } else {
        encoding.strict(bytes)?
    };
    if text
        .chars()
        .any(|ch| ch.is_control() && !matches!(ch, '\t' | '\r' | '\n' | '\x0c'))
    {
        return None;
    }
    Some(text)
}

fn still_image(
    file: impl BufRead + Seek,
    format: ImageFormat,
    budget: &Budget<'_>,
) -> io::Result<Preview> {
    let kind = match format {
        ImageFormat::Png => "PNG",
        ImageFormat::Jpeg => "JPEG",
        ImageFormat::Gif => "GIF",
        ImageFormat::WebP => "WebP",
        _ => return Err(invalid(i18n::tr("unsupported image format"))),
    };
    let mut preview = Preview::new(&i18n::format("{0} image", &[&kind]));
    preview.still_image = true;
    let mut reader = ImageReader::with_format(file, format);
    reader.limits(image_limits(12_000, 160 * MIB));
    let decoder = reader.into_decoder().map_err(io::Error::other)?;
    let (width, height) = decoder.dimensions();
    preview.lines.push(dimensions(width, height));
    if u64::from(width) * u64::from(height) > 16_000_000 || decoder.total_bytes() > 128 * MIB {
        preview
            .lines
            .push(i18n::tr("Image exceeds the preview decode limit").into());
        return Ok(preview);
    }
    let image = DynamicImage::from_decoder(decoder).map_err(io::Error::other)?;
    budget.check()?;
    let pixels = thumbnail(
        image,
        STILL_IMAGE_SIZE,
        crate::quick_view::images::native_enabled(),
    )?;
    budget.check()?;
    preview.thumbnail = Some(pixels);
    Ok(preview)
}

fn helper_image(output: Vec<u8>, max_edge: u32, native: bool) -> io::Result<Thumbnail> {
    let mut reader = ImageReader::with_format(Cursor::new(output), ImageFormat::Png);
    reader.limits(image_limits(
        max_edge,
        if native { 16 * MIB } else { 2 * MIB },
    ));
    let image = reader.decode().map_err(io::Error::other)?;
    if image.width() > max_edge || image.height() > max_edge {
        return Err(invalid(i18n::tr(
            "helper thumbnail exceeds the pixel limit",
        )));
    }
    thumbnail(image, max_edge, native)
}

fn image_limits(dimension: u32, allocation: u64) -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(dimension);
    limits.max_image_height = Some(dimension);
    limits.max_alloc = Some(allocation);
    limits
}

fn thumbnail(image: DynamicImage, limit: u32, native: bool) -> io::Result<Thumbnail> {
    let scaled = if image.width() > limit || image.height() > limit {
        image.thumbnail(limit, limit)
    } else {
        image
    };
    let scaled = scaled.to_rgba8();
    let width = scaled.width();
    let height = scaled.height();
    let mut rgb = Vec::with_capacity((width * height * 3) as usize);
    for pixel in scaled.pixels() {
        let alpha = u16::from(pixel.0[3]);
        for &channel in &pixel.0[..3] {
            let composited = (u16::from(channel) * alpha + 238 * (255 - alpha)) / 255;
            rgb.push(u8::try_from(composited).expect("RGB channel fits in one byte"));
        }
    }
    let kitty_png = if native {
        // The terminal only receives a new RGB PNG encoded from validated pixels.
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&rgb, width, height, image::ExtendedColorType::Rgb8)
            .map_err(io::Error::other)?;
        Some(base64::engine::general_purpose::STANDARD.encode(png).into())
    } else {
        None
    };
    Ok(Thumbnail {
        width,
        height,
        rgb: rgb.into(),
        kitty_png,
    })
}

fn dimensions(width: u32, height: u32) -> String {
    i18n::format("Dimensions: {0} × {1}", &[&width, &height])
}

fn text_lines(text: &str) -> Vec<String> {
    text.trim_end_matches(['\r', '\n', '\u{c}'])
        .replace("\r\n", "\n")
        .split(['\r', '\n'])
        .take(160)
        .map(|line| {
            line.chars().take(512).map(|ch| match ch {
                '\t' => ' ',
                c if c.is_control() || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') => '�',
                c => c,
            }).collect()
        })
        .collect()
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

struct Budget<'a> {
    cancel: &'a AtomicBool,
    deadline: Instant,
}

impl Budget<'_> {
    fn check(&self) -> io::Result<()> {
        if self.cancel.load(Relaxed) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                i18n::tr("preview cancelled"),
            ));
        }
        if Instant::now() >= self.deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                i18n::tr("preview timed out"),
            ));
        }
        Ok(())
    }
}

struct LimitedFile<'a, R> {
    input: R,
    length: u64,
    position: u64,
    remaining: u64,
    budget: &'a Budget<'a>,
}

impl<'a, R> LimitedFile<'a, R> {
    fn new(input: R, length: u64, limit: u64, budget: &'a Budget<'a>) -> io::Result<Self> {
        if length > limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                i18n::format(
                    "file exceeds the {0} MiB preview input limit",
                    &[&(limit / MIB)],
                ),
            ));
        }
        Ok(Self {
            input,
            length,
            position: 0,
            remaining: limit.saturating_mul(2),
            budget,
        })
    }
}

impl<R: Read> Read for LimitedFile<'_, R> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        // Read implementations may retry Interrupted automatically.
        self.budget.check().map_err(|error| {
            if error.kind() == io::ErrorKind::Interrupted {
                io::Error::other(error)
            } else {
                error
            }
        })?;
        if output.is_empty() || self.position >= self.length {
            return Ok(0);
        }
        if self.remaining == 0 {
            return Err(invalid(i18n::tr("preview input read limit exceeded")));
        }
        let limit = self.remaining.min(self.length - self.position);
        let length = output
            .len()
            .min(usize::try_from(limit).unwrap_or(usize::MAX));
        let read = self.input.read(&mut output[..length])?;
        self.remaining -= read as u64;
        self.position += read as u64;
        Ok(read)
    }
}

impl<R: Seek> Seek for LimitedFile<'_, R> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.budget.check()?;
        let position = match position {
            SeekFrom::Start(position) => Some(position),
            SeekFrom::End(offset) => self.length.checked_add_signed(offset),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
        }
        .filter(|position| *position <= self.length)
        .ok_or_else(|| invalid(i18n::tr("preview read position is outside the file")))?;
        self.position = self.input.seek(SeekFrom::Start(position))?;
        Ok(self.position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgba};

    #[test]
    fn quick_view_preserves_text_encoding_and_split_utf8() -> io::Result<()> {
        let text = "Привет мир\r\nА\rБ";
        for encoding in [
            Encoding::Utf16Le,
            Encoding::Utf16BeRaw,
            Encoding::Cp866,
            Encoding::Windows1251,
        ] {
            let mut bytes = encoding.bom().to_owned();
            bytes.extend_from_slice(&encoding.encode(text)?);
            let preview = preview_text(&bytes, false).unwrap();
            assert_eq!(text_lines(&preview), ["Привет мир", "А", "Б"]);
        }
        assert_eq!(preview_text(b"ok\xe2\x82", true).unwrap(), "ok");
        assert!(preview_text(b"binary\0data", false).is_none());
        Ok(())
    }

    #[test]
    fn still_images_preserve_detail_and_composite_transparency() -> io::Result<()> {
        let mut file = tempfile::tempfile()?;
        DynamicImage::ImageRgba8(ImageBuffer::from_pixel(400, 200, Rgba([255, 0, 0, 0])))
            .write_to(&mut file, ImageFormat::Png)
            .map_err(io::Error::other)?;
        file.rewind()?;
        let preview = render(
            file,
            Path::new("photo.png"),
            1,
            VideoSeek::Start,
            &AtomicBool::new(false),
        )?;
        assert_eq!(preview.lines, ["Dimensions: 400 × 200"]);
        let thumbnail = preview.thumbnail.unwrap();
        assert_eq!((thumbnail.width, thumbnail.height), (400, 200));
        assert!(thumbnail.rgb.iter().all(|&channel| channel == 238));
        Ok(())
    }

    #[test]
    fn recognizes_webp_by_signature_and_limits_retained_pixels() -> io::Result<()> {
        let mut file = tempfile::tempfile()?;
        DynamicImage::ImageRgb8(ImageBuffer::from_pixel(1536, 32, image::Rgb([12, 34, 56])))
            .write_to(&mut file, ImageFormat::WebP)
            .map_err(io::Error::other)?;
        file.rewind()?;
        let preview = render(
            file,
            Path::new("picture"),
            1,
            VideoSeek::Start,
            &AtomicBool::new(false),
        )?;
        assert!(preview.is_still_image());
        assert_eq!(preview.heading, "WebP image");
        let pixels = preview.thumbnail.unwrap();
        assert_eq!(pixels.width, STILL_IMAGE_SIZE);
        assert_eq!(&pixels.rgb[..3], &[12, 34, 56]);
        Ok(())
    }

    #[test]
    fn gif_preview_uses_first_frame() -> io::Result<()> {
        let mut file = tempfile::tempfile()?;
        let frames = [Rgba([255, 0, 0, 255]), Rgba([0, 0, 255, 255])]
            .map(|color| image::Frame::new(ImageBuffer::from_pixel(3, 2, color)));
        image::codecs::gif::GifEncoder::new(&mut file)
            .encode_frames(frames)
            .map_err(io::Error::other)?;
        file.rewind()?;
        let preview = render(
            file,
            Path::new("picture"),
            1,
            VideoSeek::Start,
            &AtomicBool::new(false),
        )?;
        assert_eq!(preview.heading, "GIF image");
        assert_eq!(&preview.thumbnail.unwrap().rgb[..3], &[255, 0, 0]);
        Ok(())
    }

    #[test]
    fn cancelled_request_skips_decoding() -> io::Result<()> {
        match render(
            tempfile::tempfile()?,
            Path::new("photo.png"),
            1,
            VideoSeek::Start,
            &AtomicBool::new(true),
        ) {
            Err(error) => assert_eq!(error.kind(), io::ErrorKind::Interrupted),
            Ok(_) => panic!("cancelled preview was rendered"),
        }
        Ok(())
    }
}
