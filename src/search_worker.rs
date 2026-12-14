use crate::{
    archive::{self, Stamp},
    folders::Location,
    masks::Masks,
    search_matcher::Matcher,
};
use serde::{Deserialize, Serialize};
use std::fs::OpenOptions;
use std::io;

use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::thread;

use walkdir::WalkDir;

const QUEUE_SIZE: usize = 128;
pub(crate) const RESULT_LIMIT: usize = 10_000;

// Independent search-dialog controls; several options can be combined.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Copy, Serialize, Deserialize)]
pub(crate) struct SearchOptions {
    pub(crate) recursive: bool,
    pub(crate) folders: bool,
    pub(crate) archives: bool,
    pub(crate) encodings: u8,
    pub(crate) whole_words: bool,
    pub(crate) hex: bool,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            recursive: true,
            folders: false,
            archives: false,
            encodings: 1,
            whole_words: false,
            hex: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SearchHit {
    pub(crate) location: Location,
    pub(crate) directory: bool,
    pub(crate) archive_stamp: Option<Stamp>,
    local_id: Option<(u64, u64)>,
    // Filesystems can reuse an inode between sessions.
    born: Option<std::time::Duration>,
}

fn birth(metadata: &std::fs::Metadata) -> Option<std::time::Duration> {
    metadata
        .created()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
}

impl SearchHit {
    pub(crate) fn local(path: &Path, directory: bool) -> Self {
        let metadata = std::fs::symlink_metadata(path).ok();
        Self {
            location: Location::new(path, None),
            directory,
            archive_stamp: None,
            local_id: metadata.as_ref().map(|m| (m.dev(), m.ino())),
            born: metadata.as_ref().and_then(birth),
        }
    }

    pub(crate) fn follow_save(&mut self, path: &Path, before: (u64, u64), after: (u64, u64)) {
        if self.local_id == Some(before) && self.location.parts() == (path, None) {
            self.local_id = Some(after);
            self.born = std::fs::symlink_metadata(path)
                .ok()
                .as_ref()
                .and_then(birth);
        }
    }

    pub(crate) fn check_local(&self) -> io::Result<()> {
        let (path, member) = self.location.parts();
        if member.is_none() {
            let metadata = std::fs::symlink_metadata(path).map_err(|e| {
                if e.kind() == io::ErrorKind::NotFound {
                    io::Error::new(
                        e.kind(),
                        crate::i18n::format(
                            "Result no longer exists: {0}",
                            &[&crate::panels::display_path(path)],
                        ),
                    )
                } else {
                    e
                }
            })?;
            if self.local_id != Some((metadata.dev(), metadata.ino()))
                || (self.born.is_some() && self.born != birth(&metadata))
                || !(if self.directory {
                    metadata.is_dir()
                } else {
                    metadata.is_file()
                })
            {
                return Err(io::Error::other(crate::i18n::format(
                    "Search result changed: {0}",
                    &[&crate::panels::display_path(path)],
                )));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Default)]
pub(crate) struct SearchSummary {
    pub(crate) skipped: usize,
    pub(crate) cancelled: bool,
    pub(crate) truncated: bool,
    pub(crate) error: Option<String>,
}

enum Event {
    Match(SearchHit),
    Finished(SearchSummary),
}

pub(crate) struct SearchJob {
    cancel: Arc<AtomicBool>,
    events: Receiver<Event>,
}

impl SearchJob {
    pub(crate) fn start(
        roots: Vec<Location>,
        mask: String,
        content: String,
        options: SearchOptions,
    ) -> io::Result<Self> {
        let mask = Masks::resolve(mask)?;
        let matcher = Matcher::new(
            &content,
            options.encodings,
            options.whole_words,
            options.hex,
        )?;
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let (send, events) = mpsc::sync_channel(QUEUE_SIZE);
        thread::Builder::new()
            .name("farma-search".to_owned())
            .spawn(move || {
                let mut scan = Scan {
                    mask,
                    content,
                    matcher,
                    options,
                    cancel: &worker_cancel,
                    sender: &send,
                    remaining: RESULT_LIMIT,
                    summary: SearchSummary::default(),
                };
                scan.run(&roots);
                let summary = scan.summary;
                let _ = send.send(Event::Finished(summary));
            })?;
        Ok(Self { cancel, events })
    }

    pub(crate) fn cancel(&self) {
        self.cancel.store(true, Relaxed);
    }

    /// Drain at most one queue's worth per frame. Discard the job after its final summary.
    pub(crate) fn poll(&mut self, paths: &mut Vec<SearchHit>) -> Option<SearchSummary> {
        for _ in 0..QUEUE_SIZE {
            match self.events.try_recv() {
                Ok(Event::Match(path)) => paths.push(path),
                Ok(Event::Finished(summary)) => return Some(summary),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    return Some(SearchSummary {
                        error: Some(
                            crate::i18n::tr("Search worker stopped unexpectedly").to_owned(),
                        ),
                        ..SearchSummary::default()
                    });
                }
            }
        }
        None
    }
}

impl Drop for SearchJob {
    fn drop(&mut self) {
        // Dropping the receiver also wakes a worker blocked on a full result queue.
        self.cancel();
    }
}

struct Scan<'a> {
    mask: Masks,
    content: String,
    matcher: Option<Matcher>,
    options: SearchOptions,
    cancel: &'a AtomicBool,
    sender: &'a SyncSender<Event>,
    remaining: usize,
    summary: SearchSummary,
}

impl Scan<'_> {
    fn run(&mut self, roots: &[Location]) {
        for root in roots {
            if self.stopped() {
                break;
            }
            let (path, member) = root.parts();
            let result = match member {
                Some(member) => self.archive(path, member),
                None => self.directory(path),
            };
            if let Err(error) = result {
                self.summary.skipped += 1;
                self.summary.error.get_or_insert_with(|| error.to_string());
            }
        }
        self.summary.cancelled = self.cancel.load(Relaxed);
        if self.summary.cancelled {
            self.summary.error = None;
        }
    }

