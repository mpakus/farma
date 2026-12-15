use std::borrow::Cow;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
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
use crate::i18n::{self, tr};

pub(crate) mod compare;
mod gallery;
mod listing;
use crate::masks::{Masks, matches_mask};
use crate::quick_view::images::Graphics;
use listing::Listing;
pub(crate) use listing::SortBy;

#[derive(Clone)]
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
    File,
    Special,
}

#[derive(Clone, Copy)]
pub(crate) enum FindFrom {
    Cursor,
    Next,
    Previous,
}

#[derive(Clone, Copy)]
pub(crate) enum TargetScope {
    Cursor,
    Selection,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum View {
    Full,
    Names,
    Thumbnails,
}

pub(crate) struct Panel {
    path: PathBuf,
    mount: Option<Mount>,
    entries: Arc<Vec<Entry>>,
    listing: Listing,
    marks: Arc<HashMap<OsString, u64>>,
    previous_marks: Option<Arc<HashMap<OsString, u64>>>,
    cursor: usize,
    top: usize,
    page_size: usize,
    view: View,
    gallery: gallery::Gallery,
    visible_details: HashMap<usize, Details>,
}

struct Mount {
    archive: Arc<Archive>,
    previous: Box<Panel>,
}

impl Panel {
    // Direct -v/-e sessions must not read saved panel directories.
    pub(crate) fn inactive() -> Self {
        Self::at(PathBuf::new(), Listing::default(), Vec::new())
    }

    pub(crate) fn new(path: PathBuf) -> io::Result<Self> {
        let path = fs::canonicalize(path)?;
        let listing = Listing::default();
        let entries = listing.read(&path, None)?;
        Ok(Self::at(path, listing, entries))
    }

    fn at(path: PathBuf, listing: Listing, entries: Vec<Entry>) -> Self {
        Self {
            path,
            mount: None,
            entries: Arc::new(entries),
            listing,
            marks: Arc::default(),
            previous_marks: None,
            cursor: 0,
            top: 0,
            page_size: 1,
            view: View::Full,
            gallery: gallery::Gallery::default(),
            visible_details: HashMap::new(),
        }
    }

    pub(crate) fn folder_parts(&self) -> (&Path, Option<&Path>) {
        match &self.mount {
            Some(mount) => (mount.archive.path(), Some(&self.path)),
            None => (&self.path, None),
        }
    }

    pub(crate) fn folder_location(&self) -> crate::folders::Location {
        let (path, member) = self.folder_parts();
        crate::folders::Location::new(path, member)
    }

    pub(crate) fn folder_loader(
        &self,
        location: crate::folders::Location,
    ) -> impl FnOnce(&std::sync::atomic::AtomicBool) -> io::Result<Self> + use<> {
        let listing = self.listing.clone();
        let view = self.view;
        move |cancel| {
            let (path, member) = location.parts();
            if !path.is_absolute() {
                return Err(io::Error::other(tr("Enter an absolute folder path")));
            }
            let base = if member.is_some() {
                path.parent()
                    .ok_or_else(|| io::Error::other(tr("Missing parent directory")))?
            } else {
                path
            };
            let mut panel = Self::at(base.to_owned(), listing.clone(), listing.read(base, None)?);
            panel.view = view;
            if let Some(member) = member {
                let archive = Archive::open(path.to_owned(), cancel)?;
                if !archive.contains_directory(member) {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        i18n::format(
                            "Archive folder no longer exists: {0}",
                            &[&display_path(member)],
                        ),
                    ));
                }
                panel.cursor = panel
                    .entries
                    .iter()
                    .position(|e| Some(e.name.as_os_str()) == path.file_name())
                    .unwrap_or_default();
                panel.mount(archive);
                panel.change_directory(member.to_owned())?;
            }
            Ok(panel)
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
        (self.mount.is_none() && entry.kind == EntryKind::File && archive::is_supported(&path))
            .then_some(path)
    }

    pub(crate) fn mount(&mut self, archive: Archive) {
        let archive = Arc::new(archive);
        let listing = Listing {
            show_hidden: self.listing.show_hidden,
            ..Listing::default()
        };
        let entries = listing.archive_entries(&archive, Path::new(""));
        let mut mounted = Self::at(PathBuf::new(), listing, entries);
        self.gallery.reset();
        mounted.view = self.view;
        let previous = std::mem::replace(self, mounted);
        self.mount = Some(Mount {
            archive,
            previous: Box::new(previous),
        });
    }

