//! The panel search keeps its results while a viewer, editor or copy dialog is open.
use crate::i18n;
use std::collections::BTreeSet;
use std::path::PathBuf;
use unicode_width::UnicodeWidthStr;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::widgets::{Paragraph, Wrap};

use crate::dialog_ui::{self, State};
use crate::panels::{display_path, tail};
use crate::search_worker::{SearchJob, SearchSummary};

const INPUT_LIMIT: usize = 4096;

pub(crate) enum Action {
    None,
    Close,
    Background,
    View(PathBuf),
    Edit(PathBuf),
    Reveal(PathBuf),
    Copy(Vec<PathBuf>),
}

enum Phase {
    Form,
    Running { job: SearchJob, stopping: bool },
    Finished(SearchSummary),
}

pub(crate) struct Search {
    root: PathBuf,
    phase: Phase,
    fields: [String; 2],
    inputs: [State; 2],
    focus: usize,
    paths: Vec<PathBuf>,
    marked: BTreeSet<usize>,
    selected: usize,
    first: usize,
    page_size: usize,
    error: String,
}

impl Search {
    pub(crate) fn new(root: PathBuf) -> Self {
        Self {
            root,
            phase: Phase::Form,
            fields: Default::default(),
            inputs: Default::default(),
            focus: 0,
            paths: Vec::new(),
            marked: BTreeSet::new(),
            selected: 0,
            first: 0,
            page_size: 1,
            error: String::new(),
        }
    }

    pub(crate) fn running(&self) -> bool {
        matches!(self.phase, Phase::Running { .. })
    }

    pub(crate) fn stop(&mut self) {
        if let Phase::Running { job, stopping } = &mut self.phase {
            job.cancel();
            *stopping = true;
        }
    }

    pub(crate) fn poll(&mut self) {
        if let Phase::Running { job, .. } = &mut self.phase
            && let Some(summary) = job.poll(&mut self.paths)
        {
            if let Some(error) = &summary.error {
                self.error = crate::status_line(error);
            }
            self.phase = Phase::Finished(summary);
        }
    }

    pub(crate) fn set_error(&mut self, message: String) {
        self.error = message;
    }

    pub(crate) fn status(&self) -> String {
        let state = match &self.phase {
            Phase::Form => return String::new(),
            Phase::Running { stopping: true, .. } => "Stopping",
            Phase::Running { .. } => "Searching",
            Phase::Finished(summary) if summary.error.is_some() => "Failed",
            Phase::Finished(summary) if summary.cancelled => "Stopped",
            Phase::Finished(_) => "Finished",
        };
        let mut text = i18n::format("{0} · {1} found", &[&i18n::tr(state), &self.paths.len()]);
        if let Phase::Finished(summary) = &self.phase {
            if summary.skipped > 0 {
                text.push_str(" · ");
                text.push_str(&i18n::format("{0} skipped", &[&summary.skipped]));
            }
            if summary.truncated {
                text.push_str(" · ");
                text.push_str(i18n::tr("result limit reached"));
            }
        }
        if !self.marked.is_empty() {
            text.push_str(" · ");
            text.push_str(&i18n::format("{0} marked", &[&self.marked.len()]));
        }
        text
    }

    fn start(&mut self) {
        match SearchJob::start(
            self.root.clone(),
            self.fields[0].clone(),
            self.fields[1].clone(),
        ) {
            Ok(job) => {
                self.phase = Phase::Running {
                    job,
                    stopping: false,
                };
                self.error.clear();
            }
            Err(error) => self.set_error(error.to_string()),
        }
    }

    fn reset(&mut self) {
        self.phase = Phase::Form;
        self.paths.clear();
        self.marked.clear();
        self.selected = 0;
        self.first = 0;
        self.focus = 0;
        self.error.clear();
    }

    pub(crate) fn paste(&mut self, text: &str) {
        if matches!(self.phase, Phase::Form) {
            self.inputs[self.focus].insert(&mut self.fields[self.focus], text, INPUT_LIMIT);
        }
    }

