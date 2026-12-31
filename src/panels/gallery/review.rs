//! Modal review uses the source panel's cursor and marks. A comparison freezes
//! its pair until exit, so unmarking a shot never replaces it mid-review.
use super::{
    Entry, FILE, Graphics, HEADER, K, Key, KeyEvent, Line, M, Panel, Rect, SELECT, Zoom,
    display_name, i18n, tr,
};
use crate::settings::{Context, Keymap};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Position},
};
use std::io;

#[derive(Clone, Copy)]
struct Pair {
    indices: [usize; 2],
    original: usize,
    previous_fullscreen: Option<Zoom>,
}

#[derive(Clone, Copy)]
pub(super) struct Review {
    pair: Option<Pair>,
    zoom: Zoom,
}

impl Review {
    pub(super) fn paired(self) -> bool {
        self.pair.is_some()
    }
}

fn areas(screen: Rect, compare: bool) -> Vec<Rect> {
    let body = Rect {
        height: screen.height.saturating_sub(1),
        ..screen
    };
    if !compare {
        return vec![body];
    }
    let half = [Constraint::Ratio(1, 2); 2];
    let layout = if screen.width < 60 {
        Layout::vertical(half)
    } else {
        Layout::horizontal(half)
    };
    layout.spacing(1).split(body).to_vec()
}

impl Panel {
    pub(crate) fn reviewing(&self) -> bool {
        self.gallery.review.is_some()
    }

    pub(crate) fn comparing_shots(&self) -> bool {
        self.gallery.review.is_some_and(Review::paired)
    }

