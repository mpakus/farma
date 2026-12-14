mod native;
mod rar5;
mod search;
pub(crate) use search::find_members;

use crate::i18n::tr;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use flate2::read::MultiGzDecoder;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tempfile::TempDir;

const VERSION: u8 = 1;
const MAX_FRAME: usize = 1024 * 1024;
const MAX_ENTRIES: usize = 20_000;
const MAX_PATH: usize = 1024;
const MAX_DEPTH: usize = 32;
const MAX_INPUT: u64 = 1024 * 1024 * 1024;
const MAX_SCAN: u64 = 768 * 1024 * 1024;
const MAX_INDEX_READ: u64 = 24 * 1024 * 1024;
const MAX_STAGE: u64 = 512 * 1024 * 1024;
const MAX_PREVIEW: u64 = 64 * 1024 * 1024;
const WORKER_TIMEOUT: Duration = Duration::from_secs(60);

pub(crate) struct Archive {
    path: PathBuf,
    stamp: Stamp,
    entries: BTreeMap<PathBuf, MemberInfo>,
}

pub(crate) struct Member {
    pub name: OsString,
    pub is_dir: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) enum MemberTime {
    // ZIP's DOS timestamp is a wall-clock value without a timezone.
    Dos(u16, u16),
    Unix(u64),
}

pub(crate) fn zip_time(seconds: i64) -> Option<zip::DateTime> {
    let date = crate::classic::local_calendar(seconds)?;
    zip::DateTime::from_date_and_time(
        date.tm_year.checked_add(1900)?.try_into().ok()?,
        (date.tm_mon + 1).try_into().ok()?,
        date.tm_mday.try_into().ok()?,
        date.tm_hour.try_into().ok()?,
        date.tm_min.try_into().ok()?,
        date.tm_sec.try_into().ok()?,
    )
    .ok()
}

