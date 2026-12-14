use crate::profile_data::ProfileData;
use std::io;
use std::path::Path;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::widgets::{List, ListState, Paragraph};

use super::{Folders, Location};
use crate::{App, Dialog, NamedAction, Opened, classic, control_c, dialog_ui, i18n, panels};

pub(crate) struct FolderMenu {
    shortcuts: bool,
    data: Folders,
    state: ListState,
    area: Rect,
}

impl FolderMenu {
    fn len(&self) -> usize {
        if self.shortcuts {
            self.data.slots.len()
        } else {
            self.data.history.len()
        }
    }
    fn row(&self) -> usize {
        self.state.selected().unwrap_or_default()
    }
    fn select(&mut self, row: usize) {
        self.state
            .select((self.len() != 0).then(|| row.min(self.len() - 1)));
    }
    fn location(&self) -> Option<&Location> {
        if self.shortcuts {
            self.data.slots[self.row()].as_ref()
        } else {
            self.data.history.get(self.row()).map(super::Entry::value)
        }
    }
    pub(crate) fn click(&mut self, point: Position) {
        if self.area.contains(point) {
            self.select(self.state.offset() + usize::from(point.y - self.area.y));
        }
    }
    pub(crate) fn draw(&mut self, frame: &mut Frame) {
        let title = if self.shortcuts {
            "Folder shortcuts"
        } else {
            "Folder history"
        };
        let inner = dialog_ui::surface(frame, i18n::tr(title), 88, 20, dialog_ui::NORMAL);
        let hint = if self.shortcuts {
            "Enter Open  F2/Ins Set  F4 Edit path  Del Remove  Esc Close"
        } else {
            "Ins Lock/unlock  Shift+Del Remove  Ctrl+Shift+Enter Other panel"
        };
        let hint = classic::action_hints(i18n::tr(hint), inner.width);
        let [area, footer] = Layout::vertical([
            Constraint::Min(1),
            Constraint::Length(u16::try_from(hint.height()).unwrap_or(1)),
        ])
        .areas(inner);
        self.area = area;
        let width = usize::from(area.width);
        let rows: Vec<_> = if self.shortcuts {
            self.data
                .slots
                .iter()
                .enumerate()
                .map(|(i, slot)| {
                    let name = slot
                        .as_ref()
                        .map_or_else(|| i18n::tr("(empty)").to_owned(), Location::label);
                    format!("{i}  {}", panels::tail(&name, width.saturating_sub(3)))
                })
                .collect()
        } else {
            self.data
                .history
                .iter()
                .map(|entry| {
                    let marker = entry.marker();
                    format!(
                        "{marker} {}",
                        panels::tail(
                            &entry.value().label(),
                            width.saturating_sub(marker.len() + 1)
                        )
                    )
                })
                .collect()
        };
        if rows.is_empty() {
            frame.render_widget(Paragraph::new(i18n::tr("(empty)")), area);
        } else {
            frame.render_stateful_widget(
                List::new(rows).highlight_style(dialog_ui::SELECTED),
                area,
                &mut self.state,
            );
        }
        frame.render_widget(Paragraph::new(hint).centered(), footer);
    }
}

impl App {
    pub(crate) fn observe_folders(&mut self) {
        if self.profile.settings.remember_folders {
            // Observe completed transitions, including shell cd, search reveal and archive navigation.
            for side in [self.active ^ 1, self.active] {
                if self.last_folders[side].as_ref().map(Location::parts)
                    != Some(self.panels[side].folder_parts())
                {
                    let location = self.panels[side].folder_location();
                    let result = Folders::visit(&location);
                    self.navigation_result(result);
                    self.last_folders[side] = Some(location);
                }
            }
        }
    }

    fn show_folders(&mut self, shortcuts: bool) -> io::Result<()> {
        let mut menu = FolderMenu {
            shortcuts,
            data: Folders::load()?,
            state: ListState::default(),
            area: Rect::default(),
        };
        menu.select(0);
        self.folder_menu = Some(menu);
        Ok(())
    }

    pub(crate) fn folder_keys(&mut self, key: KeyEvent) -> bool {
        let result = match (key.code, key.modifiers) {
            (KeyCode::F(n @ (1 | 2)), KeyModifiers::ALT) => {
                self.show_volumes(usize::from(n - 1));
                return true;
            }
            (KeyCode::F(12), KeyModifiers::ALT) => self.show_folders(false),
            (KeyCode::Char('b'), mods) if mods == KeyModifiers::CONTROL | KeyModifiers::ALT => {
                self.show_folders(true)
            }
            (KeyCode::Char(digit @ '0'..='9'), mods)
                if mods == KeyModifiers::CONTROL | KeyModifiers::SHIFT =>
            {
                let slot = digit as usize - '0' as usize;
                Folders::set(slot, Some(self.panels[self.active].folder_location())).map(|_| {
                    self.status = i18n::format("Saved folder shortcut {0}", &[&slot]);
                })
            }
            (KeyCode::Char(digit @ '0'..='9'), KeyModifiers::CONTROL) => {
                let slot = digit as usize - '0' as usize;
                Folders::slot(slot).map(|value| {
                    if let Some(loc) = value {
                        if self.console.editing() || self.console.visible {
                            self.insert_folder_path(&loc);
                        } else {
                            self.goto_folder(self.active, loc);
                        }
                    } else {
                        self.status = i18n::format("Folder shortcut {0} is empty", &[&slot]);
                    }
                })
            }
            _ => return false,
        };
        self.navigation_result(result);
        true
    }

