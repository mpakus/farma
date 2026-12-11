mod pack;
pub(crate) use pack::Format;

use crate::i18n::tr;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use zip::read::ZipFileEntry;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::archive::{self, Archive};
use crate::document;
use crate::panels::display_path;

const MAX_ZIP: u64 = 1024 * 1024 * 1024;
const MAX_INDEX_READ: u64 = 24 * 1024 * 1024;
const MAX_NEW_CONTENT: u64 = 512 * 1024 * 1024;
const MAX_ENTRIES: usize = 20_000;
const CHUNK: usize = 128 * 1024;

pub(crate) enum Change {
    Create {
        path: PathBuf,
        sources: Vec<PathBuf>,
    },
    Add {
        path: PathBuf,
        directory: PathBuf,
        sources: Vec<PathBuf>,
    },
    Delete {
        path: PathBuf,
        members: Vec<PathBuf>,
    },
}

pub(crate) fn apply(
    change: Change,
    cancel: &AtomicBool,
    mounted: Option<&Archive>,
) -> io::Result<usize> {
    match apply_before_publish(change, cancel, mounted, || Ok(())) {
        Err(_) if cancel.load(Relaxed) => Err(io::Error::new(
            io::ErrorKind::Interrupted,
            tr("ZIP write cancelled"),
        )),
        result => result,
    }
}

struct Addition {
    path: PathBuf,
    metadata: Metadata,
}

type Additions = BTreeMap<PathBuf, Addition>;

enum Record {
    Keep(usize),
    Write(Addition),
}

struct Edit {
    path: PathBuf,
    create: bool,
    directory: PathBuf,
    sources: Vec<PathBuf>,
    deleted: BTreeSet<PathBuf>,
}

impl Edit {
    fn parse(change: Change) -> io::Result<Self> {
        let (path, create, directory, sources, deleted) = match change {
            Change::Create { path, sources } => (path, true, PathBuf::new(), sources, Vec::new()),
            Change::Add {
                path,
                directory,
                sources,
            } => (path, false, directory, sources, Vec::new()),
            Change::Delete { path, members } => (path, false, PathBuf::new(), Vec::new(), members),
        };
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
        {
            return Err(invalid("choose a .zip archive"));
        }
        if sources.is_empty() && deleted.is_empty() {
            return Err(invalid("select at least one ZIP entry"));
        }
        if !directory.as_os_str().is_empty() {
            member_name(&directory)?;
        }
        for member in &deleted {
            member_name(member)?;
        }
        Ok(Self {
            path,
            create,
            directory,
            sources,
            deleted: deleted.into_iter().collect(),
        })
    }
}

fn apply_before_publish(
    change: Change,
    cancel: &AtomicBool,
    mounted: Option<&Archive>,
    before_publish: impl FnOnce() -> io::Result<()>,
) -> io::Result<usize> {
    check_cancel(cancel)?;
    let edit = Edit::parse(change)?;
    let destination = absolute_destination(&edit.path)?;
    let parent = destination.parent().expect("archive has a parent");
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(parent)?;
    let original = if edit.create {
        if fs::symlink_metadata(&destination).is_ok() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                tr("ZIP already exists"),
            ));
        }
        None
    } else {
        Some(open_file(&destination, true)?)
    };
    let base = original.as_ref().map(File::metadata).transpose()?;
    if let Some(base) = &base {
        if let Some(mounted) = mounted {
            mounted.check_version(base)?;
        }
        if base.len() > MAX_ZIP || base.nlink() != 1 || base.mode() & 0o7000 != 0 {
            return Err(invalid(
                "cannot rewrite an oversized, hard-linked, or special-mode ZIP",
            ));
        }
    }
    let budget = Cell::new(MAX_INDEX_READ);
    let mut old = original
        .as_ref()
        .map(|file| read_zip(file, cancel, &budget))
        .transpose()?;
    let additions = collect_sources(
        &edit.sources,
        &edit.directory,
        &destination,
        base.as_ref(),
        cancel,
    )?;
    let (records, removed) = plan(&edit, old.as_ref(), additions, cancel)?;
    let mut staged = tempfile::Builder::new()
        .prefix(".farma-zip-")
        .tempfile_in(parent)?;
    let changed = write_zip(staged.as_file_mut(), old.as_mut(), &records, cancel)?;
    verify_zip(
        staged.as_file(),
        old.as_ref(),
        original.as_ref(),
        &records,
        cancel,
    )?;
    if let (Some(original), Some(base)) = (&original, &base) {
        document::preserve_metadata(original, staged.as_file(), base)?;
    }
    staged.as_file().sync_all()?;
    before_publish()?;
    check_cancel(cancel)?;
    if identity(&directory.metadata()?) != identity(&fs::symlink_metadata(parent)?) {
        return Err(invalid("ZIP destination directory changed while staging"));
    }
    if let (Some(original), Some(base)) = (original.as_ref(), base) {
        if !same_version(&base, &original.metadata()?)
            || !same_version(&base, &fs::symlink_metadata(&destination)?)
        {
            return Err(invalid(
                "ZIP changed while staging; reopen it before updating",
            ));
        }
        staged.persist(&destination).map_err(|error| error.error)?;
    } else {
        staged
            .persist_noclobber(&destination)
            .map_err(|error| error.error)?;
    }
    let _ = directory.sync_all();
    Ok(if edit.deleted.is_empty() {
        changed
    } else {
        removed
    })
}

