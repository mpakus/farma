//! One cancellable directory walk at a time, independent of Git preview requests.
use super::Source;
use crate::{archive::Archive, i18n};
use futures_util::FutureExt as _;
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering::Relaxed},
};
use tokio::task::{JoinHandle, spawn_blocking};
use walkdir::WalkDir;

#[derive(Default)]
struct Totals {
    files: u64,
    folders: u64,
    bytes: u64,
    skipped: u64,
}

impl Totals {
    fn scan(path: &Path, archive: Option<&Archive>, cancel: &AtomicBool) -> Self {
        let mut sum = Self::default();
        if let Some(index) = archive {
            for member in index
                .descendants(path)
                .take_while(|_| !cancel.load(Relaxed))
            {
                if member.directory {
                    sum.folders += 1;
                } else {
                    sum.files += 1;
                    sum.bytes = sum.bytes.saturating_add(member.size);
                }
            }
            return sum;
        }
        // Check cancellation before requesting the next directory entry.
        let mut walk = WalkDir::new(path)
            .follow_root_links(false)
            .min_depth(1)
            .into_iter();
        while !cancel.load(Relaxed) {
            let Some(entry) = walk.next() else { break };
            match entry {
                Ok(e) if e.file_type().is_dir() => sum.folders += 1,
                Ok(e) if e.file_type().is_file() => match e.metadata() {
                    Ok(m) => {
                        sum.files += 1;
                        sum.bytes = sum.bytes.saturating_add(m.len());
                    }
                    Err(_) => sum.skipped += 1,
                },
                Err(_) => sum.skipped += 1,
                _ => {}
            }
        }
        sum
    }

    fn label(&self) -> String {
        let mut label = i18n::format(
            "Files: {0} · Folders: {1} · Bytes: {2}",
            &[&self.files, &self.folders, &self.bytes],
        );
        if self.skipped > 0 {
            label.push_str(" · ");
            label.push_str(&i18n::format("Skipped: {0}", &[&self.skipped]));
        }
        label
    }
}

#[derive(Default)]
pub(super) struct Counter {
    job: Option<(Arc<AtomicBool>, JoinHandle<Totals>)>,
    label: Option<String>,
}

impl Counter {
    pub(super) fn reset(&mut self) {
        if let Some((stop, _)) = &self.job {
            stop.store(true, Relaxed);
        }
        self.label = None;
    }

    pub(super) fn cancel(&mut self) {
        if self.label.is_none() {
            self.reset();
            self.label = Some(i18n::tr("Folder count cancelled").into());
        }
    }

    pub(super) fn tick(&mut self, source: Option<&Source>) {
        if let Some((stop, task)) = &mut self.job
            && let Some(result) = task.now_or_never()
        {
            if !stop.load(Relaxed) {
                self.label =
                    Some(result.map_or_else(|e| crate::status_line(&e.to_string()), |s| s.label()));
            }
            self.job = None;
        }
        if self.job.is_none()
            && self.label.is_none()
            && let Some(source) = source.cloned()
        {
            let stop = Arc::new(AtomicBool::new(false));
            let flag = Arc::clone(&stop);
            self.job = Some((
                stop,
                spawn_blocking(move || {
                    Totals::scan(&source.path, source.archive.as_deref(), &flag)
                }),
            ));
        }
    }

    pub(super) fn running(&self) -> bool {
        self.job.is_some()
    }

    pub(super) fn label(&self) -> &str {
        self.label
            .as_deref()
            .unwrap_or_else(|| i18n::tr("Counting folder…  Esc cancels"))
    }
}

impl Drop for Counter {
    fn drop(&mut self) {
        self.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counts_hidden_regular_files_and_skips_symlink_cycles() {
        let root = tempfile::tempdir().unwrap();
        let sub = root.path().join("sub");
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(sub.join(".hidden"), b"123").unwrap();
        std::os::unix::fs::symlink(root.path(), sub.join("back")).unwrap();
        let run = |stop| Totals::scan(root.path(), None, &AtomicBool::new(stop));
        let sum = run(false);
        assert_eq!(
            (sum.files, sum.folders, sum.bytes, sum.skipped),
            (1, 1, 3, 0)
        );
        assert_eq!(run(true).folders, 0);
    }
}