    pub(crate) fn key(&mut self, key: KeyEvent) -> Action {
        let code = if key.code == KeyCode::Char('c') && key.modifiers == KeyModifiers::CONTROL {
            KeyCode::Esc
        } else {
            key.code
        };
        if matches!(self.phase, Phase::Form) {
            match code {
                KeyCode::Esc | KeyCode::F(10) => return Action::Close,
                KeyCode::Tab | KeyCode::BackTab => self.focus ^= 1,
                KeyCode::Enter => self.start(),
                KeyCode::Char('u') if key.modifiers == KeyModifiers::CONTROL => {
                    self.fields[self.focus].clear();
                    self.inputs[self.focus] = State::default();
                }
                _ => self.inputs[self.focus].edit(&mut self.fields[self.focus], key, INPUT_LIMIT),
            }
            return Action::None;
        }

        let last = self.paths.len().saturating_sub(1);
        match code {
            KeyCode::Esc
                if matches!(
                    self.phase,
                    Phase::Running {
                        stopping: false,
                        ..
                    }
                ) =>
            {
                self.stop();
            }
            KeyCode::Esc | KeyCode::F(10) => return Action::Close,
            KeyCode::Tab | KeyCode::BackTab => return Action::Background,
            KeyCode::Char('n') if key.modifiers == KeyModifiers::CONTROL => self.reset(),
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down => self.selected = (self.selected + 1).min(last),
            KeyCode::PageUp => self.selected = self.selected.saturating_sub(self.page_size),
            KeyCode::PageDown => self.selected = (self.selected + self.page_size).min(last),
            KeyCode::Home => self.selected = 0,
            KeyCode::End => self.selected = last,
            KeyCode::Char(' ') | KeyCode::Insert if !self.paths.is_empty() => {
                if !self.marked.remove(&self.selected) {
                    self.marked.insert(self.selected);
                }
                if code == KeyCode::Insert {
                    self.selected = (self.selected + 1).min(last);
                }
            }
            KeyCode::F(5) if !self.marked.is_empty() => {
                return Action::Copy(self.marked.iter().map(|&i| self.paths[i].clone()).collect());
            }
            _ => {
                if let Some(path) = self.paths.get(self.selected) {
                    return match code {
                        KeyCode::Enter => Action::Reveal(path.clone()),
                        KeyCode::F(3) => Action::View(path.clone()),
                        KeyCode::F(4) => Action::Edit(path.clone()),
                        KeyCode::F(5) => Action::Copy(vec![path.clone()]),
                        _ => Action::None,
                    };
                }
            }
        }
        Action::None
    }

    pub(crate) fn draw(&mut self, frame: &mut Frame<'_>) {
        if matches!(self.phase, Phase::Form) {
            self.draw_form(frame);
        } else {
            self.draw_results(frame);
        }
    }

