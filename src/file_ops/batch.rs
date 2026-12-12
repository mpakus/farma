//! Host-only, single-directory rename. Never pass paths to a plugin process.
use super::{
    AtFlags, Errno, File, Job, Mode, OFlags, Path, PathBuf, RenameFlags, Stat, Worker,
    directory_move, display_path, fstat, io, open_directory, openat, optional_stat, renameat_with,
    same_entry, same_version, start_job, stat_entry, tr, unlinkat, validate_leaf,
};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

struct Source {
    name: String,
    stamp: Stat,
}

pub(crate) struct Batch {
    root: PathBuf,
    dir: File,
    sources: Vec<Source>,
}

fn stale() -> io::Error {
    io::Error::other(tr("entry changed before rename"))
}

fn conflict(name: &str) -> io::Error {
    io::Error::other(crate::i18n::format(
        "Name conflict: {0}",
        &[&display_path(Path::new(name))],
    ))
}

impl Batch {
    pub(crate) fn capture(
        root: PathBuf,
        entries: Vec<(PathBuf, u64)>,
        cancel: &AtomicBool,
    ) -> io::Result<Self> {
        let dir = open_directory(&root)?;
        let mut sources = Vec::with_capacity(entries.len());
        for (path, inode) in entries {
            if cancel.load(Ordering::Relaxed) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| io::Error::other(tr("Batch rename requires UTF-8 names.")))?;
            let stamp = stat_entry(&dir, name)?;
            if path.parent() != Some(&root) || stamp.st_ino != inode {
                return Err(stale());
            }
            sources.push(Source {
                name: name.to_owned(),
                stamp,
            });
        }
        if sources.is_empty() {
            return Err(io::Error::other(tr("Select a file or directory.")));
        }
        Ok(Self { root, dir, sources })
    }

    pub(crate) fn names(&self) -> impl ExactSizeIterator<Item = &str> {
        self.sources.iter().map(|s| s.name.as_str())
    }

    pub(crate) fn start(self, outputs: Vec<String>) -> io::Result<Job> {
        start_job("farma-rename", move |worker| {
            if outputs.len() != self.sources.len() {
                return Err(stale());
            }
            let mut changes = Vec::new();
            for (source, new) in self.sources.iter().zip(&outputs) {
                validate_leaf(new.as_ref())?;
                if &source.name != new {
                    changes.push(Change { source, new });
                }
            }
            worker.report.skipped = self.sources.len() - changes.len();
            if let Some(first) = changes.first() {
                self.check_root()?;
                directory_move::with_stage(
                    &self.dir,
                    self.root.join(&first.source.name),
                    |stage| {
                        check_names(worker, &self.dir, stage, &changes)?;
                        self.check_root()?;
                        for source in &self.sources {
                            worker.check_cancel()?;
                            if !same_version(&source.stamp, &stat_entry(&self.dir, &source.name)?) {
                                return Err(stale());
                            }
                        }
                        apply(&self.dir, stage, &changes, || worker.check_cancel())
                    },
                )?;
                worker.report.copied = changes.len();
            }
            Ok(())
        })
    }

    fn check_root(&self) -> io::Result<()> {
        if !same_entry(&fstat(&self.dir)?, &fstat(open_directory(&self.root)?)?) {
            return Err(stale());
        }
        Ok(())
    }
}

struct Change<'a> {
    source: &'a Source,
    new: &'a str,
}

