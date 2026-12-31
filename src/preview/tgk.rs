//! Optional local-media worker. Farma alone owns input, placement and terminal cleanup.
mod server;
mod video_stream;

use super::{
    Budget, LimitedFile, MIB, PREVIEW_TIME, Preview, STILL_IMAGE_SIZE, Thumbnail, VideoSeek,
    photos, tools, video::Container,
};
use crate::i18n;
use server::Server;
use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, Read, Seek};
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, OnceLock, mpsc};
use std::time::{Duration, Instant};

const IMAGE_LIMIT: u64 = 16 * MIB;
const SVG_LIMIT: u64 = MIB;

fn program() -> Option<&'static Path> {
    static TG: OnceLock<Option<PathBuf>> = OnceLock::new();
    TG.get_or_init(|| {
        if std::env::var("FARMA_GRAPHICS").as_deref() != Ok("tgk")
            || std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty())
            || std::env::var_os("TERM").is_some_and(|v| v == "dumb")
        {
            return None;
        }
        tools::optional("TGK", "tg").ok()
    })
    .as_deref()
}

pub(crate) fn enabled() -> bool {
    program().is_some()
}

fn unavailable() -> io::Error {
    super::invalid(i18n::tr("No preview"))
}

#[derive(Clone, Copy)]
enum Kind {
    Image,
    Animation,
    Video(Container),
    Extra(&'static str),
}

pub(crate) struct Source {
    path: PathBuf,
    stamp: Metadata,
    kind: Kind,
}

// A thumbnail cache can contain hundreds of entries. Do not pin that many file
// descriptors. Revalidate the open handle before activating a cached preview.
impl Source {
    pub(super) fn inspect(file: &File, path: &Path) -> Option<Arc<Self>> {
        if !enabled() {
            return None;
        }
        let stamp = file.metadata().ok()?;
        let mut head = [0; 8192];
        let len = file.read_at(&mut head, 0).ok()?;
        let header = &head[..len];
        let ext = photos::extension(path);
        let kind = if let Some(format) = Container::detect(header, &ext) {
            Kind::Video(format)
        } else if stamp.len() > IMAGE_LIMIT {
            return None;
        } else if ext == "avif" && matches!(header.get(4..12), Some(b"ftypavif" | b"ftypavis")) {
            Kind::Extra("AVIF")
        } else if ext == "jxl"
            && (header.starts_with(b"\xff\x0a") || header.starts_with(b"\0\0\0\x0cJXL \r\n\x87\n"))
        {
            Kind::Extra("JPEG XL")
        } else if ext == "svg" && stamp.len() <= SVG_LIMIT {
            Kind::Extra("SVG")
        } else {
            use image::ImageFormat;
            let format = image::guess_format(header).ok()?;
            match format {
                ImageFormat::Gif => Kind::Animation,
                ImageFormat::WebP if header.windows(4).any(|s| s == b"ANIM") => Kind::Animation,
                ImageFormat::Png if header.windows(4).any(|s| s == b"acTL") => Kind::Animation,
                // Leave oriented and large stills on the bounded photo path.
                ImageFormat::Jpeg if header.windows(6).any(|s| s == b"Exif\0\0") => return None,
                ImageFormat::Png | ImageFormat::WebP | ImageFormat::Jpeg => Kind::Image,
                _ => return None,
            }
        };
        Some(Arc::new(Self {
            path: path.to_owned(),
            stamp,
            kind,
        }))
    }

    fn matches(&self, meta: &Metadata) -> bool {
        let old = &self.stamp;
        meta.is_file()
            && old.dev() == meta.dev()
            && old.ino() == meta.ino()
            && old.len() == meta.len()
            && old.mtime() == meta.mtime()
            && old.mtime_nsec() == meta.mtime_nsec()
            && old.ctime() == meta.ctime()
            && old.ctime_nsec() == meta.ctime_nsec()
    }

    fn open(&self) -> io::Result<File> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(&self.path)?;
        if !self.matches(&file.metadata()?) {
            return Err(unavailable());
        }
        Ok(file)
    }