impl MemberTime {
    pub(crate) fn sort_key(self) -> u64 {
        match self {
            Self::Dos(date, time) => u64::from(date) << 16 | u64::from(time),
            Self::Unix(seconds) => seconds,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct MemberInfo {
    pub(crate) directory: bool,
    pub(crate) size: u64,
    pub(crate) modified: Option<MemberTime>,
}

pub(crate) fn is_supported(path: &Path) -> bool {
    Format::of(path).is_some()
}

impl Archive {
    pub(crate) fn open(path: PathBuf, cancel: &AtomicBool) -> io::Result<Self> {
        let command = Operation::Index {
            archive: path_bytes(&path),
        };
        let mut entries = BTreeMap::new();
        let mut stamp = None;
        exchange(&command, cancel, |reply| match reply {
            Reply::Stamp(value) if stamp.is_none() => {
                stamp = Some(value);
                Ok(())
            }
            Reply::Entry { path, info } => {
                *add_to_index(&mut entries, &member_path(&path)?, info.directory)? = info;
                Ok(())
            }
            _ => Err(invalid("unexpected archive index response")),
        })?;
        Ok(Self {
            path,
            stamp: stamp.ok_or_else(|| invalid("archive worker omitted file identity"))?,
            entries,
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn is_zip(&self) -> bool {
        matches!(Format::of(&self.path), Some(Format::Zip))
    }

    pub(crate) fn member_info(&self, path: &Path) -> Option<&MemberInfo> {
        self.entries.get(path)
    }

    pub(crate) fn contains_directory(&self, directory: &Path) -> bool {
        directory.as_os_str().is_empty()
            || self
                .entries
                .get(directory)
                .is_some_and(|member| member.directory)
    }

    pub(crate) fn check_version(&self, metadata: &Metadata) -> io::Result<()> {
        self.check_stamp(Stamp::from(metadata))
    }

    pub(crate) fn stamp(&self) -> Stamp {
        self.stamp
    }

    pub(crate) fn check_stamp(&self, stamp: Stamp) -> io::Result<()> {
        self.stamp.check(stamp)
    }

    pub(crate) fn descendants<'a>(&'a self, dir: &'a Path) -> impl Iterator<Item = &'a MemberInfo> {
        self.entries
            .range(dir.to_owned()..)
            .take_while(move |(path, _)| path.starts_with(dir))
            .filter(move |(path, _)| path.as_path() != dir)
            .map(|(_, member)| member)
    }

    pub(crate) fn list(&self, dir: &Path) -> Vec<Member> {
        self.entries
            .range(dir.to_owned()..)
            .take_while(|(path, _)| path.starts_with(dir))
            .filter(|(path, _)| path.parent() == Some(dir))
            .filter_map(|(path, member)| {
                Some(Member {
                    name: path.file_name()?.to_owned(),
                    is_dir: member.directory,
                })
            })
            .collect()
    }

    pub(crate) fn read(&self, member: &Path, cancel: &AtomicBool) -> io::Result<File> {
        if self.entries.get(member).is_none_or(|info| info.directory) {
            return Err(invalid("select a file inside the archive"));
        }
        let scratch = self.stage_with_limit(&[member.to_owned()], cancel, MAX_PREVIEW)?;
        File::open(scratch.path().join(leaf(member)?))
    }

    pub(crate) fn stage(
        &self,
        members: &[PathBuf],
        cancel: &AtomicBool,
    ) -> io::Result<(Vec<PathBuf>, TempDir)> {
        let scratch = self.stage_with_limit(members, cancel, MAX_STAGE)?;
        let mut sources = scratch
            .path()
            .read_dir()?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<io::Result<Vec<_>>>()?;
        sources.sort_unstable();
        Ok((sources, scratch))
    }

    fn stage_with_limit(
        &self,
        members: &[PathBuf],
        cancel: &AtomicBool,
        limit: u64,
    ) -> io::Result<TempDir> {
        let scratch = scratch_directory()?;
        let selected = members
            .iter()
            .map(|member| {
                let info = self
                    .entries
                    .get(member)
                    .ok_or_else(|| invalid("archive member disappeared"))?;
                Ok(Selected {
                    path: path_bytes(member),
                    directory: info.directory,
                })
            })
            .collect::<io::Result<Vec<_>>>()?;
        exchange(
            &Operation::Stage {
                archive: path_bytes(&self.path),
                stamp: self.stamp,
                scratch: path_bytes(scratch.path()),
                selected,
                limit,
            },
            cancel,
            |_| Err(invalid("unexpected archive extraction response")),
        )?;
        Ok(scratch)
    }
}

#[derive(Clone, Copy)]
enum Format {
    Zip,
    Tar,
    TarGz,
    SevenZip,
    Rar,
    TarXz,
    TarBz2,
    Volume,
}

impl Format {
    fn of(path: &Path) -> Option<Self> {
        let name = path.file_name()?.as_encoded_bytes().to_ascii_lowercase();
        let (stem, suffix) = name.split_at(name.len().saturating_sub(3));
        let split_7z = stem.ends_with(b".7z.") && suffix.iter().all(u8::is_ascii_digit);
        let rar_continuation = stem.ends_with(b".")
            && matches!(suffix, [b'r', a, b] if a.is_ascii_digit() && b.is_ascii_digit());
        if split_7z || rar_continuation {
            Some(Self::Volume)
        } else if name.ends_with(b".zip") {
            Some(Self::Zip)
        } else if name.ends_with(b".tar.gz") || name.ends_with(b".tgz") {
            Some(Self::TarGz)
        } else if name.ends_with(b".7z") {
            Some(Self::SevenZip)
        } else if name.ends_with(b".rar") {
            Some(Self::Rar)
        } else if name.ends_with(b".tar.xz") || name.ends_with(b".txz") {
            Some(Self::TarXz)
        } else if name.ends_with(b".tar.bz2") || name.ends_with(b".tbz2") || name.ends_with(b".tbz")
        {
            Some(Self::TarBz2)
        } else if name.ends_with(b".tar") {
            Some(Self::Tar)
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct Stamp {
    device: u64,
    inode: u64,
    len: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Stamp {
    pub(crate) fn check(self, stamp: Self) -> io::Result<()> {
        if self == stamp {
            Ok(())
        } else {
            Err(invalid(
                "archive changed. Reopen it and select members again",
            ))
        }
    }

    pub(crate) fn at(path: &Path) -> io::Result<Self> {
        Ok(Self::from(&fs::symlink_metadata(path)?))
    }

    fn from(metadata: &Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            len: metadata.len(),
            modified: (metadata.mtime(), metadata.mtime_nsec()),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
        }
    }
}

#[derive(Deserialize, Serialize)]
struct Hello {
    major: u8,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "method", rename_all = "snake_case")]
enum Operation {
    Index {
        archive: Vec<u8>,
    },
    Search {
        archive: Vec<u8>,
        directory: Vec<u8>,
        mask: crate::masks::Masks,
        content: String,
        options: crate::search_worker::SearchOptions,
    },
    Stage {
        archive: Vec<u8>,
        stamp: Stamp,
        scratch: Vec<u8>,
        selected: Vec<Selected>,
        limit: u64,
    },
}

#[derive(Deserialize, Serialize)]
struct Selected {
    path: Vec<u8>,
    directory: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "result", content = "data", rename_all = "snake_case")]
enum Reply {
    Hello(Hello),
    Stamp(Stamp),
    Entry {
        path: Vec<u8>,
        #[serde(flatten)]
        info: MemberInfo,
    },
    Done,
    Error(String),
}

struct Worker(Child);

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn exchange(
    command: &Operation,
    cancel: &AtomicBool,
    mut consume: impl FnMut(Reply) -> io::Result<()>,
) -> io::Result<()> {
    let mut child = Worker(
        Command::new(std::env::current_exe()?)
            .arg("--archive-worker")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let mut stdin = child.0.stdin.take().expect("piped worker stdin");
    let stdout = child.0.stdout.take().expect("piped worker stdout");
    write_frame(&mut stdin, &Hello { major: VERSION })?;
    let (send, receive) = mpsc::sync_channel(4);
    let reader = thread::Builder::new()
        .name("farma-archive-replies".into())
        .spawn(move || {
            let mut stdout = BufReader::new(stdout);
            loop {
                let reply = read_frame::<Reply>(&mut stdout);
                let done = matches!(reply, Err(_) | Ok(Reply::Done | Reply::Error(_)));
                if send.send(reply).is_err() || done {
                    break;
                }
            }
        })?;
    let deadline = Instant::now() + WORKER_TIMEOUT;
    let result = (|| {
        let receive_reply = || loop {
            if cancel.load(Relaxed) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    tr("archive cancelled"),
                ));
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    tr("archive worker timed out"),
                ));
            }
            match receive.recv_timeout(Duration::from_millis(30)) {
                Ok(reply) => return reply,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    #[cfg(target_os = "macos")]
                    crate::resident_memory::check(
                        child.0.id(),
                        MAX_STAGE,
                        "Archive decoder exceeded its memory limit.",
                    )?;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(invalid("archive worker stopped unexpectedly"));
                }
            }
        };
        match receive_reply()? {
            Reply::Hello(Hello { major: VERSION }) => {}
            _ => return Err(invalid("incompatible archive worker protocol")),
        }
        write_frame(&mut stdin, command)?;
        drop(stdin);
        loop {
            match receive_reply()? {
                Reply::Done => return Ok(()),
                Reply::Error(message) => return Err(io::Error::other(message)),
                reply => consume(reply)?,
            }
        }
    })();
    drop(receive);
    drop(child);
    let _ = reader.join();
    result
}

pub(crate) fn worker() -> io::Result<()> {
    native::prepare_worker();
    let mut input = BufReader::new(io::stdin().lock());
    let mut output = BufWriter::new(io::stdout().lock());
    let hello: Hello = read_frame(&mut input)?;
    if hello.major != VERSION {
        return Err(invalid("unsupported archive protocol"));
    }
    write_frame(&mut output, &Reply::Hello(Hello { major: VERSION }))?;
    output.flush()?;
    let command = read_frame(&mut input)?;
    let result = run_operation(command, &mut output);
    let final_reply = match result {
        Ok(()) => Reply::Done,
        Err(error) => Reply::Error(error.to_string().chars().take(512).collect()),
    };
    write_frame(&mut output, &final_reply)?;
    output.flush()
}

fn read_frame<T: DeserializeOwned>(input: &mut impl Read) -> io::Result<T> {
    let mut header = [0; 4];
    input.read_exact(&mut header)?;
    let length = u32::from_be_bytes(header) as usize;
    if length > MAX_FRAME {
        return Err(invalid("archive protocol frame exceeds limit"));
    }
    let mut payload = vec![0; length];
    input.read_exact(&mut payload)?;
    serde_json::from_slice(&payload).map_err(io::Error::other)
}

fn write_frame(output: &mut impl Write, message: &impl Serialize) -> io::Result<()> {
    let mut message_bytes = FrameBytes(Vec::new());
    serde_json::to_writer(&mut message_bytes, message).map_err(io::Error::other)?;
    let payload = message_bytes.0;
    output.write_all(
        &u32::try_from(payload.len())
            .expect("archive frames are limited to 1 MiB")
            .to_be_bytes(),
    )?;
    output.write_all(&payload)
}

struct FrameBytes(Vec<u8>);

impl Write for FrameBytes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_FRAME - self.0.len() {
            return Err(invalid("archive protocol frame exceeds limit"));
        }
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn run_operation(command: Operation, output: &mut impl Write) -> io::Result<()> {
    match command {
        Operation::Index { archive } => {
            let path = unix_path(archive);
            with_archive(&path, None, |archive, format, stamp| {
                write_frame(output, &Reply::Stamp(stamp))?;
                visit(archive, format, |path, info, _| {
                    write_frame(
                        output,
                        &Reply::Entry {
                            path: path_bytes(path),
                            info,
                        },
                    )
                })
            })
        }
        Operation::Search {
            archive,
            directory,
            mask,
            content,
            options,
        } => search::run(
            &unix_path(archive),
            &member_path(&directory)?,
            &mask,
            &content,
            options,
            output,
        ),
        Operation::Stage {
            archive,
            stamp,
            scratch,
            selected,
            limit,
        } => {
            let path = unix_path(archive);
            let scratch = unix_path(scratch);
            let mut stage = Stage::new(scratch, selected, limit.min(MAX_STAGE))?;
            with_archive(&path, Some(stamp), |archive, format, _| {
                visit(archive, format, |path, info, data| {
                    stage.write_member(path, info.directory, info.size, data)
                })
            })?;
            stage.finish()
        }
    }
}

fn with_archive(
    path: &Path,
    expected: Option<Stamp>,
    run: impl FnOnce(&File, Format, Stamp) -> io::Result<()>,
) -> io::Result<()> {
    let format = Format::of(path).ok_or_else(|| invalid("unsupported archive format"))?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > MAX_INPUT {
        return Err(invalid(
            "archive must be a regular file no larger than 1 GiB",
        ));
    }
    let stamp = Stamp::from(&metadata);
    if expected.is_some_and(|expected| expected != stamp) {
        return Err(invalid(
            "archive changed. Reopen it and select members again",
        ));
    }
    run(&file, format, stamp)?;
    if Stamp::from(&file.metadata()?) != stamp || Stamp::from(&fs::symlink_metadata(path)?) != stamp
    {
        return Err(invalid("archive changed during the operation"));
    }
    Ok(())
}

type Visit<'a> = dyn FnMut(&Path, MemberInfo, &mut dyn Read) -> io::Result<()> + 'a;

fn visit(
    file: &File,
    format: Format,
    mut member: impl FnMut(&Path, MemberInfo, &mut dyn Read) -> io::Result<()>,
) -> io::Result<()> {
    match format {
        Format::Volume => Err(invalid("Multi-volume archives are not supported.")),
        Format::Zip => visit_zip(file, &mut member),
        Format::Tar => visit_tar(BufReader::new(file), &mut member),
        Format::TarGz => visit_tar(MultiGzDecoder::new(BufReader::new(file)), &mut member),
        Format::SevenZip | Format::Rar | Format::TarXz | Format::TarBz2 => {
            native::visit(file, format, &mut member)
        }
    }
}

fn visit_zip(file: &File, member: &mut Visit<'_>) -> io::Result<()> {
    let allowance = std::cell::Cell::new(MAX_INDEX_READ);
    let input = Budget {
        input: BufReader::new(file),
        allowance: &allowance,
    };
    let mut zip = zip::ZipArchive::new(input).map_err(io::Error::other)?;
    check_zip_count(file, zip.central_directory_start(), zip.len())?;
    allowance.set(MAX_SCAN);
    for index in 0..zip.len() {
        let info = zip.by_index_data(index).map_err(io::Error::other)?;
        let path = member_path(info.name_raw())?;
        let directory = info.is_dir();
        if info.encrypted() {
            return Err(invalid("Encrypted archives are not supported."));
        }
        if info.is_symlink() || !zip_file_mode(info.unix_mode(), directory) {
            continue;
        }
        if path.as_os_str().is_empty() && directory {
            continue;
        }
        let size = info.size();
        let modified = info
            .last_modified()
            .filter(zip::DateTime::is_valid)
            .map(|dt| MemberTime::Dos(dt.datepart(), dt.timepart()));
        let mut entry = LazyZipEntry {
            zip: Some(&mut zip),
            index,
            entry: None,
        };
        member(
            &path,
            MemberInfo {
                directory,
                size,
                modified,
            },
            &mut entry,
        )?;
    }
    Ok(())
}

fn zip_file_mode(mode: Option<u32>, directory: bool) -> bool {
    matches!(
        (directory, mode.unwrap_or(0) & 0o170_000),
        (_, 0) | (true, 0o040_000) | (false, 0o100_000)
    )
}

struct LazyZipEntry<'a, R: Read + Seek> {
    zip: Option<&'a mut zip::ZipArchive<R>>,
    index: usize,
    entry: Option<zip::read::ZipFile<'a, R>>,
}

impl<R: Read + Seek> Read for LazyZipEntry<'_, R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if let Some(zip) = self.zip.take() {
            self.entry = Some(zip.by_index(self.index).map_err(io::Error::other)?);
        }
        self.entry
            .as_mut()
            .ok_or_else(|| invalid("could not open ZIP entry"))?
            .read(bytes)
    }
}

