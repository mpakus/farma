use crate::i18n::tr;
use std::fs::{self, File, Metadata, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rustix::fs::{CWD, RenameFlags, renameat_with};
use tempfile::{NamedTempFile, TempDir, tempdir_in};

use crate::panels::display_path;

#[path = "file_ops.rs"]
mod file_ops;

pub(crate) use file_ops::{RemovalTarget, mkdir, start_delete, start_move};

const CHUNK_SIZE: usize = 128 * 1024;

pub(crate) enum Decision {
    Overwrite,
    Skip,
    Cancel,
}

pub(crate) enum Event {
    Conflict {
        target: PathBuf,
        respond: SyncSender<Decision>,
    },
    Finished(Report),
}

#[derive(Default)]
pub(crate) struct Report {
    pub copied: usize,
    pub skipped: usize,
    pub cancelled: bool,
    pub errors: Vec<String>,
    pub notes: Vec<String>,
}

pub(crate) struct Job {
    pub cancel: Arc<AtomicBool>,
    pub bytes: Arc<AtomicU64>,
    pub events: Receiver<Event>,
    pub thread: JoinHandle<()>,
}

pub(crate) fn start(sources: Vec<PathBuf>, destination: PathBuf) -> io::Result<Job> {
    start_job("farma-copy", move |worker| {
        worker.copy_selection(&sources, &destination)
    })
}

pub(crate) fn start_named(source: PathBuf, target: PathBuf) -> io::Result<Job> {
    start_job("farma-copy", move |worker| {
        let source_info = fs::symlink_metadata(&source)?;
        if metadata_if_exists(&target)?.is_some_and(|dest| same_entry(&source_info, &dest)) {
            return Err(io::Error::other(tr(
                "source and destination are the same file",
            )));
        }
        if target.is_dir() {
            return worker.copy_selection(&[source], &target);
        }
        let parent = target
            .parent()
            .ok_or_else(|| io::Error::other(tr("copy destination")))?
            .canonicalize()?;
        let name = target
            .file_name()
            .ok_or_else(|| io::Error::other(tr("missing file name")))?;
        worker.copy_entry(&source, &parent.join(name), &fs::metadata(&parent)?, 0);
        Ok(())
    })
}

pub(crate) fn start_trash(sources: Vec<RemovalTarget>) -> io::Result<Job> {
    start_job("farma-trash", move |worker| {
        for source in sources {
            worker.check_cancel()?;
            match crate::trash::move_to_trash(&source) {
                Ok(()) => worker.report.copied += 1,
                Err(error) => worker.report.errors.push(crate::i18n::format(
                    "Trash unavailable for {0}: {1}",
                    &[&display_path(&source.path), &error],
                )),
            }
        }
        Ok(())
    })
}

pub(crate) fn start_prepared(
    destination: PathBuf,
    prepare: impl FnOnce(&AtomicBool) -> io::Result<(Vec<PathBuf>, TempDir)> + Send + 'static,
) -> io::Result<Job> {
    start_job("farma-copy", move |worker| {
        let (sources, _scratch) = prepare(&worker.cancel)?;
        worker.copy_selection(&sources, &destination)
    })
}

pub(crate) fn start_counted(
    name: &str,
    work: impl FnOnce(&AtomicBool) -> io::Result<usize> + Send + 'static,
) -> io::Result<Job> {
    start_job(name, move |worker| {
        worker.report.copied = work(&worker.cancel)?;
        Ok(())
    })
}

fn start_job(
    name: &str,
    work: impl FnOnce(&mut Worker) -> io::Result<()> + Send + 'static,
) -> io::Result<Job> {
    let cancel = Arc::new(AtomicBool::new(false));
    let bytes = Arc::new(AtomicU64::new(0));
    let (send, events) = mpsc::sync_channel(2);
    let mut worker = Worker {
        cancel: Arc::clone(&cancel),
        bytes: Arc::clone(&bytes),
        send,
        buffer: vec![0; CHUNK_SIZE],
        report: Report::default(),
    };
    let thread = thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || {
            if let Err(error) = work(&mut worker)
                && !(worker.cancelled() && error.kind() == io::ErrorKind::Interrupted)
            {
                worker.report.errors.push(error.to_string());
            }
            worker.report.cancelled = worker.cancel.load(Ordering::Relaxed);
            let _ = worker.send.send(Event::Finished(worker.report));
        })?;
    Ok(Job {
        cancel,
        bytes,
        events,
        thread,
    })
}