    pub(super) fn extra(
        &self,
        file: &File,
        edge: u32,
        budget: &Budget<'_>,
    ) -> Option<io::Result<Preview>> {
        let Kind::Extra(label) = self.kind else {
            return None;
        };
        Some(
            self.picture(file, edge, budget, &mut |_| Ok(()))
                .map(|image| {
                    let mut preview = Preview::new(&i18n::format("{0} image", &[&label]));
                    preview.still_image = true;
                    preview.thumbnail = Some(image);
                    preview
                }),
        )
    }

    fn picture(
        &self,
        mut file: &File,
        edge: u32,
        budget: &Budget<'_>,
        publish: &mut impl FnMut(Thumbnail) -> io::Result<()>,
    ) -> io::Result<Thumbnail> {
        file.rewind()?;
        let scratch = tools::scratch()?;
        let svg = matches!(self.kind, Kind::Extra("SVG"));
        let name = if svg { "picture.svg" } else { "picture.img" };
        let path = scratch.path().join(name);
        let mut input = LimitedFile::new(
            file,
            self.stamp.len(),
            if svg { SVG_LIMIT } else { IMAGE_LIMIT },
            budget,
        )?;
        if svg {
            let mut bytes = Vec::new();
            input.read_to_end(&mut bytes)?;
            std::fs::write(&path, passive_svg(&bytes).ok_or_else(unavailable)?)?;
        } else {
            let mut out = File::create(&path)?;
            if io::copy(&mut input, &mut out)? != self.stamp.len() {
                return Err(unavailable());
            }
            if !matches!(self.kind, Kind::Extra(_)) {
                let (w, h) = image::ImageReader::open(&path)?
                    .with_guessed_format()?
                    .into_dimensions()
                    .map_err(io::Error::other)?;
                if u64::from(w) * u64::from(h) > 16_000_000 {
                    return Err(unavailable());
                }
            }
        }
        if !self.matches(&file.metadata()?) {
            return Err(unavailable());
        }
        let mut server = Server::start(&scratch, edge, budget)?;
        server.open(name)?;
        let mut image = server.frame(budget)?;
        if matches!(self.kind, Kind::Animation) {
            loop {
                publish(image)?;
                server.advance()?;
                let next = Budget {
                    cancel: budget.cancel,
                    deadline: Instant::now() + PREVIEW_TIME,
                };
                image = server.frame(&next)?;
            }
        }
        Ok(image)
    }
}

// TGK embeds SVG markup into HTML. Accept only a small, passive set of drawing
// primitives and numeric/colour attributes. Exclude scripts, CSS and references.
fn passive_svg(bytes: &[u8]) -> Option<Vec<u8>> {
    use quick_xml::events::Event;
    const TAGS: &str = "svg g path rect circle ellipse polygon polyline line text title desc";
    const ATTRS: &str = "viewBox width height x y x1 y1 x2 y2 cx cy r rx ry d fill fill-rule \
                        stroke stroke-linecap stroke-linejoin stroke-width opacity transform points font-size";
    let mut reader = quick_xml::Reader::from_str(std::str::from_utf8(bytes).ok()?);
    reader.config_mut().expand_empty_elements = true;
    let mut depth = 0;
    let mut out = Vec::new();
    loop {
        match reader.read_event().ok()? {
            Event::Start(tag) => {
                let name = tag.name();
                if depth == 0 && (!out.is_empty() || name.as_ref() != b"svg")
                    || depth >= 64
                    || !TAGS
                        .split_whitespace()
                        .any(|s| s.as_bytes() == name.as_ref())
                {
                    return None;
                }
                depth += 1;
                // Rebuild the markup so XML declarations, comments and unparsed
                // tag content cannot turn into HTML when the helper wraps it.
                out.push(b'<');
                out.extend_from_slice(name.as_ref());
                for attr in tag.attributes() {
                    let attr = attr.ok()?;
                    if attr.key.as_ref() == b"xmlns"
                        && attr.value.as_ref() == b"http://www.w3.org/2000/svg"
                    {
                        continue;
                    }
                    if !ATTRS
                        .split_whitespace()
                        .any(|s| s.as_bytes() == attr.key.as_ref())
                        || !attr
                            .value
                            .iter()
                            .all(|b| b.is_ascii_alphanumeric() || b" #.,%+-()\n\r\t".contains(b))
                        || attr
                            .value
                            .windows(3)
                            .any(|s| s.eq_ignore_ascii_case(b"url"))
                    {
                        return None;
                    }
                    out.push(b' ');
                    out.extend_from_slice(attr.key.as_ref());
                    out.extend_from_slice(b"=\"");
                    out.extend_from_slice(&attr.value);
                    out.push(b'"');
                }
                out.push(b'>');
            }
            Event::End(tag) if depth > 0 => {
                depth -= 1;
                out.extend_from_slice(b"</");
                out.extend_from_slice(tag.name().as_ref());
                out.push(b'>');
            }
            Event::Text(text) if depth > 0 => out.extend_from_slice(&text),
            Event::Text(text) if text.iter().all(u8::is_ascii_whitespace) => {}
            Event::Decl(_) | Event::Comment(_) => {}
            Event::Eof if depth == 0 && !out.is_empty() => return Some(out),
            _ => return None,
        }
    }
}