pub(crate) fn check_zip_count(file: &File, mut offset: u64, indexed: usize) -> io::Result<()> {
    // The ZIP reader coalesces duplicate names. Count the actual central records
    // before allowing a name to select their contents.
    let mut count = 0;
    loop {
        let mut signature = [0; 4];
        file.read_exact_at(&mut signature, offset)?;
        if signature != *b"PK\x01\x02" {
            break;
        }
        count += 1;
        if count > MAX_ENTRIES {
            return Err(invalid("archive has too many entries"));
        }
        let mut body = [0; 42];
        file.read_exact_at(&mut body, offset + 4)?;
        let variable = [24, 26, 28]
            .iter()
            .map(|&i| u64::from(u16::from_le_bytes([body[i], body[i + 1]])))
            .sum::<u64>();
        offset += 46 + variable;
    }
    if count != indexed {
        return Err(invalid(
            "ZIP central directory has duplicate or ambiguous entries",
        ));
    }
    Ok(())
}

fn visit_tar(input: impl Read, member: &mut Visit<'_>) -> io::Result<()> {
    let allowance = std::cell::Cell::new(MAX_SCAN);
    let mut archive = tar::Archive::new(Budget {
        input,
        allowance: &allowance,
    });
    for (index, entry) in archive.entries()?.enumerate() {
        if index >= MAX_ENTRIES {
            return Err(invalid("archive has too many entries"));
        }
        let mut entry = entry?;
        let path = member_path(&entry.path_bytes())?;
        let kind = entry.header().entry_type();
        if (!kind.is_dir() && !kind.is_file()) || (kind.is_dir() && path.as_os_str().is_empty()) {
            continue;
        }
        let modified = entry.header().mtime().ok().map(MemberTime::Unix);
        member(
            &path,
            MemberInfo {
                directory: kind.is_dir(),
                size: entry.size(),
                modified,
            },
            &mut entry,
        )?;
    }
    Ok(())
}