struct Worker {
    cancel: Arc<AtomicBool>,
    bytes: Arc<AtomicU64>,
    send: SyncSender<Event>,
    buffer: Vec<u8>,
    report: Report,
}

impl Worker {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn check_cancel(&self) -> io::Result<()> {
        if self.cancelled() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                tr("operation cancelled"),
            ));
        }
        Ok(())
    }

    fn copy_selection(&mut self, sources: &[PathBuf], destination: &Path) -> io::Result<()> {
        let destination = destination.canonicalize()?;
        let parent = fs::metadata(&destination)?;
        if !parent.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                tr("copy destination"),
            ));
        }
        for source in sources {
            if self.cancelled() {
                break;
            }
            let Some(name) = source.file_name() else {
                self.report.errors.push(format!(
                    "{}: {}",
                    display_path(source),
                    tr("missing file name")
                ));
                continue;
            };
            self.copy_entry(source, &destination.join(name), &parent, 0);
        }
        Ok(())
    }

    fn copy_entry(&mut self, source: &Path, target: &Path, parent: &Metadata, depth: usize) {
        if let Err(error) = self.try_entry(source, target, parent, depth) {
            if self.cancelled() && error.kind() == io::ErrorKind::Interrupted {
                return;
            }
            self.report.errors.push(format!(
                "{} → {}: {error}",
                display_path(source),
                display_path(target)
            ));
        }
    }

    fn try_entry(
        &mut self,
        source: &Path,
        target: &Path,
        parent: &Metadata,
        depth: usize,
    ) -> io::Result<()> {
        self.check_cancel()?;
        // Limit recursive stack and directory handles on deep trees.
        if depth >= 128 {
            return Err(io::Error::other(tr("directory nesting limit reached")));
        }
        let target_dir = target.parent().expect("copy target has a parent");
        check_directory(target_dir, parent)?;
        let original = fs::symlink_metadata(source)?;
        let existing = metadata_if_exists(target)?;
        if existing
            .as_ref()
            .is_some_and(|dest| same_entry(&original, dest))
        {
            return Err(io::Error::other(tr(
                "source and destination are the same file",
            )));
        }
        let file_type = original.file_type();
        if !file_type.is_file() && !file_type.is_dir() && !file_type.is_symlink() {
            self.report.skipped += 1;
            return Err(io::Error::other(tr("skipping special file")));
        }
        if depth == 0 && file_type.is_dir() {
            for ancestor in target_dir.ancestors() {
                if same_entry(&original, &fs::metadata(ancestor)?) {
                    return Err(io::Error::other(tr("cannot copy a directory into itself")));
                }
            }
        }
        if let Some(existing) = &existing {
            if existing.is_dir() != file_type.is_dir() {
                return Err(io::Error::other(tr(
                    "cannot replace a directory with a file or vice versa",
                )));
            }
            if !existing.is_file() && !existing.is_dir() && !existing.file_type().is_symlink() {
                return Err(io::Error::other(tr("cannot replace a special file")));
            }
            if !self.resolve_conflict(target)? {
                self.report.skipped += 1;
                return Ok(());
            }
        }

        if file_type.is_dir() {
            self.check_publish(target, parent, existing.as_ref())?;
            self.copy_directory(source, target, &original, existing.as_ref(), depth)?;
        } else {
            if file_type.is_symlink() {
                self.copy_symlink(source, target, &original, parent, existing.as_ref())?;
            } else {
                self.copy_file(source, target, &original, parent, existing.as_ref())?;
            }
            self.report.copied += 1;
        }
        Ok(())
    }

    fn resolve_conflict(&self, target: &Path) -> io::Result<bool> {
        let (respond, answer) = mpsc::sync_channel(1);
        if self
            .send
            .send(Event::Conflict {
                target: target.to_owned(),
                respond,
            })
            .is_ok()
        {
            while !self.cancelled() {
                match answer.recv_timeout(Duration::from_millis(25)) {
                    Ok(Decision::Overwrite) => return Ok(true),
                    Ok(Decision::Skip) => return Ok(false),
                    Ok(Decision::Cancel) | Err(RecvTimeoutError::Disconnected) => break,
                    Err(RecvTimeoutError::Timeout) => {}
                }
            }
        }
        self.cancel.store(true, Ordering::Relaxed);
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            tr("copy cancelled"),
        ))
    }

    fn copy_file(
        &mut self,
        source: &Path,
        target: &Path,
        original: &Metadata,
        parent: &Metadata,
        existing: Option<&Metadata>,
    ) -> io::Result<Metadata> {
        self.check_publish(target, parent, existing)?;
        let mut input = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(source)?;
        check_same_version(original, &input.metadata()?)?;
        let staged = self.stage_file(
            &mut input,
            target.parent().expect("target parent"),
            original,
        )?;
        check_same_version(original, &input.metadata()?)?;
        check_same_version(original, &fs::symlink_metadata(source)?)?;
        self.check_publish(target, parent, existing)?;
        let published = if existing.is_some() {
            staged.persist(target).map_err(|error| error.error)?
        } else {
            staged
                .persist_noclobber(target)
                .map_err(|error| error.error)?
        };
        published.metadata()
    }

    fn stage_file(
        &mut self,
        input: &mut impl Read,
        dir: &Path,
        original: &Metadata,
    ) -> io::Result<NamedTempFile> {
        let mut staged = tempfile::Builder::new()
            .prefix(".farma-copy-")
            .tempfile_in(dir)?;
        loop {
            self.check_cancel()?;
            let count = match input.read(&mut self.buffer) {
                Ok(0) => break,
                Ok(count) => count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            self.check_cancel()?;
            staged.write_all(&self.buffer[..count])?;
            self.bytes.fetch_add(count as u64, Ordering::Relaxed);
        }
        self.check_cancel()?;
        staged.flush()?;
        apply_file_metadata(staged.as_file(), original)?;
        staged.as_file().sync_all()?;
        Ok(staged)
    }

    fn copy_symlink(
        &self,
        source: &Path,
        target: &Path,
        original: &Metadata,
        parent: &Metadata,
        existing: Option<&Metadata>,
    ) -> io::Result<Metadata> {
        let link = fs::read_link(source)?;
        check_same_version(original, &fs::symlink_metadata(source)?)?;
        self.check_publish(target, parent, existing)?;
        let scratch = tempdir_in(target.parent().expect("target parent"))?;
        let staged = scratch.path().join("link");
        symlink(link, &staged)?;
        let copied = fs::symlink_metadata(&staged)?;
        self.check_publish(target, parent, existing)?;
        if existing.is_some() {
            fs::rename(staged, target)?;
        } else {
            renameat_with(CWD, staged, CWD, target, RenameFlags::NOREPLACE)?;
        }
        Ok(copied)
    }

    fn copy_directory(
        &mut self,
        source: &Path,
        target: &Path,
        original: &Metadata,
        existing: Option<&Metadata>,
        depth: usize,
    ) -> io::Result<()> {
        check_same_version(original, &fs::symlink_metadata(source)?)?;
        if existing.is_none() {
            fs::DirBuilder::new().mode(0o700).create(target)?;
        }
        let destination = open_directory(target)?;
        let directory = destination.metadata()?;
        if let Some(existing) = existing {
            check_same_version(existing, &directory)?;
        } else {
            self.report.copied += 1;
        }
        for entry in fs::read_dir(source)? {
            if self.cancelled() {
                break;
            }
            let entry = entry?;
            check_directory(source, original)?;
            self.copy_entry(
                &entry.path(),
                &target.join(entry.file_name()),
                &directory,
                depth + 1,
            );
        }
        if existing.is_none() && !self.cancelled() {
            apply_file_metadata(&destination, original)?;
        }
        Ok(())
    }

    fn check_publish(
        &self,
        target: &Path,
        parent: &Metadata,
        existing: Option<&Metadata>,
    ) -> io::Result<()> {
        check_directory(target.parent().expect("target parent"), parent)?;
        match (existing, metadata_if_exists(target)?) {
            (Some(before), Some(now)) => check_same_version(before, &now)?,
            (None, None) => {}
            _ => {
                return Err(io::Error::other(tr("destination changed during copy")));
            }
        }
        self.check_cancel()
    }
}

