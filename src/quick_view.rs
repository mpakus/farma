use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

use futures_util::FutureExt as _;
use ratatui::layout::Rect;
use ratatui::prelude::Frame;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph, Wrap};
use tokio::task::{JoinHandle, spawn_blocking};

use crate::archive::Archive;
use crate::panels::{Panel, display_path};
use crate::preview::{self, Preview, Thumbnail};

const DEBOUNCE: Duration = Duration::from_millis(45);

#[derive(Clone)]
struct Source {
    path: PathBuf,
    archive: Option<Arc<Archive>>,
}

impl PartialEq for Source {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
            && match (&self.archive, &other.archive) {
                (Some(left), Some(right)) => Arc::ptr_eq(left, right),
                (None, None) => true,
                _ => false,
            }
    }
}

struct Request {
    cancel: Arc<AtomicBool>,
    task: JoinHandle<io::Result<Preview>>,
}

pub(crate) struct QuickView {
    pub(crate) enabled: bool,
    color: bool,
    source: Option<Source>,
    page: usize,
    result: Option<io::Result<Preview>>,
    request: Option<Request>,
    due: Instant,
}

impl QuickView {
    pub(crate) fn new() -> Self {
        Self {
            enabled: false,
            color: std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty())
                && std::env::var_os("TERM").is_none_or(|term| term != "dumb"),
            source: None,
            page: 1,
            result: None,
            request: None,
            due: Instant::now(),
        }
    }

    pub(crate) fn toggle(&mut self) {
        self.enabled = !self.enabled;
        if !self.enabled {
            self.suspend();
        }
    }

    pub(crate) fn suspend(&mut self) {
        if self.source.take().is_some() {
            self.invalidate();
            self.page = 1;
        }
    }

    pub(crate) fn invalidate(&mut self) {
        if let Some(request) = &self.request {
            request.cancel.store(true, Relaxed);
        }
        self.result = None;
        self.due = Instant::now() + DEBOUNCE;
    }

    pub(crate) fn update(&mut self, panel: &Panel) {
        let source = panel.file_to_view().map(|path| Source {
            path,
            archive: panel.archive(),
        });
        if self.source != source {
            self.source = source;
            self.page = 1;
            self.invalidate();
        }
    }

    pub(crate) fn page(&mut self, next: bool) {
        let Some(Ok(result)) = &self.result else {
            return;
        };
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
        self.request.is_some() || (self.source.is_some() && self.result.is_none())
    }

    pub(crate) fn tick(&mut self) {
        if let Some(request) = &mut self.request
            && let Some(result) = (&mut request.task).now_or_never()
        {
            if !request.cancel.load(Relaxed) {
                self.result = Some(result.map_err(io::Error::other).and_then(|result| result));
            }
            self.request = None;
        }

        if self.request.is_none()
            && self.result.is_none()
            && Instant::now() >= self.due
            && let Some(source) = self.source.clone()
        {
            let page = self.page;
            let cancel = Arc::new(AtomicBool::new(false));
            let signal = Arc::clone(&cancel);
            let task = spawn_blocking(move || {
                let file = if let Some(archive) = source.archive {
                    archive.read(&source.path, &signal)?
                } else {
                    preview::open_local(&source.path)?
                };
                preview::render(file, &source.path, page, &signal)
            });
            self.request = Some(Request { cancel, task });
        }
    }

    pub(crate) fn draw(&self, frame: &mut Frame, area: Rect) {
        let block = Block::bordered()
            .border_type(ratatui::widgets::BorderType::Double)
            .style(crate::classic::PANEL)
            .title_alignment(ratatui::layout::Alignment::Center)
            .title(" Quick view ");
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let Some(source) = &self.source else {
            frame.render_widget(Paragraph::new("Select a file to preview."), inner);
            return;
        };
        let title = source.path.file_name().map_or_else(
            || display_path(&source.path),
            |name| display_path(name.as_ref()),
        );
        let mut lines = vec![Line::from(title)];
        match &self.result {
            Some(Ok(preview)) => {
                lines.push(Line::from(crate::status_line(&preview.heading)));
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
                    frame.render_widget(
                        Paragraph::new(picture(
                            thumbnail,
                            artwork.width,
                            artwork.height,
                            self.color,
                        )),
                        artwork,
                    );
                    return;
                }
            }
            Some(Err(error)) => lines.push(Line::from(crate::status_line(&error.to_string()))),
            None => lines.push(Line::from("Loading preview…")),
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

fn picture(thumbnail: &Thumbnail, columns: u16, rows: u16, color: bool) -> Vec<Line<'static>> {
    let image_width = usize::try_from(thumbnail.width).unwrap_or(0);
    let image_height = usize::try_from(thumbnail.height).unwrap_or(0);
    if image_width == 0 || image_height == 0 || columns == 0 || rows == 0 {
        return Vec::new();
    }
    let max_height = image_height.min(usize::from(rows) * 2);
    let width = usize::from(columns)
        .min(image_width)
        .min((max_height * image_width / image_height).max(1));
    let height = (width * image_height / image_width).clamp(1, max_height);
    let pixel = |x: usize, y: usize| {
        let offset = (y * image_height / height * image_width + x * image_width / width) * 3;
        match thumbnail.rgb.get(offset..offset + 3) {
            Some(&[r, g, b]) => (r, g, b),
            _ => (0, 0, 0),
        }
    };
    (0..height)
        .step_by(2)
        .map(|y| {
            let cells = (0..width).map(|x| {
                let (r, g, b) = pixel(x, y);
                if color {
                    let (lower_r, lower_g, lower_b) = pixel(x, (y + 1).min(height - 1));
                    Span::styled(
                        "▀",
                        Style::default()
                            .fg(Color::Rgb(r, g, b))
                            .bg(Color::Rgb(lower_r, lower_g, lower_b)),
                    )
                } else {
                    let grayscale = (usize::from(r) + usize::from(g) + usize::from(b)) / 3;
                    let shades = b".:-=+*#%@";
                    Span::raw(char::from(shades[grayscale * (shades.len() - 1) / 255]).to_string())
                }
            });
            Line::from(cells.collect::<Vec<_>>())
        })
        .collect()
}
