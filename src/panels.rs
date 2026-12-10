use std::borrow::Cow;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::os::unix::fs::{DirEntryExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::archive::{self, Archive};
use crate::classic::{EXEC, FILE, FOLDER, FRAME, HEADER, MARK, PANEL, SELECT, local_time};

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
    names_only: bool,
    visible_details: HashMap<usize, Details>,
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
            names_only: false,
            visible_details: HashMap::new(),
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
        let mut mounted = Self::at(PathBuf::new(), entries);
        mounted.names_only = self.names_only;
        let previous = std::mem::replace(self, mounted);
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
        self.visible_details.clear();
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
            let names_only = self.names_only;
            *self = *mount.previous;
            self.names_only = names_only;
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
        self.visible_details.clear();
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
        self.visible_details.clear();
        self.entries = entries;
        Ok(())
    }

    pub(crate) fn reveal(&mut self, file: &Path) -> io::Result<()> {
        let parent = file
            .parent()
            .ok_or_else(|| io::Error::other("Missing parent directory"))?;
        let locate = |panel: &Self| {
            panel
                .entries
                .iter()
                .position(|entry| Some(entry.name.as_os_str()) == file.file_name())
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("Result no longer exists: {}", display_path(file)),
                    )
                })
        };
        if self.local_directory() == Some(parent) {
            self.refresh()?;
            self.cursor = locate(self)?;
        } else {
            let mut panel = Self::new(parent.to_owned())?;
            panel.cursor = locate(&panel)?;
            panel.names_only = self.names_only;
            *self = panel;
        }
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

    pub(crate) fn set_full(&mut self, full: bool) {
        self.names_only = !full;
    }

    pub(crate) fn select_at(&mut self, area: Rect, y: u16) -> bool {
        let rows = listing_rows(area);
        if area.width < 3 || !rows.contains(&y) {
            return false;
        }
        let index = self.top + usize::from(y - rows.start);
        if index >= self.entries.len() {
            return false;
        }
        self.cursor = index;
        true
    }

    fn title(&self) -> String {
        if let Some(mount) = &self.mount {
            format!(
                "{}!/{path} [{mode}]",
                display_path(mount.archive.path()),
                path = display_path(&self.path),
                mode = if mount.archive.is_zip() {
                    "ZIP"
                } else {
                    "read-only"
                }
            )
        } else {
            display_path(&self.path)
        }
    }

    pub(crate) fn draw(&mut self, frame: &mut Frame<'_>, area: Rect, active: bool) {
        let block = Block::bordered()
            .border_type(BorderType::Double)
            .style(PANEL)
            .border_style(FRAME);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if inner.is_empty() {
            return;
        }
        let columns = columns(inner.width, self.names_only);
        let rows = listing_rows(area);
        self.page_size = usize::from(rows.end.saturating_sub(rows.start)).max(1);
        self.top = self
            .top
            .min(self.entries.len().saturating_sub(self.page_size));
        if self.cursor < self.top {
            self.top = self.cursor;
        } else if self.cursor - self.top >= self.page_size {
            self.top = self.cursor + 1 - self.page_size;
        }

        self.draw_header(frame, area, inner, columns, rows.end, active);

        // Only stat the visible window. A directory with millions of entries costs no extra stats.
        let visible = self.top..self.top + self.page_size;
        self.visible_details
            .retain(|index, _| visible.contains(index));
        for (y, index) in rows.clone().zip(self.top..self.entries.len()) {
            let entry = &self.entries[index];
            let marked = self.is_marked(entry);
            let details = self.visible_details.entry(index).or_insert_with(|| {
                let metadata = self
                    .mount
                    .is_none()
                    .then(|| fs::symlink_metadata(self.path.join(&entry.name)).ok())
                    .flatten();
                Details::new(entry.kind, metadata.as_ref())
            });
            let selected = active && index == self.cursor;
            let style = match (selected, marked) {
                (true, true) => Style {
                    fg: MARK.fg,
                    ..SELECT
                },
                (true, false) => SELECT,
                (false, true) => MARK,
                (false, false) => details.style,
            };
            let name = display_name(&entry.name);
            let clipped = name.width() > usize::from(columns[0]);
            let values = [name.as_str(), &details.size, &details.date, &details.time];
            frame
                .buffer_mut()
                .set_style(Rect::new(inner.x, y, inner.width, 1), style);
            let mut x = inner.x;
            for (col, (&width, text)) in columns.iter().zip(values).enumerate() {
                if width == 0 {
                    continue;
                }
                if col > 0 {
                    frame.buffer_mut()[(x, y)].set_style(if selected { SELECT } else { FRAME });
                    x += 1;
                }
                let text = Line::styled(text, style);
                let text = match col {
                    0 => text,
                    1 if matches!(entry.kind, EntryKind::Directory | EntryKind::Parent) => {
                        text.centered()
                    }
                    _ => text.right_aligned(),
                };
                frame.render_widget(text, Rect::new(x, y, width, 1));
                x += width;
            }
            if clipped {
                frame.buffer_mut()[(inner.x + columns[0], y)]
                    .set_symbol("}")
                    .set_style(if selected { SELECT } else { FRAME });
            }
        }
        if area.height >= 6 {
            self.draw_status(frame, area, columns);
        }
    }

    fn draw_header(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        inner: Rect,
        columns: [u16; 4],
        rows_end: u16,
        active: bool,
    ) {
        let mut x = inner.x;
        for (width, label) in columns
            .iter()
            .copied()
            .zip(["Name", "Size", "Date", "Time"])
        {
            if width == 0 {
                continue;
            }
            if x > inner.x {
                let buf = frame.buffer_mut();
                buf[(x, area.y)].set_symbol("╤").set_style(FRAME);
                for y in inner.y..rows_end {
                    buf[(x, y)].set_symbol("│").set_style(FRAME);
                }
                x += 1;
            }
            frame.render_widget(
                Line::styled(label, HEADER).centered(),
                Rect::new(x, inner.y, width, 1),
            );
            x += width;
        }
        let title = self.title();
        let title = tail(&title, usize::from(inner.width.saturating_sub(2)));
        frame.render_widget(
            Line::from(Span::styled(
                format!(" {title} "),
                if active { SELECT } else { FRAME },
            ))
            .centered(),
            Rect::new(inner.x, area.y, inner.width, 1),
        );
    }

    fn draw_status(&self, frame: &mut Frame<'_>, area: Rect, columns: [u16; 4]) {
        let y = area.bottom() - 3;
        let buf = frame.buffer_mut();
        for x in area.x..area.right() {
            let symbol = if x == area.x {
                "╟"
            } else if x == area.right() - 1 {
                "╢"
            } else {
                "─"
            };
            buf[(x, y)].set_symbol(symbol).set_style(FRAME);
        }
        let mut x = area.x + 1;
        for &width in columns.iter().take_while(|&&width| width > 0) {
            if x != area.x + 1 {
                buf[(x, y)].set_symbol("┴");
                x += 1;
            }
            x += width;
        }
        let row = Rect::new(area.x + 1, y, area.width - 2, 1);
        if !self.marks.is_empty() {
            let summary = format!(" {} selected ", self.marks.len());
            frame.render_widget(Line::from(Span::styled(summary, MARK)).centered(), row);
        }
        if let Some(entry) = self.entries.get(self.cursor) {
            let name = display_name(&entry.name);
            frame.render_widget(
                Line::styled(name, FILE),
                Rect::new(row.x, y + 1, row.width, 1),
            );
        }
    }
}

