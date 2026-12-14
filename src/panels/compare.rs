//! Compare visible listings or full local trees. Only the UI thread commits marks.
use super::{Archive, Entry, EntryKind, Listing, Panel, display_path};
use crate::archive::MemberTime;
use crate::i18n::tr;
use rustix::fs::{
    AtFlags, FileType, Mode as FileMode, OFlags, Stat, fstat, open, openat, readlinkat, statat,
};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::DirEntryExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

type Marks = HashMap<OsString, u64>;

pub(crate) mod recursive;

pub(crate) enum Comparison<T> {
    Marked(T),
    Differences(Arc<recursive::Tree>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Metadata,
    Contents,
    Recursive { selected: bool, depth: Option<u16> },
}

struct View {
    path: PathBuf,
    archive: Option<Arc<Archive>>,
    listing: Listing,
    entries: Arc<Vec<Entry>>,
    original_marks: Arc<Marks>,
}

impl View {
    fn capture(panel: &Panel) -> Self {
        Self {
            path: panel.path.clone(),
            archive: panel.archive(),
            listing: panel.listing.clone(),
            entries: Arc::clone(&panel.entries),
            original_marks: Arc::clone(&panel.marks),
        }
    }

    fn current(&self, panel: &Panel) -> bool {
        Arc::ptr_eq(&self.entries, &panel.entries)
            && Arc::ptr_eq(&self.original_marks, &panel.marks)
    }
}

pub(crate) struct CompareJob {
    views: Arc<[View; 2]>,
    cancel: Arc<AtomicBool>,
    result: Receiver<io::Result<Comparison<[Marks; 2]>>>,
}

impl CompareJob {
    pub(crate) fn start(panels: &[Panel; 2], mode: Mode) -> io::Result<Self> {
        let views = Arc::new(panels.each_ref().map(View::capture));
        let cancel = Arc::new(AtomicBool::new(false));
        let (send, result) = mpsc::sync_channel(1);
        let input = Arc::clone(&views);
        let stop = Arc::clone(&cancel);
        thread::Builder::new()
            .name("farma-compare".to_owned())
            .spawn(move || {
                let _ = send.send(compare(&input, mode, &stop));
            })?;
        Ok(Self {
            views,
            cancel,
            result,
        })
    }

    pub(crate) fn cancel(&self) {
        self.cancel.store(true, Relaxed);
    }

    pub(crate) fn poll(
        &mut self,
        panels: &mut [Panel; 2],
    ) -> Option<io::Result<Comparison<[usize; 2]>>> {
        let result = match self.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => {
                Err(io::Error::other(tr("comparison worker stopped")))
            }
        };
        Some(check_cancel(&self.cancel).and(result).and_then(|marks| {
            if !self
                .views
                .iter()
                .zip(panels.iter())
                .all(|(view, panel)| view.current(panel))
            {
                return Err(io::Error::other(tr(
                    "panels or marks changed; compare again",
                )));
            }
            let marks = match marks {
                Comparison::Marked(marks) => marks,
                Comparison::Differences(tree) => return Ok(Comparison::Differences(tree)),
            };
            let counts = marks.each_ref().map(Marks::len);
            for (panel, marks) in panels.iter_mut().zip(marks) {
                panel.previous_marks = Some(Arc::clone(&panel.marks));
                panel.marks = Arc::new(marks);
            }
            Ok(Comparison::Marked(counts))
        }))
    }
}

impl Drop for CompareJob {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn check_cancel(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Relaxed) {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            tr("comparison cancelled"),
        ))
    } else {
        Ok(())
    }
}

fn changed(path: &Path) -> io::Error {
    io::Error::other(crate::i18n::format(
        "{0} changed; refresh the panels and compare again",
        &[&display_path(path)],
    ))
}

