//! Persist host search hits in display order. External providers never receive
//! saved paths and need not be installed when the set is reopened.
use super::{Panel, Snapshot};
use crate::{
    App, Dialog, NamedAction, Opened,
    archive::Stamp,
    classic::{Command, Menu},
    i18n::{format, tr},
    profile_data::ProfileData,
    search_worker::{RESULT_LIMIT, SearchHit},
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io,
    path::{Component, Path},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};

pub(crate) const ID: &str = "org.farma.working-sets";

#[derive(Default, Deserialize, Serialize)]
struct Library(BTreeMap<String, Saved>);

#[derive(Deserialize, Serialize)]
struct Saved {
    revision: [u8; 16],
    snapshot: Snapshot,
}

impl ProfileData for Library {
    const FILE: &'static str = "working-sets.json";
    const LIMIT: u64 = 32 * 1024 * 1024;
    const TOO_LARGE: &'static str = "Working sets exceed 32 MiB.";
}

#[derive(Clone)]
pub(crate) struct Item {
    name: String,
    revision: [u8; 16],
}

#[derive(Clone)]
pub(crate) enum Action {
    Save,
    Open(Item),
    Replace(Item),
    Forget(Item),
    Cancel,
}

pub(crate) enum Reply {
    List(Vec<Item>),
    Confirm(Item),
    Saved(String),
    Removed(String),
}

impl Reply {
    pub(crate) fn committed(&self) -> bool {
        matches!(self, Self::Saved(_) | Self::Removed(_))
    }
}

fn changed() -> io::Error {
    io::Error::other(tr("Working set changed. Reopen the list."))
}

fn invalid() -> io::Error {
    io::Error::other(tr("Invalid working set."))
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.trim() == name
        && name.len() <= 160
        && crate::plugins::clean_line(name, 160)
}

fn valid_path(path: &Path, member: Option<&Path>) -> bool {
    path.is_absolute()
        && !path.as_os_str().as_encoded_bytes().contains(&0)
        && member.is_none_or(|m| {
            !m.as_os_str().as_encoded_bytes().contains(&0)
                && m.components().all(|c| matches!(c, Component::Normal(_)))
        })
}

fn stale(hit: &SearchHit) -> Option<&'static str> {
    let (path, _) = hit.location.parts();
    let result = match hit.archive_stamp {
        Some(expected) => Stamp::at(path).and_then(|stamp| expected.check(stamp)),
        None => hit.check_local(),
    };
    result.err().map(|e| match e.kind() {
        io::ErrorKind::NotFound => "Missing",
        io::ErrorKind::PermissionDenied => "Unavailable",
        _ => "Changed",
    })
}

impl Panel {
    fn capture(&self) -> Snapshot {
        let hits = self
            .order
            .iter()
            .map(|&i| self.snapshot.hits[i].clone())
            .collect();
        let marks = self
            .order
            .iter()
            .enumerate()
            .filter_map(|(row, i)| self.snapshot.marked.contains(i).then_some(row))
            .collect();
        Snapshot::new(self.snapshot.root.clone(), hits, marks, self.cursor)
    }

    fn restore(name: String, snapshot: Snapshot, cancel: &AtomicBool) -> io::Result<Self> {
        let n = snapshot.hits.len();
        let (path, member) = snapshot.root.parts();
        if n > RESULT_LIMIT
            || snapshot.selected >= n.max(1)
            || snapshot.marked.last().is_some_and(|&i| i >= n)
            || !valid_path(path, member)
        {
            return Err(invalid());
        }
        let mut unavailable = BTreeMap::new();
        for (row, hit) in snapshot.hits.iter().enumerate() {
            if cancel.load(Relaxed) {
                return Err(io::Error::other(tr("operation cancelled")));
            }
            let (path, member) = hit.location.parts();
            if !valid_path(path, member)
                || member.is_some() != hit.archive_stamp.is_some()
                || member.is_some_and(|m| m.as_os_str().is_empty())
            {
                return Err(invalid());
            }
            if let Some(reason) = stale(hit) {
                unavailable.insert(row, reason);
            }
        }
        let mut panel = snapshot.open(None, cancel)?;
        panel.saved = Some(name);
        panel.stale = unavailable;
        Ok(panel)
    }

