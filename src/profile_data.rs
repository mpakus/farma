use crate::i18n;
use std::fs::{DirBuilder, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use rustix::fs::{FlockOperation, flock};
pub(crate) trait ProfileData:
    Default + serde::de::DeserializeOwned + serde::Serialize
{
    const FILE: &'static str;
    const TOO_LARGE: &'static str;
    fn file() -> io::Result<PathBuf> {
        crate::settings::profile_paths()
            .1
            .map(|p| p.with_file_name(Self::FILE))
            .ok_or_else(|| io::Error::other(i18n::tr("Profile directory unavailable")))
    }

    fn read(path: &Path) -> io::Result<Self> {
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(path)
        {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
        };
        if !file.metadata()?.is_file() {
            return Err(io::Error::other(i18n::tr(
                "a regular profile file is required",
            )));
        }
        let mut bytes = Vec::new();
        file.take(Self::LIMIT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > Self::LIMIT {
            return Err(io::Error::other(i18n::tr(Self::TOO_LARGE)));
        }
        Ok(serde_json::from_slice(&bytes)?)
    }

    const LIMIT: u64 = 4 * 1024 * 1024;

    fn load() -> io::Result<Self> {
        Self::read(&Self::file()?)
    }

    fn change(edit: impl FnOnce(&mut Self) -> bool) -> io::Result<Self> {
        let path = Self::file()?;
        let parent = path.parent().expect("profile data directory");
        let _lock = lock(&path)?;
        let mut data = Self::read(&path)?;
        if edit(&mut data) {
            let bytes = serde_json::to_vec(&data)?;
            if bytes.len() as u64 > Self::LIMIT {
                return Err(io::Error::other(i18n::tr(Self::TOO_LARGE)));
            }
            let mut out = tempfile::NamedTempFile::new_in(parent)?;
            out.write_all(&bytes)?;
            out.as_file().sync_all()?;
            out.persist(path).map_err(|e| e.error)?;
        }
        Ok(data)
    }
}

pub(crate) fn lock(path: &Path) -> io::Result<std::fs::File> {
    let parent = path.parent().expect("profile directory");
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)?;
    // Separate lock inode stays stable across atomic replacement by another Farma session.
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path.with_extension("lock"))?;
    if !lock.metadata()?.is_file() {
        return Err(io::Error::other(i18n::tr(
            "a regular profile file is required",
        )));
    }
    flock(&lock, FlockOperation::LockExclusive)?;
    Ok(lock)
}
