//! Recoverable local deletion. A failure to use the Trash leaves the source in place.
use crate::copy::RemovalTarget;
use std::io;

pub(crate) fn move_to_trash(target: &RemovalTarget) -> io::Result<()> {
    platform::move_item(target)
}

#[cfg(target_os = "macos")]
mod platform {
    use super::RemovalTarget;
    use std::{io, path::PathBuf};

    use objc2::rc::autoreleasepool;
    use objc2_foundation::{NSFileManager, NSURL};

    pub(super) fn move_item(target: &RemovalTarget) -> io::Result<()> {
        trash_url(target).map(drop)
    }

    fn trash_url(target: &RemovalTarget) -> io::Result<Option<PathBuf>> {
        let path = &target.path;
        let current = rustix::fs::lstat(path)?;
        target.check(&current)?;
        let is_dir =
            rustix::fs::FileType::from_raw_mode(current.st_mode) == rustix::fs::FileType::Directory;
        autoreleasepool(|_| {
            let url = NSURL::from_path(path, is_dir, None).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    crate::i18n::tr("invalid file URL"),
                )
            })?;
            let mut destination = None;
            NSFileManager::defaultManager()
                .trashItemAtURL_resultingItemURL_error(&url, Some(&mut destination))
                .map_err(|e| io::Error::other(e.to_string()))?;
            Ok(destination.and_then(|url| url.to_file_path()))
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::{fs, path::Path};

