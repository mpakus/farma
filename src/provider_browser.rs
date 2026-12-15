//! A provider owns input until its panel or viewer is closed.
use crate::{
    App, KeyEvent, Opened, Viewer, ViewerFile, classic, control_c,
    folders::Location,
    i18n,
    plugins::{PanelItem, PanelProvider, SEARCH_ID},
};
use crossterm::event::{KeyCode, KeyModifiers};
use ratatui::{
    Frame,
    layout::{Position, Rect},
    widgets::{Block, BorderType, Clear, List, ListState, Paragraph},
};
use std::path::Path;

#[derive(Clone, Default)]
pub(crate) struct Level {
    id: String,
    name: String,
    cursor: usize,
}

pub(crate) struct Browser {
    provider: PanelProvider,
    levels: Vec<Level>,
    entries: Vec<PanelItem>,
    processes: Vec<PanelItem>,
    filter: String,
    cursor: ListState,
    listing: Rect,
    viewer: Option<Viewer>,
    sftp: Option<crate::sftp::Workspace>,
    marked: std::collections::HashSet<usize>,
    pub(crate) local_focus: bool,
    safe: Option<crate::safe::Prompt>,
}

impl Browser {
    fn new(provider: PanelProvider) -> Self {
        Self {
            sftp: provider.is_sftp().then(crate::sftp::Workspace::default),
            safe: None,
            marked: std::collections::HashSet::new(),
            local_focus: false,
            provider,
            levels: Vec::new(),
            entries: Vec::new(),
            processes: Vec::new(),
            filter: String::new(),
            cursor: ListState::default(),
            listing: Rect::default(),
            viewer: None,
        }
    }

    pub(crate) fn draw(&mut self, frame: &mut Frame, area: Rect, keys: &classic::KeyBar) {
        if let Some(viewer) = &mut self.viewer {
            viewer.draw(frame, keys);
            return;
        }
        let mut title = self.provider.name.clone();
        if !self.filter.is_empty() {
            title.push_str(" / ");
            title.push_str(&self.filter);
        }
        if let Some(level) = self.levels.last().filter(|l| !l.name.is_empty()) {
            title.push_str(" / ");
            title.push_str(&level.name);
        }
        let box_ = Block::bordered()
            .border_type(BorderType::Double)
            .style(classic::PANEL)
            .title(title);
        self.listing = box_.inner(area);
        frame.render_widget(Clear, area);
        frame.render_widget(box_, area);
        let items = self.entries.iter().enumerate().map(|(index, e)| {
            if self.marked.contains(&index) {
                format!("✓ {}", e.name)
            } else if e.directory {
                format!("{}/", e.name)
            } else {
                e.name.clone()
            }
        });
        frame.render_stateful_widget(
            List::new(items)
                .style(classic::PANEL)
                .highlight_style(if self.local_focus {
                    classic::PANEL
                } else {
                    classic::SELECT
                }),
            self.listing,
            &mut self.cursor,
        );
        let footer = frame.area().rows().next_back().unwrap_or_default();
        frame.render_widget(Clear, footer);
        frame.render_widget(
            Paragraph::new(if self.provider.is_process_inspector() {
                i18n::tr("Type to filter  F3 View  F5 Refresh  Esc Close")
            } else if self.sftp.is_some() && self.levels.len() == 1 {
                i18n::tr("Enter Connect  F4 Save password  F8 Forget password  Esc Close")
            } else if self.local_focus {
                i18n::tr("F5 Upload  Ins Mark  Tab SFTP  Esc Back")
            } else if self.sftp.is_some() {
                i18n::tr("F5 Download  Tab Local files  Ins Mark  F3 View  Ctrl+R Reload  Ctrl+PageUp Parent  Esc Close")
            } else {
                i18n::tr("Enter Open  F3 View  Ctrl+PageUp Parent  Esc Close")
            })
            .style(classic::SELECT),
            footer,
        );
        if let Some(prompt) = &self.safe {
            let area =
                crate::dialog_ui::surface(frame, "Farma Safe", 62, 8, crate::dialog_ui::NORMAL);
            frame.render_widget(
                Paragraph::new(format!("{}\n{}", prompt.label(), prompt.masked()))
                    .wrap(ratatui::widgets::Wrap { trim: false })
                    .style(crate::dialog_ui::NORMAL),
                area,
            );
        }
    }

    pub(crate) fn click(&mut self, point: Position) {
        if !self.local_focus
            && self.safe.is_none()
            && self.viewer.is_none()
            && self.listing.contains(point)
        {
            self.select(self.cursor.offset() + usize::from(point.y - self.listing.y));
        }
    }

    fn select(&mut self, index: usize) {
        self.cursor
            .select((!self.entries.is_empty()).then(|| index.min(self.entries.len() - 1)));
    }

