//! Keep live document objects in this process; persist only reopenable locations.
use crate::history::{self, Entry};
use crate::{
    App, Editor, Opened, Viewer, archive::Archive, classic, folders::Location, i18n,
    panels::display_path, profile_data::ProfileData,
};
use serde::{Deserialize, Serialize};
use std::{ffi::OsString, io, path::Path};

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) enum DocumentEntry {
    Edit(OsString),
    View(Location),
}

impl DocumentEntry {
    pub(crate) fn editor(path: &Path) -> Self {
        Self::Edit(path.as_os_str().to_owned())
    }

    fn label(&self) -> String {
        match self {
            Self::Edit(path) => i18n::format("Editor · {0}", &[&display_path(Path::new(path))]),
            Self::View(location) => i18n::format("Viewer · {0}", &[&location.label()]),
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Histories {
    commands: Vec<Entry<String>>,
    documents: Vec<Entry<DocumentEntry>>,
}

impl ProfileData for Histories {
    const FILE: &'static str = "histories.json";
    const TOO_LARGE: &'static str = "History data is too large";
}

impl Histories {
    pub(crate) fn commands() -> io::Result<Vec<Entry<String>>> {
        Ok(Self::load()?.commands)
    }

    pub(crate) fn submit(command: &str) -> io::Result<Vec<Entry<String>>> {
        Ok(
            Self::change(|h| history::remember(&mut h.commands, command.to_owned(), true))?
                .commands,
        )
    }

    pub(crate) fn change_command(
        snapshot: &[Entry<String>],
        index: usize,
        action: history::Change,
    ) -> io::Result<Vec<Entry<String>>> {
        // Repeated command lines can be identical. Never apply a stale index to a new list.
        Ok(
            Self::change(|h| h.commands == snapshot && action.apply(&mut h.commands, index))?
                .commands,
        )
    }

    fn visit(entry: &DocumentEntry) -> io::Result<()> {
        Self::change(|h| history::remember(&mut h.documents, entry.clone(), false)).map(drop)
    }
}

pub(crate) enum Screen {
    View(Box<Viewer>),
    Edit(Box<Editor>),
}

impl Screen {
    fn entry(&self) -> DocumentEntry {
        match self {
            Self::View(v) => DocumentEntry::View(v.location().clone()),
            Self::Edit(e) => DocumentEntry::editor(e.path()),
        }
    }

    fn dirty(&self) -> bool {
        matches!(self, Self::Edit(e) if e.dirty())
    }
}

impl App {
    pub(crate) fn ask_edit_file(&mut self) {
        if let Some(directory) = self.panels[self.active].local_directory() {
            self.dialog = Some(crate::Dialog::Name {
                action: crate::NamedAction::EditFile(directory.to_owned()),
                input: String::new(),
            });
        } else {
            self.status = i18n::tr("The archive is read-only.").into();
        }
    }

    pub(crate) fn edit_from_viewer(&mut self) {
        let viewer = self.viewer.as_mut().expect("active viewer");
        let (path, member) = viewer.location().parts();
        if member.is_some() {
            viewer.set_notice(i18n::tr("Use F5 to extract before editing.").into());
            return;
        }
        let path = path.to_owned();
        let offset = viewer.edit_position().0;
        // F3 probes a prefix. Only an explicit choice should override F4's full-file detection.
        let encoding = viewer.editor_encoding();
        if self.resume_editor(&path, encoding) {
            let editor = self.editor.as_mut().expect("resumed editor");
            if !editor.dirty() {
                editor.seek_source_byte(offset);
            }
            return;
        }
        self.open(move |_| {
            let mut editor = Editor::open_as(path, encoding)?;
            editor.seek_source_byte(offset);
            Ok(Opened::Editor(Box::new(editor)))
        });
    }

    pub(crate) fn history_key(&mut self, key: crossterm::event::KeyEvent) -> bool {
        use crossterm::event::{KeyCode, KeyModifiers};
        match (key.code, key.modifiers) {
            (KeyCode::F(8), KeyModifiers::ALT) => self.show_command_history(),
            (KeyCode::F(11), KeyModifiers::ALT) => self.show_document_history(),
            _ => return false,
        }
        true
    }

    pub(crate) fn show_command_history(&mut self) {
        if let Err(e) = self.console.reload_history() {
            self.status = i18n::format("History: {0}", &[&crate::status_line(&e.to_string())]);
        }
        self.menu = Some(classic::Menu::history(self.console.commands()));
    }

    pub(crate) fn show_document_history(&mut self) {
        match Histories::load() {
            Ok(h) => {
                self.menu = Some(classic::Menu::document_history(
                    h.documents.into_iter().map(|e| (e.value().label(), e)),
                ));
            }
            Err(e) => self.navigation_result(Err(e)),
        }
    }

    pub(crate) fn edit_history(&mut self, action: history::Change) -> io::Result<()> {
        let menu = self.menu.as_ref().expect("history list");
        let row = menu.row;
        match menu.command() {
            Some(classic::Command::Recall(index)) => {
                self.console.change_history(index, action)?;
                self.menu = Some(classic::Menu::history(self.console.commands()));
            }
            Some(classic::Command::Document(entry)) => {
                let h = Histories::change(|h| {
                    h.documents
                        .iter()
                        .position(|e| *e == entry)
                        .is_some_and(|index| action.apply(&mut h.documents, index))
                })?;
                self.menu = Some(classic::Menu::document_history(
                    h.documents.into_iter().map(|e| (e.value().label(), e)),
                ));
            }
            _ => return Ok(()),
        }
        self.menu.as_mut().unwrap().select(row);
        Ok(())
    }

    pub(crate) fn record_document(&mut self, entry: &DocumentEntry) {
        self.status.clear();
        if self.profile.settings.remember_documents
            && let Err(e) = Histories::visit(entry)
        {
            self.status = i18n::format("History: {0}", &[&crate::status_line(&e.to_string())]);
        }
    }

    pub(crate) fn observe_editor_path(&mut self) {
        if let Some(editor) = &self.editor
            && editor.on_disk()
            && self.recorded_editor.as_deref() != Some(editor.path())
        {
            let entry = DocumentEntry::editor(editor.path());
            self.recorded_editor = Some(editor.path().to_owned());
            self.record_document(&entry);
        }
    }

    pub(crate) fn reopen_document(&mut self, entry: DocumentEntry) {
        if self.job.is_some() {
            self.status = i18n::tr("A file operation is in progress.").into();
            return;
        }
        match entry {
            DocumentEntry::Edit(path) => self.edit_path(path.into()),
            DocumentEntry::View(location) => {
                let (path, member) = location.parts();
                if let Some(member) = member {
                    let member = member.to_owned();
                    let path = path.to_owned();
                    self.open(move |cancel| {
                        let archive = Archive::open(path, cancel)?;
                        Ok(Opened::ArchiveView(std::sync::Arc::new(archive), member))
                    });
                } else {
                    self.view_path(path.to_owned(), None);
                }
            }
        }
    }

    pub(crate) fn show_screens(&mut self) {
        if self.standalone {
            return;
        }
        if self.job.is_some() {
            self.status = i18n::tr("A file operation is in progress.").into();
            return;
        }
        let mut rows = vec![i18n::tr("Panels").to_owned()];
        let label = |entry: DocumentEntry, dirty| {
            let label = entry.label();
            if dirty { format!("* {label}") } else { label }
        };
        rows.extend(self.parked.iter().map(|s| label(s.entry(), s.dirty())));
        let active = if let Some(editor) = &self.editor {
            rows.push(label(DocumentEntry::editor(editor.path()), editor.dirty()));
            rows.len() - 1
        } else if let Some(viewer) = &self.viewer {
            rows.push(DocumentEntry::View(viewer.location().clone()).label());
            rows.len() - 1
        } else {
            0
        };
        self.menu = Some(classic::Menu::screens(rows, active));
    }

    pub(crate) fn switch_screen(&mut self, index: usize) {
        if index > self.parked.len() {
            return;
        } // current document
        let next = index.checked_sub(1).map(|i| self.parked.remove(i));
        if let Some(editor) = self.editor.take() {
            self.parked.push(Screen::Edit(editor));
        }
        if let Some(viewer) = self.viewer.take() {
            self.parked.push(Screen::View(Box::new(viewer)));
        }
        self.recorded_editor = None;
        match next {
            Some(Screen::Edit(editor)) => self.editor = Some(editor),
            Some(Screen::View(mut viewer)) => {
                viewer.resume_file();
                self.record_document(&DocumentEntry::View(viewer.location().clone()));
                self.viewer = Some(*viewer);
            }
            None => {}
        }
    }

    pub(crate) fn resume_editor(
        &mut self,
        path: &Path,
        encoding: Option<crate::encoding::Encoding>,
    ) -> bool {
        if let Some(i) = self.parked.iter().position(|screen| {
            matches!(screen, Screen::Edit(e) if e.path() == path && e.can_resume(encoding))
        }) {
            self.switch_screen(i + 1);
            true
        } else {
            false
        }
    }

    pub(crate) fn guard_unsaved(&mut self) -> bool {
        if let Some(i) = self.parked.iter().rposition(Screen::dirty) {
            self.menu = None;
            self.help = None;
            self.switch_screen(i + 1);
            if let Some(editor) = &mut self.editor {
                editor.request_close();
            }
            true
        } else {
            false
        }
    }
}
