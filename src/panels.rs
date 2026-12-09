use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::os::unix::fs::DirEntryExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, List, ListItem};

use crate::archive::{self, Archive};

struct Entry {
    name: OsString,
    kind: EntryKind,
    inode: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EntryKind {
    Parent,
    Directory,
    Symlink,
    Other,
}

pub(crate) struct Panel {
    path: PathBuf,
    mount: Option<Mount>,
    entries: Vec<Entry>,
    marks: HashMap<OsString, u64>,
    cursor: usize,
    top: usize,
    page_size: usize,
}

struct Mount {
    archive: Arc<Archive>,
    previous: Box<Panel>,
}

impl Panel {
    pub(crate) fn new(path: PathBuf) -> io::Result<Self> {
        let path = fs::canonicalize(path)?;
        let entries = read_directory(&path)?;
        Ok(Self::at(path, entries))
    }

    fn at(path: PathBuf, entries: Vec<Entry>) -> Self {
        Self {
            path,
            mount: None,
            entries,
            marks: HashMap::new(),
            cursor: 0,
            top: 0,
            page_size: 1,
        }
    }

    pub(crate) fn local_directory(&self) -> Option<&Path> {
        self.mount.is_none().then_some(&self.path)
    }

    pub(crate) fn last_local_directory(&self) -> &Path {
        self.mount.as_ref().map_or(self.path.as_path(), |mount| {
            mount.previous.last_local_directory()
        })
    }

    pub(crate) fn archive(&self) -> Option<Arc<Archive>> {
        self.mount.as_ref().map(|mount| Arc::clone(&mount.archive))
    }

    pub(crate) fn zip_directory(&self) -> Option<(&Arc<Archive>, &Path)> {
        let mount = self.mount.as_ref()?;
        mount
            .archive
            .is_zip()
            .then_some((&mount.archive, &self.path))
    }

    pub(crate) fn archive_candidate(&self) -> Option<PathBuf> {
        let entry = self.entries.get(self.cursor)?;
        let path = self.path.join(&entry.name);
        (self.mount.is_none() && entry.kind == EntryKind::Other && archive::is_supported(&path))
            .then_some(path)
    }

    pub(crate) fn mount(&mut self, archive: Archive) {
        let archive = Arc::new(archive);
        let entries = archive_entries(&archive, Path::new(""));
        let previous = std::mem::replace(self, Self::at(PathBuf::new(), entries));
        self.mount = Some(Mount {
            archive,
            previous: Box::new(previous),
        });
    }

    pub(crate) fn replace_archive(&mut self, archive: &Arc<Archive>) {
        let Some(mount) = &mut self.mount else {
            return;
        };
        if mount.archive.path() != archive.path() {
            return;
        }
        while !archive.contains_directory(&self.path) {
            self.path.pop();
        }
        let cursor_name = self.entries.get(self.cursor).map(|entry| &entry.name);
        let entries = archive_entries(archive, &self.path);
        self.cursor = entries
            .iter()
            .position(|entry| Some(&entry.name) == cursor_name)
            .unwrap_or_else(|| self.cursor.min(entries.len().saturating_sub(1)));
        self.entries = entries;
        self.marks.clear();
        mount.archive = Arc::clone(archive);
    }

    pub(crate) fn file_to_view(&self) -> Option<PathBuf> {
        let entry = self.entries.get(self.cursor)?;
        matches!(entry.kind, EntryKind::Other | EntryKind::Symlink)
            .then(|| self.path.join(&entry.name))
    }

    pub(crate) fn enter(&mut self) -> io::Result<()> {
        let Some(entry) = self.entries.get(self.cursor) else {
            return Ok(());
        };
        let target = self.path.join(&entry.name);
        match entry.kind {
            EntryKind::Parent => self.parent(),
            EntryKind::Directory => self.change_directory(target),
            EntryKind::Symlink if fs::metadata(&target)?.is_dir() => self.change_directory(target),
            EntryKind::Symlink | EntryKind::Other => Ok(()),
        }
    }

    pub(crate) fn parent(&mut self) -> io::Result<()> {
        if self.path.as_os_str().is_empty()
            && let Some(mount) = self.mount.take()
        {
            *self = *mount.previous;
            return self.refresh();
        }
        let Some(parent) = self.path.parent() else {
            return Ok(());
        };
        let child = self.path.file_name().map(OsStr::to_os_string);
        self.change_directory(parent.to_path_buf())?;
        if let Some(index) = self
            .entries
            .iter()
            .position(|entry| Some(&entry.name) == child.as_ref())
        {
            self.cursor = index;
        }
        Ok(())
    }

