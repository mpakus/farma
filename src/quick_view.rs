use crate::i18n;
pub(crate) mod images;
mod repository;
use crate::preview::git;
use crossterm::event::KeyEvent;
use repository::Repository;

use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use futures_util::FutureExt as _;
use ratatui::layout::Rect;
use ratatui::prelude::Frame;
use ratatui::text::Line;
use ratatui::widgets::{Block, Paragraph, Wrap};
use tokio::task::{JoinHandle, spawn_blocking};

use crate::archive::Archive;
use crate::panels::{Panel, display_path};
use crate::plugins::{PluginInfo, Registry};
use crate::preview::{self, Preview, VideoSeek};
use images::{Graphics, Zoom};

const DEBOUNCE: Duration = Duration::from_millis(45);

#[derive(Clone)]
struct Source {
    path: PathBuf,
    archive: Option<Arc<Archive>>,
    directory: bool,
}

impl PartialEq for Source {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
            && self.directory == other.directory
            && match (&self.archive, &other.archive) {
                (Some(left), Some(right)) => Arc::ptr_eq(left, right),
                (None, None) => true,
                _ => false,
            }
    }
}

enum Content {
    File(Preview),
    Directory(Option<git::Page>),
}

struct Request {
    cancel: Arc<AtomicBool>,
    task: JoinHandle<io::Result<Content>>,
}

pub(crate) struct QuickView {
    pub(crate) enabled: bool,
    plugins: Arc<OnceLock<Registry>>,
    color: bool,
    graphics: Graphics,
    zoom: Zoom,
    seek: VideoSeek,
    dirty: bool,
    source: Option<Source>,
    page: usize,
    result: Option<io::Result<Content>>,
    repo: Repository,
    request: Option<Request>,
    due: Instant,
}

