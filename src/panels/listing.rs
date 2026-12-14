use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::fs::{DirEntryExt, MetadataExt};
use std::path::Path;

use super::{Archive, Entry, EntryKind, parent_entry};
use crate::masks::Masks;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum SortBy {
    #[default]
    Name,
    Extension,
    Size,
    Modified,
}

#[derive(Clone)]
pub(super) struct Listing {
    pub(super) sort: SortBy,
    pub(super) descending: bool,
    pub(super) show_hidden: bool,
    pub(super) filter: Masks,
}

impl Default for Listing {
    fn default() -> Self {
        Self {
            sort: SortBy::Name,
            descending: false,
            show_hidden: true,
            filter: Masks::default(),
        }
    }
}

impl Listing {
    pub(super) fn visible(&self, name: &OsStr, directory: bool) -> bool {
        (self.show_hidden || !name.as_encoded_bytes().starts_with(b"."))
            && (directory || self.filter.matches(name))
    }

    pub(super) fn with_sort(&self, sort: SortBy) -> Self {
        let descending = if sort == self.sort {
            !self.descending
        } else {
            matches!(sort, SortBy::Modified | SortBy::Size)
        };
        Self {
            sort,
            descending,
            ..self.clone()
        }
    }

    pub(super) fn read(&self, path: &Path, archive: Option<&Archive>) -> io::Result<Vec<Entry>> {
        if let Some(archive) = archive {
            return Ok(self.archive_entries(archive, path));
        }
        let mut entries = read_directory(path)?;
        if self.filter.bounds.is_some() {
            entries.retain(|e| {
                e.kind == EntryKind::Directory
                    || self.filter.path_matches(&path.join(&e.name), None)
            });
        }
        self.filter_and_order(&mut entries, |entry| {
            let meta = fs::symlink_metadata(path.join(&entry.name)).ok()?;
            Some(if self.sort == SortBy::Size {
                i128::from(meta.len())
            } else {
                i128::from(meta.mtime()) * 1_000_000_000 + i128::from(meta.mtime_nsec())
            })
        });
        if path.parent().is_some() {
            entries.insert(0, parent_entry());
        }
        Ok(entries)
    }

    pub(super) fn archive_entries(&self, archive: &Archive, path: &Path) -> Vec<Entry> {
        let mut entries: Vec<_> = archive
            .list(path)
            .into_iter()
            .filter(|m| {
                m.is_dir
                    || self.filter.bounds.is_none()
                    || self.filter.path_matches(&path.join(&m.name), Some(archive))
            })
            .map(|member| Entry {
                name: member.name,
                kind: if member.is_dir {
                    EntryKind::Directory
                } else {
                    EntryKind::File
                },
                inode: 0,
            })
            .collect();
        self.filter_and_order(&mut entries, |entry| {
            let member = archive.member_info(&path.join(&entry.name))?;
            if self.sort == SortBy::Size {
                Some(i128::from(member.size))
            } else {
                member.modified.map(|when| i128::from(when.sort_key()))
            }
        });
        entries.insert(0, parent_entry());
        entries
    }

    fn filter_and_order(
        &self,
        entries: &mut Vec<Entry>,
        mut numeric_key: impl FnMut(&Entry) -> Option<i128>,
    ) {
        if !self.show_hidden || !self.filter.source.is_empty() {
            entries.retain(|entry| self.visible(&entry.name, entry.kind == EntryKind::Directory));
        }
        entries.sort_unstable_by(|left, right| {
            (left.kind != EntryKind::Directory)
                .cmp(&(right.kind != EntryKind::Directory))
                .then_with(|| {
                    let by_name = left.name.cmp(&right.name);
                    let order =
                        if self.sort == SortBy::Extension && left.kind != EntryKind::Directory {
                            Path::new(&left.name)
                                .extension()
                                .unwrap_or_default()
                                .cmp(Path::new(&right.name).extension().unwrap_or_default())
                                .then(by_name)
                        } else {
                            by_name
                        };
                    if matches!(self.sort, SortBy::Name | SortBy::Extension) && self.descending {
                        order.reverse()
                    } else {
                        order
                    }
                })
        });
        if matches!(self.sort, SortBy::Modified | SortBy::Size) {
            // Compute the metadata key once per entry, preserving name order for ties.
            entries.sort_by_cached_key(|entry| {
                let directory = entry.kind == EntryKind::Directory;
                let key = if directory && self.sort == SortBy::Size {
                    None
                } else {
                    numeric_key(entry)
                };
                let value = key.unwrap_or_default();
                (
                    !directory,
                    key.is_none(),
                    if self.descending { -value } else { value },
                )
            });
        }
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
        } else if file_type.is_file() {
            EntryKind::File
        } else {
            EntryKind::Special
        };
        entries.push(Entry {
            name: entry.file_name(),
            kind,
            inode: entry.ino(),
        });
    }
    Ok(entries)
}