fn compare(
    views: &[View; 2],
    mode: Mode,
    cancel: &AtomicBool,
) -> io::Result<Comparison<[Marks; 2]>> {
    if let Mode::Recursive { selected, depth } = mode {
        let roots = views.each_ref().map(|view| view.path.clone());
        let marks = selected.then(|| views.each_ref().map(|v| v.original_marks.as_ref()));
        return recursive::scan(roots, marks, depth, cancel)
            .map(Arc::new)
            .map(Comparison::Differences);
    }
    let left = Side::scan(&views[0], cancel)?;
    let right = Side::scan(&views[1], cancel)?;
    let marks = match mode {
        Mode::Metadata => metadata_marks(&left, &right, cancel)?,
        Mode::Contents => content_marks(&left, &right, cancel)?,
        Mode::Recursive { .. } => unreachable!(),
    };
    left.validate(cancel)?;
    right.validate(cancel)?;
    Ok(Comparison::Marked(marks))
}

// Prefer exact Unix names. Pair a case-only difference only when unambiguous on both sides.
fn metadata_marks(
    left: &Side<'_>,
    right: &Side<'_>,
    cancel: &AtomicBool,
) -> io::Result<[Marks; 2]> {
    let mut marks = [Marks::new(), Marks::new()];
    let mut unmatched = [HashMap::new(), HashMap::new()];
    for (index, (side, other)) in [(left, right), (right, left)].into_iter().enumerate() {
        for (&name, item) in &side.items {
            check_cancel(cancel)?;
            if item.kind == EntryKind::Directory {
                continue;
            }
            marks[index].insert(name.to_owned(), item.inode);
            if other
                .items
                .get(name)
                .is_some_and(|it| it.kind != EntryKind::Directory)
            {
                continue;
            }
            let folded = name
                .to_str()
                .map_or_else(|| name.to_ascii_lowercase(), |s| s.to_lowercase().into());
            unmatched[index]
                .entry(folded)
                .and_modify(|unique| *unique = None)
                .or_insert(Some(name));
        }
    }
    let mut pair = |a: &OsStr, b: &OsStr| -> io::Result<()> {
        let x = &left.items[a];
        let y = &right.items[b];
        let order = x
            .time
            .zip(y.time)
            .and_then(|(x, y)| x.compare(y))
            .ok_or_else(|| io::Error::other(tr("modification time unavailable; use Contents")))?;
        if order == Ordering::Equal && x.size != y.size {
            return Ok(());
        }
        if order != Ordering::Greater {
            marks[0].remove(a);
        }
        if order != Ordering::Less {
            marks[1].remove(b);
        }
        Ok(())
    };
    for (&name, item) in &left.items {
        check_cancel(cancel)?;
        if item.kind != EntryKind::Directory
            && right
                .items
                .get(name)
                .is_some_and(|it| it.kind != EntryKind::Directory)
        {
            pair(name, name)?;
        }
    }
    for (folded, a) in &unmatched[0] {
        check_cancel(cancel)?;
        if let (Some(a), Some(Some(b))) = (a, unmatched[1].get(folded)) {
            pair(a, b)?;
        }
    }
    Ok(marks)
}

fn content_marks(left: &Side<'_>, right: &Side<'_>, cancel: &AtomicBool) -> io::Result<[Marks; 2]> {
    let mut marks = [Marks::new(), Marks::new()];
    // One buffer pair and at most one open input per side, independent of file length.
    let mut buffer = vec![0; 2 * 64 * 1024];
    for (&name, a) in &left.items {
        check_cancel(cancel)?;
        if let Some(b) = right.items.get(name) {
            if equivalent((left, a), (right, b), name, &mut buffer, cancel).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("{}: {error}", display_path(Path::new(name))),
                )
            })? {
                continue;
            }
            marks[1].insert(name.to_owned(), b.inode);
        }
        marks[0].insert(name.to_owned(), a.inode);
    }
    for (&name, b) in &right.items {
        check_cancel(cancel)?;
        if !left.items.contains_key(name) {
            marks[1].insert(name.to_owned(), b.inode);
        }
    }
    Ok(marks)
}

struct Side<'a> {
    view: &'a View,
    local: Option<(File, Stat)>,
    items: HashMap<&'a OsStr, Item>,
}

struct Item {
    inode: u64,
    kind: EntryKind,
    size: u64,
    time: Option<Time>,
    stat: Option<Stat>,
}