    fn draw_form(&mut self, frame: &mut Frame<'_>) {
        let area = dialog_ui::surface(frame, i18n::tr("Find file"), 76, 13, dialog_ui::NORMAL);
        let notice_text = if self.error.is_empty() {
            i18n::tr("* and ? match names. Leave the mask blank for all files.")
        } else {
            &self.error
        };
        let hint_text = i18n::tr("Enter Search  Tab Next field  Esc Cancel");
        let wrapped_rows = |text: &str| {
            let cells = text.width();
            let width = usize::from(area.width.max(1));
            u16::try_from(cells.div_ceil(width).max(1) + usize::from(cells > width))
                .unwrap_or(u16::MAX)
        };
        let hint_rows = wrapped_rows(hint_text).min(area.height.saturating_sub(3).max(1));
        let notice_rows = wrapped_rows(notice_text).min(area.height.saturating_sub(4 + hint_rows));
        let [root, fields, notice_area, keys] = Layout::vertical([
            Constraint::Length(u16::from(area.height >= 5)),
            Constraint::Min(2),
            Constraint::Length(notice_rows),
            Constraint::Length(hint_rows),
        ])
        .areas(area);
        frame.render_widget(Paragraph::new(display_path(&self.root)), root);
        let fields: [Rect; 2] = Layout::vertical([Constraint::Ratio(1, 2); 2]).areas(fields);
        for (i, (label, row)) in [i18n::tr("File mask"), i18n::tr("Containing text")]
            .iter()
            .zip(fields)
            .enumerate()
        {
            let [label_area, input_area] = if row.height > 1 {
                Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).areas(row)
            } else {
                let width = u16::try_from(label.width() + 1)
                    .unwrap_or(0)
                    .min(row.width / 2);
                Layout::horizontal([Constraint::Length(width), Constraint::Min(0)]).areas(row)
            };
            frame.render_widget(Paragraph::new(*label), label_area);
            self.inputs[i].draw_input(frame, &self.fields[i], input_area, self.focus == i);
        }
        frame.render_widget(
            Paragraph::new(notice_text).wrap(Wrap { trim: true }),
            notice_area,
        );
        frame.render_widget(Paragraph::new(hint_text).wrap(Wrap { trim: true }), keys);
    }

    fn draw_results(&mut self, frame: &mut Frame<'_>) {
        let height = frame.area().height.saturating_sub(2).max(8);
        let area = dialog_ui::surface(
            frame,
            i18n::tr("Search results"),
            100,
            height,
            dialog_ui::NORMAL,
        );
        let hint = if matches!(
            self.phase,
            Phase::Running {
                stopping: false,
                ..
            }
        ) {
            "Esc Stop"
        } else {
            "Esc Close"
        };
        let mut shortcuts = String::new();
        let mut width = 0;
        for label in [
            "F3 View",
            "F4 Edit",
            "F5 Copy",
            "Space Mark",
            "Enter Go to",
            "Tab Panels",
            "Ctrl+N New",
            hint,
        ] {
            let label = i18n::tr(label);
            if width != 0 {
                if width + 2 + label.width() > usize::from(area.width) {
                    shortcuts.push('\n');
                    width = 0;
                } else {
                    shortcuts.push_str("  ");
                    width += 2;
                }
            }
            shortcuts.push_str(label);
            width += label.width();
        }
        let key_rows = u16::try_from(shortcuts.lines().count())
            .unwrap_or(1)
            .min(area.height.saturating_sub(2));
        let [status, rows, error, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(u16::from(!self.error.is_empty())),
            Constraint::Length(key_rows),
        ])
        .areas(area);
        frame.render_widget(Paragraph::new(self.status()), status);
        frame.render_widget(Paragraph::new(self.error.as_str()), error);
        frame.render_widget(Paragraph::new(shortcuts), footer);
        self.page_size = usize::from(rows.height).max(1);
        self.first = self
            .first
            .min(self.selected)
            .max((self.selected + 1).saturating_sub(self.page_size));
        for (line, path) in self
            .paths
            .iter()
            .skip(self.first)
            .take(self.page_size)
            .enumerate()
        {
            let index = self.first + line;
            let mark = if self.marked.contains(&index) {
                '*'
            } else {
                ' '
            };
            let style = if self.selected == index {
                dialog_ui::LIST_CURSOR
            } else {
                dialog_ui::NORMAL
            };
            let relative = path.strip_prefix(&self.root).unwrap_or(path);
            let name = display_path(relative);
            let name = tail(&name, usize::from(rows.width.saturating_sub(2)));
            let item = Paragraph::new(format!("{mark} {name}")).style(style);
            let row = Rect::new(
                rows.x,
                rows.y + u16::try_from(line).unwrap_or(0),
                rows.width,
                1,
            )
            .intersection(rows);
            frame.render_widget(item, row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn appended_results_keep_marks_and_selection_for_file_actions() {
        let mut search = Search::new(PathBuf::from("/example"));
        search.phase = Phase::Finished(SearchSummary::default());
        let a = search.root.join("a.txt");
        let b = search.root.join("nested/b.txt");
        let c = search.root.join("nested/c.txt");
        search.paths.extend([a.clone(), b.clone()]);
        search.key(KeyCode::Insert.into());
        search.paths.push(c);
        assert!(matches!(search.key(KeyCode::F(3).into()), Action::View(p) if p == b));
        assert!(matches!(search.key(KeyCode::F(4).into()), Action::Edit(p) if p == b));
        assert!(matches!(search.key(KeyCode::F(5).into()), Action::Copy(paths) if paths == [a]));
        assert!(matches!(search.key(KeyCode::Enter.into()), Action::Reveal(p) if p == b));
        assert!(matches!(
            search.key(KeyCode::Tab.into()),
            Action::Background
        ));
    }

    #[test]
    fn narrow_dialog_keeps_caret_visible_and_shows_the_selected_filename() {
        let mut search = Search::new(PathBuf::from("/example"));
        let mut term = Terminal::new(TestBackend::new(32, 14)).unwrap();
        search.paste(&"長い名前".repeat(12));
        let frame = term.draw(|frame| search.draw(frame)).unwrap();
        assert!(
            frame
                .buffer
                .content
                .iter()
                .any(|cell| cell.symbol() == "前")
        );
        search.paste(".rs");
        search.key(KeyCode::Tab.into());
        search.paste("café\n");
        assert_eq!(search.fields[1], "café");

        search.phase = Phase::Finished(SearchSummary::default());
        search.paths.push(
            search
                .root
                .join("a-very-long-path/nested-directory/target.rs"),
        );
        let frame = term.draw(|frame| search.draw(frame)).unwrap();
        let screen: String = frame
            .buffer
            .content
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect();
        assert!(screen.contains("target.rs"));
        assert!(screen.contains("Finished · 1 found"));
    }
}