pub(crate) fn local_preview(
    mut file: File,
    path: &Path,
    page: usize,
    seek: VideoSeek,
    cancel: &AtomicBool,
) -> io::Result<Preview> {
    let media = Source::inspect(&file, path);
    let budget = Budget {
        cancel,
        deadline: Instant::now() + PREVIEW_TIME,
    };
    if let Some(source) = &media
        && let Some(result) = source.extra(&file, STILL_IMAGE_SIZE, &budget)
    {
        if let Ok(preview) = result {
            return Ok(preview);
        }
        budget.check()?;
        file.rewind()?;
    }
    let mut preview = super::render(file, path, page, seek, cancel)?;
    if let Some(image) = &mut preview.thumbnail {
        image.media = media.filter(|s| !matches!(s.kind, Kind::Extra(_)));
    }
    Ok(preview)
}

struct Worker {
    cancel: Arc<AtomicBool>,
    frames: mpsc::Receiver<(Thumbnail, Option<f64>)>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel.store(true, Relaxed);
    }
}

impl Worker {
    fn start(source: Arc<Source>, edge: u32, seconds: f64) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&cancel);
        let (sender, frames) = mpsc::sync_channel(1);
        tokio::task::spawn_blocking(move || -> io::Result<()> {
            let budget = Budget {
                cancel: &signal,
                deadline: Instant::now() + PREVIEW_TIME,
            };
            // Avoid starting a process for every row traversed during key repeat.
            std::thread::sleep(Duration::from_millis(70));
            budget.check()?;
            let file = source.open()?;
            let publish = |image, pos| match sender.try_send((image, pos)) {
                Ok(()) | Err(mpsc::TrySendError::Full(_)) => Ok(()),
                Err(mpsc::TrySendError::Disconnected(_)) => Err(unavailable()),
            };
            if let Kind::Video(format) = source.kind {
                video_stream::play(file, format, seconds, edge, &budget, |image, pos| {
                    publish(image, Some(pos))
                })
            } else {
                let image =
                    source.picture(&file, edge, &budget, &mut |image| publish(image, None))?;
                publish(image, None)
            }
        });
        Self { cancel, frames }
    }
}

struct Focus {
    source: Arc<Source>,
    edge: u32,
    seconds: f64,
    worker: Option<Worker>,
    image: Option<Thumbnail>,
    position: Option<f64>,
    failed: bool,
}

/// One live surface for the focused tile, review side or Quick View. A fresh
/// thumbnail has a different Arc even if a pathname is reused after refresh.
#[derive(Default)]
pub(crate) struct Player {
    focus: Option<Focus>,
    used: bool,
}

impl Player {
    pub(crate) fn pending(&self) -> bool {
        self.focus.as_ref().is_some_and(|f| f.worker.is_some())
    }

