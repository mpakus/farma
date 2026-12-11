use std::ffi::OsString;
use std::fs::{DirBuilder, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use rustix::fs::{FlockOperation, flock};
use serde::{Deserialize, Serialize};

use crate::{i18n, panels::display_path};

mod ui;
pub(crate) use ui::FolderMenu;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Location {
    path: OsString,
    member: Option<OsString>,
}

impl Location {
    pub(crate) fn new(path: &Path, member: Option<&Path>) -> Self {
        Self {
            path: path.into(),
            member: member.map(Into::into),
        }
    }

    pub(crate) fn parts(&self) -> (&Path, Option<&Path>) {
        (Path::new(&self.path), self.member.as_deref().map(Path::new))
    }

    fn label(&self) -> String {
        let (path, member) = self.parts();
        let mut result = display_path(path);
        if let Some(member) = member {
            result.push_str("!/");
            result.push_str(&display_path(member));
        }
        result
    }
}

#[derive(Default, Deserialize, Serialize)]
pub(crate) struct Folders {
    history: Vec<Location>,
    slots: [Option<Location>; 10],
}

impl Folders {
    fn file() -> io::Result<PathBuf> {
        crate::settings::profile_paths()
            .1
            .map(|p| p.with_file_name("folders.json"))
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
            return Err(io::Error::other(i18n::tr("Folder data is too large")));
        }
        Ok(serde_json::from_slice(&bytes)?)
    }

    const LIMIT: u64 = 4 * 1024 * 1024;

    fn load() -> io::Result<Self> {
        Self::read(&Self::file()?)
    }

    fn change(edit: impl FnOnce(&mut Self) -> bool) -> io::Result<Self> {
        let path = Self::file()?;
        let parent = path.parent().expect("folder data directory");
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
            .open(parent.join("folders.lock"))?;
        if !lock.metadata()?.is_file() {
            return Err(io::Error::other(i18n::tr(
                "a regular profile file is required",
            )));
        }
        flock(&lock, FlockOperation::LockExclusive)?;
        let mut folders = Self::read(&path)?;
        if edit(&mut folders) {
            let bytes = serde_json::to_vec(&folders)?;
            if bytes.len() as u64 > Self::LIMIT {
                return Err(io::Error::other(i18n::tr("Folder data is too large")));
            }
            let mut out = tempfile::NamedTempFile::new_in(parent)?;
            out.write_all(&bytes)?;
            out.as_file().sync_all()?;
            out.persist(path).map_err(|e| e.error)?;
        }
        Ok(folders)
    }

    pub(crate) fn visit(location: &Location) -> io::Result<()> {
        Self::change(|folders| {
            if folders.history.first() == Some(location) {
                return false;
            }
            folders.history.retain(|old| old != location);
            folders.history.insert(0, location.clone());
            folders.history.truncate(64);
            true
        })
        .map(drop)
    }

    fn slot(index: usize) -> io::Result<Option<Location>> {
        Ok(Self::load()?.slots[index].take())
    }

    fn set(index: usize, value: Option<Location>) -> io::Result<Self> {
        Self::change(|data| {
            if data.slots[index] == value {
                return false;
            }
            data.slots[index] = value;
            true
        })
    }
}
