//! A cross-device directory rename publishes a complete destination before unlinking any source.
use super::{
    AtFlags, Dir, File, FileType, Mode, OFlags, OsStr, OsStrExt, OsString, Path, PathBuf,
    RenameFlags, Stat, Worker, display_path, fs, fstat, io, matches_metadata, mkdirat,
    open_directory, openat, optional_stat, renameat, renameat_with, same_destination, same_entry,
    same_version, stat_entry, unlinkat,
};
use crate::i18n::tr;
use rustix::fs::{
    Timestamps, fchmod, futimens, llistxattr_query, readlinkat, symlinkat, utimensat,
};
use rustix::io::Errno;
use std::io::{Read, Seek, Write};
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::Ordering;

struct Entry<'a> {
    parent: &'a File,
    path: PathBuf,
}

impl Entry<'_> {
    fn name(&self) -> &OsStr {
        self.path.file_name().expect("move entry has a name")
    }

    fn stat(&self) -> io::Result<Stat> {
        stat_entry(self.parent, self.name())
    }

    fn require(&self, expected: &Stat) -> io::Result<()> {
        if same_version(expected, &self.stat()?)
            && matches_metadata(expected, &fs::symlink_metadata(&self.path)?)
        {
            Ok(())
        } else {
            Err(changed(&self.path))
        }
    }

    fn open(&self, flags: OFlags) -> io::Result<File> {
        let flags = flags | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
        #[cfg(target_os = "linux")]
        {
            use rustix::fs::{ResolveFlags, openat2};
            match openat2(
                self.parent,
                self.name(),
                flags,
                Mode::empty(),
                ResolveFlags::NO_XDEV,
            ) {
                Ok(fd) => return Ok(fd.into()),
                Err(Errno::NOSYS) => {}
                Err(Errno::XDEV) => {
                    return Err(io::Error::other(tr("refusing to cross a nested mount")));
                }
                Err(error) => return Err(error.into()),
            }
        }
        Ok(openat(self.parent, self.name(), flags, Mode::empty())?.into())
    }

    fn child<'a>(&self, parent: &'a File, name: &OsStr) -> Entry<'a> {
        Entry {
            parent,
            path: self.path.join(name),
        }
    }
}

fn changed(path: &Path) -> io::Error {
    io::Error::other(crate::i18n::format(
        "{0} changed during move",
        &[&display_path(path)],
    ))
}

struct Snapshot {
    name: OsString,
    source: Stat,
    copy: Stat,
    children: Vec<Self>,
}

pub(super) fn run(
    worker: &mut Worker,
    source: &Path,
    target: &Path,
    original: &Stat,
    existing: Option<&Stat>,
    (parent, _): (&File, &OsStr),
    destination: &File,
) -> io::Result<()> {
    let src = Entry {
        parent,
        path: source.to_owned(),
    };
    let dst = Entry {
        parent: destination,
        path: target.to_owned(),
    };
    let mut prepare = || -> io::Result<_> {
        src.require(original)?;
        for ancestor in target.ancestors().skip(1) {
            if same_entry(original, &fstat(open_directory(ancestor)?)?) {
                return Err(io::Error::other(tr("cannot move a directory into itself")));
            }
        }
        if existing.is_some() {
            let dir = dst.open(OFlags::RDONLY | OFlags::DIRECTORY)?;
            for item in Dir::read_from(&dir)? {
                if !matches!(item?.file_name().to_bytes(), b"." | b"..") {
                    return Err(io::Error::other(tr("cannot replace a nonempty directory")));
                }
            }
        }
        let (scratch, staging) = open_stage(&dst)?;
        let tree = scratch.child(&staging, OsStr::new("tree"));
        if optional_stat(&staging, tree.name())?.is_some() {
            return Err(changed(&tree.path));
        }
        let staged = (|| {
            let snapshot = stage(worker, &src, &tree, original, 0)?;
            inspect(worker, &src, &tree, &snapshot)?;
            worker.check_cancel()?;
            if !same_destination(existing, optional_stat(destination, dst.name())?.as_ref()) {
                return Err(changed(target));
            }
            if existing.is_some() {
                // The kernel also requires the displaced directory to still be empty.
                renameat(&staging, tree.name(), destination, dst.name())?;
            } else {
                renameat_with(
                    &staging,
                    tree.name(),
                    destination,
                    dst.name(),
                    RenameFlags::NOREPLACE,
                )?;
            }
            Ok(snapshot)
        })();
        if let Err(error) = staged {
            let cleanup = (|| {
                scratch.require(&fstat(&staging)?)?;
                if let Some(partial) = optional_stat(&staging, tree.name())? {
                    discard_stage(&tree, &partial, 0)?;
                }
                remove_empty_stage(&scratch, &staging)
            })();
            if let Err(cleanup) = cleanup {
                return Err(io::Error::other(crate::i18n::format(
                    "{0}; could not clean staging area {1}: {2}",
                    &[&error, &display_path(&scratch.path), &cleanup],
                )));
            }
            return Err(error);
        }
        Ok((staged?, scratch, staging))
    };
    let (mut snapshot, scratch, staging) = prepare().map_err(|e| {
        io::Error::new(
            e.kind(),
            crate::i18n::format("source retained; destination not published: {0}", &[&e]),
        )
    })?;
    let mut removed = 0;
    let cleanup = (|| {
        remove_empty_stage(&scratch, &staging)?;
        // Publishing changes the root ctime. Check its identity and preserved metadata.
        let published = dst.stat()?;
        if !same_entry(&published, &snapshot.copy) || !matching_metadata(&snapshot.copy, &published)
        {
            return Err(changed(target));
        }
        snapshot.copy = published;
        destination.sync_all()?;
        inspect(worker, &src, &dst, &snapshot)?;
        remove_verified(worker, &src, &dst, &snapshot, &mut removed, &|| Ok(()))
    })();
    cleanup.map_err(|error| io::Error::new(error.kind(), crate::i18n::format("destination published at {0}; {1} source entries removed; remaining source retained: {2}", &[&display_path(target), &removed, &error])))
}

