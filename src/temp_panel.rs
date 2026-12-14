//! A temporary panel maps provider rows back to the exact search hits. Paths never round-trip
//! through a display label or an external provider.
pub(crate) mod working_sets;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::{Arc, atomic::AtomicBool};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::{Block, BorderType, Paragraph};

use crate::classic::{FILE, FOLDER, MARK, PANEL, SELECT};
use crate::folders::Location;
use crate::i18n::{self, tr};
use crate::panels::compare::recursive::Tree;
use crate::search_ui::{Action, result_name};
use crate::search_worker::SearchHit;
use crate::{App, Opened, ViewMode, panels::tail, plugins, status_line};
use ratatui::layout::Position;
use ratatui::widgets::Clear;
use unicode_width::UnicodeWidthStr;

pub(crate) struct Differences {
    tree: Arc<Tree>,
    cursor: usize,
    first: usize,
    area: Rect,
}

impl Differences {
    pub(crate) fn new(tree: Arc<Tree>) -> Self {
        Self {
            tree,
            cursor: 0,
            first: 0,
            area: Rect::default(),
        }
    }

    pub(crate) fn draw(&mut self, frame: &mut Frame, area: Rect) {
        let title = i18n::format("Differences · {0}", &[&self.tree.len()]);
        let border = Block::bordered()
            .border_type(BorderType::Double)
            .style(PANEL)
            .title(Line::styled(title, SELECT).centered());
        self.area = border.inner(area);
        frame.render_widget(Clear, area);
        frame.render_widget(border, area);
        let page = usize::from(self.area.height).max(1);
        self.first = self
            .first
            .min(self.cursor)
            .max((self.cursor + 1).saturating_sub(page));
        for (index, rect) in (self.first..self.tree.len()).zip(self.area.rows()) {
            let (kind, path) = self.tree.label(index);
            let width = usize::from(rect.width).saturating_sub(kind.width() + 3);
            let label = i18n::format("{0} · {1}", &[&kind, &tail(&path, width)]);
            let style = if index == self.cursor { SELECT } else { FILE };
            frame.render_widget(Paragraph::new(label).style(style), rect);
        }
        let footer = frame.area().rows().next_back().unwrap_or_default();
        frame.render_widget(
            Paragraph::new(tr("← Left  → Right  Enter Reveal  Esc Close")).style(SELECT),
            footer,
        );
    }

    pub(crate) fn click(&mut self, point: Position) {
        if self.area.contains(point) {
            let index = self.first + usize::from(point.y - self.area.y);
            if index < self.tree.len() {
                self.cursor = index;
            }
        }
    }
}