    fn change_directory(&mut self, path: PathBuf) -> io::Result<()> {
        let entries = if let Some(mount) = &self.mount {
            archive_entries(&mount.archive, &path)
        } else {
            read_directory(&path)?
        };
        self.path = path;
        self.entries = entries;
        self.cursor = 0;
        self.top = 0;
        self.marks.clear();
        Ok(())
    }

    pub(crate) fn refresh(&mut self) -> io::Result<()> {
        if self.mount.is_some() {
            return Ok(());
        }
        let entries = read_directory(&self.path)?;
        let cursor_name = self.entries.get(self.cursor).map(|entry| &entry.name);
        self.cursor = entries
            .iter()
            .position(|entry| Some(&entry.name) == cursor_name)
            .unwrap_or_else(|| self.cursor.min(entries.len().saturating_sub(1)));

        if !self.marks.is_empty() {
            self.marks = entries
                .iter()
                .filter(|entry| self.is_marked(entry))
                .map(|entry| (entry.name.clone(), entry.inode))
                .collect();
        }
        self.entries = entries;
        Ok(())
    }

    pub(crate) fn up(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub(crate) fn down(&mut self) {
        self.cursor = (self.cursor + 1).min(self.last_row());
    }

    pub(crate) fn home(&mut self) {
        self.cursor = 0;
    }

    pub(crate) fn end(&mut self) {
        self.cursor = self.last_row();
    }

    pub(crate) fn page_up(&mut self) {
        self.cursor = self.cursor.saturating_sub(self.page_size);
    }

    pub(crate) fn page_down(&mut self) {
        self.cursor = (self.cursor + self.page_size).min(self.last_row());
    }

    fn last_row(&self) -> usize {
        self.entries.len().saturating_sub(1)
    }

    pub(crate) fn mark(&mut self) {
        if let Some(entry) = self.entries.get(self.cursor)
            && entry.kind != EntryKind::Parent
            && self.marks.remove(&entry.name).is_none()
        {
            self.marks.insert(entry.name.clone(), entry.inode);
        }
    }

    fn is_marked(&self, entry: &Entry) -> bool {
        self.marks.get(&entry.name) == Some(&entry.inode)
    }

    pub(crate) fn sources(&self) -> Vec<PathBuf> {
        if self.marks.is_empty() {
            return self
                .entries
                .get(self.cursor)
                .filter(|entry| entry.kind != EntryKind::Parent)
                .map(|entry| vec![self.path.join(&entry.name)])
                .unwrap_or_default();
        }
        self.entries
            .iter()
            .filter(|entry| self.is_marked(entry))
            .map(|entry| self.path.join(&entry.name))
            .collect()
    }

    pub(crate) fn draw(&mut self, frame: &mut Frame<'_>, area: Rect, active: bool) {
        let title_style = if active {
            Style::default().fg(Color::Cyan)
        } else {
            Style::default().fg(Color::Gray)
        };
        let title = if let Some(mount) = &self.mount {
            format!(
                " {}!/{path} [{mode}] ",
                display_path(mount.archive.path()),
                path = display_path(&self.path),
                mode = if mount.archive.is_zip() {
                    "ZIP"
                } else {
                    "read-only"
                }
            )
        } else {
            format!(" {} ", display_path(&self.path))
        };
        // Plain borders avoid switching the terminal foreground color on every row.
        let block = Block::bordered().title(Line::styled(title, title_style));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if inner.is_empty() {
            return;
        }

        self.page_size = usize::from(inner.height);
        self.top = self
            .top
            .min(self.entries.len().saturating_sub(self.page_size));
        if self.cursor < self.top {
            self.top = self.cursor;
        } else if self.cursor - self.top >= self.page_size {
            self.top = self.cursor + 1 - self.page_size;
        }

        let items = self
            .entries
            .iter()
            .enumerate()
            .skip(self.top)
            .take(self.page_size)
            .map(|(index, entry)| self.row(index, entry, active));
        frame.render_widget(List::new(items), inner);
    }

    fn row(&self, index: usize, entry: &Entry, active: bool) -> ListItem<'static> {
        let marked = self.is_marked(entry);
        let color = match entry.kind {
            _ if marked => Color::Yellow,
            EntryKind::Directory | EntryKind::Parent => Color::Cyan,
            EntryKind::Symlink => Color::LightMagenta,
            EntryKind::Other => Color::Reset,
        };
        let mut style = Style::default().fg(color);
        let on_cursor = index == self.cursor;
        if on_cursor {
            style = style.add_modifier(if active {
                Modifier::REVERSED
            } else {
                Modifier::UNDERLINED
            });
        }
        let cursor = if on_cursor && active { '>' } else { ' ' };
        let mark = if marked { '*' } else { ' ' };
        let suffix = if entry.kind == EntryKind::Directory {
            "/"
        } else {
            ""
        };
        let name = display_name(&entry.name);
        ListItem::new(format!("{cursor}{mark} {name}{suffix}")).style(style)
    }
}

fn read_directory(path: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let kind = if file_type.is_dir() {
            EntryKind::Directory
        } else if file_type.is_symlink() {
            EntryKind::Symlink
        } else {
            EntryKind::Other
        };
        entries.push(Entry {
            name: entry.file_name(),
            kind,
            inode: entry.ino(),
        });
    }
    sort_entries(&mut entries);
    if path.parent().is_some() {
        entries.insert(0, parent_entry());
    }
    Ok(entries)
}