    fn insert_folder_path(&mut self, loc: &Location) {
        if loc.member.is_none() {
            let result = self
                .console
                .insert_paths(std::iter::once(loc.path.as_os_str()));
            self.navigation_result(result);
        } else {
            self.status = i18n::tr("This location has no text path for the command line").into();
        }
    }

    pub(crate) fn goto_folder(&mut self, side: usize, location: Location) {
        self.console.visible = false;
        if side != self.active {
            self.quick_view
                .set_mode(crate::quick_view::ViewMode::Hidden);
        }
        if self.panels[side].folder_parts() == location.parts() {
            self.status.clear();
            return;
        }
        let label = location.label();
        let load = self.panels[side].folder_loader(location);
        self.open(move |cancel| {
            load(cancel)
                .map(|panel| Opened::Folder(side, Some(Box::new(panel))))
                .map_err(|e| io::Error::new(e.kind(), i18n::format("{0}: {1}", &[&label, &e])))
        });
    }

    pub(crate) fn folder_menu_key(&mut self, key: KeyEvent) -> io::Result<()> {
        let mut menu = self.folder_menu.take().expect("folder menu is open");
        let row = menu.row();
        match key.code {
            KeyCode::Esc | KeyCode::F(10) => return Ok(()),
            _ if control_c(key) => return Ok(()),
            KeyCode::Enter => {
                if let Some(loc) = menu.location().cloned() {
                    if !menu.shortcuts && key.modifiers == KeyModifiers::CONTROL {
                        self.insert_folder_path(&loc);
                        return Ok(());
                    }
                    let passive = !menu.shortcuts
                        && key
                            .modifiers
                            .contains(KeyModifiers::CONTROL | KeyModifiers::SHIFT);
                    self.goto_folder(self.active ^ usize::from(passive), loc);
                    return Ok(());
                }
            }
            KeyCode::Insert | KeyCode::F(2) if menu.shortcuts => {
                menu.data = Folders::set(row, Some(self.panels[self.active].folder_location()))?;
            }
            KeyCode::Delete if menu.shortcuts => {
                menu.data = Folders::set(row, None)?;
            }
            KeyCode::Insert | KeyCode::Delete => {
                if let (Some(entry), Some(change)) =
                    (menu.data.history.get(row), crate::history::Change::key(key))
                {
                    menu.data = Folders::change(|f| {
                        f.history
                            .iter()
                            .position(|e| e == entry)
                            .is_some_and(|i| change.apply(&mut f.history, i))
                    })?;
                    menu.select(row);
                }
            }
            KeyCode::F(4) if menu.shortcuts => {
                let input = menu
                    .location()
                    .filter(|loc| loc.member.is_none())
                    .and_then(|loc| loc.path.to_str())
                    .unwrap_or_default()
                    .to_owned();
                self.dialog = Some(Dialog::Name {
                    action: NamedAction::Shortcut(row),
                    input,
                });
                return Ok(());
            }
            KeyCode::Char(d @ '0'..='9') if menu.shortcuts => {
                menu.select(d as usize - '0' as usize);
            }
            KeyCode::Up => menu.select(row.saturating_sub(1)),
            KeyCode::Down => menu.select(row + 1),
            KeyCode::PageUp => menu.select(row.saturating_sub(usize::from(menu.area.height))),
            KeyCode::PageDown => menu.select(row + usize::from(menu.area.height)),
            KeyCode::Home => menu.select(0),
            KeyCode::End => menu.select(menu.len()),
            _ => {}
        }
        self.folder_menu = Some(menu);
        Ok(())
    }

    pub(crate) fn edit_folder_shortcut(&mut self, slot: usize, text: &str) -> io::Result<()> {
        let path = Path::new(text);
        if !path.is_absolute() {
            return Err(io::Error::other(i18n::tr("Enter an absolute folder path")));
        }
        if !std::fs::metadata(path)?.is_dir() {
            return Err(io::Error::other(i18n::tr("Enter an absolute folder path")));
        }
        Folders::set(slot, Some(Location::new(path, None)))?;
        self.show_folders(true)?;
        if let Some(menu) = &mut self.folder_menu {
            menu.select(slot);
        }
        Ok(())
    }
}