    pub(super) fn stale_target(&self, key: KeyEvent) -> bool {
        match (key.code, key.modifiers) {
            (KeyCode::F(5), KeyModifiers::NONE) if !self.snapshot.marked.is_empty() => self
                .snapshot
                .marked
                .iter()
                .any(|id| self.stale.contains_key(id)),
            (KeyCode::Enter | KeyCode::F(3..=5), _) => self
                .order
                .get(self.cursor)
                .is_some_and(|id| self.stale.contains_key(id)),
            _ => false,
        }
    }
}

impl Library {
    fn list(self) -> io::Result<Reply> {
        let items = self
            .0
            .into_iter()
            .map(|(name, entry)| {
                if !valid_name(&name) {
                    return Err(invalid());
                }
                Ok(Item {
                    name,
                    revision: entry.revision,
                })
            })
            .collect::<io::Result<_>>()?;
        Ok(Reply::List(items))
    }

    fn open(mut self, item: Item, cancel: &AtomicBool) -> io::Result<Panel> {
        let entry = self
            .0
            .remove(&item.name)
            .filter(|v| v.revision == item.revision)
            .ok_or_else(changed)?;
        Panel::restore(item.name, entry.snapshot, cancel)
    }

    fn store(
        name: String,
        snapshot: Snapshot,
        expected: Option<[u8; 16]>,
        cancel: &AtomicBool,
    ) -> io::Result<Reply> {
        let mut revision = [0; 16];
        getrandom::fill(&mut revision).map_err(|_| invalid())?;
        let mut result = Err(changed());
        Self::change(|lib| {
            if cancel.load(Relaxed) {
                return false;
            }
            let current = lib.0.get(&name).map(|v| v.revision);
            if let (Some(revision), None) = (current, expected) {
                result = Ok(Reply::Confirm(Item { name, revision }));
                return false;
            }
            if current != expected {
                return false;
            }
            lib.0.insert(name.clone(), Saved { revision, snapshot });
            result = Ok(Reply::Saved(name));
            true
        })?;
        result
    }

    fn forget(item: Item, cancel: &AtomicBool) -> io::Result<Reply> {
        let mut result = Err(changed());
        Self::change(|lib| {
            if cancel.load(Relaxed)
                || lib
                    .0
                    .get(&item.name)
                    .is_none_or(|v| v.revision != item.revision)
            {
                return false;
            }
            lib.0.remove(&item.name);
            result = Ok(Reply::Removed(item.name));
            true
        })?;
        result
    }
}

impl App {
    pub(crate) fn prompt_working_set(&mut self) {
        let Some(panel) = self.temp_panels[self.active].as_ref() else {
            self.status = tr("Open a temporary panel with F6 in Find files first.").into();
            return;
        };
        self.status.clear();
        self.dialog_state = crate::dialog_ui::State::default();
        self.dialog = Some(Dialog::Name {
            action: NamedAction::WorkingSet,
            input: panel.saved.clone().unwrap_or_default(),
        });
    }

    pub(crate) fn show_sets(&mut self) {
        self.status.clear();
        self.open(|_| Ok(Opened::Sets(Library::load()?.list()?)));
    }

    pub(crate) fn confirm_set(&mut self, action: Action) {
        let label = match &action {
            Action::Replace(item) => format("Replace working set “{0}”?", &[&item.name]),
            Action::Forget(item) => format("Forget working set “{0}”?", &[&item.name]),
            _ => return,
        };
        self.menu = Some(Menu::working_sets(vec![
            (
                tr("Cancel").into(),
                String::new(),
                Command::Sets(Action::Cancel),
            ),
            (label, String::new(), Command::Sets(action)),
        ]));
    }

    pub(crate) fn save_set(&mut self, name: &str, expected: Option<[u8; 16]>) {
        let Some(panel) = self.temp_panels[self.active].as_ref() else {
            return;
        };
        let name = name.trim().to_owned();
        if !valid_name(&name) {
            self.status = tr("Enter a working set name up to 160 bytes.").into();
            self.dialog = Some(Dialog::Name {
                action: NamedAction::WorkingSet,
                input: name,
            });
            return;
        }
        let snapshot = panel.capture();
        self.open(move |cancel| {
            Ok(Opened::Sets(Library::store(
                name, snapshot, expected, cancel,
            )?))
        });
    }