        #[test]
        fn missing_item_reports_failure() {
            let fixture = tempfile::tempdir().unwrap();
            let path = fixture.path().join("file");
            fs::write(&path, "selected").unwrap();
            let target =
                RemovalTarget::capture(path.clone(), rustix::fs::lstat(&path).unwrap().st_ino)
                    .unwrap();
            fs::remove_file(path).unwrap();
            let err = super::super::move_to_trash(&target).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::NotFound);
        }

        #[test]
        #[ignore = "round-trips one temporary directory through the current user's Finder Trash"]
        fn recover_from_finder_trash() -> io::Result<()> {
            let fixture = tempfile::tempdir()?;
            let src = fixture.path().join("farma-recoverable-trash-test");
            fs::create_dir(&src)?;
            fs::write(src.join("marker"), b"recover me")?;
            std::os::unix::fs::symlink("missing", src.join("link"))?;
            let trashed = trash_url(&RemovalTarget::capture(
                src.clone(),
                rustix::fs::lstat(&src)?.st_ino,
            )?)?
            .ok_or_else(|| io::Error::other("no resulting Trash URL"))?;
            assert!(!src.exists());
            fs::rename(trashed, &src)?;
            assert_eq!(fs::read(src.join("marker"))?, b"recover me");
            assert_eq!(fs::read_link(src.join("link"))?, Path::new("missing"));
            Ok(())
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::RemovalTarget;
    use std::{
        env,
        ffi::{OsStr, OsString},
        fs::{self, DirBuilder, File},
        io::{self, Write},
        os::unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::{DirBuilderExt, MetadataExt},
        },
        path::{Path, PathBuf},
    };

    use rustix::fs::{
        AtFlags, Mode, OFlags, RenameFlags, Stat, fstat, mkdirat, open, openat, renameat_with,
        statat, unlinkat,
    };
    use rustix::io::Errno;
    use rustix::process::geteuid;

    pub(super) fn move_item(target: &RemovalTarget) -> io::Result<()> {
        let data_home = env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| {
                env::var_os("HOME")
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
                    .map(|p| p.join(".local/share"))
            })
            .ok_or_else(|| {
                io::Error::other(crate::i18n::tr("home Trash location is unavailable"))
            })?;
        let mounts = mount_points(&fs::read("/proc/self/mountinfo")?);
        move_with(target, &data_home, &mounts)
    }

    fn mount_points(table: &[u8]) -> Vec<PathBuf> {
        table
            .split(|b| *b == b'\n')
            .filter_map(|line| {
                let name = line.split(|b| *b == b' ').nth(4)?;
                // mountinfo escapes spaces, tabs, newlines and backslashes using octal.
                let mut raw = Vec::with_capacity(name.len());
                let mut pos = 0;
                while pos < name.len() {
                    if name[pos] == b'\\'
                        && let Some(digits) = name.get(pos + 1..pos + 4)
                    {
                        let b = match digits {
                            b"040" => b' ',
                            b"011" => b'\t',
                            b"012" => b'\n',
                            b"134" => b'\\',
                            _ => return None,
                        };
                        raw.push(b);
                        pos += 4;
                    } else {
                        raw.push(name[pos]);
                        pos += 1;
                    }
                }
                Some(PathBuf::from(OsString::from_vec(raw)))
            })
            .collect()
    }

    fn volume<'a>(path: &Path, mounts: &'a [PathBuf]) -> io::Result<&'a Path> {
        mounts
            .iter()
            .filter(|m| path.starts_with(m))
            .max_by_key(|m| m.as_os_str().len())
            .map(PathBuf::as_path)
            .ok_or_else(|| {
                io::Error::other(crate::i18n::tr("cannot determine filesystem mount point"))
            })
    }

    // XDG_DATA_HOME need not exist yet and any of its existing ancestors may be a symlink.
    fn resolve_home(path: &Path) -> io::Result<PathBuf> {
        for prefix in path.ancestors() {
            match fs::canonicalize(prefix) {
                Ok(dir) => return Ok(dir.join(path.strip_prefix(prefix).expect("ancestor"))),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::other(crate::i18n::tr(
            "cannot resolve the home Trash location",
        )))
    }

    fn dir_flags() -> OFlags {
        // Directory descriptors only anchor *at calls. Shared sticky Trash can be search-only.
        OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
    }

    fn open_directory(path: &Path) -> io::Result<File> {
        Ok(File::from(open(path, dir_flags(), Mode::empty())?))
    }

    fn private_dir(parent: &File, name: &OsStr) -> io::Result<File> {
        let fd = match openat(parent, name, dir_flags(), Mode::empty()) {
            Err(Errno::NOENT) => {
                match mkdirat(parent, name, Mode::from_raw_mode(0o700)) {
                    Ok(()) | Err(Errno::EXIST) => {}
                    Err(e) => return Err(e.into()),
                }
                openat(parent, name, dir_flags(), Mode::empty())?
            }
            other => other?,
        };
        let dir = File::from(fd);
        let meta = dir.metadata()?;
        if meta.uid() != geteuid().as_raw() || meta.mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                crate::i18n::tr("Trash directory must be owned by you and private (mode 0700)"),
            ));
        }
        Ok(dir)
    }

    fn outside_trash(source: &Path, trash: &Path) -> io::Result<()> {
        if source.starts_with(trash) || trash.starts_with(source) {
            return Err(io::Error::other(crate::i18n::tr(
                "the selected path contains or belongs to the Trash",
            )));
        }
        Ok(())
    }

    fn volume_trash(root: &Path, source: &Path) -> io::Result<File> {
        let mount = open_directory(root)?;
        let uid = geteuid().as_raw();
        let shared_name = OsStr::new(".Trash");
        let shared_path = root.join(shared_name);
        if source == shared_path {
            return Err(io::Error::other(crate::i18n::tr(
                "cannot move the shared Trash directory",
            )));
        }
        outside_trash(source, &shared_path.join(uid.to_string()))?;
        let private_name = format!(".Trash-{uid}");
        outside_trash(source, &root.join(&private_name))?;
        if let Ok(fd) = openat(&mount, shared_name, dir_flags(), Mode::empty()) {
            let shared = File::from(fd);
            if shared.metadata()?.mode() & 0o1000 != 0
                && let Ok(dir) = private_dir(&shared, uid.to_string().as_ref())
            {
                return Ok(dir);
            }
        }
        private_dir(&mount, private_name.as_ref())
    }

    fn move_with(target: &RemovalTarget, data_home: &Path, mounts: &[PathBuf]) -> io::Result<()> {
        let path = &target.path;
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                crate::i18n::tr("expected a file or directory name"),
            )
        };
        let absolute = std::path::absolute(path)?;
        let leaf = absolute.file_name().ok_or_else(invalid)?;
        // Resolve parents only. A dangling link is itself a valid item to trash.
        let parent = fs::canonicalize(absolute.parent().ok_or_else(invalid)?)?;
        let source = parent.join(leaf);
        let source_dir = open_directory(&parent)?;
        // Keep the selected inode alive, including dangling symlinks, while preparing the Trash.
        let selected = openat(
            &source_dir,
            leaf,
            OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        let selected_stat = fstat(&selected)?;
        target.check(&selected_stat)?;
        let root = volume(&source, mounts)?;
        if mounts.iter().any(|mount| mount.starts_with(&source)) {
            return Err(io::Error::other(crate::i18n::tr(
                "cannot move a mount point or its parent to Trash",
            )));
        }
        let data_home = resolve_home(data_home)?;
        let (trash, original) = if root == volume(&data_home, mounts)? {
            outside_trash(&source, &data_home.join("Trash"))?;
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&data_home)?;
            (
                private_dir(&open_directory(&data_home)?, OsStr::new("Trash"))?,
                source.as_path(),
            )
        } else {
            (
                volume_trash(root, &source)?,
                source.strip_prefix(root).expect("mount prefix"),
            )
        };
        let info = private_dir(&trash, OsStr::new("info"))?;
        let files = private_dir(&trash, OsStr::new("files"))?;
        let metadata = format!(
            "[Trash Info]\nPath={}\nDeletionDate={}\n",
            encode_path(original),
            deletion_date()?
        );
        store(
            &source_dir,
            leaf,
            &selected_stat,
            &files,
            &info,
            metadata.as_bytes(),
        )
    }

    fn encode_path(path: &Path) -> String {
        use std::fmt::Write as _;
        let mut result = String::new();
        for &b in path.as_os_str().as_bytes() {
            if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
                result.push(char::from(b));
            } else {
                write!(&mut result, "%{b:02X}").expect("writing to a string");
            }
        }
        result
    }

    fn deletion_date() -> io::Result<String> {
        let mut tm = std::mem::MaybeUninit::<libc::tm>::uninit();
        // SAFETY: time accepts null and localtime_r initializes tm on success.
        #[allow(unsafe_code)]
        let t = unsafe {
            let now = libc::time(std::ptr::null_mut());
            if now == -1 || libc::localtime_r(&raw const now, tm.as_mut_ptr()).is_null() {
                return Err(io::Error::last_os_error());
            }
            tm.assume_init()
        };
        Ok(format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
            t.tm_year + 1900,
            t.tm_mon + 1,
            t.tm_mday,
            t.tm_hour,
            t.tm_min,
            t.tm_sec
        ))
    }

    fn store(
        parent: &File,
        leaf: &OsStr,
        selected: &Stat,
        files: &File,
        info: &File,
        metadata: &[u8],
    ) -> io::Result<()> {
        const EXT: &[u8] = b".trashinfo";
        for serial in 0u64.. {
            let suffix = if serial == 0 {
                String::new()
            } else {
                format!(".{serial}")
            };
            let raw = leaf.as_bytes();
            let keep = raw.len().min(255 - suffix.len() - EXT.len());
            let mut name = raw[..keep].to_vec();
            name.extend_from_slice(suffix.as_bytes());
            let mut info_name = name.clone();
            info_name.extend_from_slice(EXT);
            let info_name = OsStr::from_bytes(&info_name);
            let fd = match openat(
                info,
                info_name,
                OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC,
                Mode::from_raw_mode(0o600),
            ) {
                Ok(fd) => fd,
                Err(Errno::EXIST) => continue,
                Err(e) => return Err(e.into()),
            };
            let mut file = File::from(fd);
            let result = (|| -> io::Result<()> {
                file.write_all(metadata)?;
                file.sync_data()?;
                let current = statat(parent, leaf, AtFlags::SYMLINK_NOFOLLOW)?;
                if (current.st_dev, current.st_ino) != (selected.st_dev, selected.st_ino) {
                    return Err(io::Error::other(crate::i18n::tr(
                        "source changed before move to Trash",
                    )));
                }
                // Never replace an existing item or copy/delete across a mount boundary.
                Ok(renameat_with(
                    parent,
                    leaf,
                    files,
                    OsStr::from_bytes(&name),
                    RenameFlags::NOREPLACE,
                )?)
            })();
            match result {
                Ok(()) => return Ok(()),
                Err(e) => {
                    unlinkat(info, info_name, AtFlags::empty())?;
                    if e.kind() != io::ErrorKind::AlreadyExists {
                        return Err(e);
                    }
                }
            }
        }
        Err(io::Error::other(crate::i18n::tr("no available Trash name")))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::os::unix::fs::{PermissionsExt, symlink};

        fn move_with(path: &Path, data_home: &Path, mounts: &[PathBuf]) -> io::Result<()> {
            let target = RemovalTarget::capture(path.to_owned(), rustix::fs::lstat(path)?.st_ino)?;
            super::move_with(&target, data_home, mounts)
        }

        #[test]
        fn home_trash_recovers_names_links_and_conflicts() -> io::Result<()> {
            let tmp = tempfile::tempdir()?;
            let base = tmp.path().canonicalize()?;
            let mounts = [base.clone()];
            let data = base.join("data");
            let source_name = OsStr::from_bytes(b"sp ace%\n\xff");
            let source = base.join(source_name);
            let trash = data.join("Trash");
            fs::write(&source, b"first")?;
            move_with(&source, &data, &mounts)?;
            let info = fs::read_dir(trash.join("info"))?.next().unwrap()?.path();
            let metadata = fs::read_to_string(&info)?;
            assert!(metadata.starts_with(&format!(
                "[Trash Info]\nPath={}/sp%20ace%25%0A%FF\nDeletionDate=",
                encode_path(&base)
            )));
            let timestamp = metadata
                .lines()
                .nth(2)
                .unwrap()
                .strip_prefix("DeletionDate=")
                .unwrap();
            assert_eq!(timestamp.len(), 19);
            assert_eq!(&timestamp[10..11], "T");
            let saved = trash.join("files").join(source_name);
            assert_eq!(fs::read(&saved)?, b"first");
            assert_eq!(trash.metadata()?.mode() & 0o777, 0o700);

            symlink("missing", &source)?;
            move_with(&source, &data, &mounts)?;
            let mut second_name = source_name.to_owned();
            second_name.push(".1");
            fs::rename(trash.join("files").join(second_name), &source)?;
            assert_eq!(fs::read_link(&source)?, Path::new("missing"));
            assert_eq!(fs::read(&saved)?, b"first");
            Ok(())
        }

        #[test]
        fn volume_trash_uses_sticky_shared_dir_and_relative_path() -> io::Result<()> {
            let tmp = tempfile::tempdir()?;
            let base = tmp.path().canonicalize()?;
            let vol = base.join("other volume");
            let mounts = [base.clone(), vol.clone()];
            let shared = vol.join(".Trash");
            fs::create_dir_all(&shared)?;
            fs::set_permissions(&shared, fs::Permissions::from_mode(0o1777))?;
            let dir = vol.join("folder");
            fs::create_dir(&dir)?;
            fs::write(dir.join("child"), b"contents")?;
            move_with(&dir, &base.join("data"), &mounts)?;
            let trash = shared.join(geteuid().as_raw().to_string());
            let info = fs::read_to_string(trash.join("info/folder.trashinfo"))?;
            assert_eq!(info.lines().nth(1), Some("Path=folder"));
            fs::rename(trash.join("files/folder"), &dir)?;
            assert_eq!(fs::read(dir.join("child"))?, b"contents");
            assert!(move_with(&vol, &base.join("data"), &mounts).is_err());
            Ok(())
        }

        #[test]
        fn insecure_shared_trash_uses_private_volume_trash() -> io::Result<()> {
            let tmp = tempfile::tempdir()?;
            let base = tmp.path().canonicalize()?;
            let vol = base.join("vol");
            fs::create_dir(&vol)?;
            symlink(&base, vol.join(".Trash"))?;
            let item = vol.join("item");
            fs::write(&item, b"ok")?;
            move_with(&item, &base.join("data"), &[base.clone(), vol.clone()])?;
            let trash = vol.join(format!(".Trash-{}", geteuid().as_raw()));
            assert_eq!(fs::read(trash.join("files/item"))?, b"ok");
            assert!(!base.join(geteuid().as_raw().to_string()).exists());
            Ok(())
        }

        #[test]
        fn unavailable_or_redirected_trash_preserves_the_source() -> io::Result<()> {
            let tmp = tempfile::tempdir()?;
            let base = tmp.path().canonicalize()?;
            let data = base.join("data");
            let trash = data.join("Trash");
            fs::create_dir_all(&trash)?;
            fs::set_permissions(&trash, fs::Permissions::from_mode(0o755))?;
            let item = base.join("item");
            fs::write(&item, b"still here")?;
            assert_eq!(
                move_with(&item, &data, std::slice::from_ref(&base))
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::PermissionDenied
            );
            fs::set_permissions(&trash, fs::Permissions::from_mode(0o700))?;
            symlink(&base, trash.join("files"))?;
            assert!(move_with(&item, &data, std::slice::from_ref(&base)).is_err());
            assert_eq!(fs::read(&item)?, b"still here");
            assert_eq!(fs::read_dir(trash.join("info"))?.count(), 0);
            Ok(())
        }

        #[test]
        fn replaced_source_rolls_back_metadata() -> io::Result<()> {
            let tmp = tempfile::tempdir()?;
            let parent = File::open(tmp.path())?;
            let leaf = OsStr::new("item");
            let item = tmp.path().join(leaf);
            fs::write(&item, b"old")?;
            let selected = statat(&parent, leaf, AtFlags::SYMLINK_NOFOLLOW)?;
            fs::rename(&item, tmp.path().join("old"))?;
            fs::write(&item, b"replacement")?;
            let files = private_dir(&parent, "files".as_ref())?;
            let info = private_dir(&parent, "info".as_ref())?;
            let err = store(&parent, leaf, &selected, &files, &info, b"metadata").unwrap_err();
            assert!(err.to_string().contains("source changed"));
            assert_eq!(fs::read(&item)?, b"replacement");
            assert_eq!(fs::read_dir(tmp.path().join("info"))?.count(), 0);
            Ok(())
        }

        #[test]
        fn mountinfo_respects_escaped_paths_and_bind_mounts() {
            let mounts = mount_points(b"1 1 8:1 / / rw - ext4 /dev/root rw\n2 1 8:1 /x /with\\040space rw - ext4 /dev/root rw\n");
            assert_eq!(
                volume(Path::new("/with space/name"), &mounts).unwrap(),
                Path::new("/with space")
            );
            assert_eq!(
                volume(Path::new("/with spaces"), &mounts).unwrap(),
                Path::new("/")
            );
        }
    }
}
