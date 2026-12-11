use super::{
    Addition, Additions, Change, absolute_destination, apply, check_cancel, collect_sources,
    identity, invalid, open_file, same_version,
};
use crate::i18n;
use flate2::{Compression, write::GzEncoder};
use std::fs::{self, File, Permissions};
use std::io::{self, BufWriter, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Format {
    Zip,
    Tgz,
    Rar,
}

impl Format {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Zip => "ZIP",
            Self::Tgz => "TGZ",
            Self::Rar => "RAR",
        }
    }

    pub(crate) fn next(self) -> Self {
        match self {
            Self::Zip => Self::Tgz,
            Self::Tgz => Self::Rar,
            Self::Rar => Self::Zip,
        }
    }

    pub(crate) fn filename(self, name: &str) -> Result<String, ()> {
        if matches!(name, "" | "." | "..") || name.contains(['/', '\0']) {
            return Err(());
        }
        let lower = name.to_ascii_lowercase();
        let mut stem = name;
        for (suffix, format) in [
            (".tar.gz", Self::Tgz),
            (".tgz", Self::Tgz),
            (".rar", Self::Rar),
            (".zip", Self::Zip),
        ] {
            if lower.ends_with(suffix) {
                if format == self {
                    return Ok(name.to_owned());
                }
                stem = &name[..name.len() - suffix.len()];
                break;
            }
        }
        Ok(format!("{stem}.{}", self.label().to_ascii_lowercase()))
    }

    pub(crate) fn create(
        self,
        path: PathBuf,
        sources: Vec<PathBuf>,
        cancel: &AtomicBool,
    ) -> io::Result<usize> {
        if self == Self::Zip {
            return apply(Change::Create { path, sources }, cancel, None);
        }
        self.stage(&path, &sources, cancel).map_err(|error| {
            if cancel.load(Ordering::Relaxed) {
                io::Error::new(io::ErrorKind::Interrupted, i18n::tr("Cancelling archive"))
            } else {
                error
            }
        })
    }

    fn stage(self, path: &Path, sources: &[PathBuf], cancel: &AtomicBool) -> io::Result<usize> {
        check_cancel(cancel)?;
        let destination = absolute_destination(path)?;
        let parent = destination.parent().expect("absolute archive path");
        let directory = File::open(parent)?;
        if destination.symlink_metadata().is_ok() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                i18n::tr("Archive already exists"),
            ));
        }
        if sources.is_empty() {
            return Err(invalid("Select a file or directory to archive."));
        }
        let rar = (self == Self::Rar).then(rar_command).transpose()?;
        let entries = collect_sources(sources, Path::new(""), &destination, None, cancel)?;
        let stage = tempfile::Builder::new()
            .prefix(".farma-pack-")
            .permissions(Permissions::from_mode(0o700))
            .tempdir_in(parent)?;
        let output = stage
            .path()
            .join(if rar.is_some() { "out.rar" } else { "out.tgz" });

        if let Some(command) = rar {
            let input = stage.path().join("input");
            fs::create_dir(&input)?;
            snapshot(&entries, &input, cancel)?;
            run_rar(&command, "a", &output, &input, cancel)?;
            run_rar(&command, "t", &output, &input, cancel)?;
        } else {
            write_tgz(&entries, &output, cancel)?;
        }

        for entry in entries.values() {
            check_cancel(cancel)?;
            if !same_version(&entry.metadata, &entry.path.symlink_metadata()?) {
                return Err(invalid("Source changed while creating the archive."));
            }
        }
        let finished = open_file(&output, false)?;
        finished.set_permissions(Permissions::from_mode(0o600))?;
        finished.sync_all()?;
        if identity(&directory.metadata()?) != identity(&parent.symlink_metadata()?) {
            return Err(invalid("destination directory changed while saving"));
        }
        check_cancel(cancel)?;
        tempfile::TempPath::try_from_path(output)?
            .persist_noclobber(destination)
            .map_err(|e| e.error)?;
        let _ = directory.sync_all();
        Ok(entries.len())
    }
}

struct MemberReader<'a> {
    input: io::Take<File>,
    cancel: &'a AtomicBool,
}

impl Read for MemberReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        check_cancel(self.cancel)?;
        self.input.read(buffer)
    }
}

