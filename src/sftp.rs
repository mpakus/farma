//! One read-only OpenSSH subsystem per active SFTP browser.
mod transport;
mod wire;
use crate::{i18n::tr, plugins::PanelItem, safe::Secret};
use std::{
    collections::BTreeSet,
    env,
    fs::{File, OpenOptions},
    io::{self, Read},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
pub(crate) use transport::{askpass, endpoint};
pub(crate) use wire::Attributes;

pub(crate) const ID: &str = "org.farma.sftp";
pub(crate) const FLAG: &str = "--sftp-provider";
const MAX_ENTRIES: usize = 10_000;

fn invalid() -> io::Error {
    io::Error::other(tr("Invalid or oversized SFTP response."))
}
pub(crate) fn disconnected() -> io::Error {
    io::Error::other(tr(
        "SFTP disconnected. Check the host key and authentication, then reopen the profile.",
    ))
}

pub(crate) fn alias(name: &str) -> bool {
    name.len() <= 200
        && name
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn config() -> io::Result<PathBuf> {
    env::var_os("FARMA_SSH_CONFIG")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|s| PathBuf::from(s).join(".ssh/config")))
        .filter(|p| p.is_absolute())
        .ok_or_else(no_profiles)
}
fn no_profiles() -> io::Error {
    io::Error::other(tr("Add a named Host to ~/.ssh/config to use SFTP."))
}

fn profiles() -> io::Result<Vec<PanelItem>> {
    let mut data = String::new();
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(config()?)
        .map_err(|_| no_profiles())?;
    if !file.metadata()?.is_file() {
        return Err(no_profiles());
    }
    file.take(1024 * 1024 + 1).read_to_string(&mut data)?;
    if data.len() > 1024 * 1024 {
        return Err(invalid());
    }
    let mut names = BTreeSet::new();
    for line in data.lines() {
        let line = line.split('#').next().unwrap_or_default().trim();
        let Some((key, rest)) = line.split_once([' ', '\t', '=']) else {
            continue;
        };
        if key.eq_ignore_ascii_case("host") {
            for name in rest.trim().trim_start_matches('=').split_whitespace() {
                let name = name.trim_matches('"');
                if alias(name) {
                    names.insert(name);
                    if names.len() > MAX_ENTRIES {
                        return Err(invalid());
                    }
                }
            }
        }
    }
    if names.is_empty() {
        return Err(no_profiles());
    }
    Ok(names
        .into_iter()
        .map(|n| PanelItem {
            id: n.into(),
            name: n.into(),
            directory: true,
            sftp: None,
        })
        .collect())
}

#[derive(Default, Clone)]
pub(crate) struct Workspace(Arc<Mutex<Option<wire::Client>>>);

impl Workspace {
    pub(crate) fn list(
        &self,
        id: &str,
        master: Option<Secret>,
        cancel: &AtomicBool,
    ) -> io::Result<Vec<PanelItem>> {
        let mut slot = self.0.lock().map_err(|_| disconnected())?;
        if id.is_empty() {
            *slot = None;
            return profiles();
        }
        let mut client = if id == "." || id.starts_with("./") {
            slot.take().ok_or_else(disconnected)?
        } else {
            if !alias(id) {
                return Err(invalid());
            }
            wire::Client::connect(id, master, cancel)?
        };
        let path = if alias(id) { "." } else { id };
        let result = client.list(path, cancel)?;
        *slot = Some(client);
        Ok(result)
    }
    pub(crate) fn connected(&self) -> bool {
        self.0.try_lock().is_ok_and(|slot| slot.is_some())
    }

    pub(crate) fn download(
        &self,
        item: &PanelItem,
        file: &mut File,
        progress: &AtomicU64,
        cancel: &AtomicBool,
    ) -> io::Result<()> {
        let mut slot = self.0.lock().map_err(|_| disconnected())?;
        let mut client = slot.take().ok_or_else(disconnected)?;
        // An aborted request may leave a partial packet. Never reuse that stream.
        match client.download(item, file, progress, cancel) {
            Ok(()) => {
                *slot = Some(client);
                Ok(())
            }
            Err(_) if cancel.load(Ordering::Relaxed) => Err(io::Error::new(
                io::ErrorKind::Interrupted,
                tr("copy cancelled"),
            )),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn read(&self, id: &str, cancel: &AtomicBool) -> io::Result<File> {
        let mut slot = self.0.lock().map_err(|_| disconnected())?;
        let mut client = slot.take().ok_or_else(disconnected)?;
        let file = client.read(id, cancel)?;
        *slot = Some(client);
        Ok(file)
    }
}
