//! File-backed camera previews and bounded decoding for high-resolution stills.
use super::{
    Budget, LimitedFile, MIB, Preview, THUMBNAIL_SIZE, Thumbnail, dimensions, helper_image,
    invalid, still_image, thumbnail, tools,
};
use crate::i18n::{self, tr};
use crate::quick_view::images::native_enabled;
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage, metadata::Orientation};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek};
use std::path::Path;

const PHOTO_INPUT: u64 = 192 * MIB;
const HEIF: &[&str] = &["heic", "heif", "hif"];
const RAW: &[&str] = &[
    "dng", "nef", "nrw", "cr2", "cr3", "arw", "sr2", "raf", "rw2", "orf", "pef", "raw",
];

pub(super) fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

pub(crate) fn gallery_media(path: &Path) -> bool {
    let ext = extension(path);
    let ext = ext.as_str();
    matches!(ext, "jpg" | "jpeg" | "png" | "webp" | "gif")
        || (matches!(ext, "avif" | "jxl" | "svg" | "apng") && super::tgk::enabled())
        || HEIF.contains(&ext)
        || RAW.contains(&ext)
        || super::video::Container::from_extension(ext).is_some()
}

pub(super) enum Camera {
    Heif,
    Raw,
}

impl Camera {
    pub(super) fn detect(header: &[u8], ext: &str) -> Option<Self> {
        if HEIF.contains(&ext)
            && matches!(
                header.get(4..12),
                Some(
                    b"ftypheic"
                        | b"ftypheix"
                        | b"ftyphevc"
                        | b"ftyphevx"
                        | b"ftypmif1"
                        | b"ftypmsf1"
                )
            )
        {
            return Some(Self::Heif);
        }
        if RAW.contains(&ext)
            && (matches!(
                header.get(..4),
                Some(b"II*\0" | b"MM\0*" | b"IIU\0" | b"IIRO" | b"IIRS" | b"MMOR")
            ) || header.starts_with(b"FUJIFILMCCD-RAW")
                || header.get(4..12) == Some(b"ftypcrx "))
        {
            return Some(Self::Raw);
        }
        None
    }

    pub(super) fn preview(
        self,
        mut file: File,
        length: u64,
        edge: u32,
        budget: &Budget<'_>,
    ) -> io::Result<Preview> {
        if length > PHOTO_INPUT {
            return Err(too_large());
        }
        file.rewind()?;
        let scratch = tools::scratch()?;
        let (kind, image) = match self {
            Self::Heif => {
                let path = scratch.path().join("frame.png");
                tools::run(
                    "HEIF_THUMBNAILER",
                    "heif-thumbnailer",
                    &scratch,
                    |cmd| {
                        if edge > THUMBNAIL_SIZE {
                            cmd.arg("-p");
                        }
                        cmd.stdin(file)
                            .arg("-s")
                            .arg(edge.to_string())
                            .arg("/dev/fd/0")
                            .arg(&path)
                    },
                    1024,
                    budget,
                )?;
                let file = File::open(path)?;
                let mut png = Vec::new();
                LimitedFile::new(&file, file.metadata()?.len(), 12 * MIB, budget)?
                    .read_to_end(&mut png)?;
                ("HEIF", helper_image(png, edge, native_enabled())?)
            }
            Self::Raw => {
                let ppm = tools::run(
                    "DCRAW_EMU",
                    "dcraw_emu",
                    &scratch,
                    |cmd| {
                        cmd.env("OMP_NUM_THREADS", "1").stdin(file).args([
                            "-h",
                            "-w",
                            "-Z",
                            "-",
                            "/dev/fd/0",
                        ])
                    },
                    64 * 1024 * 1024,
                    budget,
                )?;
                (
                    "RAW",
                    thumbnail(
                        raw_pixels(ppm)?,
                        edge,
                        Orientation::NoTransforms,
                        native_enabled(),
                    )?,
                )
            }
        };
        budget.check()?;
        let mut preview = Preview::new(&i18n::format("{0} image", &[&kind]));
        preview.still_image = true;
        preview.thumbnail = Some(image);
        Ok(preview)
    }
}

fn unsupported() -> io::Error {
    invalid(tr("unsupported image format"))
}

fn too_large() -> io::Error {
    invalid(tr("Image exceeds the preview decode limit"))
}

