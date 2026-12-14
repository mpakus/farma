use crate::i18n::tr;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use rustix::fd::AsFd;
use rustix::fs::{
    AtFlags, Dir, FileType, Mode, OFlags, RenameFlags, Stat, fstat, llistxattr_query, mkdirat,
    open, openat, renameat, renameat_with, statat, unlinkat,
};
use rustix::io::Errno;

use super::{Job, Worker, metadata_if_exists, start_job};
use crate::panels::display_path;

#[path = "file_ops/batch.rs"]
pub(crate) mod batch;
#[path = "file_ops/directory_move.rs"]
mod directory_move;

pub(crate) fn mkdir(parent: &Path, name: &OsStr) -> io::Result<()> {
    validate_leaf(name)?;
    mkdirat(open_directory(parent)?, name, Mode::from_raw_mode(0o777))?;
    Ok(())
}

pub(crate) fn start_move(sources: Vec<PathBuf>, destination: PathBuf) -> io::Result<Job> {
    start_job("farma-move", move |worker| {
        worker.move_selection(&sources, &destination, None)
    })
}

/// The entry shown when the name dialog opened, before any collision prompt.
pub(crate) struct RenameSource {
    pub path: PathBuf,
    stamp: Stat,
}

impl RenameSource {
    pub(crate) fn capture(path: PathBuf, listed_inode: u64) -> io::Result<Self> {
        let stamp = rustix::fs::lstat(&path)?;
        if stamp.st_ino != listed_inode {
            return Err(io::Error::other(tr("entry changed before rename")));
        }
        Ok(Self { path, stamp })
    }

    pub(crate) fn start(self, name: OsString) -> io::Result<Job> {
        validate_leaf(&name)?;
        start_job("farma-move", move |worker| {
            let parent = self
                .path
                .parent()
                .ok_or_else(|| io::Error::other(tr("missing parent directory")))?;
            worker.move_selection(
                std::slice::from_ref(&self.path),
                parent,
                Some((&name, &self.stamp)),
            )
        })
    }
}

/// Identifies the local directory entry shown in a removal confirmation.
pub(crate) struct RemovalTarget {
    pub path: PathBuf,
    stamp: Stat,
}

impl RemovalTarget {
    pub(crate) fn capture(path: PathBuf, listed_inode: u64) -> io::Result<Self> {
        let stamp = rustix::fs::lstat(&path)?;
        if stamp.st_ino != listed_inode {
            return Err(io::Error::other(tr("entry changed before delete")));
        }
        Ok(Self { path, stamp })
    }

    pub(crate) fn check(&self, current: &Stat) -> io::Result<()> {
        let before = &self.stamp;
        // Removing another selected hard link can update ctime without changing the file.
        if same_entry(before, current)
            && before.st_mode == current.st_mode
            && before.st_size == current.st_size
            && (before.st_mtime, before.st_mtime_nsec) == (current.st_mtime, current.st_mtime_nsec)
            && (before.st_nlink > 1
                || (before.st_ctime, before.st_ctime_nsec)
                    == (current.st_ctime, current.st_ctime_nsec))
        {
            Ok(())
        } else {
            Err(io::Error::other(tr("entry changed before delete")))
        }
    }
}

pub(crate) fn start_delete(sources: Vec<RemovalTarget>) -> io::Result<Job> {
    start_job("farma-delete", move |worker| {
        for source in &sources {
            worker.check_cancel()?;
            let result = (|| {
                let (parent, name) = open_parent(&source.path)?;
                let entry = stat_entry(&parent, name)?;
                source.check(&entry)?;
                let parent_stat = fstat(&parent)?;
                worker.delete_entry(&parent, name, &entry, &parent_stat, 0)
            })();
            worker.record_operation_error(&source.path, result);
        }
        Ok(())
    })
}

pub(super) fn validate_leaf(name: &OsStr) -> io::Result<()> {
    if name.is_empty() || name == "." || name == ".." || name.as_bytes().contains(&b'/') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            tr("enter a single file or directory name"),
        ));
    }
    Ok(())
}