fn absolute_destination(path: &Path) -> io::Result<PathBuf> {
    let name = path
        .file_name()
        .ok_or_else(|| invalid("Enter one archive file name."))?;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    Ok(fs::canonicalize(parent)?.join(name))
}

fn collect_sources(
    sources: &[PathBuf],
    directory: &Path,
    destination: &Path,
    base: Option<&Metadata>,
    cancel: &AtomicBool,
) -> io::Result<Additions> {
    let mut additions = BTreeMap::new();
    let mut total = 0;
    for source in sources {
        let name = source
            .file_name()
            .ok_or_else(|| invalid("archive member has no file name"))?;
        if source == destination || destination.starts_with(fs::canonicalize(source)?) {
            return Err(invalid(
                "Choose a destination outside the selected folders.",
            ));
        }
        collect(
            source,
            &directory.join(name),
            &mut additions,
            &mut total,
            base,
            cancel,
        )?;
    }
    Ok(additions)
}

fn collect(
    source: &Path,
    member: &Path,
    additions: &mut Additions,
    total: &mut u64,
    base: Option<&Metadata>,
    cancel: &AtomicBool,
) -> io::Result<()> {
    check_cancel(cancel)?;
    member_name(member)?;
    let metadata = fs::symlink_metadata(source)?;
    if !metadata.is_file() && !metadata.is_dir() {
        return Err(io::Error::other(crate::i18n::format(
            "Select only regular files and folders: {0}",
            &[&display_path(source)],
        )));
    }
    if base.is_some_and(|base| identity(base) == identity(&metadata)) {
        return Err(invalid("cannot include the ZIP in itself"));
    }
    let directory = metadata.is_dir();
    if !directory {
        *total = total.saturating_add(metadata.len());
    }
    if additions.len() >= MAX_ENTRIES || *total > MAX_NEW_CONTENT {
        return Err(invalid(
            "Archive selection exceeds 20,000 entries or 512 MiB.",
        ));
    }
    if additions
        .insert(
            member.to_owned(),
            Addition {
                path: source.to_owned(),
                metadata,
            },
        )
        .is_some()
    {
        return Err(invalid(
            "archive contains duplicate or conflicting member paths",
        ));
    }
    if directory {
        for child in fs::read_dir(source)? {
            let child = child?;
            collect(
                &child.path(),
                &member.join(child.file_name()),
                additions,
                total,
                base,
                cancel,
            )?;
        }
        if !same_version(&additions[member].metadata, &fs::symlink_metadata(source)?) {
            return Err(invalid("Source changed while creating the archive."));
        }
    }
    Ok(())
}