fn metadata_if_exists(path: &Path) -> io::Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn same_entry(before: &Metadata, now: &Metadata) -> bool {
    before.dev() == now.dev() && before.ino() == now.ino()
}

fn check_same_version(before: &Metadata, now: &Metadata) -> io::Result<()> {
    if same_entry(before, now)
        && before.mode() == now.mode()
        && before.len() == now.len()
        && (before.mtime(), before.mtime_nsec()) == (now.mtime(), now.mtime_nsec())
        && (before.ctime(), before.ctime_nsec()) == (now.ctime(), now.ctime_nsec())
    {
        Ok(())
    } else {
        Err(io::Error::other(tr("file changed during copy")))
    }
}

fn check_directory(path: &Path, expected: &Metadata) -> io::Result<()> {
    let current = fs::symlink_metadata(path)?;
    if current.is_dir() && same_entry(expected, &current) {
        Ok(())
    } else {
        Err(io::Error::other(tr("parent directory changed during copy")))
    }
}

fn open_directory(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
}

fn apply_file_metadata(file: &File, original: &Metadata) -> io::Result<()> {
    file.set_modified(original.modified()?)?;
    file.set_permissions(Permissions::from_mode(original.mode() & 0o777))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn cancellation_during_staging_preserves_old_destination() -> io::Result<()> {
        struct CancelAfterChunk {
            bytes: Arc<AtomicU64>,
            cancel: Arc<AtomicBool>,
        }
        impl Read for CancelAfterChunk {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                if self.bytes.load(Ordering::Relaxed) != 0 {
                    self.cancel.store(true, Ordering::Relaxed);
                }
                buffer.fill(42);
                Ok(buffer.len())
            }
        }

        let dir = tempdir()?;
        let target = dir.path().join("target");
        fs::write(&target, "original")?;
        let (send, _receive) = mpsc::sync_channel(2);
        let mut worker = Worker {
            cancel: Arc::new(AtomicBool::new(false)),
            bytes: Arc::new(AtomicU64::new(0)),
            send,
            buffer: vec![0; CHUNK_SIZE],
            report: Report::default(),
        };
        let mut input = CancelAfterChunk {
            bytes: Arc::clone(&worker.bytes),
            cancel: Arc::clone(&worker.cancel),
        };
        let error = worker
            .stage_file(&mut input, dir.path(), &fs::metadata(&target)?)
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(worker.bytes.load(Ordering::Relaxed), CHUNK_SIZE as u64);
        assert_eq!(fs::read_to_string(target)?, "original");
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn changed_collision_target_is_preserved() -> io::Result<()> {
        let dir = tempdir()?;
        let destination = dir.path().join("dst");
        fs::create_dir(&destination)?;
        let source = dir.path().join("file");
        let target = destination.join("file");
        fs::write(&source, "source")?;
        fs::write(&target, "old")?;
        let job = start(vec![source], destination)?;
        let Event::Conflict { respond, .. } =
            job.events.recv_timeout(Duration::from_secs(5)).unwrap()
        else {
            panic!("expected conflict")
        };
        fs::write(&target, "new external content")?;
        respond.send(Decision::Overwrite).unwrap();
        let Event::Finished(report) = job.events.recv_timeout(Duration::from_secs(5)).unwrap()
        else {
            panic!("expected result")
        };
        job.thread.join().unwrap();
        assert_eq!(report.copied, 0);
        assert_eq!(report.errors.len(), 1);
        assert_eq!(fs::read_to_string(target)?, "new external content");
        Ok(())
    }

    #[test]
    fn directory_copy_preserves_broken_links_and_file_mode() -> io::Result<()> {
        let dir = tempdir()?;
        let destination = dir.path().join("dst");
        let source = dir.path().join("tree");
        fs::create_dir(&source)?;
        fs::create_dir(&destination)?;
        fs::write(source.join("file"), "contents")?;
        fs::set_permissions(source.join("file"), Permissions::from_mode(0o640))?;
        symlink("missing", source.join("link"))?;

        let job = start(vec![source], destination.clone())?;
        let Event::Finished(report) = job.events.recv_timeout(Duration::from_secs(5)).unwrap()
        else {
            panic!("expected result")
        };
        job.thread.join().unwrap();
        assert_eq!(report.copied, 3);
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(
            fs::read_to_string(destination.join("tree/file"))?,
            "contents"
        );
        assert_eq!(
            fs::metadata(destination.join("tree/file"))?.mode() & 0o777,
            0o640
        );
        assert_eq!(
            fs::read_link(destination.join("tree/link"))?,
            Path::new("missing")
        );
        Ok(())
    }
}
