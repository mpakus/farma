//! Alt+F6 creates new directory entries without replacing existing ones.
use crate::{App, Dialog, NamedAction, Panel, copy, i18n, panels::display_path};
use rustix::fs::{AtFlags, CWD, linkat, symlinkat};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

struct Source {
    path: PathBuf,
    metadata: Metadata,
}

impl Source {
    fn capture(path: PathBuf, inode: u64) -> io::Result<Self> {
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.ino() != inode {
            return Err(changed());
        }
        Ok(Self { path, metadata })
    }

    fn check(&self, current: &Metadata) -> io::Result<()> {
        if (
            self.metadata.dev(),
            self.metadata.ino(),
            self.metadata.mode(),
            self.metadata.mtime(),
            self.metadata.mtime_nsec(),
        ) == (
            current.dev(),
            current.ino(),
            current.mode(),
            current.mtime(),
            current.mtime_nsec(),
        ) {
            Ok(())
        } else {
            Err(changed())
        }
    }
}

fn changed() -> io::Error {
    io::Error::other(i18n::tr("Link source changed; select it again."))
}

pub(crate) struct Plan {
    sources: Vec<Source>,
    folder: PathBuf,
    hard: bool,
}

impl Plan {
    fn new(active: &Panel, passive: &Panel) -> io::Result<Self> {
        if active.local_directory().is_none() {
            return Err(io::Error::other(i18n::tr("The archive is read-only.")));
        }
        let folder = passive
            .local_directory()
            .ok_or_else(|| io::Error::other(i18n::tr("Choose a local destination folder.")))?
            .to_owned();
        let sources = active
            .listed_sources()
            .map(|(p, i)| Source::capture(p, i))
            .collect::<io::Result<Vec<_>>>()?;
        if sources.is_empty() {
            return Err(io::Error::other(i18n::tr("Select a file or directory.")));
        }
        let hard = sources.iter().all(|s| s.metadata.is_file());
        Ok(Self {
            sources,
            folder,
            hard,
        })
    }

    pub(crate) fn toggle(&mut self) {
        self.hard = !self.hard;
    }

    pub(crate) fn body(&self) -> String {
        let kind = i18n::tr(if self.hard {
            "Hard link"
        } else {
            "Symbolic link"
        });
        let who = if let [source] = self.sources.as_slice() {
            display_path(&source.path)
        } else {
            i18n::format("{0} selected items", &[&self.sources.len()])
        };
        i18n::format(
            "{0} · {1}\nDestination (empty for {2})",
            &[&kind, &who, &display_path(&self.folder)],
        )
    }

    pub(crate) fn start(self, input: &str) -> io::Result<copy::Job> {
        let dest = if input.is_empty() {
            self.folder
        } else {
            self.folder.join(input)
        };
        let (dir, rename) = match fs::metadata(&dest) {
            Ok(info) if info.is_dir() => (dest, None),
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ if self.sources.len() == 1 && !input.is_empty() && !input.ends_with('/') => {
                let leaf = dest
                    .file_name()
                    .ok_or_else(|| io::Error::other(i18n::tr("missing file name")))?;
                (
                    dest.parent().expect("named absolute path").to_owned(),
                    Some(leaf.to_owned()),
                )
            }
            _ => {
                return Err(io::Error::other(i18n::tr(
                    "Choose a local destination folder.",
                )));
            }
        };
        if self.hard && self.sources.iter().any(|s| !s.metadata.is_file()) {
            return Err(io::Error::other(i18n::tr(
                "Hard links require regular files.",
            )));
        }
        let directory = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY)
            .open(&dir)?;
        copy::start_entries("farma-links", self.sources, move |source| {
            let name = rename
                .as_deref()
                .or_else(|| source.path.file_name())
                .expect("panel entry");
            create(source, self.hard, &dir, &directory, name).map_err(|e| {
                io::Error::new(
                    e.kind(),
                    i18n::format("{0}: {1}", &[&display_path(&dir.join(name)), &e]),
                )
            })
        })
    }
}

fn create(
    source: &Source,
    hard: bool,
    dir: &Path,
    directory: &File,
    name: &std::ffi::OsStr,
) -> io::Result<()> {
    source.check(&fs::symlink_metadata(&source.path)?)?;
    if hard {
        // Check the inode actually linked before publishing the requested name.
        let stage = tempfile::Builder::new()
            .prefix(".farma-link-")
            .tempdir_in(dir)?;
        let staged = stage.path().join("entry");
        fs::hard_link(&source.path, &staged)?;
        source.check(&fs::symlink_metadata(&staged)?)?;
        linkat(CWD, &staged, directory, name, AtFlags::empty())?;
    } else {
        symlinkat(&source.path, directory, name)?;
    }
    Ok(())
}

impl App {
    pub(crate) fn metadata_key(&mut self, key: crossterm::event::KeyEvent) -> bool {
        use crossterm::event::{KeyCode, KeyModifiers};
        let link = match (key.code, key.modifiers) {
            (KeyCode::F(6), KeyModifiers::ALT) => true,
            (KeyCode::Char('a'), KeyModifiers::CONTROL) => false,
            _ => return false,
        };
        if self.job.is_none() {
            self.console.visible = false;
            let panel = &self.panels[self.active];
            let dialog = if link {
                Plan::new(panel, &self.panels[self.active ^ 1]).map(|plan| Dialog::Name {
                    action: NamedAction::Link(plan),
                    input: String::new(),
                })
            } else {
                crate::attributes::Form::new(panel).map(|form| Dialog::Attributes(Box::new(form)))
            };
            match dialog {
                Ok(dialog) => {
                    self.dialog_state = crate::dialog_ui::State::default();
                    self.dialog = Some(dialog);
                }
                Err(e) => self.navigation_result(Err(e)),
            }
        }
        true
    }
}
