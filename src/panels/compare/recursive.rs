//! Compare complete local trees without dereferencing links or retaining open
//! descriptors for every ancestor. Only differences survive the scan.
use super::{changed, check_cancel, equal_bytes, regular, same_version};
use crate::{i18n::tr, panels::display_path};
use rustix::fs::{
    AtFlags, Dir, FileType, Mode, OFlags, Stat, fstat, open, openat, readlinkat, statat,
};
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fs::File,
    io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

pub(crate) const ID: &str = "org.farma.compare";

struct Row {
    relative: PathBuf,
    versions: [Option<Stat>; 2],
}

pub(crate) struct Tree {
    roots: [PathBuf; 2],
    stamps: [Stat; 2],
    rows: Vec<Row>,
}

impl Tree {
    pub(crate) fn len(&self) -> usize {
        self.rows.len()
    }

    pub(crate) fn label(&self, index: usize) -> (&'static str, String) {
        let row = &self.rows[index];
        let label = match row.versions {
            [Some(_), None] => tr("Left only"),
            [None, Some(_)] => tr("Right only"),
            _ => tr("Changed"),
        };
        (label, display_path(&row.relative))
    }

    pub(crate) fn side(
        &self,
        index: usize,
        side: Option<usize>,
        active: usize,
    ) -> io::Result<usize> {
        let row = &self.rows[index];
        let side = side.unwrap_or_else(|| {
            if row.versions[active].is_some() {
                active
            } else {
                active ^ 1
            }
        });
        if row.versions[side].is_none() {
            return Err(io::Error::other(tr("No entry on that side.")));
        }
        Ok(side)
    }

    pub(crate) fn reveal(
        &self,
        index: usize,
        side: usize,
        panel: &mut super::Panel,
        cancel: &AtomicBool,
    ) -> io::Result<()> {
        self.validate(index, cancel)?;
        panel.reveal(&self.roots[side].join(&self.rows[index].relative))?;
        self.validate(index, cancel)
    }

    fn validate(&self, index: usize, cancel: &AtomicBool) -> io::Result<()> {
        check_cancel(cancel)?;
        let row = &self.rows[index];
        // Validate both sources of a changed pair. Never reconstruct a path
        // from the escaped, possibly shortened label shown in the panel.
        for (i, stamp) in row.versions.iter().enumerate() {
            let root = root_dir(&self.roots[i])?;
            let now = fstat(&root)?;
            if (now.st_dev, now.st_ino) != (self.stamps[i].st_dev, self.stamps[i].st_ino) {
                return Err(changed(&self.roots[i]));
            }
            let Some(stamp) = stamp else {
                if exists_exact(&root, &row.relative, cancel)? {
                    return Err(changed(&self.roots[i].join(&row.relative)));
                }
                continue;
            };
            let parent = descend(&root, row.relative.parent().expect("relative entry"))?;
            let now = statat(
                &parent,
                row.relative.file_name().expect("entry name"),
                AtFlags::SYMLINK_NOFOLLOW,
            )?;
            if !same_version(stamp, &now) {
                return Err(changed(&self.roots[i].join(&row.relative)));
            }
        }
        Ok(())
    }
}

const DIR_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::CLOEXEC)
    .union(OFlags::NOFOLLOW);

fn root_dir(path: &Path) -> io::Result<File> {
    // A user may have entered the panel root through a link. Descendants
    // always use NOFOLLOW, and the opened root identity is checked again.
    Ok(open(path, DIR_FLAGS - OFlags::NOFOLLOW, Mode::empty())?.into())
}

fn descend(root: &File, relative: &Path) -> io::Result<File> {
    let mut dir = root.try_clone()?;
    for name in relative {
        dir = openat(&dir, name, DIR_FLAGS, Mode::empty())?.into();
    }
    Ok(dir)
}

// A lookup alone can match a differently cased spelling on macOS.
fn exists_exact(root: &File, relative: &Path, cancel: &AtomicBool) -> io::Result<bool> {
    let mut dir = root.try_clone()?;
    let mut parts = relative.iter().peekable();
    while let Some(name) = parts.next() {
        let mut found = false;
        for item in Dir::read_from(&dir)? {
            check_cancel(cancel)?;
            if item?.file_name().to_bytes() == name.as_bytes() {
                found = true;
                break;
            }
        }
        if !found {
            return Ok(false);
        }
        if parts.peek().is_some() {
            let stat = statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
            if FileType::from_raw_mode(stat.st_mode) != FileType::Directory {
                return Ok(false);
            }
            dir = openat(&dir, name, DIR_FLAGS, Mode::empty())?.into();
        }
    }
    Ok(true)
}

