use crate::i18n;
use std::fs::File;
use std::io;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use memchr::memmem::{Finder, FinderRev};

use super::read_at;

const CHUNK: usize = 64 * 1024;
pub(super) const INPUT_LIMIT: usize = 4096;

pub(super) struct Job {
    cancelled: Arc<AtomicBool>,
    result: Receiver<io::Result<Option<u64>>>,
}

impl Job {
    pub(super) fn start(
        file: &File,
        length: u64,
        needle: String,
        split: u64,
        backwards: bool,
    ) -> io::Result<Self> {
        let file = file.try_clone()?;
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancelled);
        let (send, result) = mpsc::channel();
        thread::Builder::new()
            .name("viewer-find".into())
            .spawn(move || {
                let found = search(&file, length, needle.as_bytes(), split, backwards, &stop);
                let _ = send.send(found);
            })?;
        Ok(Self { cancelled, result })
    }

    pub(super) fn poll(&self) -> Option<io::Result<Option<u64>>> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                Some(Err(io::Error::other(i18n::tr("Search worker stopped"))))
            }
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancelled.store(true, Relaxed);
    }
}

// Ranges partition candidate start offsets. Each read includes enough lookahead to cover its last candidate.
fn search(
    file: &File,
    length: u64,
    needle: &[u8],
    split: u64,
    backwards: bool,
    cancelled: &AtomicBool,
) -> io::Result<Option<u64>> {
    if needle.is_empty() || needle.len() as u64 > length {
        return Ok(None);
    }
    let end = length - needle.len() as u64 + 1;
    let split = split.min(end);
    let mut ranges = [split..end, 0..split];
    if backwards {
        ranges.reverse();
    }
    let mut buffer = vec![0; CHUNK + needle.len() - 1];
    let forward = Finder::new(needle);
    let reverse = FinderRev::new(needle);
    for Range { mut start, mut end } in ranges {
        while start < end && !cancelled.load(Relaxed) {
            let count = usize::try_from((end - start).min(CHUNK as u64)).expect("bounded chunk");
            let at = if backwards { end - count as u64 } else { start };
            let read = read_at(file, &mut buffer[..count + needle.len() - 1], at)?;
            let found = if backwards {
                end = at;
                reverse.rfind(&buffer[..read])
            } else {
                start += count as u64;
                forward.find(&buffer[..read])
            };
            if let Some(index) = found {
                return Ok(Some(at + index as u64));
            }
            if read < count + needle.len() - 1 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    i18n::tr("File changed during search"),
                ));
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::FileExt;

    #[test]
    fn locates_chunk_spanning_literals_in_both_directions_and_wraps() -> io::Result<()> {
        let file = tempfile::tempfile()?;
        let length = (CHUNK as u64) * 2 + 9;
        file.set_len(length)?;
        let needle = "🦀HELLO".as_bytes();
        // A reverse scan from EOF partitions this fixture on a different boundary.
        let a = (CHUNK - 3) as u64;
        let b = length - needle.len() as u64 - CHUNK as u64 + 1;
        file.write_all_at(needle, a)?;
        let flag = AtomicBool::new(false);
        assert_eq!(search(&file, length, needle, 0, false, &flag)?, Some(a));
        assert_eq!(search(&file, length, needle, a + 1, false, &flag)?, Some(a));
        assert_eq!(search(&file, length, needle, a, true, &flag)?, Some(a));
        file.write_all_at(&[0; 16], a)?;
        file.write_all_at(needle, b - 1)?;
        assert_eq!(
            search(&file, length, needle, length, true, &flag)?,
            Some(b - 1)
        );
        assert_eq!(search(&file, length, b"absent", length, true, &flag)?, None);
        flag.store(true, Relaxed);
        assert_eq!(search(&file, length, needle, length, true, &flag)?, None);
        Ok(())
    }
}
