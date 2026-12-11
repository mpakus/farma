//! Mounted volume roots for the left and right location menus.
use crate::{App, Opened, folders::Location, i18n, panels::display_path};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(target_os = "linux")]
pub(crate) fn mount_points(table: &[u8]) -> Vec<PathBuf> {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    table
        .split(|b| *b == b'\n')
        .filter_map(|line| {
            let name = line.split(|b| *b == b' ').nth(4)?;
            // mountinfo escapes spaces, tabs, newlines and backslashes using octal.
            let mut raw = Vec::with_capacity(name.len());
            let mut pos = 0;
            while pos < name.len() {
                if name[pos] == b'\\'
                    && let Some(digits) = name.get(pos + 1..pos + 4)
                {
                    let b = match digits {
                        b"040" => b' ',
                        b"011" => b'\t',
                        b"012" => b'\n',
                        b"134" => b'\\',
                        _ => return None,
                    };
                    raw.push(b);
                    pos += 4;
                } else {
                    raw.push(name[pos]);
                    pos += 1;
                }
            }
            Some(PathBuf::from(OsString::from_vec(raw)))
        })
        .collect()
}

#[cfg(target_os = "linux")]
fn mounted() -> io::Result<Vec<PathBuf>> {
    Ok(mount_points(&std::fs::read("/proc/self/mountinfo")?))
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn mounted() -> io::Result<Vec<PathBuf>> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let mut capacity = 32;
    loop {
        let mut entries = Vec::<libc::statfs>::with_capacity(capacity);
        let bytes = i32::try_from(capacity * size_of::<libc::statfs>())
            .map_err(|_| io::Error::other(i18n::tr("Could not list mounted volumes")))?;
        // SAFETY: getfsstat writes at most 'bytes' into this caller-owned buffer.
        // MNT_NOWAIT requests cached mount data, including for network filesystems.
        let count = unsafe { libc::getfsstat(entries.as_mut_ptr(), bytes, libc::MNT_NOWAIT) };
        let count = usize::try_from(count).map_err(|_| io::Error::last_os_error())?;
        if count >= capacity {
            capacity *= 2;
            continue;
        }
        // SAFETY: count is the number of fully initialized statfs records returned.
        unsafe {
            entries.set_len(count);
        }
        let mut roots = Vec::new();
        for entry in entries {
            let bytes = entry.f_mntonname.map(i8::cast_unsigned);
            let end = bytes.iter().position(|&c| c == 0).unwrap_or(bytes.len());
            let path = Path::new(OsStr::from_bytes(&bytes[..end]));
            if path.starts_with("/dev")
                || (path.starts_with("/System/Volumes")
                    && entry.f_flags & libc::MNT_DONTBROWSE.cast_unsigned() != 0)
            {
                continue;
            }
            roots.push(path.to_owned());
        }
        return Ok(roots);
    }
}

fn visible_roots(cancel: &AtomicBool) -> io::Result<Vec<PathBuf>> {
    let mut roots = mounted()?;
    roots.push(PathBuf::from("/"));
    roots.sort_unstable();
    roots.dedup();
    roots.retain(|p| {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        #[cfg(target_os = "linux")]
        if p.starts_with("/proc")
            || p.starts_with("/sys")
            || (p.starts_with("/dev") && !p.starts_with("/dev/shm"))
        {
            return false;
        }
        // macOS supplies directory mount points. Linux also permits file bind mounts.
        #[cfg(target_os = "linux")]
        if !p.is_dir() {
            return false;
        }
        p.is_absolute()
    });
    Ok(roots)
}

impl App {
    pub(crate) fn show_volumes(&mut self, side: usize) {
        self.open(move |cancel| visible_roots(cancel).map(|roots| Opened::VolumeMenu(side, roots)));
    }

    pub(crate) fn choose_volume(&mut self, side: usize, root: PathBuf) {
        let same = self.panels[side].local_directory() == Some(root.as_path());
        let load = self.panels[side].folder_loader(Location::new(&root, None));
        self.open(move |cancel| {
            if root != Path::new("/") && !mounted()?.contains(&root) {
                return Err(io::Error::other(i18n::format(
                    "Volume is no longer mounted: {0}",
                    &[&display_path(&root)],
                )));
            }
            let panel = if same {
                None
            } else {
                Some(Box::new(load(cancel).map_err(|e| {
                    io::Error::new(
                        e.kind(),
                        i18n::format("{0}: {1}", &[&display_path(&root), &e]),
                    )
                })?))
            };
            Ok(Opened::Folder(side, panel))
        });
    }
}