// Create empty markers for proposed names in the private sibling directory.
// The filesystem decides equality (including case folding and normalization).
// An occupied destination must match a moving directory entry, not just a hard
// link to one. An unchanged selected name is occupied like any unmarked name.
fn check_names(
    worker: &Worker,
    dir: &File,
    stage: &File,
    changes: &[Change<'_>],
) -> io::Result<()> {
    let mut created = 0;
    let mut occupied = HashSet::new();
    let result = (|| {
        for change in changes {
            worker.check_cancel()?;
            let marker = openat(
                stage,
                change.new,
                OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC,
                Mode::from_raw_mode(0o600),
            )
            .map_err(|e| {
                if e == Errno::EXIST {
                    conflict(change.new)
                } else {
                    e.into()
                }
            })?;
            created += 1;
            if optional_stat(dir, change.new)?.is_some() {
                occupied.insert(fstat(&marker)?.st_ino);
            }
        }
        for change in changes {
            worker.check_cancel()?;
            if let Some(marker) = optional_stat(stage, &change.source.name)? {
                occupied.remove(&marker.st_ino);
            }
        }
        if !occupied.is_empty() {
            for change in changes {
                if occupied.contains(&stat_entry(stage, change.new)?.st_ino) {
                    return Err(conflict(change.new));
                }
            }
            return Err(stale());
        }
        Ok(())
    })();
    for change in &changes[..created] {
        unlinkat(stage, change.new, AtFlags::empty())?;
    }
    result
}

fn transfer(from: &File, old: &str, to: &File, new: &str, stamp: &Stat) -> io::Result<()> {
    if !same_entry(stamp, &stat_entry(from, old)?) {
        return Err(stale());
    }
    renameat_with(from, old, to, new, RenameFlags::NOREPLACE)?;
    Ok(())
}

// Evacuate all names before publishing any. Roll back in the same two phases
// so swaps and longer cycles never need to overwrite another entry.
fn apply(
    dir: &File,
    stage: &File,
    changes: &[Change<'_>],
    mut check: impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    let mut staged = 0;
    let mut published = 0;
    let result = (|| {
        for c in changes {
            check()?;
            // Moving another hard link in this batch can change ctime.
            if c.source.stamp.st_nlink == 1
                && !same_version(&c.source.stamp, &stat_entry(dir, &c.source.name)?)
            {
                return Err(stale());
            }
            transfer(dir, &c.source.name, stage, &c.source.name, &c.source.stamp)?;
            staged += 1;
        }
        for c in changes {
            check()?;
            transfer(stage, &c.source.name, dir, c.new, &c.source.stamp)?;
            published += 1;
        }
        Ok(())
    })();
    if result.is_err() {
        let mut incomplete = false;
        for c in &changes[..published] {
            incomplete |= transfer(dir, c.new, stage, &c.source.name, &c.source.stamp).is_err();
        }
        for c in &changes[..staged] {
            incomplete |=
                transfer(stage, &c.source.name, dir, &c.source.name, &c.source.stamp).is_err();
        }
        if incomplete {
            return Err(io::Error::other(tr(
                "Rollback incomplete. Check the folder.",
            )));
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::super::tests::finish;
    use super::*;
    use std::fs;
    use std::os::unix::fs::{MetadataExt, symlink};

    fn snapshot(root: &Path, names: &[&str]) -> io::Result<Batch> {
        let entries = names
            .iter()
            .map(|name| {
                let path = root.join(name);
                let inode = fs::symlink_metadata(&path)?.ino();
                Ok((path, inode))
            })
            .collect::<io::Result<_>>()?;
        Batch::capture(root.to_owned(), entries, &AtomicBool::new(false))
    }

    #[test]
    fn interrupted_swap_rolls_back_each_prefix() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let tmp = tempfile::tempdir_in(root.path())?;
        let stage = open_directory(tmp.path())?;
        for name in ["left", "right"] {
            fs::write(root.path().join(name), name)?;
        }
        for stop in 0..4 {
            let batch = snapshot(root.path(), &["left", "right"])?;
            let changes = [
                Change {
                    source: &batch.sources[0],
                    new: "right",
                },
                Change {
                    source: &batch.sources[1],
                    new: "left",
                },
            ];
            let mut call = 0;
            let err = apply(&batch.dir, &stage, &changes, || {
                if call == stop {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                call += 1;
                Ok(())
            })
            .unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::Interrupted);
            assert_eq!(fs::read_dir(tmp.path())?.count(), 0);
            for name in ["left", "right"] {
                assert_eq!(fs::read_to_string(root.path().join(name))?, name);
            }
        }
        Ok(())
    }

    #[test]
    fn late_target_never_overwrites_and_rolls_back() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let tmp = tempfile::tempdir_in(root.path())?;
        let stage = open_directory(tmp.path())?;
        fs::write(root.path().join("one"), "one")?;
        fs::write(root.path().join("two"), "two")?;
        let batch = snapshot(root.path(), &["one", "two"])?;
        let changes = [
            Change {
                source: &batch.sources[0],
                new: "first",
            },
            Change {
                source: &batch.sources[1],
                new: "second",
            },
        ];
        let mut call = 0;
        let result = apply(&batch.dir, &stage, &changes, || {
            call += 1;
            if call == 4 {
                fs::write(root.path().join("second"), "late")?;
            }
            Ok(())
        });
        assert!(result.is_err());
        assert!(!root.path().join("first").exists());
        assert_eq!(fs::read(root.path().join("second"))?, b"late");
        assert_eq!(fs::read(root.path().join("one"))?, b"one");
        assert_eq!(fs::read(root.path().join("two"))?, b"two");
        Ok(())
    }

    #[test]
    fn actual_volume_decides_output_aliases_and_protects_unmarked_links() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        fs::write(root.join("one"), "1")?;
        fs::hard_link(root.join("one"), root.join("other"))?;
        fs::write(root.join("two"), "2")?;
        let attempt = |a: &str, b: &str| -> io::Result<_> {
            Ok(finish(
                snapshot(root, &["one", "two"])?.start(vec![a.into(), b.into()])?,
            ))
        };
        for target in ["other", "two"] {
            let report = attempt(target, "two")?;
            assert_eq!(report.copied, 0);
            assert_eq!(report.errors.len(), 1);
            assert!(root.join("one").exists());
        }
        let folds = root.join("ONE").exists();
        let report = attempt("test", "TEST")?;
        assert_eq!(report.copied, if folds { 0 } else { 2 });
        assert_eq!(report.errors.len(), usize::from(folds));
        assert_eq!(fs::read_dir(root)?.count(), 3);
        Ok(())
    }

    #[test]
    fn directories_and_dangling_links_are_renamed_without_traversal() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        fs::create_dir(root.join("folder"))?;
        fs::write(root.join("folder/Child"), "unchanged")?;
        symlink("missing", root.join("link"))?;
        let result = finish(
            snapshot(root, &["folder", "link"])?.start(vec!["renamed".into(), "alias".into()])?,
        );
        assert_eq!(result.copied, 2);
        assert_eq!(fs::read_link(root.join("alias"))?, Path::new("missing"));
        assert_eq!(fs::read(root.join("renamed/Child"))?, b"unchanged");
        Ok(())
    }
}