    pub(crate) fn reread_archive(&mut self, archive: &Arc<Archive>) {
        if let Some(current) = self.archive()
            && current.check_stamp(archive.stamp()).is_err()
        {
            self.replace_archive(archive);
        }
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
        mount.archive = Arc::clone(archive);
        let entries = self.listing.archive_entries(archive, &self.path);
        self.marks = Arc::default();
        self.previous_marks = None;
        self.replace_entries(entries);
    }

    pub(crate) fn directory_to_preview(&self) -> Option<PathBuf> {
        let dir = &self.path;
        match self.entries.get(self.cursor)?.kind {
            EntryKind::Directory => Some(dir.join(&self.entries[self.cursor].name)),
            EntryKind::Parent => Some(dir.to_owned()),
            _ => None,
        }
    }

    pub(crate) fn file_to_view(&self) -> Option<PathBuf> {
        let entry = self.entries.get(self.cursor)?;
        matches!(entry.kind, EntryKind::File | EntryKind::Symlink)
            .then(|| self.path.join(&entry.name))
    }

    /// Navigate inside the panel, or return a local regular file for the desktop opener.
    pub(crate) fn enter(&mut self) -> io::Result<Option<PathBuf>> {
        let Some(entry) = self.entries.get(self.cursor) else {
            return Ok(None);
        };
        let target = self.path.join(&entry.name);
        match entry.kind {
            EntryKind::Parent => self.parent()?,
            EntryKind::Directory => self.change_directory(target)?,
            EntryKind::File if self.mount.is_none() => return Ok(Some(target)),
            EntryKind::Symlink if self.mount.is_none() => {
                let metadata = fs::metadata(&target)?;
                if metadata.is_dir() {
                    self.change_directory(target)?;
                } else if metadata.is_file() {
                    return Ok(Some(target));
                }
            }
            _ => {}
        }
        Ok(None)
    }