    fn stopped(&self) -> bool {
        self.cancel.load(Relaxed) || self.summary.truncated
    }

    fn emit(&mut self, hit: SearchHit) {
        if self.remaining == 0 {
            self.summary.truncated = true;
        } else if self.sender.send(Event::Match(hit)).is_err() {
            self.cancel.store(true, Relaxed);
        } else {
            self.remaining -= 1;
        }
    }

    fn archive(&mut self, path: &Path, dir: &Path) -> io::Result<()> {
        let (stamp, members) = archive::find_members(
            path,
            dir,
            &self.mask,
            &self.content,
            self.options,
            self.cancel,
        )?;
        for (member, directory) in members {
            if self.stopped() {
                break;
            }
            self.emit(SearchHit {
                location: Location::new(path, Some(&member)),
                directory,
                archive_stamp: Some(stamp),
                local_id: None,
                born: None,
            });
        }
        Ok(())
    }

    fn directory(&mut self, root: &Path) -> io::Result<()> {
        let mut walk = WalkDir::new(root).follow_root_links(false);
        if !self.options.recursive {
            walk = walk.max_depth(1);
        }
        for entry in walk {
            if self.stopped() {
                break;
            }
            let entry = match entry {
                Err(error) if error.depth() == 0 => return Err(error.into()),
                Err(_) => {
                    self.summary.skipped += 1;
                    continue;
                }
                Ok(entry) => entry,
            };
            let dir = entry.file_type().is_dir();
            if entry.depth() == 0 {
                if !dir {
                    return Err(io::Error::other(crate::i18n::tr(
                        "Search root is no longer a directory",
                    )));
                }
                continue;
            }
            if dir {
                if self.options.folders
                    && !self.options.hex
                    && self.matcher.is_none()
                    && self.mask.bounds.is_none()
                    && self.mask.matches(entry.file_name())
                {
                    self.emit(SearchHit::local(entry.path(), true));
                }
                continue;
            }
            if !entry.file_type().is_file() {
                continue;
            }
            if self.mask.matches(entry.file_name()) && self.mask.path_matches(entry.path(), None) {
                let matched = match &mut self.matcher {
                    None => Ok(true),
                    Some(filter) => matches_local(filter, entry.path(), self.cancel),
                };
                match matched {
                    Ok(true) => self.emit(SearchHit::local(entry.path(), false)),
                    Err(_) => self.summary.skipped += 1,
                    Ok(false) => {}
                }
            }
            if !self.stopped()
                && self.options.archives
                && archive::is_supported(entry.path())
                && self.archive(entry.path(), Path::new("")).is_err()
            {
                self.summary.skipped += 1;
            }
        }
        Ok(())
    }
}

