//! Edit Unix metadata on the selected local entries, without traversing links or directories.
use std::collections::HashMap;
use std::fs::{self, File, Metadata, OpenOptions, Permissions};
use std::io;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use rustix::fs::{Timespec, Timestamps, UTIME_OMIT};
use time::{Date, Month, OffsetDateTime};

use crate::{
    copy, i18n,
    panels::{Panel, display_path},
};

const FIELDS: [&str; 3] = ["Permissions (octal)", "Modified (UTC)", "Accessed (UTC)"];

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, i18n::tr(message))
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Identity {
    device: u64,
    inode: u64,
    changed: (i64, i64),
    size: u64,
}

impl From<&Metadata> for Identity {
    fn from(m: &Metadata) -> Self {
        Self {
            device: m.dev(),
            inode: m.ino(),
            changed: (m.ctime(), m.ctime_nsec()),
            size: m.size(),
        }
    }
}

#[derive(Clone)]
struct Target {
    path: PathBuf,
    identity: Identity,
}

fn capture(path: &Path, inode: u64) -> io::Result<Metadata> {
    let meta = fs::symlink_metadata(path)?;
    if meta.ino() != inode {
        return Err(invalid("The entry changed before applying attributes."));
    }
    if !(meta.is_file() || meta.is_dir()) {
        return Err(invalid(
            "Attributes require local regular files or directories.",
        ));
    }
    Ok(meta)
}

fn at_path(path: &Path, error: &io::Error) -> io::Error {
    io::Error::new(
        error.kind(),
        i18n::format("{0}: {1}", &[&display_path(path), error]),
    )
}

pub(crate) struct Form {
    targets: Vec<Target>,
    current: [String; 3],
    draft: [String; 3],
    field: usize,
    error: String,
}

impl Form {
    pub(crate) fn new(panel: &Panel) -> io::Result<Self> {
        if panel.local_directory().is_none() {
            return Err(invalid("The archive is read-only."));
        }
        let mut targets = Vec::new();
        let mut common: [Option<i64>; 3] = [None; 3];
        for (path, inode) in panel.listed_sources() {
            let meta = capture(&path, inode).map_err(|e| at_path(&path, &e))?;
            let values = [i64::from(meta.mode() & 0o7777), meta.mtime(), meta.atime()];
            for (at, value) in common.iter_mut().zip(values) {
                if targets.is_empty() {
                    *at = Some(value);
                } else if *at != Some(value) {
                    *at = None;
                }
            }
            targets.push(Target {
                path,
                identity: (&meta).into(),
            });
        }
        if targets.is_empty() {
            return Err(invalid("Select a file or directory."));
        }
        Ok(Self {
            current: std::array::from_fn(|i| {
                common[i].map_or_else(
                    || i18n::tr("Mixed values").to_owned(),
                    |n| {
                        if i == 0 {
                            format!("{n:04o}")
                        } else {
                            display_time(n)
                        }
                    },
                )
            }),
            targets,
            draft: Default::default(),
            field: 0,
            error: String::new(),
        })
    }

    pub(crate) fn input(&self) -> &str {
        &self.draft[self.field]
    }
    pub(crate) fn input_mut(&mut self) -> &mut String {
        self.error.clear();
        &mut self.draft[self.field]
    }

    pub(crate) fn next(&mut self) {
        self.field = (self.field + 1) % FIELDS.len();
        self.error.clear();
    }
    pub(crate) fn set_error(&mut self, message: String) {
        self.error = message;
    }

    pub(crate) fn body(&self) -> String {
        let mut lines = vec![if self.targets.len() == 1 {
            display_path(&self.targets[0].path)
        } else {
            i18n::format("{0} selected items", &[&self.targets.len()])
        }];
        for (i, key) in FIELDS.iter().enumerate() {
            let value = if self.draft[i].is_empty() {
                &self.current[i]
            } else {
                &self.draft[i]
            };
            let text = i18n::format("{0}: {1}", &[&i18n::tr(key), value]);
            let marker = if i == self.field { "› " } else { "  " };
            lines.push(format!("{marker}{text}"));
        }
        lines.push(if self.error.is_empty() {
            i18n::tr(if self.field == 0 {
                "F6 changes field. Enter octal permissions or leave blank to keep."
            } else {
                "F6 changes field. Use YYYY-MM-DD HH:MM:SS in UTC or leave blank to keep."
            })
            .to_owned()
        } else {
            self.error.clone()
        });
        lines.join("\n")
    }