    pub(crate) fn parent(&mut self) -> io::Result<()> {
        if self.path.as_os_str().is_empty()
            && let Some(mount) = self.mount.take()
        {
            let view = self.view;
            *self = *mount.previous;
            self.view = view;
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
        let entries = self
            .listing
            .read(&path, self.mount.as_ref().map(|mount| &*mount.archive))?;
        self.path = path;
        self.gallery.reset();
        self.visible_details.clear();
        self.entries = Arc::new(entries);
        self.cursor = 0;
        self.top = 0;
        self.marks = Arc::default();
        self.previous_marks = None;
        Ok(())
    }

    pub(crate) fn refresh(&mut self) -> io::Result<()> {
        if self.mount.is_some() {
            return Ok(());
        }
        self.update_listing(self.listing.clone())
    }

    fn update_listing(&mut self, listing: Listing) -> io::Result<()> {
        let entries = listing.read(&self.path, self.mount.as_ref().map(|mount| &*mount.archive))?;
        self.replace_entries(entries);
        self.listing = listing;
        Ok(())
    }

    pub(crate) fn follow_save(&mut self, path: &Path, before: u64, after: u64) {
        if let Some(mount) = &mut self.mount {
            mount.previous.follow_save(path, before, after);
            return;
        }
        let Some(name) = path
            .file_name()
            .filter(|_| path.parent() == Some(&self.path))
        else {
            return;
        };
        let Some(index) = self.entries.iter().position(|entry| {
            entry.inode == before && entry.name == name && entry.kind == EntryKind::File
        }) else {
            return;
        };
        Arc::make_mut(&mut self.entries)[index].inode = after;
        self.visible_details.remove(&index);
        self.gallery.invalidate();
        for marks in std::iter::once(&mut self.marks).chain(self.previous_marks.iter_mut()) {
            if marks.get(name) == Some(&before) {
                Arc::make_mut(marks).insert(name.to_owned(), after);
            }
        }
    }

    fn replace_entries(&mut self, entries: Vec<Entry>) {
        let cursor_name = self.entries.get(self.cursor).map(|entry| &entry.name);
        self.cursor = entries
            .iter()
            .position(|entry| Some(&entry.name) == cursor_name)
            .unwrap_or_else(|| self.cursor.min(entries.len().saturating_sub(1)));

        for marks in std::iter::once(&mut self.marks).chain(self.previous_marks.iter_mut()) {
            if !marks.is_empty() {
                *marks = Arc::new(
                    entries
                        .iter()
                        .filter(|entry| marks.get(&entry.name) == Some(&entry.inode))
                        .map(|entry| (entry.name.clone(), entry.inode))
                        .collect(),
                );
            }
        }
        self.visible_details.clear();
        self.entries = Arc::new(entries);
        self.gallery.invalidate();
        self.review_after_refresh();
    }

    pub(crate) fn local_snapshot(&self) -> Self {
        debug_assert!(self.mount.is_none());
        let mut panel = Self::at(self.path.clone(), self.listing.clone(), Vec::new());
        panel.entries = Arc::clone(&self.entries);
        panel.marks = Arc::clone(&self.marks);
        panel.previous_marks.clone_from(&self.previous_marks);
        panel.view = self.view;
        panel
    }

    pub(crate) fn reveal(&mut self, file: &Path) -> io::Result<()> {
        let parent = file
            .parent()
            .ok_or_else(|| io::Error::other(tr("Missing parent directory")))?;
        let name = file
            .file_name()
            .ok_or_else(|| io::Error::other(tr("Missing result filename")))?;
        let mut listing = self.listing.clone();
        if name.as_encoded_bytes().starts_with(b".") {
            listing.show_hidden = true;
        }
        // Local search results are absolute; archive members are validated relative paths.
        let archive = if file.is_relative() {
            self.archive()
        } else {
            None
        };
        if !listing.filter.matches(name) || !listing.filter.path_matches(file, archive.as_deref()) {
            listing.filter = Masks::default();
        }
        let entries = listing.read(parent, archive.as_deref())?;
        let cursor = entries
            .iter()
            .position(|entry| entry.name == name)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    i18n::format("Result no longer exists: {0}", &[&display_path(file)]),
                )
            })?;
        if self.path != parent || (self.mount.is_some() && archive.is_none()) {
            self.path = parent.to_path_buf();
            if archive.is_none() {
                self.mount = None;
            }
            self.marks = Arc::default();
            self.previous_marks = None;
            self.top = 0;
        }
        self.replace_entries(entries);
        self.listing = listing;
        self.cursor = cursor;
        Ok(())
    }

    pub(crate) fn sort_by(&mut self, sort: SortBy) -> io::Result<()> {
        let listing = self.listing.with_sort(sort);
        self.update_listing(listing)
    }

    pub(crate) fn toggle_hidden(&mut self) -> io::Result<()> {
        self.update_listing(Listing {
            show_hidden: !self.listing.show_hidden,
            ..self.listing.clone()
        })
    }

    pub(crate) fn set_filter(&mut self, mask: String) -> io::Result<()> {
        self.update_listing(Listing {
            filter: Masks::resolve(mask)?,
            ..self.listing.clone()
        })
    }

    pub(crate) fn filter(&self) -> &str {
        &self.listing.filter.source
    }

    pub(crate) fn select_mask(&mut self, source: String, mark: bool) -> io::Result<usize> {
        let patterns = Masks::resolve(source)?;
        let archive = self.archive();
        self.previous_marks = Some(Arc::clone(&self.marks));
        let mut matched = 0;
        let marks = Arc::make_mut(&mut self.marks);
        for entry in self.entries.iter().filter(|entry| {
            patterns.matches(&entry.name)
                && (patterns.bounds.is_none()
                    || (entry.kind != EntryKind::Directory
                        && patterns.path_matches(&self.path.join(&entry.name), archive.as_deref())))
        }) {
            if mark && matches!(entry.kind, EntryKind::File | EntryKind::Symlink) {
                marks.insert(entry.name.clone(), entry.inode);
                matched += 1;
            } else if !mark && marks.remove(&entry.name).is_some() {
                matched += 1;
            }
        }
        Ok(matched)
    }

    pub(crate) fn invert_selection(&mut self) {
        self.previous_marks = Some(Arc::clone(&self.marks));
        self.marks = Arc::new(
            self.entries
                .iter()
                .filter(|entry| {
                    matches!(entry.kind, EntryKind::File | EntryKind::Symlink)
                        && !self.is_marked(entry)
                })
                .map(|entry| (entry.name.clone(), entry.inode))
                .collect(),
        );
    }

    pub(crate) fn restore_selection(&mut self) -> io::Result<()> {
        let previous = self
            .previous_marks
            .as_mut()
            .ok_or_else(|| io::Error::other(tr("No previous group selection")))?;
        std::mem::swap(previous, &mut self.marks);
        Ok(())
    }

    pub(crate) fn fast_find(&mut self, query: &str, from: FindFrom) -> bool {
        let count = self.entries.len();
        let directories = query.ends_with('/');
        let prefix = query.trim_end_matches('/').to_lowercase();
        let mask = format!("{prefix}*");
        let literal_ascii = prefix.is_ascii() && !prefix.contains(['?', '*']);
        for offset in 0..count {
            let index = match from {
                FindFrom::Cursor => (self.cursor + offset) % count,
                FindFrom::Next => (self.cursor + offset + 1) % count,
                FindFrom::Previous => (self.cursor + count - offset - 1) % count,
            };
            let entry = &self.entries[index];
            if entry.kind == EntryKind::Parent
                || (directories && entry.kind != EntryKind::Directory)
            {
                continue;
            }
            let name = entry.name.as_encoded_bytes();
            let matches = if literal_ascii && name.is_ascii() {
                name.get(..prefix.len())
                    .is_some_and(|part| part.eq_ignore_ascii_case(prefix.as_bytes()))
            } else {
                matches_mask(
                    &mask,
                    OsStr::new(&entry.name.to_string_lossy().to_lowercase()),
                )
            };
            if matches {
                self.cursor = index;
                return true;
            }
        }
        false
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

    pub(crate) fn cursor_name(&self) -> Option<OsString> {
        self.entries.get(self.cursor).map(|e| e.name.clone())
    }

    pub(crate) fn focus_name(&mut self, name: Option<&OsStr>) {
        self.cursor = self
            .entries
            .iter()
            .position(|e| Some(e.name.as_os_str()) == name)
            .unwrap_or_default();
    }

    pub(crate) fn mark_range(
        &mut self,
        key: crossterm::event::KeyCode,
        selecting: Option<bool>,
    ) -> Option<bool> {
        let last = self.last_row();
        let (rows, next) = crate::panel_controls::stroke(key, self.cursor, last, self.page_size);
        let first = self.entries.get(self.cursor)?;
        let first = if first.kind == EntryKind::Parent {
            self.entries.get(self.cursor + 1)?
        } else {
            first
        };
        let mark = selecting.unwrap_or_else(|| !self.is_marked(first));
        if selecting.is_none() {
            self.previous_marks = Some(Arc::clone(&self.marks));
        }
        let marks = Arc::make_mut(&mut self.marks);
        for e in &self.entries[rows] {
            if e.kind != EntryKind::Parent {
                if mark {
                    marks.insert(e.name.clone(), e.inode);
                } else {
                    marks.remove(&e.name);
                }
            }
        }
        self.cursor = next;
        Some(mark)
    }

    pub(crate) fn clear_marks(&mut self) {
        if !self.marks.is_empty() {
            self.previous_marks = Some(std::mem::take(&mut self.marks));
        }
    }

    pub(crate) fn mark(&mut self) {
        if let Some(entry) = self.entries.get(self.cursor)
            && entry.kind != EntryKind::Parent
        {
            let marks = Arc::make_mut(&mut self.marks);
            if marks.remove(&entry.name).is_none() {
                marks.insert(entry.name.clone(), entry.inode);
            }
        }
    }

    fn is_marked(&self, entry: &Entry) -> bool {
        self.marks.get(&entry.name) == Some(&entry.inode)
    }

    fn selected_entries(&self, scope: TargetScope) -> impl Iterator<Item = &Entry> {
        let current = matches!(scope, TargetScope::Cursor) || self.marks.is_empty();
        let entries = if current {
            self.entries
                .get(self.cursor..=self.cursor)
                .unwrap_or_default()
        } else {
            &self.entries
        };
        entries.iter().filter(move |entry| {
            entry.kind != EntryKind::Parent && (current || self.is_marked(entry))
        })
    }

    pub(crate) fn listed_sources(&self) -> impl Iterator<Item = (PathBuf, u64)> {
        self.listed_sources_for(TargetScope::Selection)
    }

    pub(crate) fn listed_sources_for(
        &self,
        scope: TargetScope,
    ) -> impl Iterator<Item = (PathBuf, u64)> {
        self.selected_entries(scope)
            .map(|entry| (self.path.join(&entry.name), entry.inode))
    }

    pub(crate) fn sources(&self) -> Vec<PathBuf> {
        self.sources_for(TargetScope::Selection)
    }

    pub(crate) fn sources_for(&self, scope: TargetScope) -> Vec<PathBuf> {
        self.selected_entries(scope)
            .map(|entry| self.path.join(&entry.name))
            .collect()
    }

    pub(crate) fn selected_folders(&self) -> Vec<crate::folders::Location> {
        self.selected_entries(TargetScope::Selection)
            .filter(|entry| entry.kind == EntryKind::Directory)
            .map(|entry| {
                let folder = self.path.join(&entry.name);
                match &self.mount {
                    Some(mount) => {
                        crate::folders::Location::new(mount.archive.path(), Some(&folder))
                    }
                    None => crate::folders::Location::new(&folder, None),
                }
            })
            .collect()
    }

    pub(crate) fn removal_targets(
        &self,
        scope: TargetScope,
    ) -> io::Result<Vec<crate::copy::RemovalTarget>> {
        self.selected_entries(scope)
            .map(|entry| {
                crate::copy::RemovalTarget::capture(self.path.join(&entry.name), entry.inode)
            })
            .collect()
    }

    pub(crate) fn set_view(&mut self, view: View) {
        self.view = view;
        self.gallery.reset();
    }

    pub(crate) fn select_at(&mut self, area: Rect, x: u16, y: u16) -> bool {
        if self.thumbnails() {
            return self.gallery_click(area, x, y);
        }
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
        let mut title = if let Some(mount) = &self.mount {
            format!(
                "{}!/{path} [{mode}]",
                display_path(mount.archive.path()),
                path = display_path(&self.path),
                mode = if mount.archive.is_zip() {
                    "ZIP"
                } else {
                    tr("read-only")
                }
            )
        } else {
            display_path(&self.path)
        };
        if self.listing.sort != SortBy::Name || self.listing.descending {
            let column = tr(match self.listing.sort {
                SortBy::Name => "Name",
                SortBy::Size => "Size",
                SortBy::Extension => "Extension",
                SortBy::Modified => "Date",
            });
            let arrow = if self.listing.descending {
                '↓'
            } else {
                '↑'
            };
            let _ = write!(title, " [{column}{arrow}]");
        }
        if !self.listing.show_hidden {
            let _ = write!(title, " [{}]", tr("no dotfiles"));
        }
        if !self.listing.filter.source.is_empty() {
            let _ = write!(title, " [{}]", display_name(OsStr::new(self.filter())));
        }
        title
    }

    pub(crate) fn draw(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        active: bool,
        graphics: &mut Graphics,
    ) {
        let block = Block::bordered()
            .border_type(BorderType::Double)
            .style(PANEL)
            .border_style(FRAME);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if inner.is_empty() {
            return;
        }
        if self.thumbnails() {
            self.draw_gallery(frame, area, active, graphics);
            return;
        }
        let columns = columns(inner.width, self.view == View::Names);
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

        // Rendering needs metadata only for visible rows.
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
                let member = self
                    .mount
                    .as_ref()
                    .and_then(|mount| mount.archive.member_info(&self.path.join(&entry.name)));
                Details::new(entry.kind, metadata.as_ref(), member)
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
            // Metadata is cached while the language can change between frames.
            let size = match entry.kind {
                EntryKind::Parent => tr("Up"),
                EntryKind::Directory => tr("Folder"),
                _ => details.size.as_str(),
            };
            let values = [name.as_str(), size, &details.date, &details.time];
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
                Line::styled(tr(label), HEADER).centered(),
                Rect::new(x, inner.y, width, 1),
            );
            x += width;
        }
        self.draw_title(frame, area, inner, active);
    }

    fn draw_title(&self, frame: &mut Frame<'_>, area: Rect, inner: Rect, active: bool) {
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
            let summary = format!(" {} ", i18n::format("{0} selected", &[&self.marks.len()]));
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
    fn new(
        kind: EntryKind,
        metadata: Option<&fs::Metadata>,
        member: Option<&archive::MemberInfo>,
    ) -> Self {
        let executable =
            metadata.is_some_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
        let style = match kind {
            EntryKind::Directory | EntryKind::Parent => FOLDER,
            EntryKind::File if executable => EXEC,
            _ => FILE,
        };
        let size = match kind {
            EntryKind::Parent | EntryKind::Directory => String::new(),
            _ => metadata
                .map(fs::Metadata::len)
                .or_else(|| member.map(|info| info.size))
                .map_or_else(String::new, panel_size),
        };
        let (date, time) = metadata
            .and_then(|m| m.modified().ok())
            .and_then(local_time)
            .or_else(|| match member?.modified? {
                archive::MemberTime::Unix(seconds) => local_time(
                    std::time::UNIX_EPOCH.checked_add(std::time::Duration::from_secs(seconds))?,
                ),
                archive::MemberTime::Dos(date, time) => {
                    let dt = zip::DateTime::try_from_msdos(date, time).ok()?;
                    Some((
                        format!("{:02}.{:02}.{:02}", dt.day(), dt.month(), dt.year() % 100),
                        format!("{:02}:{:02}", dt.hour(), dt.minute()),
                    ))
                }
            })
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

pub(crate) fn display_name(name: &OsStr) -> String {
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
        term.draw(|f| panel.draw(f, area, true, &mut Graphics::new()))
            .unwrap();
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
        assert!(!panel.select_at(area, 1, 1));
        assert!(panel.select_at(area, 1, 3));
        assert_eq!(
            panel.sources(),
            [directory.path().canonicalize().unwrap().join("file-00")]
        );
        panel.end();
        term.draw(|f| panel.draw(f, area, true, &mut Graphics::new()))
            .unwrap();
        assert_eq!(panel.visible_details.len(), 17);
        assert!(!panel.visible_details.contains_key(&0));
        panel.set_view(View::Names);
        term.draw(|f| panel.draw(f, area, false, &mut Graphics::new()))
            .unwrap();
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
    fn restore_swaps_group_selections_and_discards_stale_entries() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        fs::create_dir(root.join("dir")).unwrap();
        for name in ["a.rs", "b.rs", "other"] {
            fs::write(root.join(name), []).unwrap();
        }
        let mut panel = Panel::new(root.clone()).unwrap();
        panel.down();
        panel.mark(); // Groups may clear an explicitly marked directory.
        panel.select_mask("*.rs".into(), true).unwrap();
        panel.select_mask("b*;dir".into(), false).unwrap();
        assert_eq!(panel.sources(), [root.join("a.rs")]);
        assert!(panel.select_mask("bad|bad|bad".into(), true).is_err());
        panel.restore_selection().unwrap();
        assert_eq!(
            panel.sources(),
            [root.join("dir"), root.join("a.rs"), root.join("b.rs")]
        );
        panel.restore_selection().unwrap();
        panel.invert_selection();
        assert_eq!(panel.sources(), [root.join("b.rs"), root.join("other")]);
        fs::rename(root.join("a.rs"), root.join("saved")).unwrap();
        fs::write(root.join("a.rs"), []).unwrap();
        panel.refresh().unwrap();
        panel.restore_selection().unwrap();
        assert!(panel.marks.is_empty());
        panel.change_directory(root.join("dir")).unwrap();
        assert!(panel.restore_selection().is_err());
    }

    #[test]
    fn extension_sort_groups_directories_then_uses_final_suffix_and_name() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        fs::create_dir(root.join("z.dir")).unwrap();
        for name in [".env", "noext", "a.log", "z.log", "b.tar.gz", "trail."] {
            fs::write(root.join(name), []).unwrap();
        }
        let mut panel = Panel::new(root.into()).unwrap();
        panel.sort_by(SortBy::Extension).unwrap();
        let names = |p: &Panel| p.entries.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
        assert_eq!(
            names(&panel),
            [
                "..", "z.dir", ".env", "noext", "trail.", "b.tar.gz", "a.log", "z.log"
            ]
        );
        panel.sort_by(SortBy::Extension).unwrap();
        assert_eq!(
            names(&panel),
            [
                "..", "z.dir", "z.log", "a.log", "b.tar.gz", "trail.", "noext", ".env"
            ]
        );
    }

    #[test]
    fn sorting_preserves_cursor_and_marks_and_orders_size_and_mtime() {
        use std::time::{Duration, UNIX_EPOCH};
        let directory = tempfile::tempdir().unwrap();
        fs::create_dir(directory.path().join("sub")).unwrap();
        for (name, size, seconds) in [("alpha", 3, 9), ("bravo", 1, 6), ("charlie", 2, 3)] {
            let file = fs::File::create(directory.path().join(name)).unwrap();
            file.set_len(size).unwrap();
            file.set_modified(UNIX_EPOCH + Duration::from_secs(seconds))
                .unwrap();
        }
        let mut panel = Panel::new(directory.path().into()).unwrap();
        panel.end();
        panel.select_mask("a*".into(), true).unwrap();
        let names = |panel: &Panel| {
            panel
                .entries
                .iter()
                .map(|entry| entry.name.clone())
                .collect::<Vec<_>>()
        };
        panel.sort_by(SortBy::Size).unwrap();
        assert_eq!(names(&panel), ["..", "sub", "alpha", "charlie", "bravo"]);
        assert_eq!(panel.entries[panel.cursor].name, "charlie");
        panel.sort_by(SortBy::Size).unwrap();
        assert_eq!(names(&panel), ["..", "sub", "bravo", "charlie", "alpha"]);
        panel.sort_by(SortBy::Modified).unwrap();
        assert_eq!(names(&panel), ["..", "sub", "alpha", "bravo", "charlie"]);
        assert_eq!(panel.sources(), [panel.path.join("alpha")]);
        assert_eq!(panel.entries[panel.cursor].name, "charlie");
    }

    #[test]
    fn mask_and_dotfile_filters_keep_directories_and_scope_file_operations() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        fs::create_dir(root.join("child")).unwrap();
        for file in ["a.log", "b.txt", ".audit.log", "child/c.log", "child/d.txt"] {
            fs::write(root.join(file), []).unwrap();
        }
        std::os::unix::fs::symlink("a.log", root.join("link")).unwrap();
        assert!(
            std::process::Command::new("mkfifo")
                .arg(root.join("pipe"))
                .status()
                .unwrap()
                .success()
        );
        let mut panel = Panel::new(root.clone()).unwrap();
        assert_eq!(panel.select_mask("*".into(), true).unwrap(), 4);
        assert!(panel.sources().contains(&root.join("link")));
        assert!(!panel.sources().contains(&root.join("pipe")));
        panel.set_filter("*.log".into()).unwrap();
        assert_eq!(panel.select_mask("*".into(), true).unwrap(), 2);
        assert_eq!(
            panel.sources(),
            [root.join(".audit.log"), root.join("a.log")]
        );
        panel.toggle_hidden().unwrap();
        assert_eq!(panel.sources(), [root.join("a.log")]);
        assert_eq!(panel.select_mask("?.log".into(), true).unwrap(), 1);
        panel.down();
        panel.enter().unwrap();
        assert_eq!(panel.filter(), "*.log");
        assert_eq!(panel.entries.len(), 2);
        panel.parent().unwrap();
        assert_eq!(panel.entries[panel.cursor].name, "child");

        // Revealing a search result makes it accessible even if the current view hides it.
        fs::write(root.join(".other.txt"), []).unwrap();
        panel.reveal(&root.join(".other.txt")).unwrap();
        assert_eq!(panel.entries[panel.cursor].name, ".other.txt");
        assert!(panel.filter().is_empty());
        assert!(panel.listing.show_hidden);
    }

    #[test]
    fn display_escapes_controls_and_invalid_bytes() {
        let name = OsString::from_vec(b"valid\\\n\x1b\xff".to_vec());
        assert_eq!(display_name(&name), r"valid\\\n\u{1b}\xff");
    }
}