// LibRaw emits an 8-bit binary PPM. Do not skip whitespace in the pixel data.
fn raw_pixels(mut ppm: Vec<u8>) -> io::Result<DynamicImage> {
    let mut lines = ppm.splitn(4, |b| *b == b'\n');
    if lines.next() != Some(b"P6") {
        return Err(unsupported());
    }
    let size =
        std::str::from_utf8(lines.next().ok_or_else(unsupported)?).map_err(|_| unsupported())?;
    let mut parts = size.split_ascii_whitespace();
    let mut number = || {
        parts
            .next()
            .and_then(|s| s.parse::<u32>().ok())
            .ok_or_else(unsupported)
    };
    let (width, height) = (number()?, number()?);
    if parts.next().is_some() || lines.next() != Some(b"255") {
        return Err(unsupported());
    }
    let bytes = lines.next().ok_or_else(unsupported)?.len();
    let count = u64::from(width) * u64::from(height);
    if count == 0 || count > 20_000_000 || width.max(height) > 12_000 || count * 3 != bytes as u64 {
        return Err(too_large());
    }
    ppm.drain(..ppm.len() - bytes);
    Ok(DynamicImage::ImageRgb8(
        image::RgbImage::from_raw(width, height, ppm).ok_or_else(unsupported)?,
    ))
}

pub(super) fn decode(
    file: BufReader<File>,
    length: u64,
    format: ImageFormat,
    edge: u32,
    budget: &Budget<'_>,
) -> io::Result<Preview> {
    let limit = if matches!(format, ImageFormat::Png | ImageFormat::Jpeg) {
        PHOTO_INPUT
    } else {
        48 * MIB
    };
    let mut input = BufReader::new(LimitedFile::new(file, length, limit, budget)?);
    let large = match format {
        ImageFormat::Jpeg => {
            let mut decoder = jpeg_decoder::Decoder::new(&mut input);
            decoder.read_info().map_err(io::Error::other)?;
            let info = decoder.info().ok_or_else(unsupported)?;
            let (width, height) = (u32::from(info.width), u32::from(info.height));
            needs_scaling(width, height, length)?.then(|| {
                scaled_jpeg(decoder, info, edge, budget).map(|image| ("JPEG", width, height, image))
            })
        }
        ImageFormat::Png => {
            let mut decoder = png::Decoder::new_with_limits(
                &mut input,
                png::Limits {
                    bytes: 16 * 1024 * 1024,
                },
            );
            let info = decoder.read_header_info().map_err(io::Error::other)?;
            let (width, height) = (info.width, info.height);
            needs_scaling(width, height, length)?.then(|| {
                sampled_png(decoder, edge, budget).map(|image| ("PNG", width, height, image))
            })
        }
        _ => return still_image(input, format, budget, edge),
    };
    let Some((kind, width, height, image)) = large.transpose()? else {
        input.rewind()?;
        return still_image(input, format, budget, edge);
    };
    budget.check()?;
    let mut preview = Preview::new(&i18n::format("{0} image", &[&kind]));
    preview.lines.push(dimensions(width, height));
    preview.still_image = true;
    preview.thumbnail = Some(image);
    Ok(preview)
}

fn needs_scaling(width: u32, height: u32, length: u64) -> io::Result<bool> {
    let pixels = u64::from(width) * u64::from(height);
    if pixels == 0 || pixels > 80_000_000 || width.max(height) > 24_000 {
        return Err(too_large());
    }
    Ok(pixels > 16_000_000 || width.max(height) > 12_000 || length > 48 * MIB)
}

fn scaled_jpeg(
    mut decoder: jpeg_decoder::Decoder<impl Read>,
    info: jpeg_decoder::ImageInfo,
    edge: u32,
    budget: &Budget<'_>,
) -> io::Result<Thumbnail> {
    use jpeg_decoder::{CodingProcess, PixelFormat};
    decoder.set_max_decoding_buffer_size(32 * 1024 * 1024);
    // Progressive scans retain full-resolution coefficient planes even at 1/8 scale.
    let pixels = u64::from(info.width) * u64::from(info.height);
    if info.coding_process == CodingProcess::Lossless
        || (info.coding_process == CodingProcess::DctProgressive && pixels > 24_000_000)
    {
        return Err(too_large());
    }
    let target = u16::try_from(edge).map_err(|_| too_large())?;
    let (w, h) = decoder.scale(target, target).map_err(io::Error::other)?;
    let (w, h) = (u32::from(w), u32::from(h));
    let bytes = decoder.decode().map_err(io::Error::other)?;
    budget.check()?;
    let orientation = decoder
        .exif_data()
        .and_then(Orientation::from_exif_chunk)
        .unwrap_or(Orientation::NoTransforms);
    let image = match info.pixel_format {
        PixelFormat::RGB24 => image::RgbImage::from_raw(w, h, bytes).map(DynamicImage::ImageRgb8),
        PixelFormat::L8 => image::GrayImage::from_raw(w, h, bytes).map(DynamicImage::ImageLuma8),
        _ => None,
    }
    .ok_or_else(unsupported)?;
    thumbnail(image, edge, orientation, native_enabled())
}

