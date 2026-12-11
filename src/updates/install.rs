use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;

use flate2::read::GzDecoder;
use rustix::fs::{CWD, FlockOperation, RenameFlags, flock, renameat_with};

use super::{Offer, cancelled, download, error};
use crate::i18n;

pub(super) enum Channel {
    Brew(PathBuf),
    Managed { root: PathBuf, link: PathBuf },
    Extracted(PathBuf),
}

// The public shell installer takes the same directory lock before switching its symlink.
struct InstallLock(PathBuf);

impl InstallLock {
    fn acquire(store: &Path) -> io::Result<Self> {
        let path = store.join(".install-lock");
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for InstallLock {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.0);
    }
}

fn manifest(root: &Path, version: &str) -> io::Result<()> {
    let data: serde_json::Value =
        serde_json::from_reader(File::open(root.join("build.json"))?.take(65536))?;
    if data["version"] != version || data["target"] != target() {
        return Err(error(
            "The package does not match this version and platform.",
        ));
    }
    Ok(())
}

pub(super) fn target() -> &'static str {
    match (std::env::consts::ARCH, std::env::consts::OS) {
        ("x86_64", "macos") => "x86_64-apple-darwin",
        ("aarch64", "macos") => "aarch64-apple-darwin",
        ("x86_64", "linux") => "x86_64-unknown-linux-gnu",
        ("aarch64", "linux") => "aarch64-unknown-linux-gnu",
        _ => "unsupported",
    }
}

impl Channel {
    pub(super) fn detect() -> io::Result<Self> {
        let exe = std::env::current_exe()?.canonicalize()?;
        let unsupported = || error("Use the release downloads to update this installation.");
        let root = exe
            .parent()
            .and_then(Path::parent)
            .ok_or_else(unsupported)?;
        if exe != root.join("bin/farma") {
            return Err(unsupported());
        }
        let parent = root.parent().ok_or_else(unsupported)?;
        if parent.ends_with("Cellar/farma") {
            let prefix = parent
                .parent()
                .and_then(Path::parent)
                .ok_or_else(unsupported)?;
            let brew = prefix.join("bin/brew");
            if !brew.is_file() {
                return Err(unsupported());
            }
            return Ok(Self::Brew(brew));
        }
        manifest(root, env!("CARGO_PKG_VERSION")).map_err(|_| unsupported())?;
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            let store = home.join(".local/share/farma");
            if store.canonicalize().ok().as_deref() == Some(parent) {
                let link = home.join(".local/bin/farma");
                if !root.join(".farma-release").is_file()
                    || link.canonicalize().ok().as_ref() != Some(&exe)
                {
                    return Err(unsupported());
                }
                return Ok(Self::Managed {
                    root: root.into(),
                    link,
                });
            }
        }
        Ok(Self::Extracted(root.into()))
    }

    pub(super) fn install(&self, offer: &Offer, cancel: &AtomicBool) -> io::Result<()> {
        if let Self::Brew(brew) = self {
            cancelled(cancel)?;
            brew_command(brew, &["update"])?;
            cancelled(cancel)?;
            let info = Command::new(brew)
                .args(["info", "--json=v2", "mpakus/tap/farma"])
                .env("HOMEBREW_NO_AUTO_UPDATE", "1")
                .output()?;
            let data: serde_json::Value = serde_json::from_slice(&info.stdout)?;
            if !info.status.success() || data["formulae"][0]["versions"]["stable"] != offer.version
            {
                return Err(error("Homebrew does not yet offer this version."));
            }
            cancelled(cancel)?;
            brew_command(brew, &["upgrade", "mpakus/tap/farma"])?;
            let prefix = brew
                .parent()
                .and_then(Path::parent)
                .expect("Homebrew prefix");
            return verify_version(&prefix.join("opt/farma/bin/farma"), &offer.version);
        }
        let root = match self {
            Self::Managed { root, .. } | Self::Extracted(root) => root,
            Self::Brew(_) => unreachable!(),
        };
        let parent = root.parent().expect("package parent");
        let stage = tempfile::Builder::new()
            .prefix(".farma-update-")
            .tempdir_in(parent)?;
        let archive = stage.path().join("download");
        let package = format!("farma-{}-{}", offer.version, target());
        download(
            &format!(
                "https://github.com/mpakus/farma/releases/download/v{}/{package}.tar.gz",
                offer.version
            ),
            &archive,
            offer.size,
            cancel,
        )?;
        if fs::metadata(&archive)?.len() != offer.size || checksum(&archive)? != offer.digest {
            return Err(error("Update checksum verification failed."));
        }
        let payload = stage.path().join("package");
        unpack(&archive, &package, &payload, cancel)?;
        fs::remove_file(&archive)?;
        manifest(&payload, &offer.version)?;
        verify_version(&payload.join("bin/farma"), &offer.version)?;
        let lock = File::open(parent)?;
        flock(&lock, FlockOperation::NonBlockingLockExclusive)?;
        manifest(root, env!("CARGO_PKG_VERSION"))?;
        cancelled(cancel)?;
        match self {
            Self::Managed { link, .. } => {
                let _lock = InstallLock::acquire(parent)?;
                if link.canonicalize()? != root.join("bin/farma") {
                    return Err(error("The installed version changed during the update."));
                }
                let target = parent.join(package);
                fs::write(
                    payload.join(".farma-release"),
                    format!("{}\n", offer.digest),
                )?;
                let link_stage = tempfile::tempdir_in(link.parent().expect("installation bin"))?;
                let next = link_stage.path().join("farma");
                symlink(target.join("bin/farma"), &next)?;
                renameat_with(CWD, &payload, CWD, &target, RenameFlags::NOREPLACE)?;
                if let Err(err) = fs::rename(next, link) {
                    fs::rename(target, payload)?;
                    return Err(err);
                }
            }
            Self::Extracted(_) => {
                // Keep the entire old tree, including any user-added files, after the swap.
                renameat_with(CWD, &payload, CWD, root, RenameFlags::EXCHANGE)?;
                let _backup = stage.keep();
            }
            Self::Brew(_) => unreachable!(),
        }
        Ok(())
    }
}