// Never recursively delete a stage that may still contain user data.
pub(super) fn with_stage<T>(
    parent: &File,
    target: PathBuf,
    work: impl FnOnce(&File) -> io::Result<T>,
) -> io::Result<T> {
    let (scratch, staging) = open_stage(&Entry {
        parent,
        path: target,
    })?;
    let result = work(&staging);
    if let Err(error) = remove_empty_stage(&scratch, &staging) {
        return Err(io::Error::other(crate::i18n::format(
            "Check rename recovery folder {0}: {1}",
            &[&display_path(&scratch.path), &error],
        )));
    }
    result
}

fn open_stage<'a>(dst: &Entry<'a>) -> io::Result<(Entry<'a>, File)> {
    let scratch = Entry {
        parent: dst.parent,
        path: tempfile::Builder::new()
            .prefix(".farma-move-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(dst.path.parent().expect("destination has parent"))?
            .keep(),
    };
    let staging = scratch.open(OFlags::RDONLY | OFlags::DIRECTORY)?;
    let owned = fstat(&staging)?;
    scratch.require(&owned)?;
    if owned.st_uid != rustix::process::geteuid().as_raw() || owned.st_mode & 0o077 != 0 {
        return Err(changed(&scratch.path));
    }
    Ok((scratch, staging))
}

fn remove_empty_stage(scratch: &Entry<'_>, staging: &File) -> io::Result<()> {
    scratch.require(&fstat(staging)?)?;
    unlinkat(scratch.parent, scratch.name(), AtFlags::REMOVEDIR)?;
    Ok(())
}

// Work through the private staging descriptor. Its public name can be renamed
// by another writer in a shared destination; never recursively unlink by path.
fn discard_stage(entry: &Entry<'_>, expected: &Stat, depth: usize) -> io::Result<()> {
    if depth >= 128 || expected.st_dev != fstat(entry.parent)?.st_dev {
        return Err(changed(&entry.path));
    }
    let is_dir = FileType::from_raw_mode(expected.st_mode) == FileType::Directory;
    if is_dir {
        let dir = entry.open(OFlags::RDONLY | OFlags::DIRECTORY)?;
        if !same_entry(expected, &fstat(&dir)?) {
            return Err(changed(&entry.path));
        }
        fchmod(&dir, Mode::from_raw_mode(0o700))?;
        for item in Dir::read_from(&dir)? {
            let item = item?;
            let name = OsStr::from_bytes(item.file_name().to_bytes());
            if name == "." || name == ".." {
                continue;
            }
            let child = entry.child(&dir, name);
            let stat = child.stat()?;
            if item.ino() != stat.st_ino {
                return Err(changed(&child.path));
            }
            discard_stage(&child, &stat, depth + 1)?;
        }
    }
    if !same_entry(expected, &entry.stat()?) {
        return Err(changed(&entry.path));
    }
    unlinkat(
        entry.parent,
        entry.name(),
        if is_dir {
            AtFlags::REMOVEDIR
        } else {
            AtFlags::empty()
        },
    )?;
    Ok(())
}

fn stage(
    worker: &mut Worker,
    src: &Entry<'_>,
    dst: &Entry<'_>,
    original: &Stat,
    depth: usize,
) -> io::Result<Snapshot> {
    worker.check_cancel()?;
    if depth >= 128 {
        return Err(io::Error::other(tr("directory nesting limit reached")));
    }
    if original.st_dev != fstat(src.parent)?.st_dev {
        return Err(io::Error::other(crate::i18n::format(
            "nested mount at {0}",
            &[&display_path(&src.path)],
        )));
    }
    src.require(original)?;
    let kind = FileType::from_raw_mode(original.st_mode);
    if (kind != FileType::Directory && original.st_nlink > 1)
        || (kind == FileType::RegularFile
            && original.st_blocks.saturating_mul(512) < original.st_size)
        || original.st_mode & 0o7000 != 0
    {
        return Err(io::Error::other(crate::i18n::format(
            "cannot preserve layout or special permissions of {0}",
            &[&display_path(&src.path)],
        )));
    }
    let mut children = Vec::new();
    let file = match kind {
        FileType::Directory => {
            let source = src.open(OFlags::RDONLY | OFlags::DIRECTORY)?;
            if !same_version(original, &fstat(&source)?) {
                return Err(changed(&src.path));
            }
            mkdirat(dst.parent, dst.name(), Mode::from_raw_mode(0o700))?;
            let copy = dst.open(OFlags::RDONLY | OFlags::DIRECTORY)?;
            for item in Dir::read_from(&source)? {
                let item = item?;
                let name = OsStr::from_bytes(item.file_name().to_bytes());
                if name == "." || name == ".." {
                    continue;
                }
                let child = src.child(&source, name);
                let stat = child.stat()?;
                if stat.st_ino != item.ino() {
                    return Err(changed(&child.path));
                }
                children.push(stage(
                    worker,
                    &child,
                    &dst.child(&copy, name),
                    &stat,
                    depth + 1,
                )?);
            }
            Some(copy)
        }
        FileType::RegularFile => Some(stage_file(worker, src, dst, original)?),
        FileType::Symlink => {
            let link = readlinkat(src.parent, src.name(), Vec::new())?;
            symlinkat(link.as_c_str(), dst.parent, dst.name())?;
            if link != readlinkat(dst.parent, dst.name(), Vec::new())? {
                return Err(changed(&dst.path));
            }
            None
        }
        _ => {
            return Err(io::Error::other(crate::i18n::format(
                "unsupported special file {0}",
                &[&display_path(&src.path)],
            )));
        }
    };
    restore_metadata(src, dst, original, file.as_ref())?;
    src.require(original)?;
    let copy = dst.stat()?;
    if !matching_metadata(original, &copy) {
        return Err(io::Error::other(crate::i18n::format(
            "cannot preserve metadata of {0} (mode {1}, uid {2}, gid {3}, mtime {4})",
            &[
                &display_path(&src.path),
                &format_args!("{:o}/{:o}", original.st_mode, copy.st_mode),
                &format_args!("{}/{}", original.st_uid, copy.st_uid),
                &format_args!("{}/{}", original.st_gid, copy.st_gid),
                &format_args!(
                    "{}.{:09}/{}.{:09}",
                    original.st_mtime, original.st_mtime_nsec, copy.st_mtime, copy.st_mtime_nsec
                ),
            ],
        )));
    }
    Ok(Snapshot {
        name: src.name().to_owned(),
        source: *original,
        copy,
        children,
    })
}

fn restore_metadata(
    src: &Entry<'_>,
    dst: &Entry<'_>,
    original: &Stat,
    file: Option<&File>,
) -> io::Result<()> {
    let times = Timestamps {
        last_access: rustix::fs::Timespec {
            tv_sec: time_part(original.st_atime)?,
            tv_nsec: time_part(original.st_atime_nsec)?,
        },
        last_modification: rustix::fs::Timespec {
            tv_sec: time_part(original.st_mtime)?,
            tv_nsec: time_part(original.st_mtime_nsec)?,
        },
    };
    let mode = Mode::from_raw_mode(original.st_mode & 0o777);
    let created = dst.stat()?;
    if (created.st_uid, created.st_gid) != (original.st_uid, original.st_gid) {
        use rustix::fs::{Gid, Uid, chownat};
        let owner = (created.st_uid != original.st_uid).then(|| Uid::from_raw(original.st_uid));
        let group = (created.st_gid != original.st_gid).then(|| Gid::from_raw(original.st_gid));
        chownat(
            dst.parent,
            dst.name(),
            owner,
            group,
            AtFlags::SYMLINK_NOFOLLOW,
        )?;
    }
    copy_attributes(&src.path, &dst.path, original, file)?;
    if let Some(copy) = file {
        fchmod(copy, mode)?;
        futimens(copy, &times)?;
        copy.sync_all()?;
    } else {
        utimensat(dst.parent, dst.name(), &times, AtFlags::SYMLINK_NOFOLLOW)?;
    }
    Ok(())
}

fn stage_file(
    worker: &mut Worker,
    src: &Entry<'_>,
    dst: &Entry<'_>,
    original: &Stat,
) -> io::Result<File> {
    let mut source = src.open(OFlags::RDONLY)?;
    if !same_version(original, &fstat(&source)?) {
        return Err(changed(&src.path));
    }
    let mut copy = File::from(openat(
        dst.parent,
        dst.name(),
        OFlags::CREATE | OFlags::EXCL | OFlags::RDWR | OFlags::CLOEXEC,
        Mode::from_raw_mode(0o600),
    )?);
    loop {
        worker.check_cancel()?;
        let count = source.read(&mut worker.buffer)?;
        if count == 0 {
            break;
        }
        copy.write_all(&worker.buffer[..count])?;
        worker.bytes.fetch_add(count as u64, Ordering::Relaxed);
    }
    source.rewind()?;
    copy.rewind()?;
    verify_bytes(worker, &mut source, &mut copy)?;
    Ok(copy)
}

fn time_part(value: impl TryInto<i64>) -> io::Result<i64> {
    value
        .try_into()
        .map_err(|_| io::Error::other(tr("unsupported file timestamp")))
}

fn verify_bytes(worker: &mut Worker, source: &mut File, copy: &mut File) -> io::Result<()> {
    loop {
        worker.check_cancel()?;
        let half = worker.buffer.len() / 2;
        let (input, output) = worker.buffer.split_at_mut(half);
        let count = source.read(input)?;
        if count == 0 && copy.read(&mut output[..1])? == 0 {
            return Ok(());
        }
        copy.read_exact(&mut output[..count])?;
        if count == 0 || input[..count] != output[..count] {
            return Err(io::Error::other(tr("copied file failed byte verification")));
        }
    }
}

fn matching_metadata(source: &Stat, copy: &Stat) -> bool {
    source.st_mode == copy.st_mode
        && source.st_uid == copy.st_uid
        && source.st_gid == copy.st_gid
        && (FileType::from_raw_mode(source.st_mode) == FileType::Directory
            || source.st_size == copy.st_size)
        && (source.st_mtime, source.st_mtime_nsec) == (copy.st_mtime, copy.st_mtime_nsec)
}

fn inspect(
    worker: &Worker,
    src: &Entry<'_>,
    dst: &Entry<'_>,
    snapshot: &Snapshot,
) -> io::Result<()> {
    worker.check_cancel()?;
    src.require(&snapshot.source)?;
    dst.require(&snapshot.copy)?;
    if !snapshot.children.is_empty() {
        let source = src.open(OFlags::RDONLY | OFlags::DIRECTORY)?;
        let copy = dst.open(OFlags::RDONLY | OFlags::DIRECTORY)?;
        for child in &snapshot.children {
            inspect(
                worker,
                &src.child(&source, &child.name),
                &dst.child(&copy, &child.name),
                child,
            )?;
        }
        src.require(&snapshot.source)?;
        dst.require(&snapshot.copy)?;
    }
    Ok(())
}

fn remove_verified(
    worker: &Worker,
    src: &Entry<'_>,
    dst: &Entry<'_>,
    snapshot: &Snapshot,
    removed: &mut usize,
    check_parents: &dyn Fn() -> io::Result<()>,
) -> io::Result<()> {
    worker.check_cancel()?;
    src.require(&snapshot.source)?;
    dst.require(&snapshot.copy)?;
    let dir = FileType::from_raw_mode(snapshot.source.st_mode) == FileType::Directory;
    if dir {
        let source = src.open(OFlags::RDONLY | OFlags::DIRECTORY)?;
        let copy = dst.open(OFlags::RDONLY | OFlags::DIRECTORY)?;
        let attached = || {
            check_parents()?;
            dst.require(&snapshot.copy)?;
            // Our unlinks update directory times. Its public name, inode and
            // access metadata must still belong to the directory being emptied.
            let now = src.stat()?;
            if !same_entry(&snapshot.source, &now)
                || now.st_mode != snapshot.source.st_mode
                || (now.st_uid, now.st_gid) != (snapshot.source.st_uid, snapshot.source.st_gid)
            {
                return Err(changed(&src.path));
            }
            src.require(&now)
        };
        for child in &snapshot.children {
            remove_verified(
                worker,
                &src.child(&source, &child.name),
                &dst.child(&copy, &child.name),
                child,
                removed,
                &attached,
            )?;
        }
        worker.check_cancel()?;
        attached()?;
        #[cfg(target_os = "macos")]
        check_acl_flags(&src.path, &src.stat()?)?;
        let attrs = attribute_names(&src.path)?;
        if attrs != attribute_names(&dst.path)? {
            return Err(changed(&src.path));
        }
        for attr in &attrs {
            if attribute_value(&src.path, attr)? != attribute_value(&dst.path, attr)? {
                return Err(changed(&src.path));
            }
        }
    } else {
        check_parents()?;
        dst.require(&snapshot.copy)?;
        src.require(&snapshot.source)?;
    }
    unlinkat(
        src.parent,
        src.name(),
        if dir {
            AtFlags::REMOVEDIR
        } else {
            AtFlags::empty()
        },
    )?;
    *removed += 1;
    Ok(())
}

fn copy_attributes(
    source: &Path,
    target: &Path,
    original: &Stat,
    output: Option<&File>,
) -> io::Result<()> {
    use rustix::fs::{XattrFlags, fsetxattr, lsetxattr};
    #[cfg(target_os = "macos")]
    {
        check_acl_flags(source, original)?;
        check_acl_flags(target, &rustix::fs::lstat(target)?)?;
    }
    #[cfg(not(target_os = "macos"))]
    let _ = original;
    let names = attribute_names(source)?;
    let copied = attribute_names(target)?;
    if !copied.is_subset(&names) {
        return Err(io::Error::other(tr(
            "destination inherited different extended attributes",
        )));
    }
    for name in &names {
        let bytes = name.as_bytes();
        let value = attribute_value(source, name)?;
        if copied.contains(name) && value == attribute_value(target, name)? {
            continue;
        }
        let writable = bytes.starts_with(b"user.")
            || (cfg!(target_os = "macos")
                && (bytes.starts_with(b"com.apple.metadata:")
                    || matches!(
                        bytes,
                        b"com.apple.FinderInfo"
                            | b"com.apple.ResourceFork"
                            | b"com.apple.quarantine"
                    )));
        if !writable {
            return Err(io::Error::other(crate::i18n::format(
                "cannot preserve extended attribute {0} of {1}",
                &[&display_path(Path::new(name)), &display_path(source)],
            )));
        }
        if let Some(fd) = output {
            fsetxattr(fd, name, &value, XattrFlags::empty())?;
        } else {
            lsetxattr(target, name, &value, XattrFlags::empty())?;
        }
        if value != attribute_value(target, name)? {
            return Err(changed(target));
        }
    }
    Ok(())
}

fn attribute_names(path: &Path) -> io::Result<std::collections::BTreeSet<OsString>> {
    let size = match llistxattr_query(path) {
        Ok(s) => s,
        Err(Errno::NOTSUP) => 0,
        Err(error) => return Err(error.into()),
    };
    if size > 64 * 1024 {
        return Err(io::Error::other(tr(
            "extended attribute name list too large",
        )));
    }
    let mut names = vec![0; size];
    if size > 0 && rustix::fs::llistxattr(path, &mut names[..])? != size {
        return Err(changed(path));
    }
    Ok(names
        .split(|&b| b == 0)
        .filter(|b| !b.is_empty())
        .map(|b| OsStr::from_bytes(b).to_owned())
        .collect())
}

fn attribute_value(path: &Path, name: &OsStr) -> io::Result<Vec<u8>> {
    use rustix::fs::{lgetxattr, lgetxattr_query};
    let size = lgetxattr_query(path, name)?;
    if size > 16 * 1024 * 1024 {
        return Err(io::Error::other(tr("extended attribute exceeds 16 MiB")));
    }
    let mut value = vec![0; size];
    if lgetxattr(path, name, &mut value[..])? != size {
        return Err(changed(path));
    }
    Ok(value)
}

#[cfg(target_os = "macos")]
fn check_acl_flags(source: &Path, original: &Stat) -> io::Result<()> {
    use std::ffi::CString;
    let path = CString::new(source.as_os_str().as_bytes())?;
    // SAFETY: CHECK only inspects the NUL-terminated input; no output or state is required.
    #[allow(unsafe_code)]
    let acl = unsafe {
        libc::copyfile(
            path.as_ptr(),
            std::ptr::null(),
            std::ptr::null_mut(),
            libc::COPYFILE_CHECK | libc::COPYFILE_ACL | libc::COPYFILE_NOFOLLOW_SRC,
        )
    };
    if acl < 0 {
        return Err(io::Error::last_os_error());
    }
    if acl != 0 || original.st_flags != 0 {
        return Err(io::Error::other(crate::i18n::format(
            "cannot preserve ACL or BSD flags of {0}",
            &[&display_path(source)],
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::copy::Report;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64},
        mpsc,
    };

    fn worker() -> Worker {
        Worker {
            cancel: Arc::new(AtomicBool::new(false)),
            bytes: Arc::new(AtomicU64::new(0)),
            send: mpsc::sync_channel(1).0,
            buffer: vec![0; 1024],
            report: Report::default(),
            newer_only: false,
            remembered: None,
            mask: crate::masks::Masks::default(),
        }
    }

    #[test]
    fn replacement_at_staging_name_is_retained() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let parent = open_directory(root.path())?;
        let dst = Entry {
            parent: &parent,
            path: root.path().join("destination"),
        };
        let (scratch, fd) = open_stage(&dst)?;
        assert_eq!(fstat(&fd)?.st_mode & 0o777, 0o700);
        fs::rename(&scratch.path, root.path().join("relocated"))?;
        fs::create_dir(&scratch.path)?;
        assert!(remove_empty_stage(&scratch, &fd).is_err());
        assert!(scratch.path.is_dir());
        Ok(())
    }

    #[test]
    fn changed_file_and_cancellation_preserve_unverified_sources() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let parent = open_directory(root.path())?;
        let src = Entry {
            parent: &parent,
            path: root.path().join("source"),
        };
        let dst = Entry {
            parent: &parent,
            path: root.path().join("copy"),
        };
        fs::create_dir(&src.path)?;
        fs::write(src.path.join("one"), b"original")?;
        fs::write(src.path.join("two"), b"original")?;
        let mut worker = worker();
        let tree = stage(&mut worker, &src, &dst, &src.stat()?, 0)?;
        inspect(&worker, &src, &dst, &tree)?;
        let mut removed = 0;
        worker.cancel.store(true, Ordering::Relaxed);
        let result = remove_verified(&worker, &src, &dst, &tree, &mut removed, &|| Ok(()));
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(removed, 0);
        worker.cancel.store(false, Ordering::Relaxed);

        let first = &tree.children[0].name;
        let second = &tree.children[1].name;
        fs::write(dst.path.join(second), b"modified")?;
        assert!(inspect(&worker, &src, &dst, &tree).is_err());
        // A change after the full inspection must also stop per-entry cleanup.
        let result = remove_verified(&worker, &src, &dst, &tree, &mut removed, &|| Ok(()));
        assert!(result.is_err());
        assert_eq!(removed, 1);
        assert!(!src.path.join(first).exists());
        assert_eq!(fs::read(dst.path.join(first))?, b"original");
        assert_eq!(fs::read(src.path.join(second))?, b"original");
        assert_eq!(fs::read(dst.path.join(second))?, b"modified");
        Ok(())
    }

    #[test]
    fn verify_reads_all_bytes_including_final_length() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let s = root.path().join("source");
        let d = root.path().join("copy");
        let bytes = vec![42; 8193];
        fs::write(&s, &bytes)?;
        for changed in [vec![42; 8192], vec![42; 8194], {
            let mut bad = bytes.clone();
            bad[8192] ^= 1;
            bad
        }] {
            fs::write(&d, changed)?;
            assert!(
                verify_bytes(&mut worker(), &mut File::open(&s)?, &mut File::open(&d)?).is_err()
            );
        }
        fs::write(&d, &bytes)?;
        verify_bytes(&mut worker(), &mut File::open(&s)?, &mut File::open(&d)?)
    }
}