fn open_directory(path: &Path) -> io::Result<File> {
    Ok(File::from(open(
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?))
}

fn open_parent(path: &Path) -> io::Result<(File, &OsStr)> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other(tr("missing parent directory")))?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other(tr("missing file name")))?;
    validate_leaf(name)?;
    Ok((open_directory(parent)?, name))
}

fn stat_entry(parent: impl AsFd, name: impl AsRef<Path>) -> io::Result<Stat> {
    Ok(statat(parent, name.as_ref(), AtFlags::SYMLINK_NOFOLLOW)?)
}

fn optional_stat(parent: impl AsFd, name: impl AsRef<Path>) -> io::Result<Option<Stat>> {
    match statat(parent, name.as_ref(), AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => Ok(Some(stat)),
        Err(Errno::NOENT) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn same_entry(left: &Stat, right: &Stat) -> bool {
    left.st_dev == right.st_dev && left.st_ino == right.st_ino
}

fn same_version(left: &Stat, right: &Stat) -> bool {
    same_entry(left, right)
        && left.st_mode == right.st_mode
        && left.st_size == right.st_size
        && (left.st_mtime, left.st_mtime_nsec) == (right.st_mtime, right.st_mtime_nsec)
        && (left.st_ctime, left.st_ctime_nsec) == (right.st_ctime, right.st_ctime_nsec)
}

fn same_destination(before: Option<&Stat>, now: Option<&Stat>) -> bool {
    match (before, now) {
        (Some(before), Some(now)) => same_version(before, now),
        (None, None) => true,
        _ => false,
    }
}

fn matches_metadata(stat: &Stat, metadata: &fs::Metadata) -> bool {
    i128::from(stat.st_dev) == i128::from(metadata.dev())
        && stat.st_ino == metadata.ino()
        && u64::from(stat.st_mode) == u64::from(metadata.mode())
        && i128::from(stat.st_size) == i128::from(metadata.len())
        && i128::from(stat.st_mtime) == i128::from(metadata.mtime())
        && i128::from(stat.st_mtime_nsec) == i128::from(metadata.mtime_nsec())
        && i128::from(stat.st_ctime) == i128::from(metadata.ctime())
        && i128::from(stat.st_ctime_nsec) == i128::from(metadata.ctime_nsec())
}

fn is_case_alias(parent: &File, name: &OsStr) -> io::Result<bool> {
    for entry in Dir::read_from(parent)? {
        if entry?.file_name().to_bytes() == name.as_bytes() {
            return Ok(false);
        }
    }
    Ok(true)
}

impl Worker {
    fn move_selection(
        &mut self,
        sources: &[PathBuf],
        destination: &Path,
        rename_to: Option<(&OsStr, &Stat)>,
    ) -> io::Result<()> {
        let destination = destination.canonicalize()?;
        let directory = open_directory(&destination)?;
        for (index, source) in sources.iter().enumerate() {
            if self.cancelled() {
                self.report.notes.push(crate::i18n::format(
                    "{0} selected item(s) not started, beginning with {1}",
                    &[&(sources.len() - index), &display_path(source)],
                ));
                break;
            }
            let result = self.move_entry(source, &destination, &directory, rename_to);
            if let Err(error) = &result
                && self.cancelled()
                && error.kind() == io::ErrorKind::Interrupted
            {
                self.report
                    .notes
                    .push(format!("{}: {error}", display_path(source)));
            }
            self.record_operation_error(source, result);
        }
        Ok(())
    }

    fn move_entry(
        &mut self,
        source: &Path,
        destination: &Path,
        directory: &File,
        rename_to: Option<(&OsStr, &Stat)>,
    ) -> io::Result<()> {
        let (parent, name) = open_parent(source)?;
        let original = stat_entry(&parent, name)?;
        let target_name = match rename_to {
            Some((_, stamp)) if !same_version(stamp, &original) => {
                return Err(io::Error::other(tr("entry changed before rename")));
            }
            Some((new_name, _)) => new_name,
            None => name,
        };
        let existing = optional_stat(directory, target_name)?;
        let target = destination.join(target_name);
        if let Some(existing) = &existing {
            if same_entry(&original, existing) {
                if name != target_name
                    && same_entry(&fstat(&parent)?, &fstat(directory)?)
                    && is_case_alias(directory, target_name)?
                {
                    self.check_cancel()?;
                    if !same_version(&original, &stat_entry(&parent, name)?)
                        || !same_version(existing, &stat_entry(directory, target_name)?)
                    {
                        return Err(io::Error::other(tr("entry changed before rename")));
                    }
                    renameat(&parent, name, directory, target_name)?;
                    self.report.copied += 1;
                    return Ok(());
                }
                return Err(io::Error::other(tr(
                    "source and destination are the same entry",
                )));
            }
            let source_is_dir = FileType::from_raw_mode(original.st_mode) == FileType::Directory;
            if source_is_dir != (FileType::from_raw_mode(existing.st_mode) == FileType::Directory) {
                return Err(io::Error::other(tr(
                    "cannot replace a directory with a file or vice versa",
                )));
            }
            if !matches!(
                self.resolve_conflict(&target, false)
                    .map_err(retained_if_cancelled)?,
                super::Decision::Choose(super::Choice::Overwrite, _)
            ) {
                self.report.skipped += 1;
                return Ok(());
            }
        }
        self.check_cancel().map_err(retained_if_cancelled)?;
        if !same_version(&original, &stat_entry(&parent, name)?) {
            return Err(io::Error::other(tr("source changed before move")));
        }
        if !same_destination(
            existing.as_ref(),
            optional_stat(directory, target_name)?.as_ref(),
        ) {
            return Err(io::Error::other(tr("destination changed before move")));
        }
        let result = if existing.is_some() {
            renameat(&parent, name, directory, target_name)
        } else {
            renameat_with(
                &parent,
                name,
                directory,
                target_name,
                RenameFlags::NOREPLACE,
            )
        };
        if result == Err(Errno::XDEV) {
            self.move_across_device(
                source,
                &target,
                &original,
                existing.as_ref(),
                (&parent, name),
                directory,
            )?;
        } else {
            result?;
        }
        self.report.copied += 1;
        Ok(())
    }

    fn move_across_device(
        &mut self,
        source: &Path,
        target: &Path,
        original: &Stat,
        existing: Option<&Stat>,
        (parent, name): (&File, &OsStr),
        destination: &File,
    ) -> io::Result<()> {
        let kind = FileType::from_raw_mode(original.st_mode);
        if kind == FileType::Directory {
            return directory_move::run(
                self,
                source,
                target,
                original,
                existing,
                (parent, name),
                destination,
            );
        }
        if !matches!(kind, FileType::RegularFile | FileType::Symlink) {
            return Err(io::Error::other(tr(
                "cross-filesystem moves support regular files and symlinks. Source retained",
            )));
        }
        let sparse = kind == FileType::RegularFile
            && original.st_blocks.saturating_mul(512) < original.st_size;
        if original.st_nlink > 1
            || sparse
            || original.st_mode & 0o7000 != 0
            || has_extended_attributes(source)?
        {
            return Err(io::Error::other(tr(
                "cross-filesystem move cannot preserve this entry's layout or attributes. Source retained",
            )));
        }
        let target_parent = fs::metadata(target.parent().expect("move destination has parent"))?;
        let target_before = metadata_if_exists(target)?;
        let source_before = fs::symlink_metadata(source)?;
        if !matches_metadata(original, &source_before) {
            return Err(io::Error::other(tr("source changed before move")));
        }
        let target_matches = match (existing, target_before.as_ref()) {
            (Some(before), Some(now)) => matches_metadata(before, now),
            (None, None) => true,
            _ => false,
        };
        let destination = fstat(destination)?;
        if !target_matches || !matches_metadata(&destination, &target_parent) {
            return Err(io::Error::other(tr("destination changed before move")));
        }
        let published = if kind == FileType::Symlink {
            self.copy_symlink(
                source,
                target,
                &source_before,
                &target_parent,
                target_before.as_ref(),
            )?
        } else {
            self.copy_file(
                source,
                target,
                &source_before,
                &target_parent,
                target_before.as_ref(),
                false,
            )?
        };
        if self.cancelled() {
            return Err(io::Error::other(tr(
                "copied, source retained after cancellation",
            )));
        }
        if !stat_entry(parent, name).is_ok_and(|now| same_version(original, &now)) {
            return Err(io::Error::other(tr(
                "copied, source retained because it changed",
            )));
        }
        let copied = fs::symlink_metadata(target).map_err(|error| {
            io::Error::other(crate::i18n::format(
                "copied, source retained: {0}",
                &[&error],
            ))
        })?;
        if !super::same_entry(&published, &copied)
            || published.len() != copied.len()
            || published.mode() != copied.mode()
            || published.modified()? != copied.modified()?
        {
            return Err(io::Error::other(tr(
                "copied, source retained because the destination changed",
            )));
        }
        if (original.st_uid, original.st_gid) != (copied.uid(), copied.gid()) {
            return Err(io::Error::other(tr(
                "copied, source retained because its owner or group differs",
            )));
        }
        unlinkat(parent, name, AtFlags::empty()).map_err(|error| {
            io::Error::other(crate::i18n::format(
                "copied, source retained: {0}",
                &[&error],
            ))
        })?;
        Ok(())
    }

    fn delete_entry(
        &mut self,
        parent: &File,
        name: &OsStr,
        original: &Stat,
        selected_parent: &Stat,
        depth: usize,
    ) -> io::Result<()> {
        self.check_cancel()?;
        if depth >= 128 {
            return Err(io::Error::other(tr("directory nesting limit reached")));
        }
        if original.st_dev != selected_parent.st_dev {
            return Err(io::Error::other(tr("refusing to delete across a mount")));
        }
        let directory = FileType::from_raw_mode(original.st_mode) == FileType::Directory;
        let flags = if directory {
            let child = open_delete_directory(parent, name)?;
            if !same_entry(&fstat(&child)?, original) {
                return Err(io::Error::other(tr("directory changed before delete")));
            }
            for entry in Dir::read_from(&child)? {
                self.check_cancel()?;
                let entry = entry?;
                let name = OsStr::from_bytes(entry.file_name().to_bytes());
                if name == "." || name == ".." {
                    continue;
                }
                let stat = stat_entry(&child, name)?;
                if stat.st_ino != entry.ino() {
                    return Err(io::Error::other(tr(
                        "directory entry changed before delete",
                    )));
                }
                self.delete_entry(&child, name, &stat, original, depth + 1)
                    .map_err(|error| {
                        io::Error::new(
                            error.kind(),
                            format!("{}: {error}", display_path(Path::new(name))),
                        )
                    })?;
            }
            AtFlags::REMOVEDIR
        } else {
            AtFlags::empty()
        };
        self.check_cancel()?;
        if !same_entry(original, &stat_entry(parent, name)?) {
            return Err(io::Error::other(tr("entry changed before delete")));
        }
        unlinkat(parent, name, flags)?;
        self.report.copied += 1;
        Ok(())
    }

    fn record_operation_error(&mut self, source: &Path, result: io::Result<()>) {
        if let Err(error) = result
            && !(self.cancelled() && error.kind() == io::ErrorKind::Interrupted)
        {
            self.report
                .errors
                .push(format!("{}: {error}", display_path(source)));
        }
    }
}

fn open_delete_directory(parent: &File, name: &OsStr) -> io::Result<File> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    #[cfg(target_os = "linux")]
    {
        use rustix::fs::{ResolveFlags, openat2};
        match openat2(parent, name, flags, Mode::empty(), ResolveFlags::NO_XDEV) {
            Ok(dir) => return Ok(File::from(dir)),
            Err(Errno::NOSYS) => {}
            Err(Errno::XDEV) => {
                return Err(io::Error::other(tr("refusing to delete across a mount")));
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(File::from(openat(parent, name, flags, Mode::empty())?))
}

fn has_extended_attributes(path: &Path) -> io::Result<bool> {
    match llistxattr_query(path) {
        Ok(size) => Ok(size != 0),
        Err(Errno::NOTSUP) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn retained_if_cancelled(error: io::Error) -> io::Error {
    if error.kind() == io::ErrorKind::Interrupted {
        io::Error::new(
            error.kind(),
            crate::i18n::format(
                "source retained; move cancelled before publication: {0}",
                &[&error],
            ),
        )
    } else {
        error
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::copy::{Decision, Event, Report};
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::time::Duration;

    pub(super) fn finish(job: Job) -> Report {
        let Event::Finished(report) = job.events.recv_timeout(Duration::from_secs(5)).unwrap()
        else {
            panic!("expected job to finish");
        };
        job.thread.join().unwrap();
        report
    }

    #[test]
    fn rename_rejects_a_replacement_before_or_after_opening_the_dialog() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("item");
        let saved = directory.path().join("original");
        fs::write(&path, b"original")?;
        let inode = fs::symlink_metadata(&path)?.ino();
        let source = RenameSource::capture(path.clone(), inode)?;
        fs::rename(&path, &saved)?;
        fs::write(&path, b"new file")?;
        assert!(RenameSource::capture(path.clone(), inode).is_err());
        let report = finish(source.start("renamed".into())?);
        assert_eq!(report.copied, 0);
        assert_eq!(report.errors.len(), 1);
        assert_eq!(fs::read(path)?, b"new file");
        assert_eq!(fs::read(saved)?, b"original");
        assert!(!directory.path().join("renamed").exists());
        Ok(())
    }

    #[test]
    fn move_does_not_replace_a_changed_collision_target() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let source = directory.path().join("old");
        let target = directory.path().join("new");
        fs::write(&source, b"source")?;
        fs::write(&target, b"before")?;
        let job = RenameSource::capture(source.clone(), fs::symlink_metadata(&source)?.ino())?
            .start("new".into())?;
        let Event::Conflict { respond, .. } =
            job.events.recv_timeout(Duration::from_secs(5)).unwrap()
        else {
            panic!("expected collision");
        };
        fs::write(&target, b"existing file changed")?;
        respond
            .send(Decision::Choose(crate::copy::Choice::Overwrite, false))
            .unwrap();
        let report = finish(job);
        assert_eq!(report.copied, 0);
        assert_eq!(report.errors.len(), 1);
        assert_eq!(fs::read(&source)?, b"source");
        assert_eq!(fs::read(&target)?, b"existing file changed");

        fs::remove_file(&target)?;
        let report = finish(
            RenameSource::capture(source.clone(), fs::symlink_metadata(&source)?.ino())?
                .start("new".into())?,
        );
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(report.copied, 1);
        assert_eq!(fs::read(&target)?, b"source");
        assert!(!source.exists());
        Ok(())
    }

    #[test]
    fn mkdir_validates_leaf_and_never_replaces_existing_entry() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        for name in [
            "",
            ".",
            "..",
            "../outside",
            "/absolute",
            "nested/name",
            "trailing/",
        ] {
            assert_eq!(
                mkdir(directory.path(), OsStr::new(name))
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidInput,
            );
        }
        mkdir(directory.path(), OsStr::new("new dir"))?;
        assert_eq!(
            mkdir(directory.path(), OsStr::new("new dir"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists,
        );
        assert!(directory.path().join("new dir").is_dir());
        Ok(())
    }

    #[test]
    fn rename_with_only_case_changed_updates_the_directory_entry() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let source = directory.path().join("lower");
        fs::write(&source, b"original")?;
        let report = finish(
            RenameSource::capture(source.clone(), fs::symlink_metadata(&source)?.ino())?
                .start("LOWER".into())?,
        );
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(report.copied, 1);
        assert_eq!(
            fs::read_dir(directory.path())?.next().unwrap()?.file_name(),
            "LOWER"
        );
        assert_eq!(fs::read(directory.path().join("LOWER"))?, b"original");
        Ok(())
    }

    #[test]
    fn delete_skips_a_replaced_item_and_removes_both_selected_hard_links() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let paths = ["replacement", "first", "second"].map(|name| dir.path().join(name));
        fs::write(&paths[0], b"selected")?;
        fs::write(&paths[1], b"linked")?;
        fs::hard_link(&paths[1], &paths[2])?;
        let selection = paths
            .iter()
            .map(|path| RemovalTarget::capture(path.clone(), fs::symlink_metadata(path)?.ino()))
            .collect::<io::Result<Vec<_>>>()?;

        let replacement = dir.path().join("tmp");
        fs::write(&replacement, b"new")?;
        fs::rename(replacement, &paths[0])?;
        let report = finish(start_delete(selection)?);
        assert_eq!(report.copied, 2);
        assert_eq!(report.errors.len(), 1);
        assert_eq!(fs::read(&paths[0])?, b"new");
        assert!(!paths[1].exists() && !paths[2].exists());
        Ok(())
    }

    #[test]
    fn delete_unlinks_symlinks_and_accounts_for_removed_entries() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let source = directory.path().join("tree");
        let outside = directory.path().join("outside");
        fs::create_dir_all(source.join("nested"))?;
        fs::create_dir(&outside)?;
        fs::write(outside.join("keep"), b"original")?;
        fs::write(source.join("nested/file"), b"delete")?;
        symlink(&outside, source.join("link"))?;
        let report = finish(start_delete(vec![RemovalTarget::capture(
            source.clone(),
            fs::symlink_metadata(&source)?.ino(),
        )?])?);
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(report.copied, 4);
        assert!(!source.exists());
        assert_eq!(fs::read(outside.join("keep"))?, b"original");
        Ok(())
    }

    #[test]
    fn cross_device_directory_move() -> io::Result<()> {
        use rustix::fs::{XattrFlags, lgetxattr, lsetxattr};
        let directory = tempfile::tempdir()?;
        let second = std::env::var_os("FARMA_TEST_SECOND_FS")
            .map(PathBuf::from)
            .or_else(|| cfg!(target_os = "linux").then(|| PathBuf::from("/dev/shm")));
        let Some(second) = second else {
            return Ok(());
        };
        let destination = tempfile::tempdir_in(second)?;
        assert_ne!(
            fs::metadata(directory.path())?.dev(),
            fs::metadata(destination.path())?.dev()
        );
        let source = directory.path().join("tree");
        fs::create_dir_all(source.join("nested"))?;
        #[cfg(target_os = "linux")]
        let raw_name = OsStr::from_bytes(b"raw-\xff");
        #[cfg(target_os = "macos")]
        let raw_name = OsStr::new("file with spaces");
        let file = source.join("nested").join(raw_name);
        fs::write(&file, b"contents")?;
        let attribute = if cfg!(target_os = "macos") {
            "com.apple.metadata:test"
        } else {
            "user.farma_test"
        };
        lsetxattr(&file, attribute, b"original tag", XattrFlags::empty())?;
        symlink("broken", source.join("link"))?;
        fs::set_permissions(source.join("nested"), fs::Permissions::from_mode(0o751))?;
        let before = fs::metadata(source.join("nested"))?;
        let report = finish(start_move(
            vec![source.clone()],
            destination.path().to_owned(),
        )?);
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(report.copied, 1);
        assert!(!source.exists());
        let moved_file = destination.path().join("tree/nested").join(raw_name);
        assert_eq!(fs::read(&moved_file)?, b"contents");
        let mut value = [0; 32];
        let len = lgetxattr(&moved_file, attribute, &mut value[..])?;
        assert_eq!(&value[..len], b"original tag");
        assert_eq!(
            fs::read_link(destination.path().join("tree/link"))?,
            Path::new("broken")
        );
        let after = fs::metadata(destination.path().join("tree/nested"))?;
        assert_eq!(
            (before.mode(), before.modified()?),
            (after.mode(), after.modified()?)
        );
        assert_eq!(fs::read_dir(destination.path())?.count(), 1);
        Ok(())
    }
}
