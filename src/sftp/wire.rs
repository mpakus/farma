//! SFTP v3. Only the upload worker opens files for writing, using exclusive creation.
#[path = "upload.rs"]
mod upload;
use super::{MAX_ENTRIES, PanelItem, Secret, invalid, transport::Transport};
use crate::i18n::tr;
use std::{
    collections::HashSet,
    fs::File,
    io::{self, Seek, Write},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::{Duration, Instant},
};
pub(crate) use upload::Upload;

const STATUS: u8 = 101;
const HANDLE: u8 = 102;
const DATA: u8 = 103;
const NAME: u8 = 104;
const EOF: u32 = 1;
const MAX_SIZE: u64 = 64 * 1024 * 1024;
const CHUNK: u32 = 32 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Attributes {
    mode: u32,
    size: Option<u64>,
    modified: Option<u32>,
    owner: Option<(u32, u32)>,
}
impl Attributes {
    fn kind(self) -> u32 {
        self.mode & 0o170_000
    }
    fn verify(self, actual: Self) -> io::Result<()> {
        if self.kind() != 0o100_000
            || self.size.is_none()
            || self.modified.is_none()
            || self != actual
        {
            return Err(changed());
        }
        Ok(())
    }
}

fn changed() -> io::Error {
    io::Error::other(tr(
        "SFTP source changed or cannot be verified. Reload the folder.",
    ))
}

struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        let (v, rest) = self.0.split_at_checked(n).ok_or_else(invalid)?;
        self.0 = rest;
        Ok(v)
    }
    fn int(&mut self) -> io::Result<u32> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn string(&mut self) -> io::Result<&'a [u8]> {
        let n = self.int()? as usize;
        self.take(n)
    }
    fn attrs(&mut self) -> io::Result<Attributes> {
        let flags = self.int()?;
        if flags & !0x8000_000f != 0 {
            return Err(invalid());
        }
        let size = if flags & 1 != 0 {
            Some(u64::from_be_bytes(self.take(8)?.try_into().unwrap()))
        } else {
            None
        };
        let owner = if flags & 2 != 0 {
            Some((self.int()?, self.int()?))
        } else {
            None
        };
        let mode = if flags & 4 != 0 { self.int()? } else { 0 };
        let modified = if flags & 8 != 0 {
            self.int()?; // Access time can change on every read.
            Some(self.int()?)
        } else {
            None
        };
        if flags & 0x8000_0000 != 0 {
            for _ in 0..self.int()? {
                self.string()?;
                self.string()?;
            }
        }
        Ok(Attributes {
            mode,
            size,
            modified,
            owner,
        })
    }
}

fn path_error() -> io::Error {
    io::Error::other(tr("Cannot read this remote path."))
}

pub(super) struct Client {
    channel: Transport,
    seq: u32,
    ready: bool,
}

impl Client {
    pub fn connect(name: &str, master: Option<Secret>, cancel: &AtomicBool) -> io::Result<Self> {
        let mut channel = Transport::connect(name, master)?;
        let reply = channel.exchange(&[0, 0, 0, 5, 1, 0, 0, 0, 3], cancel)?;
        if !reply.starts_with(&[2, 0, 0, 0, 3]) {
            return Err(invalid());
        }
        Ok(Self {
            channel,
            seq: 0,
            ready: true,
        })
    }