fn read_member(
    entry: &Addition,
    cancel: &AtomicBool,
    write: impl FnOnce(&mut MemberReader<'_>) -> io::Result<()>,
) -> io::Result<()> {
    let file = open_file(&entry.path, false)?;
    if !same_version(&entry.metadata, &file.metadata()?) {
        return Err(invalid("Source changed while creating the archive."));
    }
    let mut reader = MemberReader {
        input: file.take(entry.metadata.len()),
        cancel,
    };
    write(&mut reader)?;
    if reader.input.limit() != 0
        || !same_version(&entry.metadata, &reader.input.get_ref().metadata()?)
    {
        return Err(invalid("Source changed while creating the archive."));
    }
    Ok(())
}

fn write_tgz(entries: &Additions, output: &Path, cancel: &AtomicBool) -> io::Result<()> {
    let gzip = GzEncoder::new(
        BufWriter::new(File::create_new(output)?),
        Compression::default(),
    );
    let mut tar = tar::Builder::new(gzip);
    for (name, entry) in entries {
        check_cancel(cancel)?;
        let mut header = tar::Header::new_gnu();
        header.set_metadata(&entry.metadata);
        header.set_mode(entry.metadata.mode() & 0o777);
        if entry.metadata.is_dir() {
            header.set_size(0);
            tar.append_data(&mut header, name, io::empty())?;
        } else {
            read_member(entry, cancel, |reader| {
                tar.append_data(&mut header, name, reader)
            })?;
        }
    }
    tar.into_inner()?.finish()?.flush()
}

// Give RAR a private tree of exactly the approved entries. Only a constant "." is
// passed to its pattern parser, including when a real filename starts with @ or -.
fn snapshot(entries: &Additions, root: &Path, cancel: &AtomicBool) -> io::Result<()> {
    for (name, entry) in entries {
        check_cancel(cancel)?;
        let path = root.join(name);
        if entry.metadata.is_dir() {
            fs::create_dir(path)?;
        } else {
            let mut file = File::create_new(path)?;
            read_member(entry, cancel, |reader| {
                io::copy(reader, &mut file).map(|_| ())
            })?;
            file.set_modified(entry.metadata.modified()?)?;
            file.set_permissions(Permissions::from_mode(
                (entry.metadata.mode() & 0o777) | 0o400,
            ))?;
        }
    }
    for (name, entry) in entries.iter().rev().filter(|(_, e)| e.metadata.is_dir()) {
        check_cancel(cancel)?;
        let dir = File::open(root.join(name))?;
        // Keep the owner's access for traversal and cleanup, including on cancellation.
        // Other users get at most their original access when the archive is extracted.
        dir.set_permissions(Permissions::from_mode(
            (entry.metadata.mode() & 0o077) | 0o700,
        ))?;
        dir.set_modified(entry.metadata.modified()?)?;
    }
    Ok(())
}

fn rar_command() -> io::Result<PathBuf> {
    // Resolve before switching the child's working directory to the staged input.
    std::env::var_os("PATH")
        .and_then(|path| {
            std::env::split_paths(&path)
                .map(|dir| dir.join("rar"))
                .find(|exe| {
                    exe.metadata()
                        .is_ok_and(|m| m.is_file() && m.mode() & 0o111 != 0)
                })
        })
        .ok_or_else(|| invalid("Install the rar command and add it to PATH."))
        .and_then(fs::canonicalize)
}

fn run_rar(
    program: &Path,
    action: &str,
    archive: &Path,
    cwd: &Path,
    cancel: &AtomicBool,
) -> io::Result<()> {
    check_cancel(cancel)?;
    let mut command = Command::new(program);
    command
        .current_dir(cwd)
        .env_remove("RAR")
        // RAR interprets Unix filenames using its process locale, even for UTF-8 input.
        .env(
            "LC_ALL",
            if cfg!(target_os = "macos") {
                "en_US.UTF-8"
            } else {
                "C.UTF-8"
            },
        )
        .args([action, "-cfg-", "-idq", "-y", "-mt1"]);
    if action == "a" {
        command.arg("-r").arg(archive).arg(".");
    } else {
        command.arg(archive);
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            child.wait()?;
            return check_cancel(cancel);
        }
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err(io::Error::other(i18n::format(
                    "RAR command failed ({0}).",
                    &[&status],
                )))
            };
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn selected_format_controls_the_suffix() {
        for (name, expected) in [
            ("release.2", "release.2.tgz"),
            ("資料.ZIP", "資料.tgz"),
            ("build.TAR.GZ", "build.TAR.GZ"),
            ("notes", "notes.tgz"),
        ] {
            assert_eq!(Format::Tgz.filename(name).unwrap(), expected);
        }
        for invalid in ["", ".", "..", "../elsewhere", "/tmp/output"] {
            assert!(Format::Rar.filename(invalid).is_err());
        }
        assert_eq!(
            Format::Zip.filename("project.tar.gz").unwrap(),
            "project.zip"
        );
        assert_eq!(Format::Zip.next().next().next(), Format::Zip);
    }

    #[test]
    fn rejects_recursive_destination_links_and_oversize_selection() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let folder = temp.path().join("folder");
        fs::create_dir(&folder)?;
        let inside = folder.join("result.tgz");
        let cancel = AtomicBool::new(false);
        assert!(
            Format::Tgz
                .create(inside.clone(), vec![folder.clone()], &cancel)
                .is_err()
        );
        assert!(!inside.exists());
        let out = temp.path().join("result.tgz");
        symlink(&out, folder.join("link"))?;
        assert!(
            Format::Tgz
                .create(out.clone(), vec![folder.clone()], &cancel)
                .is_err()
        );
        assert!(!out.exists());
        fs::remove_file(folder.join("link"))?;
        File::create(folder.join("large"))?.set_len(super::super::MAX_NEW_CONTENT + 1)?;
        assert!(
            Format::Tgz
                .create(out.clone(), vec![folder], &cancel)
                .is_err()
        );
        assert!(!out.exists());
        Ok(())
    }

    #[test]
    fn refuses_changed_sources_and_stops_reading_on_cancel() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("file");
        fs::write(&path, "original")?;
        let entry = Addition {
            metadata: path.metadata()?,
            path: path.clone(),
        };
        let cancel = AtomicBool::new(false);
        let result = read_member(&entry, &cancel, |reader| {
            reader.read_exact(&mut [0])?;
            cancel.store(true, Ordering::Relaxed);
            reader.read_exact(&mut [0])
        });
        assert!(result.is_err());
        cancel.store(false, Ordering::Relaxed);
        fs::write(path, "changed size")?;
        assert!(read_member(&entry, &cancel, |_| panic!("changed file opened")).is_err());
        Ok(())
    }
}