    pub(crate) fn enter(&mut self, levels: Vec<Level>, entries: Vec<PanelItem>) {
        if self.provider.is_process_inspector() {
            self.processes = entries;
            self.filter_processes();
            return;
        }
        let mut levels = levels;
        if self.sftp.is_some() && levels.len() == 2 {
            levels[1].id = ".".into();
        }
        self.marked.clear();
        self.entries = entries;
        let cursor = levels.last().map_or(0, |level| level.cursor);
        self.levels = levels;
        self.cursor = ListState::default();
        self.select(cursor);
    }

    fn filter_processes(&mut self) {
        let previous = self.cursor.selected().and_then(|i| self.entries.get(i));
        let query = self.filter.to_lowercase();
        let entries: Vec<_> = self
            .processes
            .iter()
            .filter(|entry| query.is_empty() || entry.name.to_lowercase().contains(&query))
            .cloned()
            .collect();
        let cursor = previous.and_then(|p| entries.iter().position(|e| e.id == p.id));
        self.entries = entries;
        self.cursor = ListState::default();
        self.select(cursor.unwrap_or_default());
    }

    pub(crate) fn clear_marks(&mut self) {
        self.marked.clear();
    }

    pub(crate) fn show_viewer(&mut self, file: ViewerFile) {
        self.viewer = Some(Viewer::new(file));
    }

    pub(crate) fn paste(&mut self, text: &str) {
        if let Some(prompt) = &mut self.safe {
            prompt.paste(text);
        } else if let Some(viewer) = &mut self.viewer {
            viewer.paste(text);
        }
    }
}

impl App {
    pub(crate) fn plugin_click(&mut self, point: Position) -> bool {
        if let Some(browser) = &mut self.provider_browser {
            if self.dialog.is_some() {
                return false;
            }
            if self.job.is_none() {
                browser.click(point);
            }
        } else if let Some(menu) = &mut self.plugins {
            menu.click(point);
        } else {
            return false;
        }
        true
    }

    pub(crate) fn open_plugin(&mut self, index: usize) {
        let Some(mut provider) = self.quick_view.panel_provider(index) else {
            if let Some(info) = self
                .quick_view
                .plugin_list()
                .get(index)
                .filter(|p| p.role == "panel.list" && p.source == "Farma")
            {
                self.plugins = None;
                match info.id.as_str() {
                    crate::panels::compare::recursive::ID => {
                        self.start_comparison(crate::panels::compare::Mode::Recursive {
                            selected: false,
                            depth: None,
                        });
                    }
                    crate::batch::ID => self.batch_rename(),
                    crate::working_sets::ID => self.show_sets(),
                    _ => {}
                }
            }
            return;
        };
        self.plugins = None;
        if let Err(error) = provider.bind_inbox(self.panels[self.active].local_directory()) {
            self.status = error.to_string();
            return;
        }
        if provider.id == SEARCH_ID {
            self.open_search_results_panel();
        } else {
            self.provider_browser = Some(Browser::new(provider));
            self.load_provider_dir(vec![Level::default()]);
        }
    }

    fn load_provider_dir(&mut self, levels: Vec<Level>) {
        self.provider_list(levels, None);
    }

    fn provider_list(&mut self, levels: Vec<Level>, master: Option<crate::safe::Secret>) {
        let browser = self.provider_browser.as_ref().expect("active provider");
        let provider = browser.provider.clone();
        let sftp = browser.sftp.clone();
        self.status.clear();
        self.open(move |cancel| {
            let id = &levels.last().expect("root level").id;
            let entries = if let Some(workspace) = sftp {
                workspace.list(id, master, cancel)?
            } else {
                provider.list(id, cancel)?
            };
            Ok(Opened::ProviderDirectory(levels, entries))
        });
    }

    pub(crate) fn provider_key(&mut self, key: KeyEvent) {
        if self.dialog.is_some() {
            self.dialog_key(if control_c(key) || key.code == KeyCode::F(10) {
                KeyCode::Esc.into()
            } else {
                key
            });
            return;
        }
        if self.job.is_some() {
            if key.code == KeyCode::Esc || control_c(key) {
                self.cancel_job();
            }
            return;
        }
        if let Some(opening) = &self.opening {
            if key.code == KeyCode::Esc || control_c(key) {
                opening
                    .cancel
                    .store(true, std::sync::atomic::Ordering::Relaxed);
            }
            return;
        }
        let browser = self.provider_browser.as_mut().expect("active provider");
        if let Some(viewer) = &mut browser.viewer {
            let key = if key.code == KeyCode::F(10) || control_c(key) {
                KeyCode::Esc.into()
            } else {
                key
            };
            if !viewer.key(key) {
                browser.viewer = None;
            }
            return;
        }
        if browser.sftp.is_some() && browser.levels.len() == 1 && self.safe_key(key) {
            return;
        }
        let browser = self.provider_browser.as_mut().expect("active provider");
        if browser.sftp.is_some() && browser.levels.len() > 1 && self.sftp_key(key) {
            return;
        }
        let browser = self.provider_browser.as_mut().expect("active provider");
        if browser.provider.is_process_inspector() {
            match key.code {
                KeyCode::F(5) => return self.load_provider_dir(vec![Level::default()]),
                KeyCode::Char(c)
                    if key.modifiers.difference(KeyModifiers::SHIFT).is_empty()
                        && !c.is_control()
                        && browser.filter.len() < 256 =>
                {
                    browser.filter.push(c);
                }
                KeyCode::Backspace | KeyCode::Delete => {
                    browser.filter.pop();
                }
                KeyCode::Esc if !browser.filter.is_empty() => browser.filter.clear(),
                _ => return self.navigate_provider(key),
            }
            self.status.clear();
            browser.filter_processes();
            return;
        }
        self.navigate_provider(key);
    }