fn listing_rows(area: Rect) -> std::ops::Range<u16> {
    let bottom = if area.height >= 6 { 3 } else { 1 };
    area.y.saturating_add(2)..area.bottom().saturating_sub(bottom)
}

fn columns(width: u16, names_only: bool) -> [u16; 4] {
    match width {
        _ if names_only => [width, 0, 0, 0],
        32.. => [width - 22, 6, 8, 5],
        24.. => [width - 16, 6, 8, 0],
        15.. => [width - 7, 6, 0, 0],
        _ => [width, 0, 0, 0],
    }
}

// Keep the directory at the end of long titles visible, including wide and combined characters.
pub(crate) fn tail(text: &str, width: usize) -> Cow<'_, str> {
    if text.width() <= width {
        return Cow::Borrowed(text);
    }
    if width == 0 {
        return Cow::Borrowed("");
    }
    let mut start = text.len();
    let mut remaining = width - 1;
    for (at, grapheme) in text.grapheme_indices(true).rev() {
        let Some(left) = remaining.checked_sub(grapheme.width()) else {
            break;
        };
        remaining = left;
        start = at;
    }
    Cow::Owned(format!("…{}", &text[start..]))
}

struct Details {
    style: Style,
    size: String,
    date: String,
    time: String,
}

impl Details {
    fn new(kind: EntryKind, metadata: Option<&fs::Metadata>) -> Self {
        let executable =
            metadata.is_some_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
        let style = match kind {
            EntryKind::Directory | EntryKind::Parent => FOLDER,
            EntryKind::Other if executable => EXEC,
            _ => FILE,
        };
        let size = match kind {
            EntryKind::Parent => "Up".into(),
            EntryKind::Directory => "Folder".into(),
            _ => metadata.map_or_else(String::new, |m| panel_size(m.len())),
        };
        let (date, time) = metadata
            .and_then(|m| m.modified().ok())
            .and_then(local_time)
            .unwrap_or_default();
        Self {
            style,
            size,
            date,
            time,
        }
    }
}

