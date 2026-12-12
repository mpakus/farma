//! F11 batch rename preview. F2 is the only action that starts a write.
use crate::copy::batch::Batch;
use crate::dialog_ui::{self, NORMAL, SELECTED, State};
use crate::i18n::{self, tr};
use crate::{App, Opened, Operation, classic, control_c, display_path};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout};
use ratatui::widgets::Paragraph;
use std::path::Path;
use unicode_width::UnicodeWidthStr;

pub(crate) const ID: &str = "org.farma.batch-rename";

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Rule {
    #[default]
    Lower,
    Upper,
    Replace,
    Swap,
}

#[derive(Clone, Copy, Default)]
enum Part {
    #[default]
    Full,
    Stem,
    Extension,
}

#[derive(Default)]
struct Options {
    rule: Rule,
    part: Part,
    fields: [String; 2],
}

impl Options {
    fn convert(&self, name: &str) -> String {
        let dot = name.rfind('.').filter(|&i| i > 0);
        let range = match (self.part, dot) {
            (Part::Stem, Some(at)) => 0..at,
            (Part::Extension, Some(at)) => at + 1..name.len(),
            (Part::Extension, None) => return name.to_owned(),
            _ => 0..name.len(),
        };
        let part = &name[range.clone()];
        let replacement = match self.rule {
            Rule::Lower => part.to_lowercase(),
            Rule::Upper => part.to_uppercase(),
            Rule::Replace if !self.fields[0].is_empty() => {
                part.replace(&self.fields[0], &self.fields[1])
            }
            Rule::Swap | Rule::Replace => return name.to_owned(),
        };
        let mut new = name.to_owned();
        new.replace_range(range, &replacement);
        new
    }
}

pub(crate) struct Form {
    batch: Batch,
    options: Options,
    field: usize,
    state: State,
    top: usize,
    page: usize,
    error: &'static str,
}

impl Form {
    pub(crate) fn new(batch: Batch) -> Self {
        Self {
            batch,
            options: Options::default(),
            field: 0,
            state: State::default(),
            top: 0,
            page: 1,
            error: "",
        }
    }

    fn output(&self, old: &str, index: usize) -> String {
        if self.options.rule == Rule::Swap {
            self.batch
                .names()
                .nth(1 - index)
                .expect("two entries")
                .to_owned()
        } else {
            self.options.convert(old)
        }
    }

    pub(crate) fn paste(&mut self, text: &str) {
        if self.options.rule == Rule::Replace {
            self.state
                .insert(&mut self.options.fields[self.field], text, 255);
            self.error = "";
        }
    }

    fn edit(&mut self, key: KeyEvent) {
        self.error = "";
        let last = self.batch.names().len() - 1;
        match key.code {
            KeyCode::F(4) => {
                self.options.rule = match self.options.rule {
                    Rule::Lower => Rule::Upper,
                    Rule::Upper => Rule::Replace,
                    Rule::Replace if last == 1 => Rule::Swap,
                    Rule::Replace | Rule::Swap => Rule::Lower,
                };
                self.field = 0;
                self.state.focus_field();
            }
            KeyCode::F(6) if self.options.rule != Rule::Swap => {
                self.options.part = match self.options.part {
                    Part::Full => Part::Stem,
                    Part::Stem => Part::Extension,
                    Part::Extension => Part::Full,
                };
            }
            KeyCode::Up => self.top = self.top.saturating_sub(1),
            KeyCode::Down => self.top = (self.top + 1).min(last),
            KeyCode::PageUp => self.top = self.top.saturating_sub(self.page),
            KeyCode::PageDown => self.top = (self.top + self.page).min(last),
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Enter => {
                self.field ^= 1;
                self.state.focus_field();
            }
            _ if self.options.rule == Rule::Replace => {
                self.state
                    .edit(&mut self.options.fields[self.field], key, 255);
            }
            KeyCode::Home => self.top = 0,
            KeyCode::End => self.top = last,
            _ => {}
        }
    }