    pub(crate) fn finish(&mut self) {
        if !std::mem::take(&mut self.used) {
            self.focus = None;
        }
    }

    pub(crate) fn toggle(&mut self) -> bool {
        let Some(f) = self.focus.as_mut() else {
            return false;
        };
        if matches!(f.source.kind, Kind::Image) {
            return false;
        }
        f.failed = false;
        f.image = None;
        f.position = None;
        if f.worker.take().is_none() {
            f.worker = Some(Worker::start(Arc::clone(&f.source), f.edge, f.seconds));
        }
        true
    }

    pub(crate) fn focus(&mut self, source: &Arc<Source>, enlarged: bool, seconds: f64) {
        let edge = if enlarged {
            STILL_IMAGE_SIZE
        } else {
            super::THUMBNAIL_SIZE
        };
        self.used = true;
        if !self
            .focus
            .as_ref()
            .is_some_and(|f| Arc::ptr_eq(&f.source, source) && f.edge == edge)
        {
            let worker = (!matches!(source.kind, Kind::Video(_)))
                .then(|| Worker::start(Arc::clone(source), edge, seconds));
            self.focus = Some(Focus {
                source: Arc::clone(source),
                edge,
                seconds,
                worker,
                image: None,
                position: None,
                failed: false,
            });
        }
        if let Some(f) = &mut self.focus
            && let Some(worker) = &f.worker
        {
            match worker.frames.try_recv() {
                Ok((frame, position)) => {
                    f.image = Some(frame);
                    f.position = position;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    f.worker = None;
                    f.failed = f.image.is_none();
                    if !matches!(f.source.kind, Kind::Image) {
                        f.image = None;
                        f.position = None;
                    }
                }
            }
        }
    }

    pub(crate) fn position(&self) -> Option<f64> {
        self.focus.as_ref().filter(|_| self.used)?.position
    }

    pub(crate) fn frame_for(&self, image: &Thumbnail) -> Option<&Thumbnail> {
        let f = self.focus.as_ref()?;
        if self.used && Arc::ptr_eq(&f.source, image.media.as_ref()?) {
            f.image.as_ref()
        } else {
            None
        }
    }

    pub(crate) fn hint(&self, key: &str) -> Option<String> {
        let f = self.focus.as_ref().filter(|_| self.used)?;
        if f.failed {
            return Some(i18n::tr("TGK unavailable").into());
        }
        if matches!(f.source.kind, Kind::Image) {
            return f.image.is_some().then(|| "TGK".to_owned());
        }
        let action = if f.worker.is_some() {
            i18n::tr("Stop preview")
        } else {
            i18n::tr("Play preview")
        };
        Some(format!("{key} {action}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svg_allows_shapes_without_embedded_content() {
        assert_eq!(
            passive_svg(br#"<?xml version="1.0"?><!-- note --><svg><path d="M0 0"/></svg>"#)
                .unwrap(),
            br#"<svg><path d="M0 0"></path></svg>"#
        );
        for input in [
            "<svg><script/></svg>",
            "<svg onload='x'/>",
            "<svg><foreignObject/></svg>",
            "<svg><image href='data:...'/></svg>",
            "<svg fill='url(x)'/>",
            "<svg></svg><svg/>",
            "<svg><style/></svg>",
            "<!DOCTYPE svg><svg/>",
            "<svg><g>",
            "<svg>&value;</svg>",
        ] {
            assert!(passive_svg(input.as_bytes()).is_none(), "{input}");
        }
    }

    #[test]
    fn cached_preview_rejects_replacement_and_symlink() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("photo.gif");
        std::fs::write(&path, b"first")?;
        let media = Source {
            stamp: path.metadata()?,
            path: path.clone(),
            kind: Kind::Animation,
        };
        media.open()?;
        let original = dir.path().join("original");
        std::fs::rename(&path, &original)?;
        std::fs::write(&path, b"other")?;
        assert!(media.open().is_err());
        std::fs::rename(&path, dir.path().join("moved"))?;
        std::os::unix::fs::symlink(original, &path)?;
        assert!(media.open().is_err());
        Ok(())
    }
}