struct Budget<'a, R> {
    input: R,
    allowance: &'a std::cell::Cell<u64>,
}

impl<R: Read> Read for Budget<'_, R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let remaining = self.allowance.get();
        if remaining == 0 {
            return Err(invalid("archive scan exceeds its byte limit"));
        }
        let limit = bytes
            .len()
            .min(usize::try_from(remaining).unwrap_or(usize::MAX));
        let read = self.input.read(&mut bytes[..limit])?;
        self.allowance.set(remaining - read as u64);
        Ok(read)
    }
}

impl<R: Seek> Seek for Budget<'_, R> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.input.seek(position)
    }
}

struct Stage {
    scratch: PathBuf,
    roots: BTreeMap<PathBuf, bool>,
    directories: BTreeSet<PathBuf>,
    remaining: u64,
}

impl Stage {
    fn new(scratch: PathBuf, selected: Vec<Selected>, limit: u64) -> io::Result<Self> {
        let metadata = fs::symlink_metadata(&scratch)?;
        if !metadata.is_dir()
            || metadata.mode() & 0o077 != 0
            || fs::read_dir(&scratch)?.next().is_some()
        {
            return Err(invalid(
                "archive staging requires a private empty directory",
            ));
        }
        if selected.is_empty() || selected.len() > MAX_ENTRIES {
            return Err(invalid("invalid archive selection size"));
        }
        let mut roots = BTreeMap::new();
        for selected in selected {
            let path = member_path(&selected.path)?;
            if path.as_os_str().is_empty() || roots.insert(path, selected.directory).is_some() {
                return Err(invalid("invalid archive selection"));
            }
        }
        // A selected directory already includes all marked descendants.
        let mut selected_roots = BTreeMap::new();
        let mut dest_names = BTreeSet::new();
        for (path, directory) in roots {
            if path
                .ancestors()
                .skip(1)
                .any(|ancestor| selected_roots.get(ancestor) == Some(&true))
            {
                continue;
            }
            if !dest_names.insert(leaf(&path)?.to_owned()) {
                return Err(invalid(
                    "Selected archive members have the same destination name.",
                ));
            }
            selected_roots.insert(path, directory);
        }
        Ok(Self {
            scratch,
            roots: selected_roots,
            directories: BTreeSet::new(),
            remaining: limit,
        })
    }