impl<'a> Side<'a> {
    fn scan(view: &'a View, cancel: &AtomicBool) -> io::Result<Self> {
        let mut items = HashMap::new();
        if let Some(archive) = &view.archive {
            archive.check_version(&fs::symlink_metadata(archive.path())?)?;
            for entry in view.entries.iter().filter(|e| e.kind != EntryKind::Parent) {
                check_cancel(cancel)?;
                let path = view.path.join(&entry.name);
                let info = archive.member_info(&path).ok_or_else(|| changed(&path))?;
                items.insert(
                    entry.name.as_os_str(),
                    Item {
                        inode: entry.inode,
                        kind: entry.kind,
                        size: info.size,
                        time: info.modified.map(Time::from),
                        stat: None,
                    },
                );
            }
            return Ok(Self {
                view,
                items,
                local: None,
            });
        }

        let directory = File::from(open(
            &view.path,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY,
            FileMode::empty(),
        )?);
        let stamp = fstat(&directory)?;
        let listed = view
            .entries
            .iter()
            .filter(|e| e.kind != EntryKind::Parent)
            .map(|e| (e.name.as_os_str(), e))
            .collect::<HashMap<_, _>>();
        for entry in fs::read_dir(&view.path)? {
            check_cancel(cancel)?;
            let entry = entry?;
            let name = entry.file_name();
            let Some(panel_entry) = listed.get(name.as_os_str()) else {
                let directory = entry.file_type()?.is_dir();
                if !view.listing.visible(&name, directory)
                    || (!directory && !view.listing.filter.path_matches(&entry.path(), None))
                {
                    continue;
                }
                return Err(changed(&entry.path()));
            };
            let stat = statat(&directory, &name, AtFlags::SYMLINK_NOFOLLOW)?;
            let kind = match FileType::from_raw_mode(stat.st_mode) {
                FileType::RegularFile => EntryKind::File,
                FileType::Directory => EntryKind::Directory,
                FileType::Symlink => EntryKind::Symlink,
                _ => EntryKind::Special,
            };
            if panel_entry.inode != entry.ino()
                || panel_entry.kind != kind
                || (kind != EntryKind::Directory
                    && !view.listing.filter.path_matches(&entry.path(), None))
            {
                return Err(changed(&entry.path()));
            }
            items.insert(
                panel_entry.name.as_os_str(),
                Item {
                    inode: panel_entry.inode,
                    kind,
                    size: u64::try_from(stat.st_size).unwrap_or_default(),
                    time: Some(Time::Unix(
                        i128::from(stat.st_mtime),
                        Some(i128::from(stat.st_mtime_nsec)),
                    )),
                    stat: Some(stat),
                },
            );
        }
        if items.len() != listed.len() {
            return Err(changed(&view.path));
        }
        Ok(Self {
            view,
            items,
            local: Some((directory, stamp)),
        })
    }

    fn validate(&self, cancel: &AtomicBool) -> io::Result<()> {
        check_cancel(cancel)?;
        if let Some(archive) = &self.view.archive {
            return archive.check_version(&fs::symlink_metadata(archive.path())?);
        }
        let (directory, stamp) = self.local.as_ref().expect("local listing");
        for (&name, item) in &self.items {
            check_cancel(cancel)?;
            let now = statat(directory, name, AtFlags::SYMLINK_NOFOLLOW)?;
            if !same_version(item.stat.as_ref().expect("local entry"), &now) {
                return Err(changed(&self.view.path.join(name)));
            }
        }
        if !same_version(stamp, &rustix::fs::stat(&self.view.path)?) {
            return Err(changed(&self.view.path));
        }
        Ok(())
    }

    fn file(&self, name: &OsStr, item: &Item, cancel: &AtomicBool) -> io::Result<File> {
        if let Some(archive) = &self.view.archive {
            return archive.read(&self.view.path.join(name), cancel);
        }
        let dir = &self.local.as_ref().expect("local listing").0;
        regular(
            dir,
            name,
            item.stat.as_ref().expect("local entry"),
            &self.view.path,
        )
    }
}