    pub(crate) fn start(&self) -> io::Result<copy::Job> {
        let changes = Changes::parse(&self.draft)?;
        let mut applied = HashMap::new();
        copy::start_entries("farma-attributes", self.targets.clone(), move |entry| {
            changes
                .apply(entry, &mut applied)
                .map_err(|e| at_path(&entry.path, &e))
        })
    }
}

fn display_time(seconds: i64) -> String {
    OffsetDateTime::from_unix_timestamp(seconds).map_or_else(
        |_| seconds.to_string(),
        |t| {
            format!(
                "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
                t.year(),
                u8::from(t.month()),
                t.day(),
                t.hour(),
                t.minute(),
                t.second()
            )
        },
    )
}

pub(crate) fn parse_time(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 19
        || b[4] != b'-'
        || b[7] != b'-'
        || !matches!(b[10], b' ' | b'T')
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let n = |a, z| -> Option<u8> {
        let digits = b.get(a..z)?;
        if !digits.iter().all(u8::is_ascii_digit) {
            return None;
        }
        std::str::from_utf8(digits).ok()?.parse().ok()
    };
    if !b[..4].iter().all(u8::is_ascii_digit) {
        return None;
    }
    let year = s[..4].parse().ok()?;
    let date = Date::from_calendar_date(year, Month::try_from(n(5, 7)?).ok()?, n(8, 10)?).ok()?;
    Some(
        date.with_hms(n(11, 13)?, n(14, 16)?, n(17, 19)?)
            .ok()?
            .assume_utc()
            .unix_timestamp(),
    )
}

struct Changes {
    mode: Option<(u32, bool)>,
    modified: Option<i64>,
    accessed: Option<i64>,
}

impl Changes {
    fn parse(draft: &[String; 3]) -> io::Result<Self> {
        let mode = draft[0].trim();
        let mode = if mode.is_empty() {
            None
        } else {
            if !(3..=4).contains(&mode.len()) || !mode.bytes().all(|b| matches!(b, b'0'..=b'7')) {
                return Err(invalid("Enter three or four octal digits (0–7)."));
            }
            Some((
                u32::from_str_radix(mode, 8).expect("validated octal mode"),
                mode.len() == 3,
            ))
        };
        let time = |s: &str| {
            if s.trim().is_empty() {
                Ok(None)
            } else {
                parse_time(s.trim()).map(Some).ok_or_else(|| {
                    invalid("Enter a valid UTC date and time (YYYY-MM-DD HH:MM:SS).")
                })
            }
        };
        let modified = time(&draft[1])?;
        let accessed = time(&draft[2])?;
        if mode.is_none() && modified.is_none() && accessed.is_none() {
            return Err(invalid("Enter at least one attribute to change."));
        }
        Ok(Self {
            mode,
            modified,
            accessed,
        })
    }

    fn apply(&self, entry: &Target, applied: &mut HashMap<(u64, u64), Identity>) -> io::Result<()> {
        // First check the leaf type so a replaced FIFO/device cannot be operated on.
        capture(&entry.path, entry.identity.inode)?;
        let handle = Handle::open(entry)?;
        let meta = handle.metadata()?;
        let current = Identity::from(&meta);
        let key = (entry.identity.device, entry.identity.inode);
        // A previous selected hard link already edited this inode.
        if applied.get(&key) == Some(&current) {
            return Ok(());
        }
        if current != entry.identity
            || Identity::from(&fs::symlink_metadata(&entry.path)?) != current
        {
            return Err(invalid("The entry changed before applying attributes."));
        }
        self.update(&handle, &meta, |mode| handle.chmod(mode))?;
        if meta.nlink() > 1 {
            applied.insert(key, Identity::from(&handle.metadata()?));
        }
        Ok(())
    }

