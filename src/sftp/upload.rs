//! SFTP v3 uploads. RENAME must refuse occupied targets, including during rollback.
use super::{Attributes, CHUNK, Client, STATUS, invalid};
use crate::{
    copy::{self, Choice, Decision, Report},
    i18n::{self, tr},
    sftp::{Workspace, disconnected},
};
use std::{
    fs::{self, File, Metadata},
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::{Duration, Instant},
};

struct Source {
    path: PathBuf,
    name: String,
    before: Metadata,
}

pub(crate) struct Upload {
    session: Workspace,
    profile: String,
    folder: String,
    files: Vec<Source>,
}

fn check(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            tr("copy cancelled"),
        ))
    } else {
        Ok(())
    }
}
fn target_changed() -> io::Error {
    io::Error::other(tr("SFTP destination changed. Reload the folder."))
}
fn recovery(path: &str) -> io::Error {
    io::Error::other(i18n::format("Check remote recovery file: {0}", &[&path]))
}

fn remote_path(dir: &str, name: &str) -> io::Result<String> {
    if name.trim().is_empty()
        || matches!(name, "." | "..")
        || name.contains('/')
        || name.chars().any(char::is_control)
        || name.len() > 512
        || dir.len() + name.len() >= 4096
    {
        return Err(io::Error::other(tr("Invalid SFTP file name.")));
    }
    Ok(format!("{dir}/{name}"))
}

impl Upload {
    pub(crate) fn prepare(
        session: Workspace,
        profile: String,
        folder: String,
        paths: Vec<(PathBuf, u64)>,
        cancel: &AtomicBool,
    ) -> io::Result<Self> {
        if paths.is_empty() {
            return Err(io::Error::other(tr(
                "Select regular local files to upload.",
            )));
        }
        let mut files = Vec::with_capacity(paths.len());
        for (path, inode) in paths {
            check(cancel)?;
            let before = fs::symlink_metadata(&path)?;
            if !before.is_file() {
                return Err(io::Error::other(tr(
                    "Select regular local files to upload.",
                )));
            }
            if before.ino() != inode {
                return Err(io::Error::other(tr("file changed during copy")));
            }
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(|| io::Error::other(tr("Invalid SFTP file name.")))?
                .to_owned();
            remote_path(&folder, &name)?;
            files.push(Source { path, name, before });
        }
        Ok(Self {
            session,
            profile,
            folder,
            files,
        })
    }

    pub(crate) fn prompt(&self) -> String {
        let folder = self.folder.strip_prefix('.').unwrap_or(&self.folder);
        let target = format!("{}{folder}/", self.profile);
        let summary = i18n::format(
            "Upload {0} local file(s) to {1}?",
            &[&self.files.len(), &target],
        );
        format!(
            "{summary}\n{}",
            crate::panels::display_path(&self.files[0].path)
        )
    }