fn navigate(key: KeyEvent, cursor: &mut usize, last: usize, page: usize) -> bool {
    match (key.code, key.modifiers) {
        (KeyCode::Home, KeyModifiers::NONE) => *cursor = 0,
        (KeyCode::End, KeyModifiers::NONE) => *cursor = last,
        (KeyCode::Up, KeyModifiers::NONE) => *cursor = cursor.saturating_sub(1),
        (KeyCode::Down, KeyModifiers::NONE) => *cursor = (*cursor + 1).min(last),
        (KeyCode::PageUp, KeyModifiers::NONE) => {
            *cursor = cursor.saturating_sub(page);
        }
        (KeyCode::PageDown, KeyModifiers::NONE) => {
            *cursor = (*cursor + page).min(last);
        }
        _ => return false,
    }
    true
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Snapshot {
    root: Location,
    hits: Vec<SearchHit>,
    marked: BTreeSet<usize>,
    selected: usize,
}

impl Snapshot {
    pub(crate) fn new(
        root: Location,
        hits: Vec<SearchHit>,
        marked: BTreeSet<usize>,
        selected: usize,
    ) -> Self {
        Self {
            root,
            hits,
            marked,
            selected,
        }
    }

    fn open(
        self,
        provider: Option<&plugins::PanelProvider>,
        cancel: &AtomicBool,
    ) -> io::Result<Panel> {
        let order = plugins::search_order(provider, &self.hits, cancel)?;
        let cursor = order
            .iter()
            .position(|&id| id == self.selected)
            .unwrap_or_default();
        Ok(Panel {
            snapshot: self,
            saved: None,
            stale: BTreeMap::new(),
            order,
            cursor,
            first: 0,
            page: 1,
        })
    }
}

pub(crate) struct Panel {
    snapshot: Snapshot,
    saved: Option<String>,
    stale: BTreeMap<usize, &'static str>,
    order: Vec<usize>,
    cursor: usize,
    first: usize,
    page: usize,
}

impl Panel {
    pub(crate) fn selected_locations(&self) -> impl Iterator<Item = &Location> {
        self.order.iter().enumerate().filter_map(|(row, &id)| {
            let selected = if self.snapshot.marked.is_empty() {
                row == self.cursor
            } else {
                self.snapshot.marked.contains(&id)
            };
            selected.then(|| &self.snapshot.hits[id].location)
        })
    }

    pub(crate) fn selected_local_path(&self) -> Option<&std::path::Path> {
        let hit = &self.snapshot.hits[*self.order.get(self.cursor)?];
        let (path, member) = hit.location.parts();
        (member.is_none() && hit.check_local().is_ok()).then_some(path)
    }

    pub(crate) fn local_marks(&self) -> Option<Vec<std::path::PathBuf>> {
        self.snapshot
            .marked
            .iter()
            .map(|&id| {
                let hit = &self.snapshot.hits[id];
                let (path, member) = hit.location.parts();
                (member.is_none() && hit.check_local().is_ok()).then(|| path.to_owned())
            })
            .collect()
    }

    pub(crate) fn draw(&mut self, frame: &mut Frame, area: Rect, active: bool) {
        let title = self.saved.as_ref().map_or_else(
            || tr("Temporary panel").to_owned(),
            |name| i18n::format("Working set · {0}", &[name]),
        );
        let border = Block::bordered()
            .border_type(BorderType::Double)
            .style(PANEL)
            .title(Line::styled(title, if active { SELECT } else { PANEL }).centered());
        let inner = border.inner(area);
        frame.render_widget(border, area);
        let [rows, status] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(inner);
        self.page = usize::from(rows.height).max(1);
        self.first = self
            .first
            .min(self.cursor)
            .max((self.cursor + 1).saturating_sub(self.page));
        for (line, &id) in self
            .order
            .iter()
            .skip(self.first)
            .take(rows.height.into())
            .enumerate()
        {
            let hit = &self.snapshot.hits[id];
            let marked = self.snapshot.marked.contains(&id);
            let style = if active && self.first + line == self.cursor {
                SELECT
            } else if marked {
                MARK
            } else if hit.directory {
                FOLDER
            } else {
                FILE
            };
            let name = result_name(&self.snapshot.root, hit);
            let flag = self
                .stale
                .get(&id)
                .map_or_else(String::new, |reason| format!("[{}] ", tr(reason)));
            let name = tail(
                &name,
                usize::from(rows.width.saturating_sub(2)).saturating_sub(flag.width()),
            );
            let text = format!("{} {flag}{name}", if marked { '*' } else { ' ' });
            let row = Rect::new(
                rows.x,
                rows.y + u16::try_from(line).unwrap_or_default(),
                rows.width,
                1,
            );
            frame.render_widget(Paragraph::new(text).style(style), row);
        }
        let counts = i18n::format(
            "{0} results · {1} marked",
            &[&self.order.len(), &self.snapshot.marked.len()],
        );
        frame.render_widget(Paragraph::new(counts).style(MARK), status);
    }

    pub(crate) fn click(&mut self, area: Rect, y: u16) {
        if y > area.y && y < area.bottom().saturating_sub(2) {
            let index = self.first + usize::from(y - area.y - 1);
            if index < self.order.len() {
                self.cursor = index;
            }
        }
    }

    pub(crate) fn mark_range(&mut self, key: KeyCode, selecting: Option<bool>) -> Option<bool> {
        let id = self.order.get(self.cursor)?;
        let mark = selecting.unwrap_or_else(|| !self.snapshot.marked.contains(id));
        let (rows, next) =
            crate::panel_controls::stroke(key, self.cursor, self.order.len() - 1, self.page);
        for id in &self.order[rows] {
            if mark {
                self.snapshot.marked.insert(*id);
            } else {
                self.snapshot.marked.remove(id);
            }
        }
        self.cursor = next;
        Some(mark)
    }

    fn key(&mut self, key: KeyEvent) -> Option<Action> {
        let last = self.order.len().saturating_sub(1);
        if navigate(key, &mut self.cursor, last, self.page) {
            return Some(Action::None);
        }
        let id = self.order.get(self.cursor).copied();
        match (key.code, key.modifiers) {
            (KeyCode::Insert | KeyCode::Char(' '), KeyModifiers::NONE) => {
                if let Some(id) = id {
                    if !self.snapshot.marked.remove(&id) {
                        self.snapshot.marked.insert(id);
                    }
                    if key.code == KeyCode::Insert {
                        self.cursor = (self.cursor + 1).min(last);
                    }
                }
            }
            (KeyCode::F(5), KeyModifiers::NONE) if !self.snapshot.marked.is_empty() => {
                return Some(Action::Copy(
                    self.order
                        .iter()
                        .filter(|id| self.snapshot.marked.contains(id))
                        .map(|&i| self.snapshot.hits[i].clone())
                        .collect(),
                ));
            }
            (code @ (KeyCode::Enter | KeyCode::F(3..=5)), mods)
                if mods.is_empty() || (code == KeyCode::F(5) && mods == KeyModifiers::SHIFT) =>
            {
                return Some(id.map_or(Action::None, |id| {
                    let hit = self.snapshot.hits[id].clone();
                    match code {
                        KeyCode::Enter => Action::Reveal(hit),
                        KeyCode::F(3) => Action::View(hit),
                        KeyCode::F(4) => Action::Edit(hit),
                        _ => Action::Copy(vec![hit]),
                    }
                }));
            }
            _ => return None,
        }
        Some(Action::None)
    }
}

impl App {
    pub(crate) fn difference_key(&mut self, key: KeyEvent) {
        let panel = self.differences.as_mut().expect("difference list");
        let page = usize::from(panel.area.height).max(1);
        self.status.clear();
        if navigate(key, &mut panel.cursor, panel.tree.len() - 1, page) {
            return;
        }
        let requested = match key.code {
            KeyCode::Left => Some(0),
            KeyCode::Right => Some(1),
            KeyCode::Enter => None,
            KeyCode::Esc | KeyCode::F(10 | 11) => {
                self.differences = None;
                return;
            }
            _ if crate::control_c(key) => {
                self.differences = None;
                return;
            }
            _ => return,
        };
        let index = panel.cursor;
        let tree = Arc::clone(&panel.tree);
        let side = match tree.side(index, requested, self.active) {
            Ok(side) => side,
            Err(error) => {
                self.status = error.to_string();
                return;
            }
        };
        let mut target = self.panels[side].local_snapshot();
        self.open(move |cancel| {
            tree.reveal(index, side, &mut target, cancel)?;
            Ok(Opened::SearchPanel(side, Box::new(target)))
        });
    }

    // A successful save replaces the inode atomically. Keep that exact replacement usable
    // from existing results while still refusing a different occupant supplied externally.
    pub(crate) fn with_editor(&mut self, update: impl FnOnce(&mut crate::Editor) -> bool) -> bool {
        let editor = self.editor.as_mut().expect("editor is active");
        let result = update(editor);
        if let (Some(before), Some(after)) = (editor.take_replaced_id(), editor.disk_id()) {
            for panel in &mut self.panels {
                panel.follow_save(editor.path(), before.1, after.1);
            }
            let hits = self
                .temp_panels
                .iter_mut()
                .flatten()
                .flat_map(|p| &mut p.snapshot.hits);
            let dialog_hits = self.find.iter_mut().flat_map(|f| f.ui.hits_mut());
            for hit in hits.chain(dialog_hits) {
                hit.follow_save(editor.path(), before, after);
            }
        }
        result
    }

    pub(crate) fn open_search_results_panel(&mut self) {
        let Some((side, snapshot)) = self
            .find
            .as_ref()
            .and_then(|f| Some((f.panel, f.ui.snapshot()?)))
        else {
            self.search_error(tr("Run Find files to open a results panel."));
            return;
        };
        let provider = self.quick_view.search_provider();
        self.open(move |cancel| {
            Ok(Opened::Temporary(
                side,
                Box::new(snapshot.open(provider.as_ref(), cancel)?),
            ))
        });
    }

    pub(crate) fn mount_results(&mut self, side: usize, panel: Panel) {
        self.tree = None;
        self.quick_view.set_mode(ViewMode::Hidden);
        self.active = side;
        if panel.saved.is_none() {
            self.find = None;
        }
        self.temp_panels[side] = Some(panel);
        self.console.visible = false;
        self.status.clear();
    }

    pub(crate) fn finish_reveal(&mut self, side: usize) {
        if self.differences.take().is_some() {
            self.tree = None;
            self.quick_view.set_mode(ViewMode::Hidden);
            self.console.visible = false;
        } else if self.temp_panels[side].take().is_none() {
            self.find = None;
        }
        self.status.clear();
    }

    pub(crate) fn search_error(&mut self, message: &str) {
        self.status = status_line(message);
        if let Some(find) = self.find.as_mut().filter(|f| f.visible) {
            find.ui.set_error(self.status.clone());
        }
    }

    pub(crate) fn temp_panel_key(&mut self, key: KeyEvent) -> bool {
        use KeyCode::{Char, F};
        let passive = self.temp_panels[self.active ^ 1].is_some();
        let ctrl_alt = KeyModifiers::CONTROL | KeyModifiers::ALT;
        if passive
            && (matches!(
                (key.code, key.modifiers),
                (F(6), KeyModifiers::ALT) | (F(5), KeyModifiers::SHIFT)
            ) || (matches!(key.code, Char('t' | 'q' | 'l'))
                && key.modifiers == KeyModifiers::CONTROL)
                || (key.code == Char('d') && key.modifiers == ctrl_alt))
            && self.temp_panels[self.active].is_none()
        {
            tr("Choose a local destination folder.").clone_into(&mut self.status);
            return true;
        }
        let far_save = key.code == F(2) && key.modifiers == KeyModifiers::ALT | KeyModifiers::SHIFT;
        if far_save
            || (self.temp_panels[self.active].is_some()
                && key.code == F(2)
                && key.modifiers.is_empty())
        {
            self.prompt_working_set();
            return true;
        }
        let Some(panel) = &mut self.temp_panels[self.active] else {
            return false;
        };
        match (key.code, key.modifiers) {
            (KeyCode::Esc, _) if self.job.is_some() => self.cancel_job(),
            (KeyCode::Esc, _) | (KeyCode::PageUp, KeyModifiers::CONTROL) => {
                self.temp_panels[self.active] = None;
                self.status.clear();
            }
            (KeyCode::Tab | KeyCode::BackTab, _) => {
                self.active ^= 1;
                self.status.clear();
            }
            (F(9 | 11), KeyModifiers::NONE) => return false,
            _ if panel.stale_target(key) => {
                self.status = tr("Unavailable result. Unmark it or choose another file.").into();
            }
            (_, _) => {
                if let Some(action) = panel.key(key) {
                    self.status.clear();
                    self.search_action(action);
                } else {
                    tr("This action is unavailable in the temporary panel.")
                        .clone_into(&mut self.status);
                }
            }
        }
        true
    }
}
