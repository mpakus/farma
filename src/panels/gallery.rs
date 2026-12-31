//! A second layout for the existing local listing. Indices, marks and operation
//! targets always belong to Panel, including while one picture fills the pane.
mod review;
use super::{Entry, EntryKind, Panel, View, display_name, listing_rows};
use crate::classic::{FILE, FOLDER, HEADER, MARK, SELECT};
use crate::i18n::{self, tr};
use crate::preview::{self, Thumbnail};
use crate::quick_view::images::{Graphics, Zoom};
use crossterm::event::{KeyCode as K, KeyEvent, KeyModifiers as M};
use futures_util::FutureExt as _;
use ratatui::{Frame, layout::Rect, text::Line};
use review::Review;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use tokio::task::JoinHandle;

impl Entry {
    fn photo(&self) -> bool {
        self.kind == EntryKind::File && preview::gallery_media(Path::new(&self.name))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    index: usize,
    enlarged: bool,
}

type Picture = Result<Thumbnail, String>;

struct Request {
    key: Key,
    cancel: Arc<AtomicBool>,
    task: JoinHandle<Picture>,
}

impl Drop for Request {
    fn drop(&mut self) {
        self.cancel.store(true, Relaxed);
    }
}

#[derive(Default)]
pub(super) struct Gallery {
    size: i8,
    columns: usize,
    zoom: Option<Zoom>,
    review: Option<Review>,
    images: HashMap<Key, Picture>,
    loading: Vec<Request>,
}

impl Gallery {
    pub(super) fn reset(&mut self) {
        self.zoom = None;
        self.review = None;
        self.invalidate();
    }

    pub(super) fn invalidate(&mut self) {
        // A pair is tied to two indices. Single review follows the panel cursor.
        if self.review.is_some_and(Review::paired) {
            self.review = None;
        }
        self.images.clear();
        // Keep cancelled jobs in the concurrency limit until they finish.
        for request in &self.loading {
            request.cancel.store(true, Relaxed);
        }
    }

    fn retain_visible(&mut self, enlarged: bool, visible: impl Fn(usize) -> bool) {
        let needed = |key: Key| key.enlarged == enlarged && visible(key.index);
        // Keep the underlying grid warm during review.
        self.images
            .retain(|&key, _| (enlarged && !key.enlarged) || needed(key));
        for request in &self.loading {
            if !needed(request.key) {
                request.cancel.store(true, Relaxed);
            }
        }
    }

    fn focus(&self, key: Key, graphics: &mut Graphics) {
        if let Some(Ok(image)) = self.images.get(&key) {
            graphics.focus(image, key.enlarged, 0.0);
        }
    }

    fn paint(
        &self,
        key: Key,
        frame: &mut Frame<'_>,
        graphics: &mut Graphics,
        area: Rect,
        zoom: Zoom,
    ) {
        match self.images.get(&key) {
            Some(Ok(image)) => graphics.draw(frame, image, area, zoom),
            Some(Err(message)) => placeholder(frame, area, message),
            None => placeholder(frame, area, "…"),
        }
    }

    fn load(&mut self, key: Key, folder: &Path, entry: &Entry) {
        if self.loading.len() >= 2
            || self.images.contains_key(&key)
            || self.loading.iter().any(|r| r.key == key)
        {
            return;
        }
        let path = folder.join(&entry.name);
        let inode = entry.inode;
        let cancel = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&cancel);
        let task = tokio::task::spawn_blocking(move || {
            preview::gallery_image(&path, inode, key.enlarged, &signal)
                .map_err(|error| {
                    if error.kind() == std::io::ErrorKind::NotFound {
                        error.to_string()
                    } else {
                        tr("No preview").into()
                    }
                })?
                .ok_or_else(|| tr("No preview").into())
        });
        self.loading.push(Request { key, cancel, task });
    }
}

/// Use the same cell boundaries for painting and mouse input. Cap the working
/// set even on a terminal with thousands of rows or columns.
struct Grid {
    body: Rect,
    columns: u16,
    rows: u16,
}

impl Grid {
    fn new(area: Rect, size: i8, enlarged: bool) -> Self {
        let rows = listing_rows(area);
        let body = Rect::new(
            area.x + 1,
            rows.start,
            area.width.saturating_sub(2),
            rows.end.saturating_sub(rows.start),
        );
        let (w, h) = match size {
            -1 => (12, 5),
            1 => (30, 10),
            _ => (18, 6),
        };
        Self {
            body,
            columns: if enlarged {
                1
            } else {
                (body.width / w).clamp(1, 12)
            },
            rows: if enlarged {
                1
            } else {
                (body.height / h).clamp(1, 8)
            },
        }
    }

    fn len(&self) -> u16 {
        self.columns * self.rows
    }