    pub(crate) fn run(
        self,
        cancel: &AtomicBool,
        bytes: &AtomicU64,
        report: &mut Report,
        mut conflict: impl FnMut(&Path) -> io::Result<Decision>,
    ) -> io::Result<()> {
        let mut slot = self.session.0.lock().map_err(|_| disconnected())?;
        let mut client = slot.take().ok_or_else(disconnected)?;
        client.channel.drain_on_cancel = true;
        let result = self.files.iter().try_for_each(|source| {
            check(cancel)?;
            let mut target = remote_path(&self.folder, &source.name)?;
            client.renew();
            client.check_folder(&self.folder, cancel)?;
            let mut original = client.lookup(&target, cancel)?;
            if let Some(old) = original {
                if old.kind() != 0o100_000 || old.size.is_none() || old.modified.is_none() {
                    return Err(io::Error::other(tr("Expected a regular file.")));
                }
                match conflict(Path::new(&target))? {
                    Decision::Choose(Choice::Skip, _) => {
                        report.skipped += 1;
                        return Ok(());
                    }
                    Decision::Choose(Choice::Overwrite, _) => (),
                    Decision::Rename(name) => {
                        target = remote_path(&self.folder, &name)?;
                        original = None;
                    }
                    _ => return Err(invalid()),
                }
            }
            check(cancel)?;
            client.renew();
            client.check_folder(&self.folder, cancel)?;
            client.expect_path(&target, original, cancel)?;
            let mut input = copy::open_checked(&source.path, &source.before)?;
            let mut random = [0; 16];
            getrandom::fill(&mut random).map_err(|_| io::Error::other(tr("SFTP write failed.")))?;
            let stem = format!(
                "{}/.farma-{:032x}",
                self.folder,
                u128::from_be_bytes(random)
            );
            let staged = format!("{stem}.part");
            let backup = format!("{stem}.bak");
            let stamp = client.stage_upload(&staged, &mut input, source, bytes, cancel)?;
            let commit = (|| {
                client.check_folder(&self.folder, cancel)?;
                client.expect_path(&staged, Some(stamp), cancel)?;
                client.expect_path(&target, original, cancel)?;
                source.verify(&input)?;
                check(cancel)?;
                client.publish((&staged, stamp), &target, &backup, original, cancel, report)
            })();
            if let Err(error) = commit {
                client.discard(&staged, stamp)?;
                return Err(error);
            }
            report.copied += 1;
            if let Some(old) = original {
                client.discard(&backup, old)?;
            }
            Ok(())
        });
        if client.ready {
            client.channel.drain_on_cancel = false;
            *slot = Some(client);
        }
        result
    }
}

impl Source {
    fn verify(&self, file: &File) -> io::Result<()> {
        copy::check_same_version(&self.before, &file.metadata()?)?;
        copy::check_same_version(&self.before, &fs::symlink_metadata(&self.path)?)
    }
}