    fn write_member(
        &mut self,
        path: &Path,
        directory: bool,
        size: u64,
        data: &mut dyn Read,
    ) -> io::Result<()> {
        let Some(root) = path.ancestors().find(|p| self.roots.contains_key(*p)) else {
            return Ok(());
        };
        let rest = path.strip_prefix(root).expect("selected ancestor");
        let mut relative = PathBuf::from(leaf(root)?);
        if !rest.as_os_str().is_empty() {
            relative.push(rest);
        }
        if directory {
            return self.mkdir(&relative);
        }
        if let Some(parent) = relative.parent() {
            self.mkdir(parent)?;
        }
        if size > self.remaining {
            return Err(invalid(
                "selected archive data exceeds the extraction limit",
            ));
        }
        let mut target = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(self.scratch.join(relative))?;
        let copied = io::copy(&mut data.take(size + 1), &mut target)?;
        if copied != size {
            return Err(invalid("archive member size differs from its header"));
        }
        self.remaining -= copied;
        Ok(())
    }

    fn mkdir(&mut self, relative: &Path) -> io::Result<()> {
        let mut directory = PathBuf::new();
        for component in relative.components() {
            directory.push(component);
            if self.directories.insert(directory.clone()) {
                fs::create_dir(self.scratch.join(&directory))?;
            }
        }
        Ok(())
    }

