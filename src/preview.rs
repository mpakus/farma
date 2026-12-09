mod office;
mod tools;

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Cursor, Read, Seek, SeekFrom};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};

const MIB: u64 = 1024 * 1024;
const THUMBNAIL_SIZE: u32 = 160;
const PREVIEW_TIME: Duration = Duration::from_secs(8);
const TEXT_LIMIT: usize = 32 * 1024;

pub(crate) struct Preview {
    pub heading: String,
    pub lines: Vec<String>,
    pub thumbnail: Option<Thumbnail>,
    pub page: Option<Page>,
}

pub(crate) struct Page {
    pub number: usize,
    pub count: Option<usize>,
}

pub(crate) struct Thumbnail {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

impl Preview {
    fn new(heading: &str) -> Self {
        Self {
            heading: heading.into(),
            lines: Vec::new(),
            thumbnail: None,
            page: None,
        }
    }
}

pub(crate) fn open_local(path: &Path) -> io::Result<File> {
    if !fs::metadata(path)?.is_file() {
        return Err(invalid("preview requires a regular file"));
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(invalid("preview requires a regular file"));
    }
    Ok(file)
}

pub(crate) fn render(
    file: File,
    display_path: &Path,
    page: usize,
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
    if prefix.starts_with(b"\x89PNG\r\n\x1a\n") || prefix.starts_with(b"\xff\xd8\xff") {
        let format = if prefix.starts_with(b"\x89PNG") {
            ImageFormat::Png
        } else {
            ImageFormat::Jpeg
        };
        let input = LimitedFile::new(file, length, 48 * MIB, &budget)?;
        return still_image(BufReader::new(input), format, &budget);
    }
    if prefix.starts_with(b"%PDF-") || extension == "pdf" {
        if !prefix[..prefix.len().min(1024)]
            .windows(5)
            .any(|header| header == b"%PDF-")
        {
            return Err(invalid("invalid PDF header"));
        }
        let input = LimitedFile::new(file, length, 160 * MIB, &budget)?;
        return tools::pdf(input, page, &budget);
    }
    if let Some(kind) = office::Kind::from_extension(&extension) {
        let input = LimitedFile::new(file, length, 24 * MIB, &budget)?;
        return office::preview(input, kind, &budget);
    }
    if let Some(kind) = tools::Video::from_header(prefix, &extension) {
        let input = LimitedFile::new(file, length, 160 * MIB, &budget)?;
        return tools::video(input, kind, &budget);
    }
    let mut preview = if prefix.contains(&0)
        || std::str::from_utf8(prefix).is_err_and(|err| err.error_len().is_some())
    {
        Preview::new("File preview")
    } else {
        Preview::new("Text preview")
    };
    preview.lines.push(format!("{length} bytes"));
    if preview.heading == "Text preview" {
        let mut text = Vec::new();
        file.take(TEXT_LIMIT as u64).read_to_end(&mut text)?;
        preview
            .lines
            .extend(text_lines(&String::from_utf8_lossy(&text)));
    }
    Ok(preview)
}

fn still_image(
    file: impl BufRead + Seek,
    format: ImageFormat,
    budget: &Budget<'_>,
) -> io::Result<Preview> {
    let mut preview = Preview::new(match format {
        ImageFormat::Png => "PNG image",
        _ => "JPEG image",
    });
    let mut reader = ImageReader::with_format(file, format);
    reader.limits(image_limits(12_000, 160 * MIB));
    let decoder = reader.into_decoder().map_err(io::Error::other)?;
    let (width, height) = decoder.dimensions();
    preview.lines.push(dimensions(width, height));
    if u64::from(width) * u64::from(height) > 16_000_000 || decoder.total_bytes() > 128 * MIB {
        preview
            .lines
            .push("Image exceeds the preview decode limit".into());
        return Ok(preview);
    }
    let image = DynamicImage::from_decoder(decoder).map_err(io::Error::other)?;
    budget.check()?;
    preview.thumbnail = Some(thumbnail(image));
    Ok(preview)
}

fn helper_image(output: Vec<u8>) -> io::Result<Thumbnail> {
    let mut reader = ImageReader::with_format(Cursor::new(output), ImageFormat::Png);
    reader.limits(image_limits(THUMBNAIL_SIZE, 2 * MIB));
    let image = reader.decode().map_err(io::Error::other)?;
    if image.width() > THUMBNAIL_SIZE || image.height() > THUMBNAIL_SIZE {
        return Err(invalid("helper thumbnail exceeds the pixel limit"));
    }
    Ok(thumbnail(image))
}

fn image_limits(dimension: u32, allocation: u64) -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(dimension);
    limits.max_image_height = Some(dimension);
    limits.max_alloc = Some(allocation);
    limits
}

fn thumbnail(image: DynamicImage) -> Thumbnail {
    let scaled = if image.width() > THUMBNAIL_SIZE || image.height() > THUMBNAIL_SIZE {
        image.thumbnail(THUMBNAIL_SIZE, THUMBNAIL_SIZE)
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
    Thumbnail { width, height, rgb }
}

fn dimensions(width: u32, height: u32) -> String {
    format!("Dimensions: {width} × {height}")
}

fn text_lines(text: &str) -> Vec<String> {
    text.trim_end_matches(['\r', '\n', '\u{c}'])
        .lines()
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
                "preview cancelled",
            ));
        }
        if Instant::now() >= self.deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "preview timed out"));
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
                format!("file exceeds the {} MiB preview input limit", limit / MIB),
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
            return Err(invalid("preview input read limit exceeded"));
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
        .ok_or_else(|| invalid("preview read position is outside the file"))?;
        self.position = self.input.seek(SeekFrom::Start(position))?;
        Ok(self.position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgba};

    #[test]
    fn renders_a_scaled_transparent_png() -> io::Result<()> {
        let mut file = tempfile::tempfile()?;
        DynamicImage::ImageRgba8(ImageBuffer::from_pixel(400, 200, Rgba([255, 0, 0, 0])))
            .write_to(&mut file, ImageFormat::Png)
            .map_err(io::Error::other)?;
        file.rewind()?;
        let preview = render(file, Path::new("photo.png"), 1, &AtomicBool::new(false))?;
        assert_eq!(preview.lines, ["Dimensions: 400 × 200"]);
        let thumbnail = preview.thumbnail.unwrap();
        assert_eq!((thumbnail.width, thumbnail.height), (160, 80));
        assert!(thumbnail.rgb.iter().all(|&channel| channel == 238));
        Ok(())
    }

    #[test]
    fn cancelled_request_skips_decoding() -> io::Result<()> {
        match render(
            tempfile::tempfile()?,
            Path::new("photo.png"),
            1,
            &AtomicBool::new(true),
        ) {
            Err(error) => assert_eq!(error.kind(), io::ErrorKind::Interrupted),
            Ok(_) => panic!("cancelled preview was rendered"),
        }
        Ok(())
    }
}
