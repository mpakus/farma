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

use crate::{masks::Masks, panels::display_path};

#[path = "file_ops.rs"]
mod file_ops;
#[path = "search_copy.rs"]
mod search_copy;
pub(crate) use search_copy::{LocalSources, TransferSources};

pub(crate) use file_ops::{RemovalTarget, RenameSource, batch, mkdir, start_delete, start_move};

const CHUNK_SIZE: usize = 128 * 1024;

#[derive(Clone, Copy)]
pub(crate) enum Choice {
    Overwrite,
    Skip,
    AutoRename,
    Append,
}

pub(crate) enum Decision {
    Choose(Choice, bool),
    Rename(String),
    Cancel,
}

pub(crate) enum Event {
    Conflict {
        regular: bool,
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

/// Preflight the roots together, then stage and publish each file independently.
pub(crate) fn start_options(
    sources: impl Into<LocalSources>,
    destinations: Vec<PathBuf>,
    newer_only: bool,
    mask: Masks,
) -> io::Result<Job> {
    let selection = sources.into();
    start_job("farma-copy", move |worker| {
        let sources = selection.paths()?;
        worker.newer_only = newer_only;
        worker.mask = mask;
        let roots = worker.destination_roots(&sources, &destinations)?;
        for (root, metadata) in roots {
            worker.check_cancel()?;
            check_directory(&root, &metadata)?;
            selection.copy_to(worker, &sources, &root, &metadata)?;
        }
        Ok(())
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

pub(crate) fn start_upload(upload: crate::sftp::Upload) -> io::Result<Job> {
    start_job("farma-sftp-upload", move |worker| {
        let cancel = worker.cancel.clone();
        let bytes = worker.bytes.clone();
        let mut report = Report::default();
        let result = upload.run(&cancel, &bytes, &mut report, |target| {
            worker.resolve_conflict(target, true)
        });
        worker.report = report;
        result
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

pub(crate) fn start_entries<T: Send + 'static>(
    name: &str,
    entries: Vec<T>,
    mut apply: impl FnMut(&T) -> io::Result<()> + Send + 'static,
) -> io::Result<Job> {
    start_job(name, move |worker| {
        for entry in &entries {
            worker.check_cancel()?;
            match apply(entry) {
                Ok(()) => worker.report.copied += 1,
                Err(error) => worker.report.errors.push(error.to_string()),
            }
        }
        Ok(())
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
        newer_only: false,
        remembered: None,
        mask: Masks::default(),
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

pub(crate) fn open_checked(path: &Path, expected: &Metadata) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    check_same_version(expected, &file.metadata()?)?;
    Ok(file)
}

fn staging_file(dir: &Path) -> io::Result<NamedTempFile> {
    tempfile::Builder::new()
        .prefix(".farma-copy-")
        .tempfile_in(dir)
}

#[derive(Default)]
struct TargetChoice {
    rename: Option<PathBuf>,
    append: bool,
}

struct Worker {
    cancel: Arc<AtomicBool>,
    bytes: Arc<AtomicU64>,
    send: SyncSender<Event>,
    buffer: Vec<u8>,
    report: Report,
    newer_only: bool,
    remembered: Option<Choice>,
    mask: Masks,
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

    fn destination_roots(
        &self,
        sources: &[PathBuf],
        destinations: &[PathBuf],
    ) -> io::Result<Vec<(PathBuf, Metadata)>> {
        use std::collections::HashSet;

        if destinations.is_empty() {
            return Err(io::Error::other(tr("Enter a destination directory.")));
        }
        // Canonicalize the parent, not the source leaf: a symlink is itself a copyable entry.
        let sources = sources
            .iter()
            .map(|path| {
                self.check_cancel()?;
                let name = path
                    .file_name()
                    .ok_or_else(|| io::Error::other(tr("missing file name")))?;
                let parent = path.parent().expect("entry has a parent").canonicalize()?;
                let path = parent.join(name);
                let directory = fs::symlink_metadata(&path)?.is_dir();
                Ok((path, directory))
            })
            .collect::<io::Result<Vec<_>>>()?;
        let folders = sources
            .iter()
            .filter(|(_, directory)| *directory)
            .filter_map(|(path, _)| path.file_name())
            .collect::<HashSet<_>>();
        let inside_output = |path: &Path, root: &Path| {
            path.strip_prefix(root)
                .ok()
                .and_then(|tail| tail.iter().next())
                .is_some_and(|first| folders.contains(first))
        };
        let mut identities = HashSet::new();
        let mut roots = Vec::with_capacity(destinations.len());
        for destination in destinations {
            self.check_cancel()?;
            let root = destination.canonicalize().map_err(|e| {
                io::Error::new(e.kind(), format!("{}: {e}", display_path(destination)))
            })?;
            let info = fs::metadata(&root)?;
            if !info.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::NotADirectory,
                    crate::i18n::format(
                        "Not a destination directory: {0}",
                        &[&display_path(destination)],
                    ),
                ));
            }
            if !identities.insert((info.dev(), info.ino())) {
                return Err(io::Error::other(tr("Duplicate copy destination.")));
            }
            for (source, directory) in &sources {
                if *directory && root.starts_with(source) {
                    return Err(io::Error::other(tr("cannot copy a directory into itself")));
                }
                if source.parent() == Some(&root) {
                    return Err(io::Error::other(tr(
                        "source and destination are the same file",
                    )));
                }
                if inside_output(source, &root) {
                    return Err(io::Error::other(tr(
                        "A copy target contains a selected source.",
                    )));
                }
            }
            roots.push((root, info));
        }
        Ok(roots)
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
        self.copy_into(sources, &destination, &parent)
    }

    fn copy_into(
        &mut self,
        sources: &[PathBuf],
        destination: &Path,
        parent: &Metadata,
    ) -> io::Result<()> {
        for source in sources {
            self.check_cancel()?;
            let Some(name) = source.file_name() else {
                self.report.errors.push(format!(
                    "{}: {}",
                    display_path(source),
                    tr("missing file name")
                ));
                continue;
            };
            self.copy_entry(source, &destination.join(name), parent, 0);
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
        if !original.is_dir()
            && (!self
                .mask
                .matches(source.file_name().expect("copy entry has a name"))
                || !self.mask.metadata_matches(&original))
        {
            self.report.skipped += 1;
            return Ok(());
        }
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
        let mut append = false;
        let mut renamed = None;
        if let Some(existing) = &existing {
            if existing.is_dir() != file_type.is_dir() {
                return Err(io::Error::other(tr(
                    "cannot replace a directory with a file or vice versa",
                )));
            }
            if !existing.is_file() && !existing.is_dir() && !existing.file_type().is_symlink() {
                return Err(io::Error::other(tr("cannot replace a special file")));
            }
            if self.newer_only {
                if !file_type.is_dir()
                    && (original.mtime(), original.mtime_nsec())
                        <= (existing.mtime(), existing.mtime_nsec())
                {
                    self.report.skipped += 1;
                    return Ok(());
                }
            } else {
                // Never extend approval for regular files to a symlink or directory.
                let regular = original.is_file() && existing.is_file();
                let Some(choice) = self.choose_target(target, regular)? else {
                    return Ok(());
                };
                renamed = choice.rename;
                append = choice.append;
            }
        }
        let existing = existing.filter(|_| renamed.is_none());
        let target = renamed.as_deref().unwrap_or(target);

        if file_type.is_dir() {
            self.check_publish(target, parent, existing.as_ref())?;
            self.copy_directory(source, target, &original, existing.as_ref(), depth)?;
        } else {
            if file_type.is_symlink() {
                self.copy_symlink(source, target, &original, parent, existing.as_ref())?;
            } else {
                self.copy_file(source, target, &original, parent, existing.as_ref(), append)?;
            }
            self.report.copied += 1;
        }
        Ok(())
    }

    fn choose_target(&mut self, target: &Path, regular: bool) -> io::Result<Option<TargetChoice>> {
        let mut result = TargetChoice::default();
        match self.resolve_conflict(target, regular)? {
            Decision::Rename(name) => {
                file_ops::validate_leaf(name.as_ref())?;
                result.rename = Some(target.with_file_name(name));
            }
            Decision::Choose(Choice::AutoRename, _) => {
                result.rename = Some(self.numbered_copy(target)?);
            }
            Decision::Choose(Choice::Skip, _) => {
                self.report.skipped += 1;
                return Ok(None);
            }
            Decision::Choose(Choice::Append, _) => result.append = true,
            Decision::Choose(Choice::Overwrite, _) => (),
            Decision::Cancel => unreachable!("cancellation interrupts the worker"),
        }
        Ok(Some(result))
    }

    fn numbered_copy(&self, target: &Path) -> io::Result<PathBuf> {
        let mut index = 1_u64;
        loop {
            self.check_cancel()?;
            let mut name = target.file_stem().unwrap().to_owned();
            name.push(format!(" ({index})"));
            if let Some(extension) = target.extension() {
                name.push(".");
                name.push(extension);
            }
            let candidate = target.with_file_name(name);
            if metadata_if_exists(&candidate)?.is_none() {
                return Ok(candidate);
            }
            index += 1;
        }
    }

    fn resolve_conflict(&mut self, target: &Path, regular: bool) -> io::Result<Decision> {
        if regular && let Some(choice) = self.remembered {
            return Ok(Decision::Choose(choice, true));
        }
        let (respond, answer) = mpsc::sync_channel(1);
        if self
            .send
            .send(Event::Conflict {
                regular,
                target: target.to_owned(),
                respond,
            })
            .is_ok()
        {
            while !self.cancelled() {
                match answer.recv_timeout(Duration::from_millis(25)) {
                    Ok(Decision::Cancel) | Err(RecvTimeoutError::Disconnected) => break,
                    Ok(answer) => {
                        if regular && let Decision::Choose(choice, true) = answer {
                            self.remembered = Some(choice);
                        }
                        return Ok(answer);
                    }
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

    fn download(
        &mut self,
        workspace: &crate::sftp::Workspace,
        item: &crate::plugins::PanelItem,
        dir: &Path,
        parent: &Metadata,
    ) -> io::Result<()> {
        file_ops::validate_leaf(item.name.as_ref())?;
        check_directory(dir, parent)?;
        let target = dir.join(&item.name);
        let existing = metadata_if_exists(&target)?;
        let choice = if let Some(before) = &existing {
            if !before.is_file() {
                return Err(io::Error::other(tr("Expected a regular file.")));
            }
            let Some(choice) = self.choose_target(&target, true)? else {
                return Ok(());
            };
            choice
        } else {
            TargetChoice::default()
        };
        let before = existing.as_ref().filter(|_| choice.rename.is_none());
        let target = choice.rename.as_deref().unwrap_or(&target);
        self.check_publish(target, parent, before)?;
        let mut staged = staging_file(dir)?;
        if choice.append {
            let original = before.expect("append requires existing file");
            self.copy_bytes(&mut open_checked(target, original)?, &mut staged)?;
            if staged.as_file().metadata()?.len() != original.len() {
                return Err(io::Error::other(tr("file changed during copy")));
            }
        }
        self.check_cancel()?;
        workspace.download(item, staged.as_file_mut(), &self.bytes, &self.cancel)?;
        if choice.append {
            staged
                .as_file()
                .set_permissions(Permissions::from_mode(before.unwrap().mode() & 0o777))?;
        }
        staged.as_file().sync_all()?;
        self.publish_file(staged, target, parent, before)?;
        self.report.copied += 1;
        Ok(())
    }

    fn copy_file(
        &mut self,
        source: &Path,
        target: &Path,
        original: &Metadata,
        parent: &Metadata,
        existing: Option<&Metadata>,
        append: bool,
    ) -> io::Result<Metadata> {
        self.check_publish(target, parent, existing)?;
        let mut input = open_checked(source, original)?;
        let dir = target.parent().expect("target parent");
        let staged = if append {
            let before = existing.expect("append requires a regular target");
            let prefix = open_checked(target, before)?;
            let staged = self.stage_file(&mut prefix.chain(&mut input), dir, before, true)?;
            if staged.as_file().metadata()?.len() != before.len() + original.len() {
                return Err(io::Error::other(tr("file changed during copy")));
            }
            staged
        } else {
            self.stage_file(&mut input, dir, original, false)?
        };
        check_same_version(original, &input.metadata()?)?;
        check_same_version(original, &fs::symlink_metadata(source)?)?;
        self.publish_file(staged, target, parent, existing)
    }

    fn publish_file(
        &self,
        staged: NamedTempFile,
        target: &Path,
        parent: &Metadata,
        existing: Option<&Metadata>,
    ) -> io::Result<Metadata> {
        check_same_version(
            &staged.as_file().metadata()?,
            &fs::symlink_metadata(staged.path())?,
        )?;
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

    fn copy_bytes(&mut self, input: &mut impl Read, staged: &mut NamedTempFile) -> io::Result<()> {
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
        Ok(())
    }

    fn stage_file(
        &mut self,
        input: &mut impl Read,
        dir: &Path,
        original: &Metadata,
        append: bool,
    ) -> io::Result<NamedTempFile> {
        let mut staged = staging_file(dir)?;
        self.copy_bytes(input, &mut staged)?;
        staged.flush()?;
        if append {
            staged
                .as_file()
                .set_permissions(Permissions::from_mode(original.mode() & 0o777))?;
        } else {
            apply_file_metadata(staged.as_file(), original)?;
        }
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
        let times = rustix::fs::Timestamps {
            last_access: rustix::fs::Timespec {
                tv_sec: original.atime(),
                tv_nsec: original.atime_nsec(),
            },
            last_modification: rustix::fs::Timespec {
                tv_sec: original.mtime(),
                tv_nsec: original.mtime_nsec(),
            },
        };
        rustix::fs::utimensat(CWD, &staged, &times, rustix::fs::AtFlags::SYMLINK_NOFOLLOW)?;
        check_same_version(original, &fs::symlink_metadata(source)?)?;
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

pub(crate) fn check_same_version(before: &Metadata, now: &Metadata) -> io::Result<()> {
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

    fn finish(job: Job) -> Report {
        let Event::Finished(report) = job.events.recv_timeout(Duration::from_secs(5)).unwrap()
        else {
            panic!("unexpected copy conflict");
        };
        job.thread.join().unwrap();
        report
    }

    fn write_at(path: &Path, contents: &str, nanos: u32) -> io::Result<()> {
        let mut file = File::create(path)?;
        file.write_all(contents.as_bytes())?;
        file.set_modified(std::time::UNIX_EPOCH + Duration::new(1_700_000_000, nanos))
    }

    #[test]
    fn copy_newer_compares_each_destination_and_filters_nested_leaves() -> io::Result<()> {
        let root = tempdir()?;
        let tree = root.path().join("selection");
        let first = root.path().join("first");
        let second = root.path().join("second");
        for folder in [&tree, &first.join("selection"), &second.join("selection")] {
            fs::create_dir_all(folder.join("nested"))?;
        }
        let relative = Path::new("selection/nested/value.txt");
        let src = root.path().join(relative);
        let a = first.join(relative);
        let b = second.join(relative);
        write_at(&src, "source", 500_000_000)?;
        write_at(&a, "older", 100_000_000)?;
        write_at(&b, "newer", 900_000_000)?;
        write_at(&tree.join("exclude.txt"), "excluded", 0)?;
        write_at(&tree.join("nested/ignore.bin"), "excluded", 0)?;
        let link = tree.join("broken.txt");
        symlink("missing", &link)?;
        let run = || {
            start_options(
                vec![tree.clone()],
                vec![first.clone(), second.clone()],
                true,
                Masks::parse("*.txt|exclude*".into())?,
            )
        };
        let report = finish(run()?);
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(report.copied, 3);
        assert_eq!(fs::read_to_string(&a)?, "source");
        assert_eq!(
            fs::metadata(&src)?.modified()?,
            fs::metadata(&a)?.modified()?
        );
        assert_eq!(fs::read_to_string(&b)?, "newer");
        for dest in [first.join("selection"), second.join("selection")] {
            assert!(!dest.join("exclude.txt").exists());
            assert!(!dest.join("nested/ignore.bin").exists());
            let copy_link = dest.join("broken.txt");
            assert_eq!(fs::read_link(&copy_link)?, Path::new("missing"));
            assert_eq!(
                fs::symlink_metadata(copy_link)?.modified()?,
                fs::symlink_metadata(&link)?.modified()?
            );
        }
        assert_eq!(finish(run()?).copied, 0);
        Ok(())
    }

    #[test]
    fn all_roots_are_validated_before_first_publication() -> io::Result<()> {
        let root = tempdir()?;
        let source = root.path().join("source");
        let first = root.path().join("first");
        fs::create_dir(&source)?;
        fs::create_dir(&first)?;
        let alias = root.path().join("alias");
        symlink(&first, &alias)?;
        for invalid in [&alias, &root.path().join("missing"), &source] {
            let report = finish(start_options(
                vec![source.clone()],
                vec![first.clone(), invalid.clone()],
                true,
                Masks::default(),
            )?);
            assert_eq!(report.copied, 0);
            assert_eq!(report.errors.len(), 1);
            assert!(!first.join("source").exists());
        }
        // Merging a selected directory into its own ancestor could change a source
        // that is still needed for a later destination.
        let nested = first.join("tree/tree");
        fs::create_dir_all(&nested)?;
        let report = finish(start_options(
            vec![nested],
            vec![first.clone()],
            true,
            Masks::default(),
        )?);
        assert_eq!(report.copied, 0);
        assert_eq!(report.errors.len(), 1);
        Ok(())
    }

    #[test]
    fn multi_target_cancellation_preserves_completed_files_and_later_targets() -> io::Result<()> {
        let root = tempdir()?;
        let file = root.path().join("file");
        fs::write(&file, "source")?;
        let destinations = ["a", "b", "c"].map(|s| root.path().join(s));
        for dest in &destinations {
            fs::create_dir(dest)?;
        }
        fs::write(destinations[1].join("file"), "original")?;
        let job = start_options(vec![file], destinations.to_vec(), false, Masks::default())?;
        let Event::Conflict {
            target, respond, ..
        } = job.events.recv_timeout(Duration::from_secs(5)).unwrap()
        else {
            panic!("expected second-destination conflict");
        };
        assert_eq!(target, destinations[1].canonicalize()?.join("file"));
        respond.send(Decision::Cancel).unwrap();
        let report = finish(job);
        assert!(report.cancelled && report.errors.is_empty());
        assert_eq!(report.copied, 1);
        assert_eq!(fs::read_to_string(destinations[0].join("file"))?, "source");
        assert_eq!(
            fs::read_to_string(destinations[1].join("file"))?,
            "original"
        );
        assert!(!destinations[2].join("file").exists());
        Ok(())
    }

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
            newer_only: false,
            remembered: None,
            mask: Masks::default(),
        };
        let mut input = CancelAfterChunk {
            bytes: Arc::clone(&worker.bytes),
            cancel: Arc::clone(&worker.cancel),
        };
        let error = worker
            .stage_file(&mut input, dir.path(), &fs::metadata(&target)?, false)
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
        respond
            .send(Decision::Choose(Choice::Overwrite, false))
            .unwrap();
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
