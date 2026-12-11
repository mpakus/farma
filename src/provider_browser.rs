//! A read-only provider owns input until its panel or viewer is closed.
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
    cursor: ListState,
    listing: Rect,
    viewer: Option<Viewer>,
}

impl Browser {
    fn new(provider: PanelProvider) -> Self {
        Self {
            provider,
            levels: Vec::new(),
            entries: Vec::new(),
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
        let items = self.entries.iter().map(|e| {
            if e.directory {
                format!("{}/", e.name)
            } else {
                e.name.clone()
            }
        });
        frame.render_stateful_widget(
            List::new(items)
                .style(classic::PANEL)
                .highlight_style(classic::SELECT),
            self.listing,
            &mut self.cursor,
        );
        let footer = frame.area().rows().next_back().unwrap_or_default();
        frame.render_widget(
            Paragraph::new(i18n::tr(
                "Enter Open  F3 View  Ctrl+PageUp Parent  Esc Close",
            ))
            .style(classic::SELECT),
            footer,
        );
    }

    pub(crate) fn click(&mut self, point: Position) {
        if self.viewer.is_none() && self.listing.contains(point) {
            self.select(self.cursor.offset() + usize::from(point.y - self.listing.y));
        }
    }

    fn select(&mut self, index: usize) {
        self.cursor
            .select((!self.entries.is_empty()).then(|| index.min(self.entries.len() - 1)));
    }

    pub(crate) fn enter(&mut self, levels: Vec<Level>, entries: Vec<PanelItem>) {
        self.entries = entries;
        let cursor = levels.last().map_or(0, |level| level.cursor);
        self.levels = levels;
        self.cursor = ListState::default();
        self.select(cursor);
    }

    pub(crate) fn show_viewer(&mut self, file: ViewerFile) {
        self.viewer = Some(Viewer::new(file));
    }

    pub(crate) fn paste(&mut self, text: &str) {
        if let Some(viewer) = &mut self.viewer {
            viewer.paste(text);
        }
    }
}

impl App {
    pub(crate) fn plugin_click(&mut self, point: Position) -> bool {
        if let Some(browser) = &mut self.provider_browser {
            browser.click(point);
        } else if let Some(menu) = &mut self.plugins {
            menu.click(point);
        } else {
            return false;
        }
        true
    }

    pub(crate) fn open_plugin(&mut self, index: usize) {
        let Some(mut provider) = self.quick_view.panel_provider(index) else {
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
        let provider = self
            .provider_browser
            .as_ref()
            .expect("active provider")
            .provider
            .clone();
        self.status.clear();
        self.open(move |cancel| {
            let entries = provider.list(&levels.last().expect("root level").id, cancel)?;
            Ok(Opened::ProviderDirectory(levels, entries))
        });
    }

    pub(crate) fn provider_key(&mut self, key: KeyEvent) {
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
                    self.status.clear();
                    self.open(move |cancel| {
                        let file = provider.read(&item.id, cancel)?;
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