fn matches_local(matcher: &mut Matcher, path: &Path, cancel: &AtomicBool) -> io::Result<bool> {
    // A regular file may have become a symlink or FIFO since enumeration.
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Ok(false);
    }
    matcher.matches(file, cancel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::masks::matches_mask;
    use std::ffi::OsStr;
    use std::fs::{self, File};
    use std::io::Write;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;
    use std::time::{Duration, Instant};

    #[test]
    fn masks_match_whole_native_names() {
        for (mask, name, expected) in [
            ("", b".hidden".as_slice(), true),
            ("f*o?.rs", b"foo-bar.rs", false),
            ("f*o?.rs", "foo雪.rs".as_bytes(), true),
            ("?.toml", b"\xff.toml", true),
            ("??.toml", "é.toml".as_bytes(), false),
            ("*ab*c?", b"abracadabra-abxcy", true),
            ("*.rs", b"source.RS", false),
            ("*.rs", b"source.rs.bak", false),
            ("*", b"", true),
        ] {
            assert_eq!(
                matches_mask(mask, OsStr::from_bytes(name)),
                expected,
                "{mask} {name:?}"
            );
        }
    }

    fn finish(job: &mut SearchJob, paths: &mut Vec<SearchHit>) -> SearchSummary {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(summary) = job.poll(paths) {
                return summary;
            }
            assert!(Instant::now() < deadline, "search did not finish");
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn searches_hidden_subtrees_and_content_across_chunks_without_following_links() {
        let source = tempfile::tempdir().unwrap();
        let root = source.path();
        let nested = root.join(".hidden");
        fs::create_dir(&nested).unwrap();
        #[cfg(target_os = "linux")]
        let raw_path = nested.join(OsStr::from_bytes(b"report-\xff.toml"));
        #[cfg(not(target_os = "linux"))]
        let raw_path = nested.join("report-雪.toml");
        let mut file = File::create(&raw_path).unwrap();
        file.write_all(&vec![b'.'; 64 * 1024 - 1]).unwrap();
        file.write_all("雪search!".as_bytes()).unwrap();
        drop(file);
        fs::write(root.join("wrong.toml"), "雪SEARCH!").unwrap();
        fs::write(root.join("wrong.txt"), "雪search!").unwrap();
        symlink(root, nested.join("loop")).unwrap();
        symlink(&raw_path, root.join("alias.toml")).unwrap();
        let pipe = std::process::Command::new("mkfifo")
            .arg(root.join("pipe.toml"))
            .status()
            .unwrap();
        assert!(pipe.success());

        let mut paths = Vec::new();
        let mut job = SearchJob::start(
            vec![Location::new(root, None)],
            "*.toml;*.txt | wrong*".into(),
            "雪search!".into(),
            SearchOptions::default(),
        )
        .unwrap();
        let summary = finish(&mut job, &mut paths);
        assert_eq!(paths, [SearchHit::local(&raw_path, false)]);
        assert_eq!(summary.skipped, 0);
        assert!(summary.error.is_none() && !summary.cancelled && !summary.truncated);
    }

    #[test]
    fn scoped_search_includes_matching_directories_only_for_empty_content() {
        let source = tempfile::tempdir().unwrap();
        let folder = source.path().join("project");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("project.txt"), b"project").unwrap();
        let run = |root: &Path, content: &str, options| {
            let mut job = SearchJob::start(
                vec![Location::new(root, None)],
                "project*".into(),
                content.into(),
                options,
            )
            .unwrap();
            let mut hits = Vec::new();
            assert!(finish(&mut job, &mut hits).error.is_none());
            hits
        };
        let immediate = SearchOptions {
            folders: true,
            recursive: false,
            ..SearchOptions::default()
        };
        assert_eq!(
            run(source.path(), "", immediate),
            [SearchHit::local(&folder, true)]
        );
        assert!(run(source.path(), "project", immediate).is_empty());
        assert_eq!(
            run(&folder, "project", immediate),
            [SearchHit::local(&folder.join("project.txt"), false)]
        );
    }

    #[test]
    fn truncates_only_if_an_extra_match_exists() {
        let dir = tempfile::tempdir().unwrap();
        File::create(dir.path().join("one")).unwrap();
        let (sender, events) = mpsc::sync_channel(2);
        let stop = AtomicBool::new(false);
        let root = Location::new(dir.path(), None);
        for (name, truncated) in [(None, false), (Some("two"), true)] {
            if let Some(name) = name {
                File::create(dir.path().join(name)).unwrap();
            }
            let mut scan = Scan {
                mask: Masks::default(),
                content: String::new(),
                matcher: None,
                options: SearchOptions::default(),
                cancel: &stop,
                sender: &sender,
                remaining: 1,
                summary: SearchSummary::default(),
            };
            scan.run(std::slice::from_ref(&root));
            assert_eq!(scan.summary.truncated, truncated);
        }
        assert_eq!(events.try_iter().count(), 2);
    }

    #[test]
    fn cancels_active_scan_and_reports_missing_root() {
        let dir = tempfile::tempdir().unwrap();
        File::create(dir.path().join("sparse"))
            .unwrap()
            .set_len(16 << 30)
            .unwrap();
        let mut job = SearchJob::start(
            vec![Location::new(dir.path(), None)],
            "*".into(),
            "needle".into(),
            SearchOptions::default(),
        )
        .unwrap();
        job.cancel();
        let mut paths = Vec::new();
        assert!(finish(&mut job, &mut paths).cancelled);
        assert!(paths.is_empty());

        let mut job = SearchJob::start(
            vec![Location::new(&dir.path().join("missing"), None)],
            "*".into(),
            String::new(),
            SearchOptions::default(),
        )
        .unwrap();
        assert!(finish(&mut job, &mut paths).error.is_some());
    }
}
