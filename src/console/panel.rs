use crate::{App, Opened, classic::Menu, i18n, panels::TargetScope, status_line};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers as M};

impl App {
    pub(crate) fn command_line_key(&mut self, key: KeyEvent) -> bool {
        use KeyCode::{Char, Enter, Tab};
        let ctrl_shift = M::CONTROL | M::SHIFT;
        let ctrl_alt = M::CONTROL | M::ALT;
        if (key.code == Char(' ') && key.modifiers == M::CONTROL)
            || (key.code == Tab && key.modifiers.is_empty() && self.console.editing())
        {
            match self
                .console
                .completion(self.panels[self.active].last_local_directory())
            {
                Ok(query) => self.open(move |cancel| {
                    let (start, words) = query.candidates(cancel)?;
                    Ok(Opened::CommandCompletions(start, words))
                }),
                Err(error) => self.status = status_line(&error.to_string()),
            }
            return true;
        }
        let passive = self.active ^ 1;
        let (side, folder, full, scope) = match (key.code, key.modifiers) {
            (Enter, M::CONTROL) => (self.active, false, false, TargetScope::Cursor),
            (Enter, m) if m == ctrl_shift => (passive, false, false, TargetScope::Cursor),
            (Char('j'), m) if m == ctrl_alt => (self.active, false, false, TargetScope::Selection),
            (Char('p'), m) if m == ctrl_alt => (self.active, false, true, TargetScope::Cursor),
            (Char(';'), M::CONTROL) => (passive, false, true, TargetScope::Cursor),
            (Char('['), m) if m == ctrl_shift => (self.active, true, true, TargetScope::Cursor),
            (Char(']'), m) if m == ctrl_shift => (passive, true, true, TargetScope::Cursor),
            _ => return false,
        };
        if self.temp_panels[side].is_some() {
            i18n::tr("This action is unavailable in the temporary panel.")
                .clone_into(&mut self.status);
            return true;
        }
        let panel = &self.panels[side];
        let Some(directory) = panel.local_directory() else {
            self.status = i18n::tr("Extract archive members before inserting shell paths.").into();
            return true;
        };
        let result = if folder {
            self.console
                .insert_paths(std::iter::once(directory.as_os_str()))
        } else {
            let paths = panel.sources_for(scope);
            self.console.insert_paths(paths.iter().filter_map(|p| {
                if full {
                    Some(p.as_os_str())
                } else {
                    p.file_name()
                }
            }))
        };
        self.status = result
            .err()
            .map_or_else(String::new, |e| status_line(&e.to_string()));
        true
    }

    pub(crate) fn command_completions(&mut self, start: usize, mut words: Vec<String>) {
        match words.len() {
            0 => self.status = i18n::tr("No matching completion.").into(),
            1 => self.apply_completion(start, &words.pop().unwrap()),
            _ => self.menu = Some(Menu::completions(start, words)),
        }
    }

    pub(crate) fn apply_completion(&mut self, start: usize, word: &str) {
        self.status = self
            .console
            .choose_completion(start, word)
            .err()
            .map_or_else(String::new, |e| status_line(&e.to_string()));
    }
}