    fn finish(&self) -> io::Result<()> {
        for (path, &directory) in &self.roots {
            let metadata = fs::symlink_metadata(self.scratch.join(leaf(path)?))?;
            if metadata.is_dir() != directory {
                return Err(invalid("archive member changed type"));
            }
        }
        Ok(())
    }
}

fn member_path(bytes: &[u8]) -> io::Result<PathBuf> {
    if bytes.len() > MAX_PATH || bytes.contains(&0) {
        return Err(invalid(
            "archive contains an invalid or oversized member name",
        ));
    }
    let mut clean = PathBuf::new();
    let mut count = 0;
    for component in Path::new(OsStr::from_bytes(bytes)).components() {
        match component {
            Component::Normal(name) if name.as_bytes().len() <= 255 && count < MAX_DEPTH => {
                clean.push(name);
                count += 1;
            }
            Component::CurDir => {}
            _ => return Err(invalid("archive contains an unsafe member path")),
        }
    }
    Ok(clean)
}

pub(crate) fn add_to_index<'a>(
    index: &'a mut BTreeMap<PathBuf, MemberInfo>,
    path: &Path,
    directory: bool,
) -> io::Result<&'a mut MemberInfo> {
    if path.as_os_str().is_empty() {
        return Err(invalid("archive contains an empty member name"));
    }
    for parent in path
        .ancestors()
        .skip(1)
        .filter(|p| !p.as_os_str().is_empty())
    {
        if !index
            .entry(parent.to_owned())
            .or_insert(MemberInfo {
                directory: true,
                size: 0,
                modified: None,
            })
            .directory
        {
            return Err(invalid("archive contains conflicting member paths"));
        }
    }
    if let Some(&previous) = index.get(path) {
        if !previous.directory || !directory {
            return Err(invalid(
                "archive contains duplicate or conflicting member paths",
            ));
        }
    } else {
        index.insert(
            path.to_owned(),
            MemberInfo {
                directory,
                size: 0,
                modified: None,
            },
        );
    }
    if index.len() > MAX_ENTRIES {
        return Err(invalid("expanded archive index has too many entries"));
    }
    Ok(index.get_mut(path).expect("entry was indexed"))
}