fn plan(
    edit: &Edit,
    old: Option<&ZipArchive<Input<'_>>>,
    mut additions: Additions,
    cancel: &AtomicBool,
) -> io::Result<(BTreeMap<PathBuf, Record>, usize)> {
    let mut existing = BTreeMap::new();
    let mut records = BTreeMap::new();
    let mut explicit = BTreeSet::new();
    let mut removed = 0;
    if let Some(old) = old {
        for index in 0..old.len() {
            check_cancel(cancel)?;
            let entry = old.by_index_data(index)?;
            let path = entry_path(&entry)?;
            let kind = entry.is_dir();
            if !explicit.insert(path.clone()) {
                return Err(invalid("ZIP contains duplicate paths"));
            }
            archive::add_to_index(&mut existing, &path, kind)?;
            if path
                .ancestors()
                .any(|ancestor| edit.deleted.contains(ancestor))
            {
                removed += 1;
            } else if let Some(addition) = additions.get(&path) {
                if kind != addition.metadata.is_dir() {
                    return Err(invalid(
                        "a ZIP file would replace a directory, or vice versa",
                    ));
                }
                if kind {
                    additions.remove(&path);
                    records.insert(path, Record::Keep(index));
                }
            } else {
                records.insert(path, Record::Keep(index));
            }
        }
        if edit.deleted.iter().any(|path| !existing.contains_key(path))
            || (!edit.directory.as_os_str().is_empty()
                && existing
                    .get(&edit.directory)
                    .is_none_or(|member| !member.directory))
        {
            return Err(invalid("a selected ZIP path no longer exists"));
        }
    }
    if records.len() + additions.len() > MAX_ENTRIES {
        return Err(invalid("ZIP has too many entries"));
    }
    for (path, addition) in additions {
        records.insert(path, Record::Write(addition));
    }
    let mut index = BTreeMap::new();
    for (path, record) in &records {
        let directory = match record {
            Record::Keep(entry) => old.expect("existing ZIP").by_index_data(*entry)?.is_dir(),
            Record::Write(addition) => addition.metadata.is_dir(),
        };
        archive::add_to_index(&mut index, path, directory)?;
    }
    Ok((records, removed))
}

fn write_zip(
    output: &mut File,
    mut old: Option<&mut ZipArchive<Input<'_>>>,
    records: &BTreeMap<PathBuf, Record>,
    cancel: &AtomicBool,
) -> io::Result<usize> {
    let mut writer = ZipWriter::new(BufWriter::new(output));
    if let Some(old) = old.as_ref() {
        writer.set_raw_comment(old.comment().into())?;
    }
    let mut changed = 0;
    let mut buffer = vec![0; CHUNK];
    for (path, record) in records {
        check_cancel(cancel)?;
        match record {
            Record::Keep(index) => {
                let old = old.as_mut().expect("existing ZIP");
                writer
                    .raw_copy_file(old.by_index_raw(*index)?)
                    .map_err(|error| {
                        io::Error::other(crate::i18n::format(
                            "cannot preserve ZIP member {0}: {1}",
                            &[&display_path(path), &error],
                        ))
                    })?;
            }
            Record::Write(addition) => {
                let name = member_name(path)?;
                let metadata = &addition.metadata;
                if !same_version(metadata, &fs::symlink_metadata(&addition.path)?) {
                    return Err(invalid("ZIP source changed before writing"));
                }
                let options = SimpleFileOptions::default()
                    .unix_permissions(metadata.mode() & 0o777)
                    .last_modified_time(archive::zip_time(metadata.mtime()).unwrap_or_default());
                if metadata.is_dir() {
                    writer.add_directory(name, options)?;
                } else {
                    let mut input = open_file(&addition.path, false)?;
                    if !same_version(metadata, &input.metadata()?) {
                        return Err(invalid("ZIP source file changed before writing"));
                    }
                    writer.start_file(
                        name,
                        options.compression_method(CompressionMethod::Deflated),
                    )?;
                    let written = transfer(
                        (&mut input).take(metadata.len() + 1),
                        &mut writer,
                        &mut buffer,
                        cancel,
                    )?;
                    if written != metadata.len()
                        || !same_version(metadata, &input.metadata()?)
                        || !same_version(metadata, &fs::symlink_metadata(&addition.path)?)
                    {
                        return Err(invalid("ZIP source file changed while writing"));
                    }
                }
                changed += 1;
            }
        }
    }
    writer.finish()?.flush()?;
    Ok(changed)
}