    fn update(
        &self,
        handle: &Handle,
        meta: &Metadata,
        chmod: impl FnOnce(u32) -> io::Result<()>,
    ) -> io::Result<()> {
        let times = self.modified.is_some() || self.accessed.is_some();
        if times {
            let ts = |value: Option<i64>| Timespec {
                tv_sec: value.unwrap_or(0),
                tv_nsec: if value.is_some() { 0 } else { UTIME_OMIT },
            };
            handle.set_times(&Timestamps {
                last_access: ts(self.accessed),
                last_modification: ts(self.modified),
            })?;
        }
        if let Some((mode, preserve_special)) = self.mode {
            let mode = mode
                | if preserve_special {
                    meta.mode() & 0o7000
                } else {
                    0
                };
            if let Err(error) = chmod(mode) {
                if times {
                    let old = Timestamps {
                        last_access: Timespec {
                            tv_sec: meta.atime(),
                            tv_nsec: if self.accessed.is_some() {
                                meta.atime_nsec()
                            } else {
                                UTIME_OMIT
                            },
                        },
                        last_modification: Timespec {
                            tv_sec: meta.mtime(),
                            tv_nsec: if self.modified.is_some() {
                                meta.mtime_nsec()
                            } else {
                                UTIME_OMIT
                            },
                        },
                    };
                    if let Err(restore) = handle.set_times(&old) {
                        return Err(io::Error::other(i18n::format(
                            "{0}; restoring timestamps failed: {1}",
                            &[&error, &restore],
                        )));
                    }
                }
                return Err(error);
            }
        }
        Ok(())
    }
}

enum Handle {
    File(File),
    #[cfg(target_os = "linux")]
    PathFd(File),
    #[cfg(target_os = "macos")]
    VolumeId(PathBuf),
}