fn brew_command(brew: &Path, args: &[&str]) -> io::Result<()> {
    let output = Command::new(brew)
        .args(args)
        .env("HOMEBREW_NO_AUTO_UPDATE", "1")
        .stdin(Stdio::null())
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(i18n::format(
            "Homebrew failed: {0}",
            &[&String::from_utf8_lossy(&output.stderr).trim()],
        )));
    }
    Ok(())
}

fn verify_version(exe: &Path, version: &str) -> io::Result<()> {
    let output = Command::new(exe).arg("--version").output()?;
    if !output.status.success() || output.stdout != format!("farma {version}\n").as_bytes() {
        return Err(error(
            "The package does not match this version and platform.",
        ));
    }
    Ok(())
}

fn checksum(path: &Path) -> io::Result<String> {
    let mut command = if cfg!(target_os = "macos") {
        let mut cmd = Command::new("shasum");
        cmd.args(["-a", "256"]);
        cmd
    } else {
        Command::new("sha256sum")
    };
    let output = command.stdin(File::open(path)?).output()?;
    if !output.status.success() {
        return Err(error("Update checksum verification failed."));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_owned())
}

fn unpack(path: &Path, package: &str, dest: &Path, cancel: &AtomicBool) -> io::Result<()> {
    let mut tar = tar::Archive::new(GzDecoder::new(File::open(path)?));
    let invalid = || error("Invalid update archive.");
    let mut remaining = 256_u64 * 1024 * 1024;
    for (index, entry) in tar.entries()?.enumerate() {
        cancelled(cancel)?;
        let mut entry = entry?;
        let path = entry.path()?;
        let rel = path.strip_prefix(package).map_err(|_| invalid())?;
        if index >= 8192
            || rel.as_os_str().is_empty()
            || !rel.components().all(|c| matches!(c, Component::Normal(_)))
            || !entry.header().entry_type().is_file()
        {
            return Err(invalid());
        }
        remaining = remaining.checked_sub(entry.size()).ok_or_else(invalid)?;
        let out = dest.join(rel);
        fs::create_dir_all(out.parent().expect("package file parent"))?;
        let mut file = File::create_new(out)?;
        let mode = if entry.header().mode()? & 0o111 != 0 {
            0o755
        } else {
            0o644
        };
        io::copy(&mut entry, &mut file)?;
        file.set_permissions(fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}
