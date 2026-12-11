use crate::{
    i18n,
    preview::git::{Page, Query, Screen},
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Frame, layout::Rect, text::Line, widgets::Paragraph};
use unicode_width::UnicodeWidthStr;

#[derive(Default)]
pub(super) struct Repository {
    pub(super) query: Query,
    pub(super) focused: bool,
    selected: usize,
    detail_max_scroll: usize,
    input: Option<String>,
    history_position: (usize, usize),
}

impl Repository {
    pub(super) fn paste(&mut self, text: &str) {
        if let Some(input) = &mut self.input {
            for ch in text.chars().filter(|ch| !ch.is_control()) {
                if input.len() + ch.len_utf8() > 256 {
                    break;
                }
                input.push(ch);
            }
        }
    }

    // Returns true when a new asynchronous read is needed.
    pub(super) fn key(&mut self, key: KeyEvent, page: Option<&Page>) -> bool {
        if let Some(input) = &mut self.input {
            match key.code {
                KeyCode::Esc => {
                    self.input = None;
                }
                KeyCode::Backspace => {
                    input.pop();
                }
                KeyCode::Enter => {
                    self.query.search = self.input.take().unwrap_or_default();
                    self.query.screen = Screen::History;
                    self.query.page = 0;
                    self.selected = 0;
                    return true;
                }
                KeyCode::Char(ch)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    self.paste(&ch.to_string());
                }
                _ => {}
            }
            return false;
        }
        match key.code {
            KeyCode::Esc => {
                if matches!(self.query.screen, Screen::History) {
                    self.focused = false;
                    return false;
                }
                self.query.screen = Screen::History;
                (self.query.page, self.selected) = self.history_position;
            }
            KeyCode::Char('b' | 'B') if !matches!(self.query.screen, Screen::Branches) => {
                if matches!(self.query.screen, Screen::History) {
                    self.history_position = (self.query.page, self.selected);
                }
                self.query.screen = Screen::Branches;
                self.query.page = 0;
                self.selected = 0;
            }
            KeyCode::Char('/') if matches!(self.query.screen, Screen::History) => {
                self.input = Some(String::new());
                return false;
            }
            KeyCode::PageDown if page.is_some_and(|p| p.more) => {
                self.query.page += 1;
                self.selected = 0;
            }
            KeyCode::PageUp
                if self.query.page > 0 && !matches!(self.query.screen, Screen::Detail(_)) =>
            {
                self.query.page -= 1;
                self.selected = 0;
            }
            KeyCode::Down | KeyCode::Up | KeyCode::Home | KeyCode::End => {
                let last = if matches!(self.query.screen, Screen::Detail(_)) {
                    self.detail_max_scroll
                } else {
                    page.map_or(0, |p| p.rows.len().saturating_sub(1))
                };
                self.selected = match key.code {
                    KeyCode::Down => self.selected.saturating_add(1).min(last),
                    KeyCode::Up => self.selected.saturating_sub(1),
                    KeyCode::Home => 0,
                    _ => last,
                };
                return false;
            }
            KeyCode::Enter => {
                let Some(row) = page.and_then(|p| p.rows.get(self.selected)) else {
                    return false;
                };
                match &self.query.screen {
                    Screen::History => {
                        self.history_position = (self.query.page, self.selected);
                        self.query.screen = Screen::Detail(row.oid.clone());
                    }
                    Screen::Branches => {
                        self.query.target = Some(row.clone());
                        self.query.search.clear();
                        self.query.screen = Screen::History;
                    }
                    Screen::Detail(_) => return false,
                }
                self.query.page = 0;
                self.selected = 0;
            }
            _ => return false,
        }
        true
    }

    pub(super) fn draw(&mut self, frame: &mut Frame, area: Rect, page: &Page) {
        let mut lines = vec![Line::from(i18n::format(
            "Git repository · {0}",
            &[&page.target.label],
        ))];
        let detail = matches!(self.query.screen, Screen::Detail(_));
        let title = match self.query.screen {
            Screen::History => i18n::tr("Commit history"),
            Screen::Branches => i18n::tr("Branches"),
            Screen::Detail(_) => i18n::tr("Commit details"),
        };
        lines.push(Line::from(if detail {
            title.to_owned()
        } else {
            i18n::format("{0} · Page {1}", &[&title, &(self.query.page + 1)])
        }));
        if self.focused {
            let hint = match self.query.screen {
                Screen::History => i18n::tr("B Branches  / Search  Enter Details  PgUp/PgDn"),
                Screen::Branches => i18n::tr("Enter Select branch  PgUp/PgDn  Esc Back"),
                Screen::Detail(_) => i18n::tr("↑/↓ Scroll  Esc Back"),
            };
            let hints = crate::classic::action_hints(hint, area.width);
            lines.extend(hints.lines);
        } else {
            lines.push(Line::from(i18n::tr("Ctrl+G Browse Git")));
        }
        if let Some(input) = &self.input {
            let prefix = i18n::tr("Search commits");
            let available = usize::from(area.width).saturating_sub(prefix.width() + 3);
            let mut visible = input.as_str();
            while visible.width() > available {
                visible = &visible[visible.chars().next().unwrap().len_utf8()..];
            }
            lines.push(Line::from(format!("{prefix}: {visible}▏")));
        } else if !self.query.search.is_empty() && matches!(self.query.screen, Screen::History) {
            lines.push(Line::from(i18n::format(
                "Search: {0}",
                &[&self.query.search],
            )));
        }
        let height = usize::from(area.height).saturating_sub(lines.len());
        if detail {
            let mut body = Vec::new();
            for row in &page.rows {
                if row.label.is_empty() {
                    body.push(Line::default());
                } else {
                    body.extend(crate::classic::wrapped_lines(
                        &row.label,
                        usize::from(area.width),
                    ));
                }
            }
            self.detail_max_scroll = body.len().saturating_sub(height);
            self.selected = self.selected.min(self.detail_max_scroll);
            lines.extend(body.into_iter().skip(self.selected).take(height));
        } else if page.rows.is_empty() {
            lines.push(Line::from(i18n::tr(if page.target.oid.is_empty() {
                "No commits yet."
            } else {
                "No matches."
            })));
        } else {
            let start = self.selected.saturating_add(1).saturating_sub(height);
            for (index, row) in page.rows.iter().enumerate().skip(start).take(height) {
                let cursor = if self.focused && index == self.selected && !detail {
                    "> "
                } else {
                    "  "
                };
                let prefix = if matches!(self.query.screen, Screen::History) {
                    format!("{} ", row.oid.get(..8).unwrap_or(&row.oid))
                } else {
                    String::new()
                };
                lines.push(Line::from(format!("{cursor}{prefix}{}", row.label)));
            }
        }
        frame.render_widget(Paragraph::new(lines), area);
    }
}