fn verify_zip(
    output: &File,
    old: Option<&ZipArchive<Input<'_>>>,
    original: Option<&File>,
    records: &BTreeMap<PathBuf, Record>,
    cancel: &AtomicBool,
) -> io::Result<()> {
    let budget = Cell::new(MAX_INDEX_READ);
    let mut staged = read_zip(output, cancel, &budget)?;
    if staged.len() != records.len() || old.is_some_and(|old| old.comment() != staged.comment()) {
        return Err(invalid(
            "staged ZIP directory or archive comment does not match",
        ));
    }
    let mut buffer = vec![0; CHUNK];
    for (index, (path, record)) in records.iter().enumerate() {
        check_cancel(cancel)?;
        let entry = staged.by_index_data(index)?;
        if entry_path(&entry)? != *path {
            return Err(invalid("staged ZIP directory does not match"));
        }
        match record {
            Record::Keep(old_index) => {
                let old_entry = old.expect("existing ZIP").by_index_data(*old_index)?;
                verify_preserved(original.expect("existing ZIP"), &old_entry, output, &entry)?;
            }
            Record::Write(addition) => {
                let directory = addition.metadata.is_dir();
                let expected = if directory {
                    0
                } else {
                    addition.metadata.len()
                };
                if entry.is_dir() != directory || entry.size() != expected {
                    return Err(invalid("staged ZIP member has an unexpected type or size"));
                }
                if !directory
                    && transfer(
                        staged.by_index(index)?.take(expected + 1),
                        &mut io::sink(),
                        &mut buffer,
                        cancel,
                    )? != expected
                {
                    return Err(invalid("staged ZIP member failed size or CRC verification"));
                }
            }
        }
    }
    Ok(())
}

fn verify_preserved(
    original: &File,
    old: &ZipFileEntry<'_>,
    output: &File,
    new: &ZipFileEntry<'_>,
) -> io::Result<()> {
    if old.name_raw() != new.name_raw()
        || old.is_dir() != new.is_dir()
        || old.size() != new.size()
        || old.compressed_size() != new.compressed_size()
        || old.compression() != new.compression()
        || old.crc32() != new.crc32()
        || old.comment() != new.comment()
        || old.last_modified() != new.last_modified()
        || old.system() != new.system()
        || old.external_attributes() != new.external_attributes()
        || extra_metadata(original, old)? != extra_metadata(output, new)?
    {
        return Err(invalid(
            "rewriting the ZIP would change metadata of a retained entry",
        ));
    }
    Ok(())
}

fn extra_metadata(
    file: &File,
    entry: &ZipFileEntry<'_>,
) -> io::Result<([u16; 3], Vec<u8>, Vec<u8>)> {
    let mut central = [0; 46];
    file.read_exact_at(&mut central, entry.central_header_start())?;
    let mut local = [0; 30];
    file.read_exact_at(&mut local, entry.header_start())?;
    let read_extra = |offset, name_len, length| {
        let mut extra = vec![0; length];
        file.read_exact_at(&mut extra, offset + u64::from(name_len))?;
        Ok::<_, io::Error>(extra)
    };
    let extra_len = number(&central, 30);
    let comment_len = number(&central, 32);
    Ok((
        [number(&central, 36), extra_len, comment_len],
        read_extra(
            entry.central_header_start() + 46,
            number(&central, 28),
            usize::from(extra_len) + usize::from(comment_len),
        )?,
        read_extra(
            entry.header_start() + 30,
            number(&local, 26),
            usize::from(number(&local, 28)),
        )?,
    ))
}

fn number(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn entry_path(entry: &ZipFileEntry<'_>) -> io::Result<PathBuf> {
    let name = std::str::from_utf8(entry.name_raw()).map_err(io::Error::other)?;
    let kind = entry.unix_mode().unwrap_or_default() & 0o170_000;
    if entry.encrypted()
        || entry.name()? != name
        || !matches!(
            (entry.is_dir(), kind),
            (_, 0) | (true, 0o040_000) | (false, 0o100_000)
        )
        || !matches!(
            entry.compression(),
            CompressionMethod::Stored | CompressionMethod::Deflated
        )
    {
        return Err(invalid(
            "ZIP has encrypted, special, or unsupported entries",
        ));
    }
    let path = PathBuf::from(if entry.is_dir() {
        name.strip_suffix('/').unwrap_or(name)
    } else {
        name
    });
    member_name(&path)?;
    Ok(path)
}

fn member_name(path: &Path) -> io::Result<&str> {
    let name = path
        .to_str()
        .ok_or_else(|| invalid("archive contains an invalid or oversized member name"))?;
    if name.len() > 1023
        || name.contains(['\\', '\0', ':'])
        || name.split('/').count() > 32
        || name
            .split('/')
            .any(|part| part.is_empty() || part.len() > 255 || part == "." || part == "..")
    {
        return Err(invalid("archive contains an unsafe member path"));
    }
    Ok(name)
}

fn open_file(path: &Path, writable: bool) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(writable)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(invalid("Expected a regular file."));
    }
    Ok(file)
}

