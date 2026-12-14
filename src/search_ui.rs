//! The panel search keeps its results while a viewer, editor or copy dialog is open.
use crate::folders::Location;
use crate::i18n;
use crate::search_matcher::{ALL, ENCODINGS};
use std::collections::BTreeSet;
use unicode_width::UnicodeWidthStr;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::widgets::{Paragraph, Wrap};

use crate::dialog_ui::{self, State};
use crate::panels::{display_path, tail};
use crate::search_worker::{SearchHit, SearchJob, SearchOptions, SearchSummary};

const INPUT_LIMIT: usize = 4096;
const FIELD_COUNT: usize = 8;
const SCOPES: [&str; 3] = ["Folder tree", "Current folder only", "Selected folders"];
pub(crate) enum Action {
    None,
    Close,
    Background,
    Panel,
    View(SearchHit),
    Edit(SearchHit),
    Reveal(SearchHit),
    Copy(Vec<SearchHit>),
}

enum Phase {
    Form,
    Running { job: SearchJob, stopping: bool },
    Finished(SearchSummary),
}

pub(crate) struct Search {
    root: Location,
    selected_folders: Vec<Location>,
    scope: usize,
    encoding: usize,
    selected_encodings: u8,
    options: SearchOptions,
    phase: Phase,
    fields: [String; 2],
    inputs: [State; 2],
    focus: usize,
    paths: Vec<SearchHit>,
    marked: BTreeSet<usize>,
    selected: usize,
    first: usize,
    page_size: usize,
    error: String,
}

