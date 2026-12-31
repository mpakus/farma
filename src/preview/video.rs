use crate::i18n;
use std::env;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek};
use std::path::Path;
use std::process::Command;

use serde_json::Value;
use tempfile::TempDir;

use super::tools::{METADATA_OUTPUT, THUMBNAIL_OUTPUT, run};
use super::{Budget, Preview, THUMBNAIL_SIZE, Thumbnail, dimensions, helper_image, invalid};

// Opening this path in the child gives FFmpeg a seekable regular file even when
// an archive member has already been unlinked. pipe:0 would disable seeking.
const INPUT: &str = "/dev/fd/0";
const NATIVE_FRAME_SIZE: u32 = 960;
const NATIVE_FRAME_BYTES: usize = 3 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum VideoSeek {
    Start,
    Middle,
    End,
    At(f64),
}

#[derive(Clone, Copy)]
pub(crate) struct VideoFrame {
    pub seconds: f64,
    pub duration: Option<f64>,
    pub frame_interval: f64,
}

impl VideoFrame {
    fn position(self, seek: VideoSeek) -> f64 {
        let end = self
            .duration
            .map(|duration| (duration - self.frame_interval).max(0.0));
        let seconds = match seek {
            VideoSeek::Start => 0.0,
            VideoSeek::Middle => self
                .duration
                .map_or(self.seconds, |duration| duration / 2.0),
            VideoSeek::End => end.unwrap_or(self.seconds),
            VideoSeek::At(seconds) if seconds.is_finite() => seconds.max(0.0),
            VideoSeek::At(_) => self.seconds,
        };
        end.map_or(seconds, |end| seconds.min(end))
    }