    fn tile(&self, offset: u16) -> Rect {
        let col = offset % self.columns;
        let row = offset / self.columns;
        let x = |i| self.body.x + self.body.width / self.columns * i;
        let y = |i| self.body.y + self.body.height / self.rows * i;
        let right = if col + 1 == self.columns {
            self.body.right()
        } else {
            x(col + 1) - 1
        };
        let bottom = if row + 1 == self.rows {
            self.body.bottom()
        } else {
            y(row + 1)
        };
        Rect::new(x(col), y(row), right - x(col), bottom - y(row))
    }
}

impl Panel {
    pub(super) fn thumbnails(&self) -> bool {
        self.view == View::Thumbnails && self.mount.is_none()
    }

    pub(crate) fn gallery_pending(&self) -> bool {
        !self.gallery.loading.is_empty()
    }

    pub(crate) fn poll_gallery(&mut self) {
        let gallery = &mut self.gallery;
        gallery.loading.retain_mut(|request| {
            let Some(result) = (&mut request.task).now_or_never() else {
                return true;
            };
            if !request.cancel.load(Relaxed) {
                gallery.images.insert(
                    request.key,
                    result.unwrap_or_else(|_| Err(tr("No preview").into())),
                );
            }
            false
        });
    }

    pub(crate) fn close_photo(&mut self) -> bool {
        self.gallery.zoom.take().is_some()
    }

    pub(crate) fn toggle_photo(&mut self) -> bool {
        if !self.thumbnails() || !self.entries.get(self.cursor).is_some_and(Entry::photo) {
            return false;
        }
        if !self.close_photo() {
            self.gallery.zoom = Some(Zoom::default());
        }
        true
    }

    fn step_photo(&mut self, forward: bool) {
        let next = if forward {
            (self.cursor + 1..self.entries.len()).find(|&i| self.entries[i].photo())
        } else {
            (0..self.cursor).rev().find(|&i| self.entries[i].photo())
        };
        if let Some(next) = next {
            self.cursor = next;
            if let Some(zoom) = &mut self.gallery.zoom {
                zoom.fit();
            }
        }
    }

    pub(super) fn review_after_refresh(&mut self) {
        if (self.gallery.zoom.is_some() || self.reviewing())
            && !self.entries.get(self.cursor).is_some_and(Entry::photo)
        {
            self.step_photo(true);
            if !self.entries.get(self.cursor).is_some_and(Entry::photo) {
                self.step_photo(false);
            }
            if !self.entries.get(self.cursor).is_some_and(Entry::photo) {
                self.gallery.reset();
            }
        }
    }

    pub(crate) fn gallery_key(&mut self, key: KeyEvent, quick_view: bool) -> bool {
        if !self.thumbnails() {
            return false;
        }
        let enlarged = self.gallery.zoom.is_some();
        match (key.code, key.modifiers) {
            (K::Char(ch @ ('=' | '-' | '0')), M::ALT) if enlarged || !quick_view => {
                if let Some(zoom) = &mut self.gallery.zoom {
                    match ch {
                        '=' => zoom.increase(),
                        '-' => zoom.decrease(),
                        _ => zoom.fit(),
                    }
                } else {
                    let size = &mut self.gallery.size;
                    *size = match ch {
                        '=' => (*size + 1).min(1),
                        '-' => (*size - 1).max(-1),
                        _ => 0,
                    };
                }
            }
            (K::Insert, M::NONE) if enlarged => {
                self.mark();
                self.step_photo(true);
            }
            (K::Left | K::Up | K::PageUp, M::NONE) if enlarged => self.step_photo(false),
            (K::Right | K::Down | K::PageDown, M::NONE) if enlarged => self.step_photo(true),
            (K::Left, M::NONE) => self.up(),
            (K::Right, M::NONE) => self.down(),
            (K::Up, M::NONE) => self.cursor = self.cursor.saturating_sub(self.gallery.columns),
            (K::Down, M::NONE) => {
                self.cursor = (self.cursor + self.gallery.columns).min(self.last_row());
            }
            _ => return false,
        }
        true
    }

    pub(super) fn gallery_click(&mut self, area: Rect, x: u16, y: u16) -> bool {
        let grid = Grid::new(area, self.gallery.size, self.gallery.zoom.is_some());
        for offset in 0..grid.len() {
            let tile = grid.tile(offset);
            if tile.contains((x, y).into()) {
                let index = if self.gallery.zoom.is_some() {
                    self.cursor
                } else {
                    self.top + usize::from(offset)
                };
                if index >= self.entries.len() {
                    return false;
                }
                self.cursor = index;
                if y == tile.bottom() - 1 {
                    if x < tile.x + 3 {
                        self.mark();
                    }
                } else {
                    self.toggle_photo();
                }
                return true;
            }
        }
        false
    }