impl QuickView {
    pub(crate) fn new() -> Self {
        Self {
            enabled: false,
            repo: Repository::default(),
            plugins: Arc::default(),
            graphics: Graphics::new(),
            zoom: Zoom::default(),
            seek: VideoSeek::Start,
            dirty: false,
            color: std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty())
                && std::env::var_os("TERM").is_none_or(|term| term != "dumb"),
            source: None,
            page: 1,
            result: None,
            request: None,
            due: Instant::now(),
        }
    }

    pub(crate) fn plugin_list(&self) -> Vec<PluginInfo> {
        self.plugins.get_or_init(Registry::discover).list()
    }

    pub(crate) fn reload_plugins(&mut self) {
        self.plugins = Arc::default();
        self.invalidate();
    }

    pub(crate) fn toggle(&mut self) {
        self.enabled = !self.enabled;
        if !self.enabled {
            self.suspend();
        }
    }

    pub(crate) fn suspend(&mut self) {
        if self.source.take().is_some() {
            self.repo = Repository::default();
            self.invalidate();
            self.page = 1;
        }
    }

    pub(crate) fn invalidate(&mut self) {
        self.result = None;
        self.schedule();
    }

    fn schedule(&mut self) {
        if let Some(request) = &self.request {
            request.cancel.store(true, Relaxed);
        }
        self.dirty = true;
        self.due = Instant::now() + DEBOUNCE;
    }

    pub(crate) fn update(&mut self, panel: &Panel) {
        let source = panel
            .file_to_view()
            .map(|path| Source {
                path,
                archive: panel.archive(),
                directory: false,
            })
            .or_else(|| {
                panel.directory_to_preview().map(|path| Source {
                    path,
                    directory: true,
                    archive: None,
                })
            });
        if self.source != source {
            self.repo = Repository::default();
            self.source = source;
            self.page = 1;
            self.zoom.fit();
            self.seek = VideoSeek::Start;
            self.invalidate();
        }
    }

    pub(crate) fn page(&mut self, next: bool) {
        let Some(Ok(Content::File(result))) = &self.result else {
            return;
        };
        if let Some(video) = result.video {
            self.seek = video.step(self.seek, next);
            self.schedule();
            return;
        }
        let Some(page) = &result.page else {
            return;
        };
        let target = if next {
            page.number
                .saturating_add(1)
                .min(page.count.unwrap_or(10_000))
        } else {
            page.number.saturating_sub(1).max(1)
        };
        if target != self.page {
            self.page = target;
            self.invalidate();
        }
    }

    pub(crate) fn pending(&self) -> bool {
        self.request.is_some() || (self.source.is_some() && self.dirty)
    }

    pub(crate) fn seek(&mut self, seek: VideoSeek) {
        if matches!(&self.result, Some(Ok(Content::File(preview))) if preview.video.is_some()) {
            self.seek = seek;
            self.schedule();
        }
    }

    pub(crate) fn zoom(&mut self, key: char) {
        if matches!(&self.result, Some(Ok(Content::File(preview))) if preview.is_still_image()) {
            match key {
                '=' => self.zoom.increase(),
                '-' => self.zoom.decrease(),
                _ => self.zoom.fit(),
            }
        }
    }

    pub(crate) fn git_focused(&self) -> bool {
        self.enabled && self.repo.focused
    }

    pub(crate) fn git_focus(&mut self) -> bool {
        if matches!(self.result, Some(Ok(Content::Directory(Some(_))))) {
            self.repo.focused = true;
            true
        } else {
            false
        }
    }

    pub(crate) fn git_paste(&mut self, text: &str) {
        self.repo.paste(text);
    }

    pub(crate) fn git_key(&mut self, key: KeyEvent) {
        let page = match &self.result {
            Some(Ok(Content::Directory(Some(page)))) => Some(page),
            _ => None,
        };
        if self.repo.key(key, page) {
            self.invalidate();
        }
    }
    pub(crate) fn play(&self) -> io::Result<crate::desktop::Launcher> {
        let Some(source) = &self.source else {
            return Err(io::Error::other(i18n::tr("Select a video in Quick View.")));
        };
        if !matches!(&self.result, Some(Ok(Content::File(preview))) if preview.video.is_some()) {
            return Err(io::Error::other(i18n::tr("Select a video in Quick View.")));
        }
        if source.archive.is_some() {
            return Err(io::Error::other(i18n::tr(
                "Extract the video with F5 before playback.",
            )));
        }
        preview::open_player(&source.path)
    }

    pub(crate) fn begin_frame(&mut self) {
        self.graphics.begin_frame();
    }

    pub(crate) fn finish_frame(&mut self) -> io::Result<()> {
        self.graphics.finish_frame(&mut io::stdout().lock())
    }

    pub(crate) fn clear_graphics(&mut self) -> io::Result<()> {
        self.graphics.clear(&mut io::stdout().lock())
    }

    pub(crate) fn tick(&mut self) {
        if let Some(request) = &mut self.request
            && let Some(result) = (&mut request.task).now_or_never()
        {
            if !request.cancel.load(Relaxed) {
                let value = result.map_err(io::Error::other).and_then(|result| result);
                if let Ok(Content::Directory(Some(page))) = &value {
                    self.repo.query.target = Some(page.target.clone());
                }
                self.result = Some(value);
            }
            self.request = None;
        }

        if self.request.is_none()
            && self.dirty
            && Instant::now() >= self.due
            && let Some(source) = self.source.clone()
        {
            self.dirty = false;
            let page = self.page;
            let seek = self.seek;
            let cancel = Arc::new(AtomicBool::new(false));
            let signal = Arc::clone(&cancel);
            let plugins = Arc::clone(&self.plugins);
            let query = self.repo.query.clone();
            let task = spawn_blocking(move || {
                if source.directory {
                    return git::read(&source.path, &query, &signal).map(Content::Directory);
                }
                let file = if let Some(archive) = source.archive {
                    archive.read(&source.path, &signal)?
                } else {
                    preview::open_local(&source.path)?
                };
                if let Some(preview) =
                    plugins
                        .get_or_init(Registry::discover)
                        .preview(&file, &source.path, &signal)?
                {
                    return Ok(Content::File(preview));
                }
                preview::render(file, &source.path, page, seek, &signal).map(Content::File)
            });
            self.request = Some(Request { cancel, task });
        }
    }

    pub(crate) fn draw(&mut self, frame: &mut Frame, area: Rect, allow_native: bool) {
        let block = Block::bordered()
            .border_type(ratatui::widgets::BorderType::Double)
            .style(crate::classic::PANEL)
            .title_alignment(ratatui::layout::Alignment::Center)
            .title(format!(" {} ", i18n::tr("Quick view")));
        let mut inner = block.inner(area);
        frame.render_widget(block, area);
        let Some(source) = &self.source else {
            frame.render_widget(Paragraph::new(i18n::tr("Select a file to preview.")), inner);
            return;
        };
        let title = source.path.file_name().map_or_else(
            || display_path(&source.path),
            |name| display_path(name.as_ref()),
        );
        let mut lines = vec![Line::from(title)];
        match &self.result {
            Some(Ok(Content::Directory(Some(page)))) => {
                self.repo.draw(frame, inner, page);
                return;
            }
            Some(Ok(Content::Directory(None))) => {
                lines.push(Line::from(i18n::tr("Select a file to preview.")));
            }
            Some(Ok(Content::File(preview))) => {
                let still = preview.is_still_image();
                let hint = if still {
                    lines.push(Line::from(format!(
                        "{} · {}",
                        preview.heading,
                        self.zoom.label()
                    )));
                    Some(i18n::tr("Alt+=/- Zoom  Alt+0 Fit"))
                } else {
                    lines.push(Line::from(crate::status_line(&preview.heading)));
                    preview
                        .video
                        .map(|_| i18n::tr("[ ] Step  Alt+1/2/3 Seek  Ctrl+P Play"))
                };
                if let Some(hint) = hint.filter(|_| inner.height >= 6) {
                    let hint = crate::classic::action_hints(hint, inner.width);
                    let rows = u16::try_from(hint.height())
                        .unwrap_or(1)
                        .min(inner.height - 3);
                    inner.height -= rows;
                    let footer = Rect::new(inner.x, inner.bottom(), inner.width, rows);
                    frame.render_widget(Paragraph::new(hint).style(crate::classic::HEADER), footer);
                }
                let limit = if preview.thumbnail.is_some() {
                    usize::from(inner.height / 2).saturating_sub(2)
                } else {
                    usize::from(inner.height).saturating_sub(2)
                };
                lines.extend(
                    preview
                        .lines
                        .iter()
                        .take(limit)
                        .map(|line| Line::from(crate::status_line(line))),
                );
                if let Some(thumbnail) = &preview.thumbnail {
                    let used = u16::try_from(lines.len())
                        .unwrap_or(u16::MAX)
                        .min(inner.height);
                    let text = Rect::new(inner.x, inner.y, inner.width, used);
                    let artwork =
                        Rect::new(inner.x, inner.y + used, inner.width, inner.height - used);
                    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), text);
                    self.graphics.draw(
                        frame,
                        thumbnail,
                        artwork,
                        self.zoom,
                        self.color,
                        allow_native && (still || preview.video.is_some()),
                    );
                    return;
                }
            }
            Some(Err(error)) => lines.push(Line::from(crate::status_line(&error.to_string()))),
            None => lines.push(Line::from(i18n::tr("Loading preview…"))),
        }
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
    }
}

impl Drop for QuickView {
    fn drop(&mut self) {
        if let Some(request) = &self.request {
            request.cancel.store(true, Relaxed);
        }
    }
}
