use std::ffi::OsStr;
use std::fs::OpenOptions;
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::thread;

use memchr::memmem::Finder;
use walkdir::WalkDir;

const READ_CHUNK: usize = 64 * 1024;
const QUEUE_SIZE: usize = 128;
const RESULT_LIMIT: usize = 10_000;

#[derive(Debug, Default)]
pub(crate) struct SearchSummary {
    pub(crate) skipped: usize,
    pub(crate) cancelled: bool,
    pub(crate) truncated: bool,
    pub(crate) error: Option<String>,
}

enum Event {
    Match(PathBuf),
    Finished(SearchSummary),
}

pub(crate) struct SearchJob {
    cancel: Arc<AtomicBool>,
    events: Receiver<Event>,
}

impl SearchJob {
    pub(crate) fn start(root: PathBuf, mask: String, content: String) -> io::Result<Self> {
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let (send, events) = mpsc::sync_channel(QUEUE_SIZE);
        thread::Builder::new()
            .name("farma-search".to_owned())
            .spawn(move || {
                let summary = scan(&root, &mask, &content, &worker_cancel, &send, RESULT_LIMIT);
                let _ = send.send(Event::Finished(summary));
            })?;
        Ok(Self { cancel, events })
    }

    pub(crate) fn cancel(&self) {
        self.cancel.store(true, Relaxed);
    }

    /// Drain at most one queue's worth per frame. Discard the job after its final summary.
    pub(crate) fn poll(&mut self, paths: &mut Vec<PathBuf>) -> Option<SearchSummary> {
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

fn scan(
    root: &Path,
    mask: &str,
    content: &str,
    cancel: &AtomicBool,
    sender: &SyncSender<Event>,
    limit: usize,
) -> SearchSummary {
    let mut summary = SearchSummary::default();
    let mut count = 0;
    let mut filter = (!content.is_empty()).then(|| ContentFilter::new(content));
    for entry in WalkDir::new(root).follow_root_links(false) {
        if cancel.load(Relaxed) {
            break;
        }
        let entry = match entry {
            Err(error) if error.depth() == 0 => {
                summary.error = Some(error.to_string());
                break;
            }
            Err(_) => {
                summary.skipped += 1;
                continue;
            }
            Ok(entry) => entry,
        };
        if entry.depth() == 0 {
            if !entry.file_type().is_dir() {
                summary.error =
                    Some(crate::i18n::tr("Search root is no longer a directory").to_owned());
                break;
            }
            continue;
        }
        if !entry.file_type().is_file() || !matches_mask(mask, entry.file_name()) {
            continue;
        }
        if let Some(filter) = &mut filter {
            match filter.matches(entry.path(), cancel) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(_) => {
                    summary.skipped += 1;
                    continue;
                }
            }
        }
        if count == limit {
            summary.truncated = true;
            break;
        }
        if sender.send(Event::Match(entry.into_path())).is_err() {
            break;
        }
        count += 1;
    }
    summary.cancelled = cancel.load(Relaxed);
    summary
}

// Literals compare native filename bytes; wildcards consume Unicode scalars or single invalid bytes.
pub(crate) fn matches_mask(mask: &str, name: &OsStr) -> bool {
    if mask.is_empty() || mask == "*" {
        return true;
    }
    let mut pattern = mask.as_bytes();
    let mut name = name.as_bytes();
    let mut star = None;
    while !name.is_empty() {
        match pattern.split_first() {
            Some((&b'*', rest)) => {
                if rest.is_empty() {
                    return true;
                }
                pattern = rest;
                star = Some((rest, name));
            }
            Some((&b'?', rest)) => {
                pattern = rest;
                name = next_character(name);
            }
            Some((&literal, rest)) if literal == name[0] => {
                pattern = rest;
                name = &name[1..];
            }
            _ => match star {
                Some((rest, tried)) if !tried.is_empty() => {
                    name = next_character(tried);
                    pattern = rest;
                    star = Some((rest, name));
                }
                _ => return false,
            },
        }
    }
    pattern.iter().all(|&byte| byte == b'*')
}

fn next_character(bytes: &[u8]) -> &[u8] {
    let length = if bytes[0].is_ascii() {
        1
    } else {
        bytes
            .utf8_chunks()
            .next()
            .and_then(|chunk| chunk.valid().chars().next())
            .map_or(1, char::len_utf8)
    };
    &bytes[length..]
}

struct ContentFilter<'a> {
    needle: Finder<'a>,
    buffer: Vec<u8>,
}

impl<'a> ContentFilter<'a> {
    fn new(content: &'a str) -> Self {
        Self {
            needle: Finder::new(content.as_bytes()),
            buffer: vec![0; READ_CHUNK + content.len() - 1],
        }
    }

    fn matches(&mut self, path: &Path, cancel: &AtomicBool) -> io::Result<bool> {
        // A regular file may have become a symlink or FIFO since enumeration.
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        if !file.metadata()?.is_file() {
            return Ok(false);
        }
        let mut overlap = 0;
        while !cancel.load(Relaxed) {
            let chunk = &mut self.buffer[overlap..overlap + READ_CHUNK];
            let read = match file.read(chunk) {
                Ok(0) => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                result => result?,
            };
            let end = overlap + read;
            if self.needle.find(&self.buffer[..end]).is_some() {
                return Ok(true);
            }
            overlap = (self.needle.needle().len() - 1).min(end);
            self.buffer.copy_within(end - overlap..end, 0);
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, File};
    use std::io::Write;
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

    fn finish(job: &mut SearchJob, paths: &mut Vec<PathBuf>) -> SearchSummary {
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
        file.write_all(&vec![b'.'; READ_CHUNK - 1]).unwrap();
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
        let mut job =
            SearchJob::start(root.to_owned(), "*.toml".into(), "雪search!".into()).unwrap();
        let summary = finish(&mut job, &mut paths);
        assert_eq!(paths, [raw_path]);
        assert_eq!(summary.skipped, 0);
        assert!(summary.error.is_none() && !summary.cancelled && !summary.truncated);
    }

    #[test]
    fn truncates_only_if_an_extra_match_exists() {
        let dir = tempfile::tempdir().unwrap();
        File::create(dir.path().join("one")).unwrap();
        let (sender, events) = mpsc::sync_channel(2);
        let stop = AtomicBool::new(false);
        assert!(!scan(dir.path(), "*", "", &stop, &sender, 1).truncated);
        File::create(dir.path().join("two")).unwrap();
        assert!(scan(dir.path(), "*", "", &stop, &sender, 1).truncated);
        assert_eq!(events.try_iter().count(), 2);
    }

    #[test]
    fn cancels_active_scan_and_reports_missing_root() {
        let dir = tempfile::tempdir().unwrap();
        File::create(dir.path().join("sparse"))
            .unwrap()
            .set_len(16 << 30)
            .unwrap();
        let mut job = SearchJob::start(dir.path().to_owned(), "*".into(), "needle".into()).unwrap();
        job.cancel();
        let mut paths = Vec::new();
        assert!(finish(&mut job, &mut paths).cancelled);
        assert!(paths.is_empty());

        let mut job =
            SearchJob::start(dir.path().join("missing"), "*".into(), String::new()).unwrap();
        assert!(finish(&mut job, &mut paths).error.is_some());
    }
}