fn archive_entries(archive: &Archive, path: &Path) -> Vec<Entry> {
    let mut entries: Vec<_> = archive
        .list(path)
        .into_iter()
        .map(|member| Entry {
            name: member.name,
            kind: if member.is_dir {
                EntryKind::Directory
            } else {
                EntryKind::Other
            },
            inode: 0,
        })
        .collect();
    sort_entries(&mut entries);
    entries.insert(0, parent_entry());
    entries
}

fn sort_entries(entries: &mut [Entry]) {
    entries.sort_unstable_by(|left, right| {
        let left_is_directory = left.kind == EntryKind::Directory;
        let right_is_directory = right.kind == EntryKind::Directory;
        right_is_directory
            .cmp(&left_is_directory)
            .then_with(|| left.name.cmp(&right.name))
    });
}

fn parent_entry() -> Entry {
    Entry {
        name: OsString::from(".."),
        kind: EntryKind::Parent,
        inode: 0,
    }
}

pub(crate) fn display_path(path: &Path) -> String {
    display_name(path.as_os_str())
}

fn display_name(name: &OsStr) -> String {
    let mut displayed = String::new();
    for chunk in name.as_encoded_bytes().utf8_chunks() {
        for character in chunk.valid().chars() {
            match character {
                '\\' => displayed.push_str("\\\\"),
                '\u{061c}'
                | '\u{200e}'
                | '\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}' => {
                    displayed.extend(character.escape_unicode());
                }
                character if character.is_control() => displayed.extend(character.escape_debug()),
                character => displayed.push(character),
            }
        }
        for byte in chunk.invalid() {
            let _ = write!(displayed, "\\x{byte:02x}");
        }
    }
    displayed
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt;

    #[test]
    fn marked_entries_override_the_cursor_and_survive_refresh() {
        let directory = tempfile::tempdir().unwrap();
        let marked = directory.path().join("mark");
        let other = directory.path().join("other");
        fs::write(&marked, []).unwrap();
        fs::write(&other, []).unwrap();

        let mut panel = Panel::new(directory.path().to_path_buf()).unwrap();
        panel.mark();
        assert!(panel.sources().is_empty());
        panel.down();
        panel.mark();
        panel.down();
        assert_eq!(panel.sources(), [panel.path.join("mark")]);

        fs::write(directory.path().join("earlier"), []).unwrap();
        panel.refresh().unwrap();
        assert_eq!(panel.sources(), [panel.path.join("mark")]);
        assert_eq!(panel.entries[panel.cursor].name, "other");

        fs::rename(&marked, directory.path().join("renamed")).unwrap();
        fs::write(&marked, []).unwrap();
        panel.refresh().unwrap();
        assert_eq!(panel.sources(), [panel.path.join("other")]);
    }

    #[test]
    fn entering_and_leaving_a_directory_restores_the_child_cursor() {
        let directory = tempfile::tempdir().unwrap();
        fs::create_dir(directory.path().join("folder")).unwrap();
        fs::write(directory.path().join("alpha"), []).unwrap();
        let mut panel = Panel::new(directory.path().to_path_buf()).unwrap();

        panel.down();
        panel.enter().unwrap();
        assert!(panel.path.ends_with("folder"));
        panel.enter().unwrap();
        assert_eq!(panel.sources(), [panel.path.join("folder")]);
    }

    #[test]
    fn display_escapes_controls_and_invalid_bytes() {
        let name = OsString::from_vec(b"valid\\\n\x1b\xff".to_vec());
        assert_eq!(display_name(&name), r"valid\\\n\u{1b}\xff");
    }
}