    fn sftp_key(&mut self, key: KeyEvent) -> bool {
        use crate::{Dialog, Operation, copy::TransferSources};
        let browser = self.provider_browser.as_mut().expect("active provider");
        if browser.local_focus {
            return self.upload_key(key);
        }
        let workspace = browser.sftp.as_ref().expect("SFTP workspace");
        match (key.code, key.modifiers) {
            (KeyCode::Tab, KeyModifiers::NONE) => {
                let side = self.active ^ 1;
                if self.panels[side].local_directory().is_none() || self.temp_panels[side].is_some()
                {
                    self.status = i18n::tr("Select regular local files to upload.").into();
                } else if !workspace.connected() {
                    self.status = crate::sftp::disconnected().to_string();
                } else {
                    self.controls.hidden = None;
                    self.console.visible = false;
                    self.status.clear();
                    browser.local_focus = true;
                }
            }
            (KeyCode::Insert | KeyCode::Char(' '), KeyModifiers::NONE) => {
                if let Some(i) = browser.cursor.selected() {
                    if !browser.entries[i].directory && !browser.marked.insert(i) {
                        browser.marked.remove(&i);
                    }
                    if key.code == KeyCode::Insert {
                        browser.select(i + 1);
                    }
                }
            }
            (KeyCode::Char('r') | KeyCode::PageUp, KeyModifiers::CONTROL) => {
                if !workspace.connected() {
                    let root = browser.levels[..1].to_vec();
                    self.load_provider_dir(root);
                } else if key.code == KeyCode::PageUp {
                    return false;
                } else {
                    let mut levels = browser.levels.clone();
                    levels.last_mut().unwrap().cursor =
                        browser.cursor.selected().unwrap_or_default();
                    self.load_provider_dir(levels);
                }
            }
            (KeyCode::F(5), KeyModifiers::NONE) => {
                let side = self.active ^ 1;
                let Some(destination) = self.panels[side]
                    .local_directory()
                    .filter(|_| self.temp_panels[side].is_none())
                else {
                    self.status = i18n::tr("Choose a local destination folder.").into();
                    return true;
                };
                let files: Vec<_> = browser
                    .entries
                    .iter()
                    .enumerate()
                    .filter(|(index, item)| {
                        !item.directory
                            && if browser.marked.is_empty() {
                                Some(*index) == browser.cursor.selected()
                            } else {
                                browser.marked.contains(index)
                            }
                    })
                    .map(|(_, entry)| entry.clone())
                    .collect();
                if files.is_empty() {
                    self.status = i18n::tr("Select a regular file to download.").into();
                } else if !workspace.connected() {
                    self.status = crate::sftp::disconnected().to_string();
                } else {
                    self.status.clear();
                    self.dialog_state = crate::dialog_ui::State::default();
                    self.dialog = Some(Dialog::Transfer {
                        operation: Operation::Copy,
                        sources: TransferSources::Sftp(workspace.clone(), files),
                        destination: destination.to_owned(),
                        draft: None,
                    });
                }
            }
            _ => return false,
        }
        true
    }

    fn upload_key(&mut self, key: KeyEvent) -> bool {
        let browser = self.provider_browser.as_mut().expect("SFTP browser");
        let panel = &mut self.panels[self.active ^ 1];
        match key.code {
            KeyCode::Tab | KeyCode::Esc | KeyCode::F(10 | 11) => browser.local_focus = false,
            _ if control_c(key) => browser.local_focus = false,
            _ if !key.modifiers.is_empty() => (),
            KeyCode::Home => panel.home(),
            KeyCode::End => panel.end(),
            KeyCode::Up => panel.up(),
            KeyCode::Down => panel.down(),
            KeyCode::PageUp => panel.page_up(),
            KeyCode::PageDown => panel.page_down(),
            KeyCode::Char(' ') => panel.mark(),
            KeyCode::Insert => {
                panel.mark();
                panel.down();
            }
            KeyCode::F(5) => {
                let session = browser.sftp.clone().expect("SFTP workspace");
                let profile = browser.levels[1].name.clone();
                let folder = browser.levels.last().unwrap().id.clone();
                let paths = panel.listed_sources().collect();
                self.status.clear();
                self.open(move |cancel| {
                    crate::sftp::Upload::prepare(session, profile, folder, paths, cancel)
                        .map(Opened::Upload)
                });
            }
            _ => (),
        }
        true
    }

