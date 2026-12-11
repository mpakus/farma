//! A transient directory tree. Expand one directory at a time, retaining raw paths.
use crate::{
    App, Opened,
    archive::Archive,
    classic,
    folders::Location,
    i18n,
    panels::{Panel, display_path},
};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::Rect,
    text::Line,
    widgets::{Block, BorderType, Paragraph},
};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
};

struct Node {
    path: PathBuf,
    depth: usize,
    expanded: bool,
}

pub(crate) struct Tree {
    archive: Option<Arc<Archive>>,
    rows: Vec<Node>,
    cursor: usize,
    top: usize,
    page_size: usize,
    pub(crate) focused: bool,
}

impl Tree {
    fn new(panel: &Panel) -> Self {
        let (file, member) = panel.folder_parts();
        Self {
            archive: panel.archive(),
            rows: vec![Node {
                path: member.unwrap_or(file).to_owned(),
                depth: 0,
                expanded: false,
            }],
            cursor: 0,
            top: 0,
            page_size: 1,
            focused: true,
        }
    }

    pub(crate) fn insert(&mut self, children: Vec<PathBuf>) {
        let row = &mut self.rows[self.cursor];
        row.expanded = true;
        let depth = row.depth + 1;
        let start = self.cursor + 1;
        self.rows.splice(
            start..start,
            children.into_iter().map(|path| Node {
                path,
                depth,
                expanded: false,
            }),
        );
    }

    fn left(&mut self) {
        let node = &self.rows[self.cursor];
        let depth = node.depth;
        if node.expanded {
            let start = self.cursor + 1;
            let count = self.rows[start..]
                .iter()
                .take_while(|r| r.depth > depth)
                .count();
            self.rows.drain(start..start + count);
            self.rows[self.cursor].expanded = false;
        } else if self.cursor > 0 {
            self.cursor = self.rows[..self.cursor]
                .iter()
                .rposition(|r| r.depth < depth)
                .unwrap_or(0);
        } else if let Some(parent) = node.path.parent() {
            self.rows[0].path = parent.to_owned();
        }
    }

    pub(crate) fn draw(&mut self, frame: &mut Frame, area: Rect) {
        let block = Block::bordered()
            .border_type(BorderType::Double)
            .style(classic::PANEL)
            .title_alignment(ratatui::layout::Alignment::Center)
            .title(format!(" {} ", i18n::tr("Directory tree")));
        let mut body = block.inner(area);
        frame.render_widget(block, area);
        if body.height > 3 {
            let hints = classic::action_hints(
                i18n::tr("←/→ Collapse/expand  Enter Open  Tab Focus"),
                body.width,
            );
            let rows = u16::try_from(hints.height())
                .unwrap_or(1)
                .min(body.height - 2);
            body.height -= rows;
            frame.render_widget(
                Paragraph::new(hints).style(classic::HEADER),
                Rect::new(body.x, body.bottom(), body.width, rows),
            );
        }
        self.page_size = usize::from(body.height).max(1);
        self.top = self
            .top
            .min(self.cursor)
            .max((self.cursor + 1).saturating_sub(self.page_size));
        let lines: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .skip(self.top)
            .take(self.page_size)
            .map(|(i, node)| {
                let label = if i == 0 {
                    if let Some(archive) = &self.archive {
                        format!(
                            "{}!/{}",
                            display_path(archive.path()),
                            display_path(&node.path)
                        )
                    } else {
                        display_path(&node.path)
                    }
                } else {
                    display_path(Path::new(node.path.file_name().unwrap_or_default()))
                };
                let marker = if node.expanded { "−" } else { "+" };
                let indent = " ".repeat((node.depth * 2).min(usize::from(body.width / 2)));
                let line = Line::from(format!("{indent}{marker} {label}"));
                if i == self.cursor && self.focused {
                    line.style(classic::SELECT)
                } else {
                    line
                }
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
    }

    pub(crate) fn click(&mut self, area: Rect, y: u16) {
        self.focused = true;
        if y > area.y && usize::from(y - area.y - 1) < self.page_size {
            self.cursor = (self.top + usize::from(y - area.y - 1)).min(self.rows.len() - 1);
        }
    }
}

fn children(
    path: &Path,
    archive: Option<&Archive>,
    cancel: &AtomicBool,
) -> io::Result<Vec<PathBuf>> {
    if let Some(archive) = archive {
        return Ok(archive
            .list(path)
            .into_iter()
            .filter(|m| m.is_dir)
            .map(|m| path.join(m.name))
            .collect());
    }
    let mut dirs = Vec::new();
    for entry in std::fs::read_dir(path)? {
        if cancel.load(Relaxed) {
            break;
        }
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            dirs.push(entry.path());
        }
    }
    dirs.sort_unstable();
    Ok(dirs)
}

impl App {
    pub(crate) fn toggle_tree(&mut self) {
        if self.tree.take().is_some() {
            return;
        }
        self.quick_view
            .set_mode(crate::quick_view::ViewMode::Hidden);
        self.console.visible = false;
        self.tree = Some(Tree::new(&self.panels[self.active]));
        self.expand_tree();
    }

    fn expand_tree(&mut self) {
        let Some(tree) = &self.tree else { return };
        let path = tree.rows[tree.cursor].path.clone();
        let archive = tree.archive.clone();
        self.open(move |cancel| {
            children(&path, archive.as_deref(), cancel).map(Opened::TreeChildren)
        });
    }

    pub(crate) fn tree_key(&mut self, key: KeyEvent) -> bool {
        let Some(tree) = &mut self.tree else {
            return false;
        };
        if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) {
            tree.focused = !tree.focused;
            return true;
        }
        if !tree.focused {
            return false;
        }
        match key.code {
            KeyCode::Esc => self.tree = None,
            KeyCode::Up => tree.cursor = tree.cursor.saturating_sub(1),
            KeyCode::Down => tree.cursor = (tree.cursor + 1).min(tree.rows.len() - 1),
            KeyCode::Home => tree.cursor = 0,
            KeyCode::End => tree.cursor = tree.rows.len() - 1,
            KeyCode::PageUp => tree.cursor = tree.cursor.saturating_sub(tree.page_size),
            KeyCode::PageDown => {
                tree.cursor = (tree.cursor + tree.page_size).min(tree.rows.len() - 1);
            }
            KeyCode::Left | KeyCode::Backspace => tree.left(),
            KeyCode::Right if tree.rows[tree.cursor].expanded => {
                if tree
                    .rows
                    .get(tree.cursor + 1)
                    .is_some_and(|n| n.depth > tree.rows[tree.cursor].depth)
                {
                    tree.cursor += 1;
                }
            }
            KeyCode::Right => self.expand_tree(),
            KeyCode::Enter => {
                let path = &tree.rows[tree.cursor].path;
                let location = tree.archive.as_ref().map_or_else(
                    || Location::new(path, None),
                    |a| Location::new(a.path(), Some(path)),
                );
                tree.focused = false;
                self.goto_folder(self.active, location);
            }
            KeyCode::F(9) => return false,
            _ => {}
        }
        true
    }
}