    pub(crate) fn step(self, from: VideoSeek, forward: bool) -> VideoSeek {
        let step = if forward {
            self.frame_interval
        } else {
            -self.frame_interval
        };
        let seconds = self.position(VideoSeek::At(self.position(from) + step));
        if self.duration.is_some() && seconds >= self.position(VideoSeek::End) && forward {
            VideoSeek::End
        } else {
            VideoSeek::At(seconds)
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Container {
    Mov,
    Matroska,
}

pub(crate) fn video_file(path: &Path) -> bool {
    Container::from_extension(&super::photos::extension(path)).is_some()
}

impl Container {
    pub(super) fn from_extension(extension: &str) -> Option<Self> {
        match extension {
            "mp4" | "m4v" | "mov" => Some(Self::Mov),
            "webm" | "mkv" => Some(Self::Matroska),
            _ => None,
        }
    }

    pub(super) fn detect(bytes: &[u8], extension: &str) -> Option<Self> {
        Self::from_extension(extension).filter(|kind| match kind {
            Self::Mov => bytes.get(4..8) == Some(b"ftyp"),
            Self::Matroska => bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]),
        })
    }

    pub(super) fn input_options(self, command: &mut Command) -> &mut Command {
        command.args([
            "-protocol_whitelist",
            "file,pipe",
            "-threads",
            "1",
            "-probesize",
            "4194304",
            "-analyzeduration",
            "1500000",
        ]);
        match self {
            Self::Mov => {
                command.args(["-f", "mov", "-enable_drefs", "0", "-use_absolute_path", "0"])
            }
            Self::Matroska => command.args(["-f", "matroska"]),
        }
    }
}

pub(crate) fn open_player(path: &Path) -> io::Result<crate::desktop::Launcher> {
    let path = std::path::absolute(path)?;
    let mut file = BufReader::new(super::open_local(&path)?);
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if Container::detect(file.fill_buf()?, &extension).is_none() {
        return Err(invalid(i18n::tr(
            "Select a supported local video for playback",
        )));
    }
    let player = match env::var_os("FARMA_PLAYER") {
        Some(program) if Path::new(&program).is_absolute() => program,
        Some(_) => {
            return Err(invalid(&i18n::format(
                "{0} must be an absolute executable path",
                &[&"FARMA_PLAYER"],
            )));
        }
        None => crate::desktop::OPENER.into(),
    };
    crate::desktop::Launcher::start(&player, &path)
}

pub(super) fn render(
    mut file: File,
    format: Container,
    seek: VideoSeek,
    budget: &Budget<'_>,
) -> io::Result<Preview> {
    let scratch = super::tools::scratch()?;
    let mut preview = Preview::new(i18n::tr("Video preview"));
    let mut frame = VideoFrame {
        seconds: 0.0,
        duration: None,
        frame_interval: 1.0,
    };
    file.rewind()?;
    let input = file.try_clone()?;
    match run(
        "FFPROBE", "ffprobe", &scratch,
        |cmd| format.input_options(cmd.stdin(input).args(["-v", "error", "-max_alloc", "134217728"]))
            .args(["-select_streams", "v:0", "-show_entries", "stream=codec_name,width,height,duration,avg_frame_rate,r_frame_rate:format=duration", "-of", "json", "-i", INPUT]),
        METADATA_OUTPUT, budget,
    ).and_then(|data| parse_info(&data)) {
        Ok(info) => {
            frame.duration = info.duration;
            frame.frame_interval = info.interval;
            frame.seconds = frame.position(seek);
            if let Some(codec) = info.codec {
                preview.lines.push(i18n::format("Codec: {0}", &[&codec]));
            }
            if let Some((width, height)) = info.dimensions {
                preview.lines.push(dimensions(width, height));
                if u64::from(width) * u64::from(height) > 16_000_000 {
                    preview.lines.push(i18n::tr("Video frame exceeds the preview decode limit").into());
                    preview.video = Some(frame);
                    return Ok(preview);
                }
            }
            if let Some(duration) = frame.duration {
                preview.lines.push(i18n::format("Duration: {0} s", &[&format_args!("{duration:.1}")]));
            }
        }
        Err(error) => {
            budget.check()?;
            preview.lines.push(error.to_string());
        }
    }
    frame.seconds = frame.position(seek);
    let last = matches!(seek, VideoSeek::End) && frame.duration.is_some();
    let position = format_args!("{:.3}", frame.seconds).to_string();
    preview.lines.push(if last {
        i18n::format("Position: {0} s (end)", &[&position])
    } else {
        i18n::format("Position: {0} s", &[&position])
    });
    preview.video = Some(frame);
    if matches!(seek, VideoSeek::Middle | VideoSeek::End) && frame.duration.is_none() {
        preview
            .lines
            .push(i18n::tr("Duration unavailable for this seek").into());
        return Ok(preview);
    }
    file.rewind()?;
    match poster(
        &scratch,
        file,
        format,
        frame.seconds,
        last,
        crate::quick_view::images::native_enabled(),
        budget,
    ) {
        Ok(image) => preview.thumbnail = Some(image),
        Err(error) => {
            budget.check()?;
            preview.lines.push(error.to_string());
        }
    }
    Ok(preview)
}

struct VideoInfo {
    codec: Option<String>,
    dimensions: Option<(u32, u32)>,
    duration: Option<f64>,
    interval: f64,
}

fn parse_info(bytes: &[u8]) -> io::Result<VideoInfo> {
    let info: Value = serde_json::from_slice(bytes).map_err(io::Error::other)?;
    let stream = info["streams"]
        .as_array()
        .and_then(|streams| streams.first())
        .ok_or_else(|| invalid(i18n::tr("video has no readable video stream")))?;
    let dimension = |key: &str| u32::try_from(stream[key].as_u64()?).ok();
    let duration = [&stream["duration"], &info["format"]["duration"]]
        .iter()
        .find_map(|value| {
            value
                .as_str()?
                .parse::<f64>()
                .ok()
                .filter(|d| d.is_finite() && *d > 0.0)
        });
    let interval = ["avg_frame_rate", "r_frame_rate"]
        .iter()
        .find_map(|key| {
            let (num, den) = stream[key].as_str()?.split_once('/')?;
            let step = den.parse::<f64>().ok()? / num.parse::<f64>().ok()?;
            (step.is_finite() && step > 0.0).then_some(step)
        })
        .unwrap_or(1.0);
    Ok(VideoInfo {
        codec: stream["codec_name"]
            .as_str()
            .map(|name| name.chars().take(32).collect()),
        dimensions: dimension("width").zip(dimension("height")),
        duration,
        interval,
    })
}

pub(super) fn gallery_poster(
    mut file: File,
    format: Container,
    enlarged: bool,
    budget: &Budget<'_>,
) -> io::Result<Thumbnail> {
    file.rewind()?;
    poster(
        &super::tools::scratch()?,
        file,
        format,
        0.0,
        false,
        enlarged,
        budget,
    )
}

fn poster(
    scratch: &TempDir,
    file: File,
    format: Container,
    seek: f64,
    last: bool,
    enlarged: bool,
    budget: &Budget<'_>,
) -> io::Result<Thumbnail> {
    let end_png = scratch.path().join("last.png");
    let position = format!("{seek:.6}");
    let native = crate::quick_view::images::native_enabled();
    let (edge, output_limit) = if enlarged {
        (NATIVE_FRAME_SIZE, NATIVE_FRAME_BYTES)
    } else {
        (THUMBNAIL_SIZE, THUMBNAIL_OUTPUT)
    };
    let filter = if enlarged {
        format!("scale='min(iw,{edge})':'min(ih,{edge})':force_original_aspect_ratio=decrease")
    } else {
        format!("scale={edge}:{edge}:force_original_aspect_ratio=decrease")
    };
    let bytes = run(
        "FFMPEG",
        "ffmpeg",
        scratch,
        |cmd| {
            cmd.stdin(file).args([
                "-v",
                "error",
                "-nostdin",
                "-max_alloc",
                "134217728",
                "-filter_threads",
                "1",
                "-max_pixels",
                "16000000",
            ]);
            if last {
                // Decode the final GOP through EOF. Using a single exact timestamp
                // can miss the last frame of a variable-frame-rate clip.
                cmd.arg("-noaccurate_seek");
            }
            format.input_options(cmd.args(["-ss", &position])).args([
                "-i", INPUT, "-map", "0:v:0", "-an", "-sn", "-dn", "-vf", &filter, "-c:v", "png",
                "-pix_fmt", "rgb24", "-threads", "1",
            ]);
            if last {
                cmd.args(["-fps_mode", "passthrough", "-f", "image2", "-update", "1"])
                    .arg(&end_png)
            } else {
                cmd.args(["-frames:v", "1", "-f", "image2pipe", "pipe:1"])
            }
        },
        output_limit,
        budget,
    )?;
    let bytes = if last {
        let mut bytes = Vec::new();
        File::open(end_png)?
            .take(output_limit as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > output_limit {
            return Err(invalid(i18n::tr("last frame exceeds the preview limit")));
        }
        bytes
    } else {
        bytes
    };
    if bytes.is_empty() {
        return Err(invalid(i18n::tr("No video frame at this position")));
    }
    budget.check()?;
    let image = helper_image(bytes, edge, native)?;
    budget.check()?;
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use image::{DynamicImage, ImageFormat};
    use std::io::Cursor;

    #[test]
    fn native_video_normalizes_frame_pixels_and_keeps_strict_fallback_limits() -> io::Result<()> {
        let mut input = Cursor::new(Vec::new());
        let image = DynamicImage::ImageRgba8(image::ImageBuffer::from_pixel(
            576,
            360,
            image::Rgba([37, 58, 79, 255]),
        ));
        image
            .write_to(&mut input, ImageFormat::Png)
            .map_err(io::Error::other)?;
        let mut input = input.into_inner();
        input.extend_from_slice(b"irrelevant trailing data");
        assert!(helper_image(input.clone(), THUMBNAIL_SIZE, false).is_err());
        let frame = helper_image(input, NATIVE_FRAME_SIZE, true)?;
        let pixels = base64::engine::general_purpose::STANDARD
            .decode(frame.kitty_png.as_deref().unwrap())
            .unwrap();
        assert!(!pixels.ends_with(b"irrelevant trailing data"));
        let decoded = image::load_from_memory_with_format(&pixels, ImageFormat::Png)
            .map_err(io::Error::other)?;
        assert_eq!((decoded.width(), decoded.height()), (576, 360));
        assert_eq!(decoded.color(), image::ColorType::Rgb8);
        assert_eq!(decoded.as_bytes(), frame.rgb.as_ref());
        Ok(())
    }

    #[test]
    fn video_stream_timing_takes_precedence_over_longer_audio() -> io::Result<()> {
        let info = parse_info(br#"{"streams":[{"duration":"3.0","width":64,"height":32,"avg_frame_rate":"4/1"}],"format":{"duration":"12.0"}}"#)?;
        let frame = VideoFrame {
            seconds: 0.0,
            duration: info.duration,
            frame_interval: info.interval,
        };
        assert_eq!(frame.step(VideoSeek::Start, false), VideoSeek::At(0.0));
        assert_eq!(frame.step(VideoSeek::Middle, true), VideoSeek::At(1.75));
        assert_eq!(frame.step(VideoSeek::At(2.5), true), VideoSeek::End);
        assert_eq!(frame.step(VideoSeek::End, false), VideoSeek::At(2.5));
        let single = VideoFrame {
            seconds: 0.0,
            duration: Some(0.01),
            frame_interval: 0.1,
        };
        assert_eq!(single.step(VideoSeek::End, false), VideoSeek::At(0.0));
        Ok(())
    }

    #[test]
    fn malformed_timing_still_allows_stepping_by_seconds() -> io::Result<()> {
        let info = parse_info(br#"{"streams":[{"avg_frame_rate":"0/0","r_frame_rate":"0/1","duration":"NaN"}],"format":{"duration":"inf"}}"#)?;
        assert!(info.duration.is_none());
        let frame = VideoFrame {
            seconds: 2.0,
            duration: info.duration,
            frame_interval: info.interval,
        };
        assert_eq!(frame.step(VideoSeek::At(2.0), true), VideoSeek::At(3.0));
        assert_eq!(
            frame.step(VideoSeek::At(f64::NAN), false),
            VideoSeek::At(1.0)
        );
        Ok(())
    }

    #[test]
    fn playback_rechecks_video_magic_before_launch() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("changed.mp4");
        std::fs::write(&path, b"This is text, despite the filename")?;
        let error = open_player(&path).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        Ok(())
    }
}