    pub(crate) fn draw(&mut self, frame: &mut Frame) {
        let title = i18n::format(
            "{0} · {1}",
            &[&tr("Batch rename"), &self.batch.names().len()],
        );
        let area = dialog_ui::surface(frame, &title, 104, 26, NORMAL);
        let hints = classic::action_hints(tr("↑/↓ Preview  F2 Apply  Esc Cancel"), area.width);
        let replace = self.options.rule == Rule::Replace;
        let [rules, fields, list, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(if replace { 2 } else { 0 }),
            Constraint::Min(1),
            Constraint::Length(u16::try_from(hints.height()).unwrap_or(1)),
        ])
        .areas(area);
        let rule = match self.options.rule {
            Rule::Lower => tr("Lowercase"),
            Rule::Upper => tr("Uppercase"),
            Rule::Replace => tr("Replace"),
            Rule::Swap => tr("Swap names"),
        };
        let part = match self.options.part {
            Part::Full => tr("Full name"),
            Part::Stem => tr("Name"),
            Part::Extension => tr("Extension"),
        };
        let mut header = format!("F4 {rule}");
        if self.options.rule != Rule::Swap {
            header.push_str("    F6 ");
            header.push_str(part);
        }
        frame.render_widget(Paragraph::new(header).style(SELECTED), rules);
        for (index, row) in fields.rows().enumerate() {
            let label = [tr("Find"), tr("Tab Replace with")][index];
            let width = u16::try_from(label.width() + 2).unwrap_or(0);
            let [caption, input] =
                Layout::horizontal([Constraint::Length(width), Constraint::Min(1)]).areas(row);
            frame.render_widget(Paragraph::new(label), caption);
            let value = &self.options.fields[index];
            if self.field == index {
                self.state.draw_input(frame, value, input, true);
            } else {
                State::default().draw_input(frame, value, input, false);
            }
        }
        let mut rows = list.rows().peekable();
        self.page = 0;
        for (index, old) in self.batch.names().enumerate().skip(self.top) {
            let new = self.output(old, index);
            let line = format!(
                "{} → {}",
                display_path(Path::new(old)),
                display_path(Path::new(&new))
            );
            for segment in classic::wrapped_lines(&line, usize::from(list.width)) {
                let Some(row) = rows.next() else { break };
                frame.render_widget(
                    Paragraph::new(segment).style(if index == self.top {
                        SELECTED
                    } else {
                        NORMAL
                    }),
                    row,
                );
            }
            self.page += 1;
            if rows.peek().is_none() {
                break;
            }
        }
        if self.error.is_empty() {
            frame.render_widget(Paragraph::new(hints), footer);
        } else {
            frame.render_widget(Paragraph::new(self.error).style(SELECTED), footer);
        }
    }
}

impl App {
    pub(crate) fn batch_rename(&mut self) {
        let panel = &self.panels[self.active];
        let Some(root) = panel
            .local_directory()
            .filter(|_| self.temp_panels[self.active].is_none())
        else {
            self.status = tr("Batch rename requires a local panel.").into();
            return;
        };
        if self.job.is_some() {
            self.status = tr("Wait for the operation to finish.").into();
            return;
        }
        let entries = panel.listed_sources().collect();
        let path = root.to_owned();
        self.open(move |cancel| Batch::capture(path, entries, cancel).map(Opened::Batch));
    }

    pub(crate) fn batch_key(&mut self, key: KeyEvent) {
        let form = self.batch.as_mut().expect("rename preview");
        if matches!(key.code, KeyCode::Esc | KeyCode::F(10)) || control_c(key) {
            self.batch = None;
            return;
        }
        if key.code != KeyCode::F(2) || key.modifiers != KeyModifiers::NONE {
            form.edit(key);
            return;
        }
        if form.options.rule == Rule::Replace && form.options.fields[0].is_empty() {
            form.error = tr("Enter text to find");
            return;
        }
        let outputs: Vec<_> = form
            .batch
            .names()
            .enumerate()
            .map(|(i, n)| form.output(n, i))
            .collect();
        if outputs
            .iter()
            .any(|n| matches!(n.as_str(), "" | "." | "..") || n.contains('/'))
        {
            form.error = tr("enter a single file or directory name");
            return;
        }
        if form.batch.names().eq(outputs.iter().map(String::as_str)) {
            form.error = tr("No names changed.");
            return;
        }
        let batch = self.batch.take().expect("rename preview").batch;
        self.start_job(Operation::Batch, batch.start(outputs));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_and_literal_rules_respect_last_extension_and_dotfiles() {
        let mut opts = Options {
            rule: Rule::Upper,
            part: Part::Stem,
            ..Options::default()
        };
        assert_eq!(opts.convert("straße.tar.gz"), "STRASSE.TAR.gz");
        assert_eq!(opts.convert(".env"), ".ENV");
        opts.part = Part::Extension;
        assert_eq!(opts.convert(".env"), ".env");
        assert_eq!(opts.convert(".env.local"), ".env.LOCAL");
        opts.rule = Rule::Replace;
        opts.part = Part::Full;
        opts.fields = [".".into(), "$".into()];
        assert_eq!(opts.convert("a.b.c"), "a$b$c");
    }
}