struct Input<'a> {
    file: BufReader<&'a File>,
    budget: &'a Cell<u64>,
    cancel: &'a AtomicBool,
}

impl Read for Input<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        check_cancel(self.cancel)?;
        let remaining = self.budget.get();
        if remaining == 0 {
            return Err(invalid("ZIP exceeded its read budget"));
        }
        let limit = buffer
            .len()
            .min(usize::try_from(remaining).unwrap_or(usize::MAX));
        let size = self.file.read(&mut buffer[..limit])?;
        self.budget.set(remaining - size as u64);
        Ok(size)
    }
}

impl Seek for Input<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        check_cancel(self.cancel)?;
        self.file.seek(position)
    }
}

fn read_zip<'a>(
    file: &'a File,
    cancel: &'a AtomicBool,
    budget: &'a Cell<u64>,
) -> io::Result<ZipArchive<Input<'a>>> {
    if file.metadata()?.len() > MAX_ZIP {
        return Err(invalid("ZIP exceeds the 1 GiB archive limit"));
    }
    let zip = ZipArchive::new(Input {
        file: BufReader::new(file),
        budget,
        cancel,
    })?;
    if zip.len() > MAX_ENTRIES
        || zip.offset() != 0
        || zip.raw_zip64_extensible_data_sector().is_some()
    {
        return Err(invalid("ZIP has an unsupported archive layout"));
    }
    archive::check_zip_count(file, zip.central_directory_start(), zip.len())?;
    budget.set(MAX_ZIP * 2);
    Ok(zip)
}

fn transfer(
    mut input: impl Read,
    output: &mut impl Write,
    buffer: &mut [u8],
    cancel: &AtomicBool,
) -> io::Result<u64> {
    let mut copied = 0;
    loop {
        check_cancel(cancel)?;
        let count = input.read(buffer)?;
        if count == 0 {
            return Ok(copied);
        }
        output.write_all(&buffer[..count])?;
        copied += count as u64;
    }
}

fn identity(metadata: &Metadata) -> (u64, u64) {
    (metadata.dev(), metadata.ino())
}

fn same_version(before: &Metadata, now: &Metadata) -> bool {
    identity(before) == identity(now)
        && before.len() == now.len()
        && before.mode() == now.mode()
        && before.nlink() == now.nlink()
        && (before.mtime(), before.mtime_nsec()) == (now.mtime(), now.mtime_nsec())
        && (before.ctime(), before.ctime_nsec()) == (now.ctime(), now.ctime_nsec())
}