fn leaf(path: &Path) -> io::Result<&OsStr> {
    path.file_name()
        .ok_or_else(|| invalid("archive member has no file name"))
}

fn path_bytes(path: &Path) -> Vec<u8> {
    path.as_os_str().as_bytes().to_vec()
}

fn unix_path(bytes: Vec<u8>) -> PathBuf {
    PathBuf::from(OsString::from_vec(bytes))
}

fn scratch_directory() -> io::Result<TempDir> {
    tempfile::Builder::new()
        .prefix("farma-archive-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, tr(message))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

    #[test]
    fn stages_results_from_multiple_folders_and_coalesces_selected_descendants() -> io::Result<()> {
        let scratch = scratch_directory()?;
        let selected = |path: &str, directory| Selected {
            path: path.as_bytes().to_vec(),
            directory,
        };
        let mut stage = Stage::new(
            scratch.path().into(),
            vec![
                selected("different/b.txt", false),
                selected("nested/a.txt", false),
                selected("nested", true),
            ],
            2,
        )?;
        for (path, byte) in [("nested/a.txt", b'a'), ("different/b.txt", b'b')] {
            stage.write_member(Path::new(path), false, 1, &mut [byte].as_slice())?;
        }
        stage.finish()?;
        assert_eq!(fs::read(scratch.path().join("nested/a.txt"))?, b"a");
        assert_eq!(fs::read(scratch.path().join("b.txt"))?, b"b");
        assert!(!scratch.path().join("a.txt").exists());

        let collision = scratch_directory()?;
        let result = Stage::new(
            collision.path().into(),
            vec![selected("one/note", true), selected("two/note", false)],
            10,
        );
        assert!(result.is_err());
        assert_eq!(fs::read_dir(collision.path())?.count(), 0);
        Ok(())
    }

    #[test]
    fn recognizes_compressed_tar_aliases_and_all_new_extensions_case_insensitively() {
        for name in [
            "a.TAR.XZ",
            "a.TXZ",
            "a.Tar.Bz2",
            "a.tbz",
            "a.TBZ2",
            "a.RAR",
            "a.7Z",
        ] {
            assert!(is_supported(Path::new(name)), "{name}");
        }
        for name in ["a.xz", "a.bz2", "a.7z.txt"] {
            assert!(!is_supported(Path::new(name)), "{name}");
        }
    }

    fn append_tar(builder: &mut tar::Builder<impl Write>) -> io::Result<()> {
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o644);
        header.set_size(6);
        header.set_mtime(1_703_250_000);
        header.set_cksum();
        builder.append_data(&mut header, "folder/file.txt", &b"archiv"[..])?;
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        builder.append_link(&mut header, "folder/link", "/outside")?;
        Ok(())
    }

    #[test]
    fn reads_regular_members_from_zip_tar_and_gzip_tar() -> io::Result<()> {
        let fixtures = tempfile::tempdir()?;
        let zip_path = fixtures.path().join("test.zip");
        let mut zip = ZipWriter::new(File::create(&zip_path)?);
        let timestamp = zip::DateTime::from_date_and_time(2023, 12, 22, 15, 44, 12).unwrap();
        zip.start_file(
            "folder/file.txt",
            SimpleFileOptions::default()
                .compression_method(CompressionMethod::Deflated)
                .last_modified_time(timestamp),
        )
        .map_err(io::Error::other)?;
        zip.write_all(b"archiv")?;
        zip.finish().map_err(io::Error::other)?;

        let tar_path = fixtures.path().join("test.tar");
        let mut tar = tar::Builder::new(File::create(&tar_path)?);
        append_tar(&mut tar)?;
        tar.finish()?;
        let gzip_path = fixtures.path().join("test.tar.gz");
        let gzip = GzEncoder::new(File::create(&gzip_path)?, Compression::fast());
        let mut tar = tar::Builder::new(gzip);
        append_tar(&mut tar)?;
        tar.into_inner()?.finish()?;

        for (path, expected_time) in [
            (
                zip_path,
                MemberTime::Dos(timestamp.datepart(), timestamp.timepart()),
            ),
            (tar_path, MemberTime::Unix(1_703_250_000)),
            (gzip_path, MemberTime::Unix(1_703_250_000)),
        ] {
            let mut replies = Vec::new();
            run_operation(
                Operation::Index {
                    archive: path_bytes(&path),
                },
                &mut replies,
            )?;
            let mut input = replies.as_slice();
            assert!(matches!(read_frame::<Reply>(&mut input)?, Reply::Stamp(_)));
            let Reply::Entry { path: name, info } = read_frame::<Reply>(&mut input)? else {
                panic!("missing index entry")
            };
            assert_eq!(name, b"folder/file.txt");
            assert_eq!(
                info,
                MemberInfo {
                    directory: false,
                    size: 6,
                    modified: Some(expected_time)
                }
            );
            assert!(input.is_empty());

            let scratch = scratch_directory()?;
            let mut stage = Stage::new(
                scratch.path().to_owned(),
                vec![Selected {
                    path: b"folder".to_vec(),
                    directory: true,
                }],
                10,
            )?;
            with_archive(&path, None, |archive, format, _| {
                visit(archive, format, |path, info, data| {
                    stage.write_member(path, info.directory, info.size, data)
                })
            })?;
            stage.finish()?;
            assert_eq!(fs::read(scratch.path().join("folder/file.txt"))?, b"archiv");
            assert_eq!(fs::read_dir(scratch.path().join("folder"))?.count(), 1);
        }
        Ok(())
    }

    #[test]
    fn rejects_traversal_and_ambiguous_paths_in_the_index() -> io::Result<()> {
        for unsafe_path in [
            b"../outside".as_slice(),
            b"a/../outside",
            b"/outside",
            b"x\0y",
        ] {
            assert!(member_path(unsafe_path).is_err());
        }
        let mut index = BTreeMap::new();
        add_to_index(&mut index, &member_path(b"./folder/file.txt")?, false)?;
        assert!(index.get(Path::new("folder")).unwrap().directory);
        assert!(add_to_index(&mut index, &member_path(b"folder/file.txt")?, false).is_err());
        assert!(add_to_index(&mut index, &member_path(b"folder")?, false).is_err());
        Ok(())
    }

    #[test]
    fn stages_selected_leaf_and_checks_declared_size() -> io::Result<()> {
        let scratch = scratch_directory()?;
        let mut stage = Stage::new(
            scratch.path().to_owned(),
            vec![Selected {
                path: b"folder/file".to_vec(),
                directory: false,
            }],
            5,
        )?;
        assert!(
            stage
                .write_member(Path::new("folder/file"), false, 6, &mut &b"longer"[..])
                .is_err()
        );
        assert!(!scratch.path().join("file").exists());
        stage.write_member(Path::new("folder/file"), false, 5, &mut &b"bytes"[..])?;
        stage.finish()?;
        assert_eq!(fs::read(scratch.path().join("file"))?, b"bytes");
        Ok(())
    }
}