fn different(
    dirs: &[Option<File>; 2],
    parent: &Path,
    name: &OsStr,
    versions: &[Option<Stat>; 2],
    buffer: &mut [u8],
    cancel: &AtomicBool,
) -> io::Result<bool> {
    let [Some(a), Some(b)] = versions else {
        return Ok(true);
    };
    let kind = FileType::from_raw_mode(a.st_mode);
    if kind != FileType::from_raw_mode(b.st_mode) {
        return Ok(true);
    }
    let [left, right] = dirs.each_ref().map(|d| d.as_ref().expect("paired entries"));
    match kind {
        FileType::Directory => Ok(false),
        FileType::Symlink => {
            Ok(readlinkat(left, name, Vec::new())? != readlinkat(right, name, Vec::new())?)
        }
        FileType::RegularFile if a.st_size != b.st_size => Ok(true),
        FileType::RegularFile if same_version(a, b) => Ok(false),
        FileType::RegularFile => Ok(!equal_bytes(
            regular(left, name, a, parent)?,
            regular(right, name, b, parent)?,
            buffer,
            cancel,
        )?),
        _ => Ok(a.st_rdev != b.st_rdev),
    }
}

fn check_marks(
    roots: &[PathBuf; 2],
    both: [&super::Marks; 2],
    entries: &BTreeMap<OsString, [Option<Stat>; 2]>,
    cancel: &AtomicBool,
) -> io::Result<()> {
    for (side, selected) in both.iter().enumerate() {
        for (name, inode) in *selected {
            check_cancel(cancel)?;
            if entries
                .get(name)
                .and_then(|e| e[side])
                .is_none_or(|s| s.st_ino != *inode)
            {
                return Err(changed(&roots[side].join(name)));
            }
        }
    }
    Ok(())
}

pub(super) fn scan(
    roots: [PathBuf; 2],
    marks: Option<[&super::Marks; 2]>,
    limit: Option<u16>,
    cancel: &AtomicBool,
) -> io::Result<Tree> {
    if marks.is_some_and(|both| both.iter().all(|m| m.is_empty())) {
        return Err(io::Error::other(tr("Mark entries in either panel first.")));
    }
    let handles = [root_dir(&roots[0])?, root_dir(&roots[1])?];
    let stamps = [fstat(&handles[0])?, fstat(&handles[1])?];
    let mut pending = vec![(PathBuf::new(), stamps.map(Some), 0_usize)];
    let mut rows = Vec::new();
    let mut buffer = vec![0; 128 * 1024];
    while let Some((relative, expected, depth)) = pending.pop() {
        check_cancel(cancel)?;
        let mut dirs = [None, None];
        let mut entries = BTreeMap::<OsString, [Option<Stat>; 2]>::new();
        for (i, stamp) in expected.iter().enumerate() {
            let Some(stamp) = stamp else { continue };
            let dir = descend(&handles[i], &relative)?;
            if !same_version(stamp, &fstat(&dir)?) {
                return Err(changed(&roots[i].join(&relative)));
            }
            for entry in Dir::read_from(&dir)? {
                check_cancel(cancel)?;
                let entry = entry?;
                let name = OsStr::from_bytes(entry.file_name().to_bytes());
                if name == "."
                    || name == ".."
                    || (depth == 0
                        && marks.is_some_and(|both| both.iter().all(|m| !m.contains_key(name))))
                {
                    continue;
                }
                let stat = statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
                entries.entry(name.to_owned()).or_default()[i] = Some(stat);
            }
            dirs[i] = Some(dir);
        }
        if depth == 0
            && let Some(both) = marks
        {
            check_marks(&roots, both, &entries, cancel)?;
        }
        for (name, versions) in entries {
            check_cancel(cancel)?;
            let path = relative.join(&name);
            let differs = different(&dirs, &relative, &name, &versions, &mut buffer, cancel)?;
            for (i, stamp) in versions.iter().enumerate() {
                if let Some(stamp) = stamp {
                    let now = statat(
                        dirs[i].as_ref().expect("parent"),
                        &name,
                        AtFlags::SYMLINK_NOFOLLOW,
                    )?;
                    if !same_version(stamp, &now) {
                        return Err(changed(&roots[i].join(&path)));
                    }
                }
            }
            let children = versions
                .map(|s| s.filter(|v| FileType::from_raw_mode(v.st_mode) == FileType::Directory));
            if limit.is_none_or(|n| depth < usize::from(n)) && children.iter().any(Option::is_some)
            {
                pending.push((path.clone(), children, depth + 1));
            }
            if differs {
                if rows.len() == 10_000 {
                    return Err(io::Error::other(tr(
                        "More than 10,000 differences. Compare smaller folders.",
                    )));
                }
                rows.push(Row {
                    relative: path,
                    versions,
                });
            }
        }
        for (i, dir) in dirs.iter().enumerate() {
            if let Some(dir) = dir
                && !same_version(expected[i].as_ref().expect("directory"), &fstat(dir)?)
            {
                return Err(changed(&roots[i].join(&relative)));
            }
        }
    }
    for (i, root) in roots.iter().enumerate() {
        if !same_version(&stamps[i], &fstat(root_dir(root)?)?) {
            return Err(changed(root));
        }
    }
    rows.sort_unstable_by(|a, b| a.relative.cmp(&b.relative));
    Ok(Tree {
        roots,
        stamps,
        rows,
    })
}