fn check_cancel(cancel: &AtomicBool) -> io::Result<()> {
    // Standard copy routines retry Interrupted, so a cancelled reader must use a different error.
    if cancel.load(Relaxed) {
        Err(io::Error::other(tr("ZIP write cancelled")))
    } else {
        Ok(())
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, tr(message))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(path: &Path, member: &str) -> io::Result<String> {
        let mut zip = ZipArchive::new(File::open(path)?)?;
        let mut text = String::new();
        zip.by_name(member)?.read_to_string(&mut text)?;
        Ok(text)
    }

    #[test]
    fn creates_updates_and_deletes_members_without_losing_other_entries() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("bundle.zip");
        let original = temp.path().join("original");
        fs::create_dir(&original)?;
        let folder = original.join("folder");
        fs::create_dir(&folder)?;
        fs::write(folder.join("keep"), "retained")?;
        fs::write(folder.join("replace"), "old")?;
        let cancel = AtomicBool::new(false);
        assert_eq!(
            apply(
                Change::Create {
                    path: path.clone(),
                    sources: vec![folder]
                },
                &cancel,
                None
            )?,
            3
        );
        let update = temp.path().join("update");
        fs::create_dir_all(update.join("folder"))?;
        fs::write(update.join("folder/replace"), "new")?;
        fs::write(update.join("folder/add"), "added")?;
        assert_eq!(
            apply(
                Change::Add {
                    path: path.clone(),
                    directory: PathBuf::new(),
                    sources: vec![update.join("folder")],
                },
                &cancel,
                None
            )?,
            2
        );
        assert_eq!(read(&path, "folder/keep")?, "retained");
        assert_eq!(read(&path, "folder/replace")?, "new");
        assert_eq!(read(&path, "folder/add")?, "added");
        assert_eq!(
            apply(
                Change::Delete {
                    path: path.clone(),
                    members: vec!["folder".into()]
                },
                &cancel,
                None
            )?,
            4
        );
        assert!(ZipArchive::new(File::open(path)?)?.is_empty());
        Ok(())
    }

    #[test]
    fn disk_full_and_cancel_before_publish_leave_original_unchanged() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("bundle.zip");
        let source = temp.path().join("item");
        fs::write(&source, "original")?;
        let cancel = AtomicBool::new(false);
        apply(
            Change::Create {
                path: path.clone(),
                sources: vec![source],
            },
            &cancel,
            None,
        )?;
        let bytes = fs::read(&path)?;
        let change = || Change::Delete {
            path: path.clone(),
            members: vec!["item".into()],
        };
        let error = apply_before_publish(change(), &cancel, None, || {
            Err(io::Error::from_raw_os_error(libc::ENOSPC))
        })
        .unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::ENOSPC));
        assert_eq!(fs::read(&path)?, bytes);

        let result = apply_before_publish(change(), &cancel, None, || {
            cancel.store(true, Relaxed);
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(fs::read(&path)?, bytes);
        assert_eq!(fs::read_dir(temp.path())?.count(), 2);
        Ok(())
    }

    #[test]
    fn archive_and_member_metadata_survive_a_rewrite() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("bundle.zip");
        let mut writer = ZipWriter::new(File::create(&path)?);
        writer.set_raw_comment(Box::from(&b"archive comment"[..]))?;
        writer.start_file(
            "retained",
            SimpleFileOptions::default()
                .unix_permissions(0o640)
                .compression_method(CompressionMethod::Deflated)
                .into_full_options()
                .with_file_comment("entry comment"),
        )?;
        writer.write_all(b"compressed original")?;
        writer.start_file("delete", SimpleFileOptions::default())?;
        writer.finish()?;
        let mut zip = ZipArchive::new(File::open(&path)?)?;
        let mut raw = Vec::new();
        zip.by_index_raw(0)?.read_to_end(&mut raw)?;
        let cancel = AtomicBool::new(false);
        apply(
            Change::Delete {
                path: path.clone(),
                members: vec!["delete".into()],
            },
            &cancel,
            None,
        )?;
        let mut zip = ZipArchive::new(File::open(&path)?)?;
        assert_eq!(zip.comment(), b"archive comment");
        let mut kept = zip.by_index_raw(0)?;
        assert_eq!(kept.comment(), "entry comment");
        assert_eq!(kept.unix_mode().unwrap() & 0o777, 0o640);
        let mut after = Vec::new();
        kept.read_to_end(&mut after)?;
        assert_eq!(after, raw);
        Ok(())
    }

    #[test]
    fn create_never_replaces_a_destination_created_during_staging() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("bundle.zip");
        let source = temp.path().join("item");
        fs::write(&source, "original")?;
        let cancel = AtomicBool::new(false);
        let change = Change::Create {
            path: path.clone(),
            sources: vec![source],
        };
        let error = apply_before_publish(change, &cancel, None, || fs::write(&path, b"external"))
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&path)?, b"external");
        Ok(())
    }

    #[test]
    fn rejects_creating_the_zip_inside_its_selected_directory() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("bundle.zip");
        let result = apply(
            Change::Create {
                path: path.clone(),
                sources: vec![temp.path().to_path_buf()],
            },
            &AtomicBool::new(false),
            None,
        );
        assert!(result.is_err());
        assert!(!path.exists());
        assert_eq!(fs::read_dir(temp.path())?.count(), 0);
        Ok(())
    }

    #[test]
    fn a_racing_archive_change_is_never_overwritten() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("bundle.zip");
        let source = temp.path().join("item");
        fs::write(&source, "original")?;
        let cancel = AtomicBool::new(false);
        apply(
            Change::Create {
                path: path.clone(),
                sources: vec![source],
            },
            &cancel,
            None,
        )?;
        let change = Change::Delete {
            path: path.clone(),
            members: vec!["item".into()],
        };
        let result = apply_before_publish(change, &cancel, None, || fs::write(&path, b"external"));
        assert!(result.is_err());
        assert_eq!(fs::read(&path)?, b"external");
        Ok(())
    }
}