impl Search {
    pub(crate) fn new(root: Location, selected_folders: Vec<Location>) -> Self {
        Self {
            root,
            selected_folders,
            scope: 0,
            encoding: 0,
            selected_encodings: 0,
            options: SearchOptions::default(),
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

    pub(crate) fn snapshot(&self) -> Option<crate::temp_panel::Snapshot> {
        (!matches!(self.phase, Phase::Form)).then(|| {
            crate::temp_panel::Snapshot::new(
                self.root.clone(),
                self.paths.clone(),
                self.marked.clone(),
                self.selected,
            )
        })
    }

    pub(crate) fn hits_mut(&mut self) -> &mut [SearchHit] {
        &mut self.paths
    }

    pub(crate) fn current_local_path(&self) -> Option<&std::path::Path> {
        let (path, member) = self.paths.get(self.selected)?.location.parts();
        member.is_none().then_some(path)
    }

    pub(crate) fn marked_local_paths(&self) -> Option<Vec<std::path::PathBuf>> {
        self.marked
            .iter()
            .map(|&i| {
                let (path, member) = self.paths[i].location.parts();
                member.is_none().then(|| path.to_owned())
            })
            .collect()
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
        let roots = if self.scope == 2 {
            if self.selected_folders.is_empty() {
                self.set_error(i18n::tr("Select a folder in the panel first.").into());
                return;
            }
            self.selected_folders.clone()
        } else {
            vec![self.root.clone()]
        };
        self.options.recursive = self.scope != 1;
        self.options.encodings = if self.selected_encodings != 0 {
            self.selected_encodings
        } else if self.encoding == ENCODINGS.len() {
            ALL
        } else {
            1 << self.encoding
        };
        match SearchJob::start(
            roots,
            self.fields[0].clone(),
            self.fields[1].clone(),
            self.options,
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
        if matches!(self.phase, Phase::Form) && self.focus < 2 {
            self.inputs[self.focus].insert(&mut self.fields[self.focus], text, INPUT_LIMIT);
        }
    }

    fn change_option(&mut self, code: KeyCode) {
        let cycle =
            |i: usize, len: usize| (i + if code == KeyCode::Left { len - 1 } else { 1 }) % len;
        match self.focus {
            2 => self.scope = cycle(self.scope, SCOPES.len()),
            3 if !self.options.hex => {
                self.encoding = cycle(self.encoding, ENCODINGS.len() + 1);
                if self.encoding == ENCODINGS.len() {
                    self.selected_encodings = 0;
                }
            }
            4 if self.fields[1].is_empty() && !self.options.hex => {
                self.options.folders ^= true;
            }
            5 => self.options.archives ^= true,
            6 if !self.options.hex => self.options.whole_words ^= true,
            7 => self.options.hex ^= true,
            _ => {}
        }
    }

    fn option_label(&self, i: usize) -> String {
        if i == 2 {
            i18n::tr(SCOPES[self.scope]).to_owned()
        } else if let Some(enc) = ENCODINGS.get(self.encoding) {
            if self.selected_encodings == 0 {
                enc.name().to_owned()
            } else {
                let mark = if self.selected_encodings & (1 << self.encoding) == 0 {
                    ' '
                } else {
                    'x'
                };
                format!(
                    "[{mark}] {} ({})",
                    enc.name(),
                    self.selected_encodings.count_ones()
                )
            }
        } else {
            i18n::tr("All encodings").to_owned()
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
                KeyCode::BackTab => self.focus = (self.focus + FIELD_COUNT - 1) % FIELD_COUNT,
                KeyCode::Tab => self.focus = (self.focus + 1) % FIELD_COUNT,
                KeyCode::F(5) if self.focus == 0 => {
                    self.error = crate::filters::cycle(&mut self.fields[0])
                        .err()
                        .map(|e| e.to_string())
                        .unwrap_or_default();
                    self.inputs[0] = State::default();
                }
                KeyCode::Insert if self.focus == 3 && !self.options.hex => {
                    if self.encoding == ENCODINGS.len() {
                        self.selected_encodings = 0;
                    } else {
                        self.selected_encodings ^= 1 << self.encoding;
                    }
                }
                KeyCode::Left | KeyCode::Right | KeyCode::Char(' ') if self.focus >= 2 => {
                    self.change_option(code);
                }
                KeyCode::Enter => self.start(),
                KeyCode::Char('u') if self.focus < 2 && key.modifiers == KeyModifiers::CONTROL => {
                    self.fields[self.focus].clear();
                    self.inputs[self.focus] = State::default();
                }
                _ if self.focus < 2 => {
                    self.inputs[self.focus].edit(&mut self.fields[self.focus], key, INPUT_LIMIT);
                }
                _ => {}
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
            KeyCode::F(6) => return Action::Panel,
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
        let area = dialog_ui::surface(frame, i18n::tr("Find file"), 78, 18, dialog_ui::NORMAL);
        let hint = i18n::tr(match self.focus {
            3 if !self.options.hex => "←/→ Encoding  Ins Toggle set  Enter Search",
            0 => "F5 Named filter  Tab Field  Enter Search  Esc Cancel",
            _ => "Tab Field  Space Change  Enter Search  Esc Cancel",
        });
        let hint_rows = u16::try_from(hint.width().div_ceil(usize::from(area.width.max(1))))
            .unwrap_or(u16::MAX);
        let [root, fields, error, keys] = Layout::vertical([
            Constraint::Length(u16::from(usize::from(area.height) > FIELD_COUNT + 1)),
            Constraint::Min(1),
            Constraint::Length(if self.error.is_empty() { 0 } else { 2 }),
            Constraint::Length(hint_rows.min(2)),
        ])
        .areas(area);
        frame.render_widget(Paragraph::new(self.root.label()), root);
        let content_label = if self.options.hex {
            "Hex bytes"
        } else {
            "Containing text"
        };
        let labels = [
            "File mask",
            content_label,
            "Search scope",
            "Encoding",
            "Find folders",
            "Search archives",
            "Whole words",
            "Hex search",
        ]
        .map(i18n::tr);
        let label_width =
            u16::try_from(labels[..4].iter().map(|s| s.width()).max().unwrap_or(0) + 1)
                .unwrap_or(u16::MAX)
                .min(fields.width / 2);
        let first = (self.focus + 1).saturating_sub(usize::from(fields.height));
        for (i, label) in labels
            .iter()
            .enumerate()
            .skip(first)
            .take(fields.height.into())
        {
            let row = Rect::new(
                fields.x,
                fields.y + u16::try_from(i - first).unwrap_or_default(),
                fields.width,
                1,
            );
            let enabled = match i {
                3 | 6 => !self.options.hex,
                4 => self.fields[1].is_empty() && !self.options.hex,
                _ => true,
            };
            let mut style = if self.focus == i {
                dialog_ui::LIST_CURSOR
            } else {
                dialog_ui::NORMAL
            };
            if !enabled {
                style = style.add_modifier(ratatui::style::Modifier::DIM);
            }
            if i < 4 {
                let [left, right] =
                    Layout::horizontal([Constraint::Length(label_width), Constraint::Min(0)])
                        .areas(row);
                frame.render_widget(Paragraph::new(*label).style(style), left);
                if i < 2 {
                    self.inputs[i].draw_input(frame, &self.fields[i], right, self.focus == i);
                } else {
                    let value = self.option_label(i);
                    frame.render_widget(Paragraph::new(value).style(style), right);
                }
            } else {
                let checked = [
                    self.options.folders,
                    self.options.archives,
                    self.options.whole_words,
                    self.options.hex,
                ][i - 4];
                let mark = if enabled && checked { 'x' } else { ' ' };
                frame.render_widget(
                    Paragraph::new(format!("[{mark}] {label}")).style(style),
                    row,
                );
            }
        }
        frame.render_widget(
            Paragraph::new(self.error.as_str()).wrap(Wrap { trim: true }),
            error,
        );
        frame.render_widget(Paragraph::new(hint).wrap(Wrap { trim: true }), keys);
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
            "F6 Panel",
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
            let name = result_name(&self.root, path);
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

pub(crate) fn result_name(root: &Location, path: &SearchHit) -> String {
    let (file, member) = path.location.parts();
    let (root_file, root_member) = root.parts();
    let mut name = match (root_member, member) {
        (Some(base), Some(member)) if file == root_file => {
            display_path(member.strip_prefix(base).unwrap_or(member))
        }
        (_, member) => Location::new(file.strip_prefix(root_file).unwrap_or(file), member).label(),
    };
    if path.directory {
        name.push('/');
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};
    use std::path::Path;

    #[test]
    fn appended_results_keep_marks_and_selection_for_file_actions() {
        let mut search = Search::new(Location::new(Path::new("/example"), None), Vec::new());
        search.phase = Phase::Finished(SearchSummary::default());
        let a = SearchHit::local(Path::new("/example/a.txt"), false);
        let b = SearchHit::local(Path::new("/example/nested/b.txt"), false);
        let c = SearchHit::local(Path::new("/example/nested/c.txt"), false);
        search.paths.extend([a.clone(), b.clone()]);
        search.key(KeyCode::Insert.into());
        search.paths.push(c);
        assert!(
            matches!(search.key(KeyCode::F(3).into()), Action::View(p) if p.location == b.location)
        );
        assert!(
            matches!(search.key(KeyCode::F(4).into()), Action::Edit(p) if p.location == b.location)
        );
        assert!(
            matches!(search.key(KeyCode::F(5).into()), Action::Copy(paths) if paths.len() == 1 && paths[0].location == a.location)
        );
        assert!(
            matches!(search.key(KeyCode::Enter.into()), Action::Reveal(p) if p.location == b.location)
        );
        assert!(matches!(
            search.key(KeyCode::Tab.into()),
            Action::Background
        ));
    }

    #[test]
    fn narrow_dialog_keeps_caret_visible_and_shows_the_selected_filename() {
        let mut search = Search::new(Location::new(Path::new("/example"), None), Vec::new());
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
        search.paths.push(SearchHit::local(
            Path::new("/example/a-very-long-path/nested-directory/target.rs"),
            false,
        ));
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