    fn call(
        &mut self,
        kind: u8,
        param: &[u8],
        extra: &[u8],
        expected: u8,
        cancel: &AtomicBool,
    ) -> io::Result<Option<Vec<u8>>> {
        self.seq = self.seq.wrapping_add(1);
        let len = u32::try_from(param.len()).map_err(|_| invalid())?;
        let mut packet = (9 + len + u32::try_from(extra.len()).map_err(|_| invalid())?)
            .to_be_bytes()
            .to_vec();
        packet.push(kind);
        packet.extend_from_slice(&self.seq.to_be_bytes());
        packet.extend_from_slice(&len.to_be_bytes());
        packet.extend_from_slice(param);
        packet.extend_from_slice(extra);
        if !self.ready {
            return Err(super::disconnected());
        }
        self.ready = false;
        let reply = self.channel.exchange(&packet, cancel)?;
        if reply[1..5] != self.seq.to_be_bytes() {
            return Err(invalid());
        }
        if reply[0] == STATUS {
            let code = Cursor(&reply[5..]).int()?;
            self.ready = true;
            return match code {
                2 if kind == 7 => Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    tr("Cannot read this remote path."),
                )),
                _ if code != 0 && matches!(kind, 6 | 13 | 18) => {
                    Err(io::Error::other(tr("SFTP write failed.")))
                }
                EOF if matches!(expected, NAME | DATA) => Ok(None),
                0 if expected == STATUS => Ok(None),
                _ => Err(path_error()),
            };
        }
        if reply[0] != expected || expected == STATUS {
            return Err(invalid());
        }
        self.ready = true;
        Ok(Some(reply))
    }

    fn open(
        &mut self,
        kind: u8,
        path: &str,
        extra: &[u8],
        cancel: &AtomicBool,
    ) -> io::Result<Vec<u8>> {
        let reply = self
            .call(kind, path.as_bytes(), extra, HANDLE, cancel)?
            .ok_or_else(invalid)?;
        let handle = Cursor(&reply[5..]).string()?;
        if handle.len() > 256 {
            return Err(invalid());
        }
        Ok(handle.to_vec())
    }

    pub fn list(&mut self, path: &str, cancel: &AtomicBool) -> io::Result<Vec<PanelItem>> {
        self.channel.deadline = Instant::now() + Duration::from_secs(30);
        let handle = self.open(11, path, &[], cancel)?;
        let mut items = Vec::new();
        let mut seen = HashSet::new();
        let mut total = 0;
        while let Some(reply) = self.call(12, &handle, &[], NAME, cancel)? {
            let mut fields = Cursor(&reply[5..]);
            let count = fields.int()? as usize;
            total += count;
            if count == 0 || total > MAX_ENTRIES + 2 {
                return Err(invalid());
            }
            for _ in 0..count {
                let raw = fields.string()?;
                fields.string()?; // Ignore server-formatted display strings.
                let attrs = fields.attrs()?;
                let mode = attrs.kind();
                if raw == b"." || raw == b".." || !matches!(mode, 0o040_000 | 0o100_000) {
                    continue;
                }
                let Ok(name) = std::str::from_utf8(raw) else {
                    continue;
                };
                if name.trim().is_empty()
                    || name.len() > 512
                    || name.contains('/')
                    || name.chars().any(char::is_control)
                    || path.len() + name.len() >= 4096
                    || !seen.insert(name.to_owned())
                    || items.len() >= MAX_ENTRIES
                {
                    return Err(invalid());
                }
                let id = format!("{path}/{name}");
                items.push(PanelItem {
                    id,
                    sftp: (mode == 0o100_000).then(|| Box::new(attrs)),
                    name: name.into(),
                    directory: mode == 0o040_000,
                });
            }
            if !fields.0.is_empty() {
                return Err(invalid());
            }
        }
        self.call(4, &handle, &[], STATUS, cancel)?;
        items.sort_by(|a, b| {
            b.directory
                .cmp(&a.directory)
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(items)
    }

    pub fn read(&mut self, path: &str, cancel: &AtomicBool) -> io::Result<File> {
        self.channel.deadline = Instant::now() + Duration::from_secs(30);
        let attrs = self.stat(7, path.as_bytes(), cancel)?;
        if attrs.kind() != 0o100_000 || attrs.size.is_some_and(|n| n > MAX_SIZE) {
            return Err(path_error());
        }
        let handle = self.open(3, path, &[0, 0, 0, 1, 0, 0, 0, 0], cancel)?;
        let mut file = tempfile::tempfile()?;
        let size = self.stream(&handle, &mut file, MAX_SIZE, None, cancel)?;
        self.call(4, &handle, &[], STATUS, cancel)?;
        if attrs.size.is_some_and(|n| n != size) {
            return Err(path_error());
        }
        file.rewind()?;
        Ok(file)
    }

    fn stat(&mut self, kind: u8, id: &[u8], cancel: &AtomicBool) -> io::Result<Attributes> {
        let reply = self.call(kind, id, &[], 105, cancel)?.ok_or_else(invalid)?;
        let mut fields = Cursor(&reply[5..]);
        let attrs = fields.attrs()?;
        if !fields.0.is_empty() {
            return Err(invalid());
        }
        Ok(attrs)
    }

    pub fn download(
        &mut self,
        item: &PanelItem,
        file: &mut File,
        progress: &AtomicU64,
        cancel: &AtomicBool,
    ) -> io::Result<()> {
        self.channel.deadline = Instant::now() + Duration::from_secs(30);
        let path = &item.id;
        let expected = *item.sftp.as_deref().ok_or_else(changed)?;
        let size = expected.size.ok_or_else(changed)?;
        // SFTP v3 LSTAT checks the directory entry, FSTAT checks the opened object.
        expected.verify(self.stat(7, path.as_bytes(), cancel)?)?;
        let handle = self.open(3, path, &[0, 0, 0, 1, 0, 0, 0, 0], cancel)?;
        expected.verify(self.stat(8, &handle, cancel)?)?;
        let count = self.stream(&handle, file, size, Some(progress), cancel)?;
        if count != size {
            return Err(changed());
        }
        expected.verify(self.stat(8, &handle, cancel)?)?;
        self.call(4, &handle, &[], STATUS, cancel)?;
        expected.verify(self.stat(7, path.as_bytes(), cancel)?)
    }

    fn stream(
        &mut self,
        handle: &[u8],
        file: &mut File,
        limit: u64,
        progress: Option<&AtomicU64>,
        cancel: &AtomicBool,
    ) -> io::Result<u64> {
        let mut offset = 0u64;
        loop {
            let mut extra = offset.to_be_bytes().to_vec();
            extra.extend_from_slice(&CHUNK.to_be_bytes());
            let Some(reply) = self.call(5, handle, &extra, DATA, cancel)? else {
                break;
            };
            let mut fields = Cursor(&reply[5..]);
            let data = fields.string()?;
            if data.is_empty() || data.len() > CHUNK as usize || !fields.0.is_empty() {
                return Err(invalid());
            }
            offset = offset.checked_add(data.len() as u64).ok_or_else(invalid)?;
            if offset > limit {
                return Err(changed());
            }
            file.write_all(data)?;
            if let Some(bytes) = progress {
                bytes.fetch_add(data.len() as u64, Ordering::Relaxed);
                self.channel.deadline = Instant::now() + Duration::from_secs(30);
            }
        }
        Ok(offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remote_lengths_flags_and_attributes_are_bounded() {
        assert!(Cursor(&[255; 4]).string().is_err());
        assert!(Cursor(&[0, 0, 0, 1, 0]).attrs().is_err());
        assert!(Cursor(&[0, 0, 0, 16]).attrs().is_err());
        let attrs = [0, 0, 0, 5, 0, 0, 0, 0, 0, 0, 0, 42, 0, 0, 0x81, 0xa4];
        let attrs = Cursor(&attrs).attrs().unwrap();
        assert_eq!((attrs.kind(), attrs.size), (0o100_000, Some(42)));
        assert!(attrs.verify(attrs).is_err());
    }
    #[test]
    fn downloads_require_matching_regular_file_attributes() {
        let listed = Attributes {
            mode: 0o100_644,
            size: Some(3),
            modified: Some(22),
            owner: Some((10, 20)),
        };
        assert!(listed.verify(listed).is_ok());
        for different in [
            Attributes {
                size: Some(2),
                ..listed
            },
            Attributes {
                modified: Some(23),
                ..listed
            },
            Attributes {
                owner: Some((20, 10)),
                ..listed
            },
            Attributes {
                mode: 0o120_644,
                ..listed
            },
            Attributes {
                size: None,
                ..listed
            },
            Attributes {
                modified: None,
                ..listed
            },
        ] {
            assert!(listed.verify(different).is_err());
        }
    }
}