    fn prepare_page(&mut self, grid: &Grid, enlarged: bool) -> usize {
        let start = if enlarged {
            self.cursor
        } else {
            let cols = usize::from(grid.columns);
            self.gallery.columns = cols;
            self.page_size = usize::from(grid.len());
            let first = (self.cursor / cols + 1).saturating_sub(usize::from(grid.rows));
            let last = (self.cursor / cols).min(
                self.entries
                    .len()
                    .div_ceil(cols)
                    .saturating_sub(usize::from(grid.rows)),
            );
            self.top = (self.top / cols).clamp(first, last) * cols;
            self.top
        };
        let range = start..start + usize::from(grid.len());
        self.gallery
            .retain_visible(enlarged, |i| range.contains(&i));
        start
    }

    pub(super) fn draw_gallery(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        active: bool,
        graphics: &mut Graphics,
    ) {
        let inner = area.inner(ratatui::layout::Margin::new(1, 1));
        self.draw_title(frame, area, inner, active);
        if !self.entries.get(self.cursor).is_some_and(Entry::photo) {
            self.close_photo();
        }
        let enlarged = self.gallery.zoom.is_some();
        let grid = Grid::new(area, self.gallery.size, enlarged);
        if active && !graphics.prefer_quick_view && !grid.body.is_empty() {
            self.gallery.focus(
                Key {
                    index: self.cursor,
                    enlarged,
                },
                graphics,
            );
        }
        let mut heading = self.gallery.zoom.map_or_else(
            || tr("Thumbnails").to_owned(),
            |zoom| i18n::format("Photo · {0} · ← →", &[&zoom.label()]),
        );
        if active
            && !graphics.prefer_quick_view
            && let Some(hint) = graphics.hint()
        {
            heading.push_str(" · ");
            heading.push_str(&hint);
        }
        frame.render_widget(
            Line::styled(heading, HEADER).centered(),
            Rect::new(inner.x, inner.y, inner.width, 1),
        );
        if area.height >= 6 {
            self.draw_status(frame, area, [0; 4]);
        }
        if grid.body.is_empty() {
            return;
        }

        let start = self.prepare_page(&grid, enlarged);
        for offset in 0..grid.len() {
            let index = start + usize::from(offset);
            let Some(entry) = self.entries.get(index) else {
                break;
            };
            let tile = grid.tile(offset);
            let picture = Rect::new(tile.x, tile.y, tile.width, tile.height - 1);
            if entry.photo() && !picture.is_empty() {
                let key = Key { index, enlarged };
                self.gallery.load(key, &self.path, entry);
                self.gallery.paint(
                    key,
                    frame,
                    graphics,
                    picture,
                    self.gallery.zoom.unwrap_or_default(),
                );
            } else if !picture.is_empty() {
                let label = match entry.kind {
                    EntryKind::Parent => tr("Up").to_owned(),
                    EntryKind::Directory => tr("Folder").to_owned(),
                    _ => Path::new(&entry.name)
                        .extension()
                        .map_or_else(|| "—".into(), display_name),
                };
                placeholder(frame, picture, &label);
            }
            let video =
                if entry.kind == EntryKind::File && preview::video_file(Path::new(&entry.name)) {
                    "▶ "
                } else {
                    ""
                };
            let marked = self.is_marked(entry);
            let style = match (active && index == self.cursor, marked) {
                (true, true) => ratatui::style::Style {
                    fg: MARK.fg,
                    ..SELECT
                },
                (true, false) => SELECT,
                (false, true) => MARK,
                _ => FILE,
            };
            let caption = Rect::new(tile.x, tile.bottom() - 1, tile.width, 1);
            let mark = if entry.kind == EntryKind::Parent {
                ""
            } else if marked {
                "[+]"
            } else {
                "[ ]"
            };
            frame.buffer_mut().set_style(caption, style);
            frame.render_widget(
                Line::styled(format!("{mark}{video}{}", display_name(&entry.name)), style),
                caption,
            );
        }
    }
}

fn placeholder(frame: &mut Frame<'_>, area: Rect, text: &str) {
    let row = Rect::new(area.x, area.y + area.height / 2, area.width, 1);
    frame.render_widget(Line::styled(text, FOLDER).centered(), row);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_fits_classic_and_narrow_panels_and_stays_bounded() {
        let usual = Grid::new(Rect::new(0, 1, 40, 22), 0, false);
        assert_eq!((usual.columns, usual.rows), (2, 2));
        for (w, h) in [(3, 6), (11, 11), (24, 18), (40, 22), (73, 29), (600, 180)] {
            for size in [-1, 0, 1] {
                let grid = Grid::new(Rect::new(7, 2, w, h), size, false);
                assert!((1..=96).contains(&grid.len()));
                for offset in 0..grid.len() {
                    let tile = grid.tile(offset);
                    assert!(!tile.is_empty());
                    assert_eq!(tile.intersection(grid.body), tile);
                    assert!((0..offset).all(|i| !grid.tile(i).intersects(tile)));
                }
            }
        }
    }
}