fn sampled_png(
    mut decoder: png::Decoder<impl BufRead + Seek>,
    edge: u32,
    budget: &Budget<'_>,
) -> io::Result<Thumbnail> {
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(io::Error::other)?;
    let info = reader.info();
    let (w, h) = (info.width, info.height);
    let longest = w.max(h);
    if info.interlaced {
        return Err(too_large());
    }
    let orientation = info
        .exif_metadata
        .as_deref()
        .and_then(Orientation::from_exif_chunk)
        .unwrap_or(Orientation::NoTransforms);
    let channels = reader.output_color_type().0.samples();
    let scale = |n: u32| (n * edge.min(longest) / longest).max(1);
    let mut output = RgbaImage::new(scale(w), scale(h));
    // Select the center of each sample without materializing a full frame.
    let sample = |i, source, target| (2 * i + 1) * source / (2 * target);
    let mut y = 0;
    for row in 0..h {
        budget.check()?;
        let data = reader
            .next_row()
            .map_err(io::Error::other)?
            .ok_or_else(unsupported)?;
        if y >= output.height() || row != sample(y, h, output.height()) {
            continue;
        }
        for x in 0..output.width() {
            let offset = sample(x, w, output.width()) as usize * channels;
            let pixel = rgba(
                data.data()
                    .get(offset..offset + channels)
                    .ok_or_else(unsupported)?,
            )?;
            output.put_pixel(x, y, Rgba(pixel));
        }
        y += 1;
    }
    reader.finish().map_err(io::Error::other)?;
    thumbnail(
        DynamicImage::ImageRgba8(output),
        edge,
        orientation,
        native_enabled(),
    )
}

fn rgba(data: &[u8]) -> io::Result<[u8; 4]> {
    match *data {
        [v] => Ok([v, v, v, 255]),
        [v, a] => Ok([v, v, v, a]),
        [r, g, b] => Ok([r, g, b, 255]),
        [r, g, b, a] => Ok([r, g, b, a]),
        _ => Err(unsupported()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_suffixes_alone_do_not_run_helpers() {
        for ext in ["heic", "nef", "cr3", "raf", "dng"] {
            assert!(Camera::detect(b"not a camera file", ext).is_none());
        }
        assert!(Camera::detect(b"\0\0\0\x18ftypheic", "heic").is_some());
        assert!(Camera::detect(b"\0\0\0\x18ftypheic", "mov").is_none());
        assert!(Camera::detect(b"II*\0", "arw").is_some());
        assert!(Camera::detect(b"II*\0", "jpg").is_none());
        assert!(Camera::detect(b"FUJIFILMCCD-RAW ", "raf").is_some());
        assert!(Camera::detect(b"\0\0\0\x18ftypcrx ", "cr3").is_some());
    }

    #[test]
    fn raw_output_requires_complete_bounded_pixels() {
        let image = raw_pixels(b"P6\n1 1\n255\n\n \0".to_vec()).unwrap();
        assert_eq!(image.as_bytes(), b"\n \0");
        for bad in [
            "P6\n1 1\n255\nab",
            "P6\n4294967295 4294967295\n255\nabc",
            "P6\n0 0\n255\n",
            "P6\n1 1\n65535\nabc",
            "P5\n1 1\n255\nabc",
        ] {
            assert!(raw_pixels(bad.as_bytes().to_vec()).is_err());
        }
    }

    #[test]
    fn reject_oversized_headers_before_decoding() -> io::Result<()> {
        assert!(!needs_scaling(4000, 4000, 48 * MIB)?);
        assert!(needs_scaling(4000, 4001, 48 * MIB)?);
        assert!(needs_scaling(4000, 4000, 48 * MIB + 1)?);
        assert!(needs_scaling(10000, 8000, PHOTO_INPUT)?);
        assert!(needs_scaling(10000, 8001, 1).is_err());
        assert!(needs_scaling(24001, 1, 1).is_err());
        assert!(needs_scaling(u32::MAX, u32::MAX, 1).is_err());
        Ok(())
    }
}