    pub(crate) fn open_review(&mut self, compare: bool) -> io::Result<()> {
        if self.local_directory().is_none() {
            return Err(io::Error::other(tr("Thumbnails require a local folder.")));
        }
        let pair = if compare {
            let mut marked = self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| self.is_marked(entry))
                .map(|(i, _)| i);
            let first = marked.next().unwrap_or(self.cursor);
            let second = marked.next().unwrap_or(self.cursor);
            let indices = [first, second];
            if first == second
                || marked.next().is_some()
                || !indices
                    .iter()
                    .all(|&i| self.entries.get(i).is_some_and(Entry::photo))
            {
                return Err(io::Error::other(tr(
                    "Mark two photos or videos, or mark one and focus another.",
                )));
            }
            Some(Pair {
                indices,
                original: self.cursor,
                previous_fullscreen: self.gallery.review.map(|review| review.zoom),
            })
        } else {
            if !self.entries.get(self.cursor).is_some_and(Entry::photo) {
                return Err(io::Error::other(tr("Choose a photo or video.")));
            }
            None
        };
        if let Some(pair) = pair {
            self.cursor = pair.indices[0];
        }
        self.gallery.review = Some(Review {
            pair,
            zoom: self
                .gallery
                .review
                .map(|r| r.zoom)
                .or(self.gallery.zoom)
                .unwrap_or_default(),
        });
        Ok(())
    }

    pub(crate) fn close_review(&mut self) {
        if let Some(pair) = self.gallery.review.take().and_then(|r| r.pair) {
            self.cursor = pair.original;
            if let Some(zoom) = pair.previous_fullscreen {
                self.gallery.review = Some(Review { pair: None, zoom });
                return;
            }
        }
        let enlarged = self.gallery.zoom.is_some();
        self.gallery
            .retain_visible(enlarged, |i| !enlarged || i == self.cursor);
    }

    pub(crate) fn review_key(&mut self, key: KeyEvent) {
        let Some(review) = &mut self.gallery.review else {
            return;
        };
        match (key.code, key.modifiers) {
            (K::Char('='), M::ALT) => review.zoom.increase(),
            (K::Char('-'), M::ALT) => review.zoom.decrease(),
            (K::Char('0'), M::ALT) => review.zoom.fit(),
            (K::Char(' '), M::NONE) => self.mark(),
            (
                K::Left | K::Right | K::Up | K::Down | K::PageUp | K::PageDown | K::Insert | K::Tab,
                M::NONE,
            ) => {
                let pair = review.pair;
                if key.code == K::Insert {
                    self.mark();
                }
                let back = matches!(key.code, K::Left | K::Up | K::PageUp);
                if let Some(Pair {
                    indices: [a, b], ..
                }) = pair
                {
                    self.cursor = if matches!(key.code, K::Tab | K::Insert) {
                        if self.cursor == a { b } else { a }
                    } else if back {
                        a
                    } else {
                        b
                    };
                } else if key.code != K::Tab {
                    self.step_photo(!back);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn review_click(&mut self, screen: Rect, point: Position) {
        let Some(review) = self.gallery.review else {
            return;
        };
        for (i, area) in areas(screen, review.pair.is_some()).into_iter().enumerate() {
            if area.contains(point) {
                if let Some(pair) = review.pair {
                    self.cursor = pair.indices[i];
                }
                if point.y == area.y && point.x - area.x < 3 {
                    self.mark();
                }
                return;
            }
        }
    }

    pub(crate) fn draw_review(
        &mut self,
        frame: &mut Frame<'_>,
        graphics: &mut Graphics,
        keys: &Keymap,
        status: &str,
    ) {
        let Some(review) = self.gallery.review else {
            return;
        };
        let screen = frame.area();
        if screen.is_empty() {
            return;
        }
        let compare = review.pair.is_some();
        let indices = review.pair.map_or([self.cursor; 2], |pair| pair.indices);
        self.gallery.retain_visible(true, |i| indices.contains(&i));
        for (index, area) in indices.into_iter().zip(areas(screen, compare)) {
            let Some(entry) = self.entries.get(index) else {
                continue;
            };
            if area.is_empty() {
                continue;
            }
            let style = if self.cursor == index { SELECT } else { FILE };
            let caption = Rect { height: 1, ..area };
            let mark = if self.is_marked(entry) { "[+]" } else { "[ ]" };
            frame.buffer_mut().set_style(caption, style);
            frame.render_widget(
                Line::styled(format!("{mark}{}", display_name(&entry.name)), style),
                caption,
            );
            let picture = Rect {
                y: area.y + 1,
                height: area.height - 1,
                ..area
            };
            if !picture.is_empty() {
                let key = Key {
                    index,
                    enlarged: true,
                };
                self.gallery.load(key, &self.path, entry);
                if index == self.cursor {
                    self.gallery.focus(key, graphics);
                }
                self.gallery
                    .paint(key, frame, graphics, picture, review.zoom);
            }
        }
        let footer = Rect::new(screen.x, screen.bottom() - 1, screen.width, 1);
        let title = if compare {
            tr("Compare two shots")
        } else {
            tr("Full-screen preview")
        };
        let selected = i18n::format("{0} selected", &[&self.marks.len()]);
        let hint = if status.is_empty() {
            let shortcut = |id: &str| {
                keys.actions(Context::Panels)
                    .find(|b| b.id == id)
                    .and_then(|b| b.keys.split(" / ").next())
                    .unwrap_or_default()
            };
            let mut hint = format!("{title} · {}", review.zoom.label());
            if let Some(media) = graphics.hint() {
                hint = format!("{media} · {hint}");
            }
            for field in [
                selected,
                "← →".to_owned(),
                format!("{} {}", shortcut("mark"), tr("Mark")),
                format!(
                    "{} / {}",
                    shortcut("image_zoom_in"),
                    shortcut("image_zoom_out")
                ),
            ] {
                let next = format!("{hint} · {field}");
                if Line::from(next.as_str()).width() + 6 > usize::from(footer.width) {
                    break;
                }
                hint = next;
            }
            format!("{hint} · Esc")
        } else {
            status.to_owned()
        };
        let hint = Line::styled(hint, HEADER);
        if hint.width() > usize::from(footer.width) {
            frame.render_widget(hint, footer);
        } else {
            frame.render_widget(hint.centered(), footer);
        }
    }
}