fn regular(dir: &File, name: &OsStr, expected: &Stat, parent: &Path) -> io::Result<File> {
    let file = File::from(openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
        FileMode::empty(),
    )?);
    if !same_version(expected, &fstat(&file)?) {
        return Err(changed(&parent.join(name)));
    }
    Ok(file)
}

fn same_version(a: &Stat, b: &Stat) -> bool {
    a.st_dev == b.st_dev
        && a.st_ino == b.st_ino
        && a.st_mode == b.st_mode
        && a.st_size == b.st_size
        && (a.st_mtime, a.st_mtime_nsec) == (b.st_mtime, b.st_mtime_nsec)
        && (a.st_ctime, a.st_ctime_nsec) == (b.st_ctime, b.st_ctime_nsec)
}

fn equivalent(
    (left, left_item): (&Side<'_>, &Item),
    (right, right_item): (&Side<'_>, &Item),
    name: &OsStr,
    buffer: &mut [u8],
    cancel: &AtomicBool,
) -> io::Result<bool> {
    if left_item.kind != right_item.kind {
        return Ok(false);
    }
    match left_item.kind {
        EntryKind::Directory => Ok(true),
        EntryKind::Parent => unreachable!("parent rows are excluded"),
        EntryKind::Symlink => {
            let link = |side: &Side<'_>| {
                readlinkat(
                    &side.local.as_ref().expect("local symlink").0,
                    name,
                    Vec::new(),
                )
            };
            Ok(link(left)? == link(right)?)
        }
        EntryKind::Special => {
            let x = left_item.stat.as_ref().expect("local special file");
            let y = right_item.stat.as_ref().expect("local special file");
            Ok(
                FileType::from_raw_mode(x.st_mode) == FileType::from_raw_mode(y.st_mode)
                    && x.st_rdev == y.st_rdev,
            )
        }
        EntryKind::File if left_item.size != right_item.size => Ok(false),
        EntryKind::File => {
            if let (Some(x), Some(y)) = (left_item.stat.as_ref(), right_item.stat.as_ref())
                && same_version(x, y)
            {
                return Ok(true);
            }
            equal_bytes(
                left.file(name, left_item, cancel)?,
                right.file(name, right_item, cancel)?,
                buffer,
                cancel,
            )
        }
    }
}

fn equal_bytes(
    mut left_file: File,
    mut right_file: File,
    buffer: &mut [u8],
    cancel: &AtomicBool,
) -> io::Result<bool> {
    let (first, second) = buffer.split_at_mut(buffer.len() / 2);
    loop {
        check_cancel(cancel)?;
        let count = left_file.read(first)?;
        if count == 0 {
            return Ok(right_file.read(&mut second[..1])? == 0);
        }
        right_file.read_exact(&mut second[..count])?;
        if first[..count] != second[..count] {
            return Ok(false);
        }
    }
}

#[derive(Clone, Copy)]
enum Time {
    Unix(i128, Option<i128>),
    Dos(u16, u16),
}

impl From<MemberTime> for Time {
    fn from(time: MemberTime) -> Self {
        match time {
            MemberTime::Unix(s) => Self::Unix(i128::from(s), None),
            MemberTime::Dos(date, time) => Self::Dos(date, time),
        }
    }
}

impl Time {
    fn compare(self, other: Self) -> Option<Ordering> {
        match (self, other) {
            (Self::Unix(x, nx), Self::Unix(y, ny)) => Some(
                x.cmp(&y)
                    .then_with(|| nx.zip(ny).map_or(Ordering::Equal, |(a, b)| a.cmp(&b))),
            ),
            (Self::Dos(a, b), Self::Dos(c, d)) => Some((a, b).cmp(&(c, d))),
            (Self::Unix(s, _), Self::Dos(d, t)) => {
                // Dates outside the DOS range still have a known order.
                let year = crate::classic::local_calendar(s.try_into().ok()?)?.tm_year + 1900;
                match year {
                    ..1980 => Some(Ordering::Less),
                    2108.. => Some(Ordering::Greater),
                    _ => Some(local_dos(s)?.cmp(&(d, t))),
                }
            }
            (a @ Self::Dos(..), b @ Self::Unix(..)) => b.compare(a).map(Ordering::reverse),
        }
    }
}

fn local_dos(seconds: i128) -> Option<(u16, u16)> {
    let dt = crate::archive::zip_time(seconds.try_into().ok()?)?;
    Some((dt.datepart(), dt.timepart()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::time::{Duration, Instant, UNIX_EPOCH};

    fn finish(mut job: CompareJob, panels: &mut [Panel; 2]) -> io::Result<[usize; 2]> {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(done) = job.poll(panels) {
                return done.map(|report| match report {
                    Comparison::Marked(counts) => counts,
                    Comparison::Differences(_) => panic!("expected a shallow comparison"),
                });
            }
            assert!(Instant::now() < until, "comparison timed out");
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn run(panels: &mut [Panel; 2], mode: Mode) -> io::Result<[usize; 2]> {
        finish(CompareJob::start(panels, mode)?, panels)
    }

    fn fixture(path: &Path, name: &str, bytes: &[u8], second: u64) -> io::Result<()> {
        let file = path.join(name);
        fs::write(&file, bytes)?;
        File::open(file)?.set_modified(UNIX_EPOCH + Duration::from_secs(second))
    }

    #[test]
    fn metadata_and_contents_replace_marks_by_visible_raw_name() -> io::Result<()> {
        let dirs = [tempfile::tempdir()?, tempfile::tempdir()?];
        for root in &dirs {
            let dir = root.path();
            fixture(dir, "equal", b"equal", 10)?;
            fs::create_dir(dir.join("sub"))?;
            symlink("dead", dir.join("same.link"))?;
        }
        let l = dirs[0].path();
        let r = dirs[1].path();
        fixture(l, "sub/ignored", b"x", 5)?;
        fixture(l, "timestamp", b"abc", 10)?;
        fixture(r, "timestamp", b"abc", 15)?;
        fixture(l, "bytes", b"AAA", 10)?;
        fixture(r, "bytes", b"BBB", 10)?;
        fixture(l, "type", b"", 10)?;
        fs::create_dir(r.join("type"))?;
        fs::create_dir(l.join("onlydir"))?;
        fixture(r, "onlyfile", b"R", 10)?;
        symlink("../A", l.join("different.link"))?;
        symlink("../B", r.join("different.link"))?;
        let mut p = [Panel::new(l.to_owned())?, Panel::new(r.to_owned())?];
        p[0].select_mask("equal".into(), true).unwrap();
        run(&mut p, Mode::Metadata)?;
        for (index, side) in p.iter().enumerate() {
            for name in ["equal", "onlydir", "sub", "bytes"] {
                assert!(!side.marks.contains_key(OsStr::new(name)));
            }
            assert_eq!(side.marks.contains_key(OsStr::new("type")), index == 0);
            assert_eq!(side.marks.contains_key(OsStr::new("timestamp")), index == 1);
            assert_eq!(side.marks.contains_key(OsStr::new("onlyfile")), index == 1);
        }
        assert_eq!(run(&mut p, Mode::Contents)?, [4, 4]);
        for side in &p {
            assert!(side.marks.contains_key(OsStr::new("bytes")));
            assert!(!side.marks.contains_key(OsStr::new("timestamp")));
        }
        assert!(p[0].sources().contains(&p[0].path.join("onlydir")));
        assert!(p[1].sources().contains(&p[1].path.join("onlyfile")));
        p[0].set_filter("*.txt".into())?;
        p[1].set_filter("*.txt".into())?;
        // Directories remain visible through a filename filter.
        assert_eq!(run(&mut p, Mode::Contents)?, [1, 1]);
        Ok(())
    }

    #[test]
    fn metadata_pairs_case_variants_and_marks_by_timestamp_before_size() -> io::Result<()> {
        let dirs = [tempfile::tempdir()?, tempfile::tempdir()?];
        let l = dirs[0].path();
        let r = dirs[1].path();
        fixture(l, "Résumé", b"left", 20)?;
        fixture(r, "résumé", b"right", 15)?;
        fixture(l, "size", b"abc", 10)?;
        fixture(r, "size", b"x", 10)?;
        fixture(l, "older", b"abc", 10)?;
        fixture(r, "older", b"abc", 11)?;
        fs::create_dir(r.join("right-dir"))?;
        let mut panels = [Panel::new(l.to_owned())?, Panel::new(r.to_owned())?];
        assert_eq!(run(&mut panels, Mode::Metadata)?, [2, 2]);
        for (index, names) in [["Résumé", "size"], ["size", "older"]].iter().enumerate() {
            assert!(
                names
                    .iter()
                    .all(|name| panels[index].marks.contains_key(OsStr::new(name)))
            );
        }
        Ok(())
    }

    #[test]
    fn stale_listing_manual_marks_and_cancellation_are_atomic() -> io::Result<()> {
        let dirs = [tempfile::tempdir()?, tempfile::tempdir()?];
        for dir in &dirs {
            fixture(dir.path(), "keep", b"x", 10)?;
            fixture(dir.path(), "extra", b"x", 10)?;
        }
        let mut p = [
            Panel::new(dirs[0].path().to_owned())?,
            Panel::new(dirs[1].path().to_owned())?,
        ];
        for side in &mut p {
            side.select_mask("keep".into(), true).unwrap();
        }
        let job = CompareJob::start(&p, Mode::Metadata)?;
        p[0].select_mask("extra".into(), true).unwrap();
        assert!(finish(job, &mut p).is_err());
        assert_eq!([p[0].marks.len(), p[1].marks.len()], [2, 1]);
        let job = CompareJob::start(&p, Mode::Metadata)?;
        job.cancel();
        assert_eq!(
            finish(job, &mut p).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        fs::write(dirs[1].path().join("new-visible"), b"x")?;
        assert!(run(&mut p, Mode::Contents).is_err());
        assert_eq!([p[0].marks.len(), p[1].marks.len()], [2, 1]);
        Ok(())
    }

    #[test]
    fn changed_input_is_rejected_even_at_the_same_size_and_mtime() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let name = OsStr::new("member");
        fixture(root.path(), "member", b"original", 10)?;
        let panel = Panel::new(root.path().to_owned())?;
        let view = View::capture(&panel);
        let cancel = AtomicBool::new(false);
        let side = Side::scan(&view, &cancel)?;
        fixture(root.path(), "other", b"modified", 10)?;
        fs::rename(root.path().join("other"), root.path().join(name))?;
        assert!(side.file(name, &side.items[name], &cancel).is_err());
        assert!(side.validate(&cancel).is_err());
        Ok(())
    }

    #[test]
    fn compares_at_the_precision_available_in_each_source() {
        let t = 1_700_000_000;
        let (date, time) = local_dos(t).unwrap();
        assert_eq!(
            Time::Dos(date, time).compare(Time::Unix(t + 1, Some(100))),
            Some(Ordering::Equal)
        );
        assert_ne!(
            Time::Dos(date, time).compare(Time::Unix(t + 2, None)),
            Some(Ordering::Equal)
        );
        assert_eq!(
            Time::Unix(t, None).compare(Time::Unix(t, Some(999))),
            Some(Ordering::Equal)
        );
        assert_ne!(
            Time::Unix(t, Some(0)).compare(Time::Unix(t, Some(1))),
            Some(Ordering::Equal)
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn invalid_utf8_names_remain_distinct() -> io::Result<()> {
        use std::os::unix::ffi::OsStrExt;
        let dirs = [tempfile::tempdir()?, tempfile::tempdir()?];
        let raw = [
            OsStr::from_bytes(b"file-\xfe"),
            OsStr::from_bytes(b"file-\xff"),
        ];
        for (dir, name) in dirs.iter().zip(raw) {
            fs::write(dir.path().join(name), b"x")?;
        }
        let mut p = [
            Panel::new(dirs[0].path().to_owned())?,
            Panel::new(dirs[1].path().to_owned())?,
        ];
        assert_eq!(run(&mut p, Mode::Contents)?, [1, 1]);
        for (side, expected) in p.iter().zip(raw) {
            assert!(side.marks.contains_key(expected));
        }
        Ok(())
    }
}