impl Handle {
    fn open(entry: &Target) -> io::Result<Self> {
        let flags = libc::O_NONBLOCK | libc::O_NOFOLLOW;
        let open = |flags| {
            OpenOptions::new()
                .read(true)
                .custom_flags(flags)
                .open(&entry.path)
        };
        match open(flags) {
            #[cfg(target_os = "linux")]
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                Ok(Self::PathFd(open(flags | libc::O_PATH)?))
            }
            #[cfg(target_os = "macos")]
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                // A mode-000 file cannot be opened on Darwin, even by its owner.
                // volfs addresses the original volume/file ID across directory-entry renames.
                Ok(Self::VolumeId(PathBuf::from(format!(
                    "/.vol/{}/{}",
                    entry.identity.device, entry.identity.inode
                ))))
            }
            result => result.map(Self::File),
        }
    }

    fn metadata(&self) -> io::Result<Metadata> {
        match self {
            Self::File(file) => file.metadata(),
            #[cfg(target_os = "linux")]
            Self::PathFd(file) => file.metadata(),
            #[cfg(target_os = "macos")]
            Self::VolumeId(path) => fs::symlink_metadata(path),
        }
    }

    #[cfg(target_os = "linux")]
    fn fd_path(file: &File) -> PathBuf {
        use std::os::fd::AsRawFd;
        PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
    }

    fn chmod(&self, mode: u32) -> io::Result<()> {
        let permissions = Permissions::from_mode(mode);
        match self {
            Self::File(file) => file.set_permissions(permissions),
            #[cfg(target_os = "linux")]
            Self::PathFd(file) => fs::set_permissions(Self::fd_path(file), permissions),
            #[cfg(target_os = "macos")]
            Self::VolumeId(path) => fs::set_permissions(path, permissions),
        }
    }

    fn set_times(&self, times: &Timestamps) -> io::Result<()> {
        match self {
            Self::File(file) => rustix::fs::futimens(file, times),
            #[cfg(target_os = "linux")]
            Self::PathFd(file) => rustix::fs::utimensat(
                rustix::fs::CWD,
                Self::fd_path(file),
                times,
                rustix::fs::AtFlags::empty(),
            ),
            #[cfg(target_os = "macos")]
            Self::VolumeId(path) => rustix::fs::utimensat(
                rustix::fs::CWD,
                path,
                times,
                rustix::fs::AtFlags::SYMLINK_NOFOLLOW,
            ),
        }
        .map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn target(path: &Path) -> io::Result<Target> {
        Ok(Target {
            path: path.to_owned(),
            identity: (&fs::symlink_metadata(path)?).into(),
        })
    }

    #[test]
    fn dates_are_strict_utc_and_blank_fields_are_omitted() {
        assert_eq!(parse_time("1969-12-31 23:59:59"), Some(-1));
        assert!(parse_time("2024-02-29T00:00:00").is_some());
        for s in [
            "2023-02-29 00:00:00",
            "2024-03-01 24:00:00",
            "2024-03-01 01:60:00",
            "0001-02-03 00:0猫",
        ] {
            assert_eq!(parse_time(s), None);
        }
        assert!(Changes::parse(&["08x".into(), String::new(), String::new()]).is_err());
        assert!(Changes::parse(&Default::default()).is_err());
    }

    #[test]
    fn modes_times_and_aliases_address_the_same_inode() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("data");
        let alias = tmp.path().join("alias");
        fs::write(&path, "contents")?;
        fs::hard_link(&path, &alias)?;
        fs::set_permissions(&path, Permissions::from_mode(0o1700))?;
        let data = target(&path)?;
        let hard_link = target(&alias)?;
        let m = fs::metadata(&path)?;
        let change = Changes::parse(&["640".into(), "2024-03-17 12:24:30".into(), String::new()])?;
        let mut applied = HashMap::new();
        change.apply(&data, &mut applied)?;
        change.apply(&hard_link, &mut applied)?;
        let edited = fs::metadata(&path)?;
        assert_eq!(edited.mode() & 0o7777, 0o1640);
        assert_eq!(
            (edited.atime(), edited.atime_nsec()),
            (m.atime(), m.atime_nsec())
        );
        assert_eq!(edited.mtime(), parse_time("2024-03-17 12:24:30").unwrap());
        Ok(())
    }

    #[test]
    fn chmod_failure_restores_requested_timestamps() -> io::Result<()> {
        let temp = tempfile::NamedTempFile::new()?;
        let handle = Handle::open(&target(temp.path())?)?;
        let before = handle.metadata()?;
        let change = Changes::parse(&["600".into(), "2024-03-17 12:24:30".into(), String::new()])?;
        let result = change.update(&handle, &before, |_| {
            assert_eq!(
                handle.metadata()?.mtime(),
                parse_time("2024-03-17 12:24:30").unwrap()
            );
            Err(io::ErrorKind::PermissionDenied.into())
        });
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        let after = handle.metadata()?;
        assert_eq!(
            (after.mtime(), after.mtime_nsec()),
            (before.mtime(), before.mtime_nsec())
        );
        assert_eq!(
            (after.atime(), after.atime_nsec()),
            (before.atime(), before.atime_nsec())
        );
        assert_eq!(before.mode(), after.mode());
        Ok(())
    }

    #[test]
    fn owner_can_restore_mode_and_replacements_are_rejected() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("protected");
        let original = tmp.path().join("original");
        fs::write(&path, "original")?;
        fs::set_permissions(&path, Permissions::from_mode(0o000))?;
        let change = Changes::parse(&["0600".into(), String::new(), "2024-03-17 12:24:30".into()])?;
        change.apply(&target(&path)?, &mut HashMap::new())?;
        assert_eq!(fs::metadata(&path)?.mode() & 0o7777, 0o600);
        let chosen = target(&path)?;
        fs::rename(&path, &original)?;
        fs::write(&path, "replacement")?;
        let mode = fs::metadata(&path)?.mode();
        assert!(change.apply(&chosen, &mut HashMap::new()).is_err());
        assert_eq!(fs::metadata(&path)?.mode(), mode);
        fs::remove_file(&path)?;
        symlink(&original, &path)?;
        assert!(capture(&path, fs::symlink_metadata(&path)?.ino()).is_err());
        assert!(change.apply(&chosen, &mut HashMap::new()).is_err());
        Ok(())
    }
}