    pub(crate) fn refresh_sftp(&mut self) {
        if let Some(browser) = &self.provider_browser
            && browser
                .sftp
                .as_ref()
                .is_some_and(crate::sftp::Workspace::connected)
        {
            let mut levels = browser.levels.clone();
            levels.last_mut().unwrap().cursor = browser.cursor.selected().unwrap_or_default();
            self.load_provider_dir(levels);
        }
    }

    fn safe_key(&mut self, key: KeyEvent) -> bool {
        use crate::safe::{Mode, Prompt, Task};
        let browser = self.provider_browser.as_mut().expect("active provider");
        let index = browser.cursor.selected().unwrap_or_default();
        let Some(item) = browser.entries.get(index) else {
            return false;
        };
        let name = item.name.clone();
        if let Some(prompt) = &mut browser.safe {
            if key.code == KeyCode::Esc || control_c(key) {
                browser.safe = None;
                return true;
            }
            let task = prompt.key(key);
            if matches!(task, Ok(None)) {
                return true;
            }
            browser.safe = None;
            match task {
                Ok(Some(Task::Unlock(master))) => {
                    let mut levels = browser.levels.clone();
                    levels[0].cursor = index;
                    levels.push(Level {
                        id: name.clone(),
                        name,
                        cursor: 0,
                    });
                    self.provider_list(levels, Some(master));
                }
                Ok(Some(task)) => {
                    self.open(move |cancel| {
                        task.change("sftp", &name, cancel)?;
                        Ok(Opened::SafeChanged)
                    });
                }
                Err(e) => self.status = e.to_string(),
                Ok(None) => unreachable!(),
            }
            return true;
        }
        let mode = match key.code {
            KeyCode::F(4) => Mode::Set,
            KeyCode::F(8) => Mode::Remove,
            KeyCode::Enter => match crate::safe::contains(&name) {
                Ok(true) => Mode::Unlock,
                Ok(false) => return false,
                Err(e) => {
                    self.status = e.to_string();
                    return true;
                }
            },
            _ => return false,
        };
        self.status.clear();
        browser.safe = Some(Prompt::new(mode));
        true
    }

    fn navigate_provider(&mut self, key: KeyEvent) {
        let browser = self.provider_browser.as_mut().expect("active provider");
        let index = browser.cursor.selected().unwrap_or(0);
        let page = usize::from(browser.listing.height.max(1));
        match key.code {
            KeyCode::Esc | KeyCode::F(10 | 11) => self.provider_browser = None,
            _ if control_c(key) => self.provider_browser = None,
            KeyCode::Up => browser.select(index.saturating_sub(1)),
            KeyCode::Down => browser.select(index + 1),
            KeyCode::PageUp if key.modifiers == KeyModifiers::CONTROL => {
                if browser.levels.len() > 1 {
                    let mut levels = browser.levels.clone();
                    levels.pop();
                    self.load_provider_dir(levels);
                }
            }
            KeyCode::PageUp => browser.select(index.saturating_sub(page)),
            KeyCode::PageDown => browser.select(index + page),
            KeyCode::Home => browser.select(0),
            KeyCode::End => browser.select(usize::MAX),
            KeyCode::Enter | KeyCode::F(3) => {
                let Some(item) = browser.entries.get(index).cloned() else {
                    return;
                };
                if item.directory && key.code == KeyCode::Enter {
                    if browser.levels.len() < 128 {
                        let mut levels = browser.levels.clone();
                        levels.last_mut().expect("root level").cursor = index;
                        levels.push(Level {
                            id: item.id,
                            name: item.name,
                            cursor: 0,
                        });
                        self.load_provider_dir(levels);
                    }
                } else if !item.directory {
                    let provider = browser.provider.clone();
                    let sftp = browser.sftp.clone();
                    self.status.clear();
                    self.open(move |cancel| {
                        let file = if let Some(workspace) = sftp {
                            workspace.read(&item.id, cancel)?
                        } else {
                            provider.read(&item.id, cancel)?
                        };
                        let label =
                            Location::new(Path::new(&provider.name), Some(Path::new(&item.name)));
                        Ok(Opened::ProviderView(ViewerFile::from_file(file, label)?))
                    });
                }
            }
            _ => {}
        }
    }
}
