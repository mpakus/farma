use crate::i18n;
use std::fs::File;
use std::io;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use memchr::memmem::{Finder, FinderRev};

use super::{Encoding, read_at, wrap::source_prefix};

pub(super) enum Pattern {
    Literal(Vec<u8>, bool),
    Regex(String, Encoding),
}
type Hit = (u64, usize);

const CHUNK: usize = 64 * 1024;
pub(super) const INPUT_LIMIT: usize = 4096;

pub(super) struct Job {
    cancelled: Arc<AtomicBool>,
    result: Receiver<io::Result<Option<Hit>>>,
}

impl Job {
    pub(super) fn start(
        file: &File,
        length: u64,
        pattern: Pattern,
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
                let found = match pattern {
                    Pattern::Literal(needle, utf16) => {
                        search(&file, length, &needle, utf16, split, backwards, &stop)
                            .map(|hit| hit.map(|at| (at, needle.len())))
                    }
                    Pattern::Regex(query, encoding) => {
                        regex_search(&file, length, &query, encoding, split, backwards, &stop)
                    }
                };
                let _ = send.send(found);
            })?;
        Ok(Self { cancelled, result })
    }

    pub(super) fn poll(&self) -> Option<io::Result<Option<Hit>>> {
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
    utf16: bool,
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
            if backwards {
                end = at;
            } else {
                start += count as u64;
            }
            let mut window = 0..read;
            loop {
                let found = if backwards {
                    reverse.rfind(&buffer[window.clone()])
                } else {
                    forward.find(&buffer[window.clone()])
                };
                let Some(index) = found.map(|idx| window.start + idx) else {
                    break;
                };
                let offset = at + index as u64;
                if !utf16 || offset.is_multiple_of(2) {
                    return Ok(Some(offset));
                }
                // A byte sequence spanning adjacent UTF-16 units isn't a text match.
                // Keep overlapping candidates when skipping it in either direction.
                if backwards {
                    window.end = index + needle.len() - 1;
                } else {
                    window.start = index + 1;
                }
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

// Match complete logical lines, never arbitrary read windows. A backwards
// search keeps the last hit before the split, or the last hit overall on wrap.
fn regex_search(
    file: &File,
    length: u64,
    query: &str,
    enc: Encoding,
    split: u64,
    backwards: bool,
    stop: &AtomicBool,
) -> io::Result<Option<Hit>> {
    let regex = regex::Regex::new(query).map_err(|error| {
        io::Error::other(i18n::format("Invalid regular expression: {0}", &[&error]))
    })?;
    let mut line = Vec::new();
    let mut buffer = vec![0; CHUNK];
    let mut pos = 0;
    let mut first = None;
    let mut last = None;
    let mut before = None;
    while pos < length {
        let count = usize::try_from((length - pos).min(CHUNK as u64)).expect("bounded chunk");
        if read_at(file, &mut buffer[..count], pos)? != count {
            return Err(io::Error::other(i18n::tr("File changed during search")));
        }
        let mut rest = &buffer[..count];
        while !rest.is_empty() {
            if stop.load(Relaxed) {
                return Ok(None);
            }
            let end = enc.newline_end(rest, false);
            let n = end.unwrap_or(rest.len());
            if line.len() + n > 1024 * 1024 {
                return Err(io::Error::other(i18n::tr(
                    "Regex search stopped at a line over 1 MiB",
                )));
            }
            line.extend_from_slice(&rest[..n]);
            rest = &rest[n..];
            pos += n as u64;
            if end.is_none() && pos < length {
                continue;
            }
            let body = enc.body(&line, pos - line.len() as u64);
            let base = pos - body.len() as u64;
            let decoded = enc.display(body, 1);
            let text = decoded.trim_end_matches(['\r', '\n']);
            let mut raw = 0;
            let mut used = 0;
            for hit in regex.find_iter(text) {
                if stop.load(Relaxed) {
                    return Ok(None);
                }
                if hit.is_empty() {
                    continue;
                }
                raw += source_prefix(enc, &body[raw..], &text[used..], hit.start() - used);
                let size = source_prefix(enc, &body[raw..], &text[hit.start()..], hit.len());
                let at = base + raw as u64;
                let found = Some((at, size));
                if at >= split && !backwards {
                    return Ok(found);
                }
                if first.is_none() {
                    first = found;
                }
                if at < split {
                    before = found;
                }
                last = found;
                used = hit.end();
                raw += size;
            }
            if backwards && pos >= split && before.is_some() {
                return Ok(before);
            }
            line.clear();
        }
    }
    Ok(if backwards { before.or(last) } else { first })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::FileExt;

    #[test]
    fn regex_offsets_are_source_bytes_in_both_directions() -> io::Result<()> {
        for enc in [
            Encoding::Utf8Bom,
            Encoding::Utf16Le,
            Encoding::Utf16Be,
            Encoding::Windows1251,
            Encoding::Cp866,
            Encoding::Windows1252,
        ] {
            let file = tempfile::tempfile()?;
            let prefix = "a".repeat(CHUNK / enc.unit_width() - 6);
            let word = if enc == Encoding::Windows1252 {
                "café"
            } else {
                "ёж"
            };
            let mut bytes = enc.bom().to_vec();
            bytes.extend_from_slice(&enc.encode(&prefix)?);
            let first = bytes.len() as u64;
            let size = enc.encode(word)?.len();
            bytes.extend_from_slice(&enc.encode(&format!("{word}1\r\n{word}123\r"))?);
            let len = bytes.len() as u64;
            file.write_all_at(&bytes, 0)?;
            let stop = AtomicBool::new(false);
            let find = |split, reverse| {
                regex_search(
                    &file,
                    len,
                    &format!("{word}[0-9]+$"),
                    enc,
                    split,
                    reverse,
                    &stop,
                )
            };
            let a = Some((first, size + enc.unit_width()));
            let b = Some((
                first + (size + 3 * enc.unit_width()) as u64,
                size + 3 * enc.unit_width(),
            ));
            assert_eq!(find(0, false)?, a);
            assert_eq!(find(first + 1, false)?, b);
            assert_eq!(find(first, true)?, b);
            assert_eq!(find(first + 1, true)?, a);
            assert_eq!(find(len, false)?, a);
            stop.store(true, Relaxed);
            assert_eq!(find(0, false)?, None);
        }
        Ok(())
    }

    #[test]
    fn regex_limits_are_explicit() -> io::Result<()> {
        let file = tempfile::tempfile()?;
        file.set_len(1024 * 1024 + 1)?;
        let find = |query| {
            regex_search(
                &file,
                1024 * 1024 + 1,
                query,
                Encoding::Utf8,
                0,
                false,
                &AtomicBool::new(false),
            )
        };
        assert!(find("[").is_err());
        assert!(find("missing").unwrap_err().to_string().contains("1 MiB"));
        Ok(())
    }

    #[test]
    fn cyrillic_search_spans_a_chunk_in_each_file_encoding() -> io::Result<()> {
        use crate::encoding::Encoding;
        for enc in [
            Encoding::Windows1251,
            Encoding::Cp866,
            Encoding::Utf16LeRaw,
            Encoding::Utf16BeRaw,
        ] {
            let file = tempfile::tempfile()?;
            let needle = enc.encode("Привет")?;
            let at = (CHUNK - if enc.utf16() { 2 } else { 1 }) as u64;
            // Choose the length so both scans straddle the same boundary.
            let length = (2 * CHUNK + needle.len() - 1) as u64;
            file.set_len(length)?;
            file.write_all_at(&needle, at)?;
            for backwards in [false, true] {
                assert_eq!(
                    search(
                        &file,
                        length,
                        &needle,
                        enc.utf16(),
                        if backwards { length } else { 0 },
                        backwards,
                        &AtomicBool::new(false)
                    )?,
                    Some(at)
                );
            }
        }
        Ok(())
    }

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
        assert_eq!(
            search(&file, length, needle, false, 0, false, &flag)?,
            Some(a)
        );
        assert_eq!(
            search(&file, length, needle, false, a + 1, false, &flag)?,
            Some(a)
        );
        assert_eq!(
            search(&file, length, needle, false, a, true, &flag)?,
            Some(a)
        );
        file.write_all_at(&[0; 16], a)?;
        file.write_all_at(needle, b - 1)?;
        assert_eq!(
            search(&file, length, needle, false, length, true, &flag)?,
            Some(b - 1)
        );
        assert_eq!(
            search(&file, length, b"absent", false, length, true, &flag)?,
            None
        );
        flag.store(true, Relaxed);
        assert_eq!(
            search(&file, length, needle, false, length, true, &flag)?,
            None
        );
        Ok(())
    }
}
