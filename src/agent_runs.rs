//! The built-in inbox runs in the active local panel directory. Exports are data.
use crate::{
    cli_panel::entry,
    i18n::{format, tr},
    panels::display_path,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use rustix::fs::{Mode, OFlags, openat};
use serde::Deserialize;
use serde_json::Value;
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, Read},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Component, Path},
};

pub(crate) const ID: &str = "org.farma.agent-runs";
pub(crate) const FLAG: &str = "--agent-runs-provider";
const MANIFEST_LIMIT: u64 = 64 * 1024;
const ARTIFACT_LIMIT: u64 = 64 * 1024 * 1024;

#[derive(Deserialize)]
struct Run {
    version: u32,
    title: String,
    task: Option<String>,
    transcript: Option<String>,
    changed_files: Option<String>,
    diff: Option<String>,
}

impl Run {
    fn artifacts(&self) -> [(&'static str, Option<&str>); 4] {
        [
            (tr("Task"), self.task.as_deref()),
            (tr("Transcript"), self.transcript.as_deref()),
            (tr("Changed files"), self.changed_files.as_deref()),
            (tr("Proposed diff"), self.diff.as_deref()),
        ]
    }
}

fn invalid() -> io::Error {
    io::Error::other(tr("Invalid or incomplete run.json."))
}

fn unavailable() -> io::Error {
    io::Error::other(tr("Run artifact missing, unsafe or too large."))
}

// Open one component at a time relative to the pinned directory. A symlink
// swapped in after listing cannot redirect a later open outside the export.
fn child(parent: &File, name: &OsStr, directory: bool) -> io::Result<File> {
    if !matches!(Path::new(name).components().next(), Some(Component::Normal(part)) if part == name)
    {
        return Err(unavailable());
    }
    let mut flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    if directory {
        flags |= OFlags::DIRECTORY;
    }
    Ok(openat(parent, name, flags, Mode::empty())?.into())
}

fn load(root: &File, path: &str, limit: u64) -> io::Result<Vec<u8>> {
    let mut parent = root.try_clone()?;
    let mut parts = path.split('/');
    let name = parts.next_back().ok_or_else(unavailable)?;
    for part in parts {
        parent = child(&parent, part.as_ref(), true)?;
    }
    let file = child(&parent, name.as_ref(), false)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 || meta.len() > limit {
        return Err(unavailable());
    }
    let mut data = Vec::new();
    file.take(limit + 1).read_to_end(&mut data)?;
    if data.len() > usize::try_from(limit).expect("bounded size") {
        return Err(unavailable());
    }
    Ok(data)
}

fn manifest(data: &[u8]) -> io::Result<Run> {
    let run: Run = serde_json::from_slice(data).map_err(|_| invalid())?;
    if run.version != 1 || run.title.trim().is_empty() || run.title.chars().count() > 160 {
        return Err(invalid());
    }
    Ok(run)
}

fn run_id(dir: &File, name: &OsStr) -> io::Result<String> {
    let meta = dir.metadata()?;
    let encoded = URL_SAFE_NO_PAD.encode(name.as_bytes());
    Ok(format!("{encoded}:{}:{}", meta.dev(), meta.ino()))
}

fn open_run(id: &str) -> io::Result<(File, Run)> {
    let (encoded, _) = id.split_once(':').ok_or_else(invalid)?;
    let bytes = URL_SAFE_NO_PAD.decode(encoded).map_err(|_| invalid())?;
    let name = OsStr::from_bytes(&bytes);
    let dir = child(&File::open(".")?, name, true).map_err(|_| unavailable())?;
    if run_id(&dir, name)? != id {
        return Err(unavailable());
    }
    let data = load(&dir, "run.json", MANIFEST_LIMIT).map_err(|_| invalid())?;
    Ok((dir, manifest(&data)?))
}

fn inbox() -> io::Result<Vec<Value>> {
    let root = File::open(".")?;
    let mut rows = Vec::new();
    for item in fs::read_dir(".")? {
        let item = item?;
        let name = item.file_name();
        if !item.file_type()?.is_dir() {
            continue;
        }
        let Ok(dir) = child(&root, &name, true) else {
            continue;
        };
        let data = match load(&dir, "run.json", MANIFEST_LIMIT) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            data => data,
        };
        let title = data.and_then(|bytes| manifest(&bytes)).map_or_else(
            |_| tr("Invalid or incomplete run.json.").to_owned(),
            |run| display_path(Path::new(&run.title)),
        );
        let folder = display_path(Path::new(&name));
        let label = format("{0} · {1}", &[&folder, &title])
            .chars()
            .take(512)
            .collect::<String>();
        rows.push((run_id(&dir, &name)?, label));
        if rows.len() > 10_000 {
            return Err(io::Error::other(tr("Too many exported runs.")));
        }
    }
    if rows.is_empty() {
        return Err(io::Error::other(tr(
            "No run folders with run.json found here.",
        )));
    }
    rows.sort_unstable_by(|a, b| a.1.cmp(&b.1));
    Ok(rows
        .into_iter()
        .map(|(id, label)| entry(&id, &label, true))
        .collect())
}

fn list(id: &str) -> io::Result<Vec<Value>> {
    if id.is_empty() {
        return inbox();
    }
    let (_, run) = open_run(id)?;
    let mut rows = Vec::new();
    for (index, (label, path)) in run.artifacts().iter().enumerate() {
        if path.is_some() {
            rows.push(entry(&format!("{id}/{index}"), label, false));
        }
    }
    if rows.is_empty() {
        return Err(invalid());
    }
    Ok(rows)
}

fn read(id: &str) -> io::Result<Vec<u8>> {
    let (run_id, index) = id.rsplit_once('/').ok_or_else(invalid)?;
    let index: usize = index.parse().map_err(|_| invalid())?;
    let (dir, run) = open_run(run_id)?;
    let path = run
        .artifacts()
        .get(index)
        .and_then(|(_, path)| *path)
        .ok_or_else(invalid)?;
    load(&dir, path, ARTIFACT_LIMIT).map_err(|_| unavailable())
}

pub(crate) fn worker() -> io::Result<()> {
    crate::cli_panel::worker(list, read, invalid)
}