fn panel_size(mut bytes: u64) -> String {
    if bytes <= 999_999 {
        return bytes.to_string();
    }
    for unit in ["K", "M", "G", "T", "P", "E"] {
        bytes /= 1024;
        if bytes <= 9999 {
            return format!("{bytes} {unit}");
        }
    }
    unreachable!("a u64 fits in exabytes")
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
    fn full_panel_matches_classic_geometry_and_only_stats_visible_entries() {
        use ratatui::{Terminal, backend::TestBackend};
        let directory = tempfile::tempdir().unwrap();
        for i in 0..25 {
            fs::write(directory.path().join(format!("file-{i:02}")), b"hello").unwrap();
        }
        let mut panel = Panel::new(directory.path().into()).unwrap();
        let mut term = Terminal::new(TestBackend::new(40, 22)).unwrap();
        let area = Rect::new(0, 0, 40, 22);
        term.draw(|f| panel.draw(f, area, true)).unwrap();
        let buf = term.backend().buffer();
        assert_eq!(buf[(0, 0)].symbol(), "╔");
        for x in [17, 24, 33] {
            assert_eq!(buf[(x, 1)].symbol(), "│");
            assert_eq!(Some(buf[(x, 2)].bg), SELECT.bg);
            assert_eq!(buf[(x, 19)].symbol(), "┴");
        }
        assert_eq!(buf[(1, 20)].symbol(), ".");
        assert_eq!(buf[(23, 3)].symbol(), "5");
        assert_eq!(panel.visible_details.len(), 17);
        assert!(!panel.select_at(area, 1));
        assert!(panel.select_at(area, 3));
        assert_eq!(
            panel.sources(),
            [directory.path().canonicalize().unwrap().join("file-00")]
        );
        panel.end();
        term.draw(|f| panel.draw(f, area, true)).unwrap();
        assert_eq!(panel.visible_details.len(), 17);
        assert!(!panel.visible_details.contains_key(&0));
        panel.set_full(false);
        term.draw(|f| panel.draw(f, area, false)).unwrap();
        assert_eq!(term.backend().buffer()[(17, 1)].symbol(), " ");
        panel.refresh().unwrap();
        assert!(panel.visible_details.is_empty());
    }

    #[test]
    fn sizes_and_titles_fit_their_cells() {
        for width in 1..150 {
            let cols = columns(width, false);
            let used = cols.iter().copied().filter(|n| *n > 0).collect::<Vec<_>>();
            assert_eq!(
                usize::from(used.iter().sum::<u16>()) + used.len() - 1,
                usize::from(width)
            );
        }
        assert_eq!(panel_size(999_999), "999999");
        assert_eq!(panel_size(1_048_576), "1024 K");
        assert!(panel_size(u64::MAX).len() <= 6);
        assert_eq!(tail("/some/long/測試", 6), "…/測試");
        assert_eq!(tail("wide", 0), "");
    }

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
