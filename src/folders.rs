use crate::profile_data::ProfileData;
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::io;
use std::path::Path;

use crate::panels::display_path;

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

    pub(crate) fn label(&self) -> String {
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

impl ProfileData for Folders {
    const FILE: &'static str = "folders.json";
    const TOO_LARGE: &'static str = "Folder data is too large";
}

impl Folders {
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