    pub(crate) fn set_action(&mut self, action: Action) {
        let side = self.active;
        self.status.clear();
        match action {
            Action::Save => self.prompt_working_set(),
            Action::Open(item) => self.open(move |cancel| {
                let panel = Library::load()?.open(item, cancel)?;
                Ok(Opened::Temporary(side, Box::new(panel)))
            }),
            Action::Replace(item) => self.save_set(&item.name, Some(item.revision)),
            Action::Forget(item) => {
                self.open(move |cancel| Ok(Opened::Sets(Library::forget(item, cancel)?)));
            }
            Action::Cancel => {}
        }
    }

    pub(crate) fn finish_sets(&mut self, reply: Reply) {
        match reply {
            Reply::List(items) => {
                let mut rows: Vec<_> = items
                    .into_iter()
                    .map(|item| {
                        (
                            item.name.clone(),
                            tr("Del Forget").into(),
                            Command::Sets(Action::Open(item)),
                        )
                    })
                    .collect();
                if self.temp_panels[self.active].is_some() {
                    rows.push((
                        tr("Save working set").into(),
                        String::new(),
                        Command::Sets(Action::Save),
                    ));
                }
                if rows.is_empty() {
                    self.status = tr("Open a temporary panel with F6 in Find files first.").into();
                }
                self.menu = Some(Menu::working_sets(rows));
            }
            Reply::Confirm(item) => self.confirm_set(Action::Replace(item)),
            Reply::Saved(name) => {
                self.status = format("Working set saved · {0}", &[&name]);
                if let Some(panel) = self.temp_panels[self.active].as_mut() {
                    panel.saved = Some(name);
                }
            }
            Reply::Removed(name) => {
                self.status = format("Working set forgotten · {0}", &[&name]);
                for panel in self.temp_panels.iter_mut().flatten() {
                    if panel.saved.as_deref() == Some(&name) {
                        panel.saved = None;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folders::Location;
    use std::{collections::BTreeSet, ffi::OsStr, os::unix::ffi::OsStrExt};

    #[test]
    fn profile_round_trip_preserves_raw_paths_provider_order_marks_and_cursor() {
        let path = Path::new(OsStr::from_bytes(b"/tmp/farma-\xff.zip"));
        let member = Path::new(OsStr::from_bytes(b"folder/\xfe.txt"));
        let file = tempfile::NamedTempFile::new().unwrap();
        let local = SearchHit::local(file.path(), false);
        let mut archived = SearchHit::local(path, false);
        archived.location = Location::new(path, Some(member));
        archived.archive_stamp = Some(Stamp::at(file.path()).unwrap());
        let cancel = AtomicBool::new(false);
        let mut panel = Snapshot::new(
            Location::new(Path::new("/tmp"), None),
            vec![local.clone(), archived.clone()],
            BTreeSet::from([0]),
            0,
        )
        .open(None, &cancel)
        .unwrap();
        panel.order.reverse();
        panel.cursor = 1;
        let bytes = serde_json::to_vec(&panel.capture()).unwrap();
        let saved: Snapshot = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(saved.hits, vec![archived, local]);
        let reopened = Panel::restore("test".into(), saved, &cancel).unwrap();
        assert_eq!(reopened.cursor, 1);
        assert_eq!(reopened.snapshot.marked, BTreeSet::from([1]));
        assert_eq!(reopened.selected_local_path(), Some(file.path()));
    }

    #[test]
    fn corrupt_indices_unsafe_paths_and_cancelled_restore_never_mount() {
        let path = Path::new("/tmp/result");
        let root = Location::new(Path::new("/tmp"), None);
        let hit = SearchHit::local(path, false);
        let make = || Snapshot::new(root.clone(), vec![hit.clone()], BTreeSet::new(), 0);
        let restore = |s| Panel::restore("test".into(), s, &AtomicBool::new(false));
        let mut snapshot = make();
        snapshot.marked.insert(1);
        assert!(restore(snapshot).is_err());
        let mut snapshot = make();
        snapshot.selected = usize::MAX;
        assert!(restore(snapshot).is_err());
        let mut snapshot = make();
        snapshot.hits[0].location = Location::new(path, Some(Path::new("member")));
        assert!(restore(snapshot).is_err());
        assert!(!valid_path(path, Some(Path::new("../file"))));
        assert!(!valid_path(Path::new("relative"), None));
        assert!(!valid_name("\u{202e}bad"));
        assert!(Panel::restore("name".into(), make(), &AtomicBool::new(true)).is_err());
    }
}