impl Client {
    fn renew(&mut self) {
        self.channel.deadline = Instant::now() + Duration::from_secs(30);
    }
    fn lookup(&mut self, path: &str, cancel: &AtomicBool) -> io::Result<Option<Attributes>> {
        match self.stat(7, path.as_bytes(), cancel) {
            Ok(attrs) => Ok(Some(attrs)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }
    fn check_folder(&mut self, folder: &str, cancel: &AtomicBool) -> io::Result<()> {
        for path in Path::new(folder)
            .ancestors()
            .filter_map(Path::to_str)
            .filter(|s| !s.is_empty())
        {
            check(cancel)?;
            if self.stat(7, path.as_bytes(), cancel)?.kind() != 0o040_000 {
                return Err(target_changed());
            }
        }
        Ok(())
    }
    fn expect_path(
        &mut self,
        path: &str,
        expected: Option<Attributes>,
        cancel: &AtomicBool,
    ) -> io::Result<()> {
        if self.lookup(path, cancel)? == expected {
            Ok(())
        } else {
            Err(target_changed())
        }
    }
    fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
        let mut extra = u32::try_from(to.len())
            .map_err(|_| invalid())?
            .to_be_bytes()
            .to_vec();
        extra.extend_from_slice(to.as_bytes());
        self.call(18, from.as_bytes(), &extra, STATUS, &AtomicBool::new(false))?;
        Ok(())
    }
    fn discard(&mut self, path: &str, stamp: Attributes) -> io::Result<()> {
        let finish = AtomicBool::new(false);
        self.channel.deadline = Instant::now() + Duration::from_secs(4);
        self.expect_path(path, Some(stamp), &finish)
            .and_then(|()| self.call(13, path.as_bytes(), &[], STATUS, &finish))
            .map(drop)
            .map_err(|_| recovery(path))
    }

    fn stage_upload(
        &mut self,
        path: &str,
        input: &mut File,
        source: &Source,
        bytes: &AtomicU64,
        cancel: &AtomicBool,
    ) -> io::Result<Attributes> {
        // SSH_FXF_WRITE | CREAT | EXCL, SSH_FILEXFER_ATTR_PERMISSIONS, owner only.
        check(cancel)?;
        let handle = match self.open(3, path, &[0, 0, 0, 42, 0, 0, 0, 4, 0, 0, 1, 128], cancel) {
            Ok(h) => h,
            Err(_) if !self.ready => return Err(recovery(path)),
            Err(_) => return Err(io::Error::other(tr("SFTP write failed."))),
        };
        let result = self.write_chunks(&handle, input, source, bytes, cancel);
        let finish = AtomicBool::new(false);
        if result.is_err() || cancel.load(Ordering::Relaxed) {
            self.channel.deadline = Instant::now() + Duration::from_secs(4);
        }
        let attrs = self.stat(8, &handle, &finish);
        let close = self.call(4, &handle, &[], STATUS, &finish);
        let attrs = attrs.map_err(|_| recovery(path))?;
        if attrs.kind() != 0o100_000 {
            return Err(recovery(path));
        }
        let verified = result.and(close).and_then(|_| {
            check(cancel)?;
            if attrs.size != Some(source.before.len()) || attrs.modified.is_none() {
                return Err(target_changed());
            }
            Ok(attrs)
        });
        if verified.is_err() {
            self.discard(path, attrs)?;
        }
        verified
    }

    fn write_chunks(
        &mut self,
        handle: &[u8],
        input: &mut File,
        source: &Source,
        bytes: &AtomicU64,
        cancel: &AtomicBool,
    ) -> io::Result<()> {
        let mut extra = vec![0; 12 + CHUNK as usize];
        let mut offset = 0u64;
        while offset < source.before.len() {
            check(cancel)?;
            let n = (source.before.len() - offset).min(u64::from(CHUNK));
            extra[..8].copy_from_slice(&offset.to_be_bytes());
            extra[8..12].copy_from_slice(&u32::try_from(n).unwrap().to_be_bytes());
            let end = 12 + usize::try_from(n).unwrap();
            input.read_exact(&mut extra[12..end])?;
            self.renew();
            self.call(6, handle, &extra[..end], STATUS, cancel)?;
            bytes.fetch_add(n, Ordering::Relaxed);
            offset += n;
        }
        check(cancel)?;
        source.verify(input)
    }

    fn publish(
        &mut self,
        (staged, stamp): (&str, Attributes),
        target: &str,
        backup: &str,
        original: Option<Attributes>,
        cancel: &AtomicBool,
        report: &mut Report,
    ) -> io::Result<()> {
        // Once the destination moves, finish publication or restoration even on Esc.
        let finish = AtomicBool::new(false);
        if let Some(old) = original {
            if let Err(error) = self.rename(target, backup) {
                if !self.ready {
                    report.errors.push(recovery(backup).to_string());
                }
                return Err(error);
            }
            let result = self
                .expect_path(backup, Some(old), &finish)
                .and_then(|()| self.expect_path(staged, Some(stamp), &finish))
                .and_then(|()| check(cancel))
                .and_then(|()| self.rename(staged, target));
            if let Err(error) = result {
                self.channel.deadline = Instant::now() + Duration::from_secs(4);
                if self
                    .expect_path(backup, Some(old), &finish)
                    .and_then(|()| self.expect_path(target, None, &finish))
                    .and_then(|()| self.rename(backup, target))
                    .is_err()
                {
                    report.errors.push(recovery(backup).to_string());
                }
                return Err(error);
            }
        } else {
            self.rename(staged, target)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remote_leaf_cannot_change_directory() {
        for name in ["", ".", "..", "../file", "a/b", "a\nb", "a\0b"] {
            assert!(remote_path(".", name).is_err());
        }
        assert_eq!(remote_path("./dir", "雪 [0]").unwrap(), "./dir/雪 [0]");
    }
}
