use crate::i18n;
use std::ffi::CStr;
use std::fs::{self, File, Metadata, OpenOptions, Permissions};
use std::io::{self, BufWriter, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use rustix::fs::{
    XattrFlags, fchown, fgetxattr, fgetxattr_query, flistxattr, flistxattr_query, fsetxattr,
};
use rustix::io::Errno;
use rustix::process::{Gid, Uid};
use tempfile::NamedTempFile;

pub(crate) const MAX_TEXT_BYTES: usize = 8 * 1024 * 1024;
const MAX_METADATA_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy)]
enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
}

pub(crate) struct Document {
    path: PathBuf,
    target: PathBuf,
    base: Metadata,
    encoding: Encoding,
    newline: &'static str,
    text: String,
}

pub(crate) struct Overwrite {
    target: PathBuf,
    base: Metadata,
}

impl Document {
    pub(crate) fn open(path: PathBuf) -> io::Result<Self> {
        let path = std::path::absolute(path)?;
        let target = fs::canonicalize(&path)?;
        let mut input = open_regular(&target, false)?;
        let base = input.metadata()?;
        if base.len() > MAX_TEXT_BYTES as u64 {
            return Err(size_error());
        }
        let mut bytes = Vec::new();
        (&mut input)
            .take(MAX_TEXT_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_TEXT_BYTES {
            return Err(size_error());
        }
        if fs::canonicalize(&path)? != target
            || !same_version(&base, &input.metadata()?)
            || !same_version(&base, &fs::symlink_metadata(&target)?)
        {
            return Err(conflict(i18n::tr("file changed while opening")));
        }
        let (encoding, text) = decode(bytes)?;
        Ok(Self {
            path,
            target,
            base,
            encoding,
            newline: preferred_newline(&text),
            text,
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn take_text(&mut self) -> String {
        std::mem::take(&mut self.text)
    }

    pub(crate) fn newline(&self) -> &'static str {
        self.newline
    }

    pub(crate) fn save(&mut self, text: &str) -> io::Result<()> {
        if self.base.nlink() > 1 {
            return Err(conflict(i18n::tr("save would detach this hard link")));
        }
        self.replace(text, &self.base.clone())
    }

    pub(crate) fn prepare_overwrite(&self) -> io::Result<Overwrite> {
        let file = self.current_target()?;
        Ok(Overwrite {
            target: self.target.clone(),
            base: file.metadata()?,
        })
    }

    pub(crate) fn overwrite(&mut self, approval: Overwrite, text: &str) -> io::Result<()> {
        let Overwrite { target, base } = approval;
        if target != self.target {
            return Err(conflict(i18n::tr(
                "save target no longer matches the confirmation",
            )));
        }
        self.replace(text, &base)
    }

    fn current_target(&self) -> io::Result<File> {
        let resolved = fs::canonicalize(&self.path).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                conflict(i18n::tr("the original file is missing; use Save As"))
            } else {
                error
            }
        })?;
        if resolved != self.target {
            return Err(conflict(i18n::tr(
                "file link changed; reload or use Save As",
            )));
        }
        open_regular(&self.target, true)
    }

    fn replace(&mut self, text: &str, expected: &Metadata) -> io::Result<()> {
        let original = self.current_target()?;
        if !same_version(expected, &original.metadata()?) {
            return Err(conflict(i18n::tr("file changed on disk")));
        }
        if expected.mode() & 0o7000 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                i18n::tr("refusing to replace a file with special mode bits; use Save As"),
            ));
        }
        let parent = self.target.parent().expect("regular file has a parent");
        let (mut staged, directory) = start_stage(parent)?;
        write_text(staged.as_file_mut(), self.encoding, text)?;
        preserve_metadata(&original, staged.as_file(), expected)?;
        staged.as_file().sync_all()?;
        check_parent(parent, &directory)?;
        if !same_version(expected, &self.current_target()?.metadata()?) {
            return Err(conflict(i18n::tr("file changed while saving")));
        }
        let published = staged.persist(&self.target).map_err(|error| error.error)?;
        self.base = published.metadata()?;
        self.newline = preferred_newline(text);
        // Rename has committed even if this filesystem cannot sync directories.
        let _ = directory.sync_all();
        Ok(())
    }

    pub(crate) fn save_as(&mut self, path: PathBuf, text: &str) -> io::Result<()> {
        let name = path
            .as_os_str()
            .as_bytes()
            .rsplit(|byte| *byte == b'/')
            .next();
        if matches!(name, None | Some(b"" | b"." | b"..")) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                i18n::tr("enter a file name"),
            ));
        }
        let path = self
            .path
            .parent()
            .expect("regular file has a parent")
            .join(path);
        let parent = path.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, i18n::tr("invalid save path"))
        })?;
        let name = path.file_name().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, i18n::tr("enter a file name"))
        })?;
        let actual_parent = fs::canonicalize(parent)?;
        let target = actual_parent.join(name);
        let (mut staged, directory) = start_stage(&actual_parent)?;
        write_text(staged.as_file_mut(), self.encoding, text)?;
        staged.as_file().sync_all()?;
        check_parent(&actual_parent, &directory)?;
        if fs::canonicalize(parent)? != actual_parent {
            return Err(conflict(i18n::tr(
                "destination directory link changed while saving",
            )));
        }
        let published = staged
            .persist_noclobber(&target)
            .map_err(|error| error.error)?;
        self.base = published.metadata()?;
        self.path = path;
        self.target = target;
        self.newline = preferred_newline(text);
        let _ = directory.sync_all();
        Ok(())
    }
}

fn open_regular(path: &Path, writable: bool) -> io::Result<File> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(invalid(i18n::tr(
            "F4 requires a regular text file; use F3 to view",
        )));
    }
    let file = OpenOptions::new()
        .read(true)
        .write(writable)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(invalid(i18n::tr(
            "file was replaced by a non-regular entry",
        )));
    }
    Ok(file)
}

fn start_stage(parent: &Path) -> io::Result<(NamedTempFile, File)> {
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(parent)?;
    let staged = tempfile::Builder::new()
        .prefix(".farma-edit-")
        .tempfile_in(parent)?;
    Ok((staged, directory))
}

fn check_parent(parent: &Path, directory: &File) -> io::Result<()> {
    let before = directory.metadata()?;
    let now = fs::symlink_metadata(parent)?;
    if (before.dev(), before.ino()) == (now.dev(), now.ino()) {
        Ok(())
    } else {
        Err(conflict(i18n::tr(
            "destination directory changed while saving",
        )))
    }
}

fn same_version(before: &Metadata, now: &Metadata) -> bool {
    (
        before.dev(),
        before.ino(),
        before.len(),
        before.mode(),
        before.nlink(),
    ) == (now.dev(), now.ino(), now.len(), now.mode(), now.nlink())
        && (before.mtime(), before.mtime_nsec()) == (now.mtime(), now.mtime_nsec())
        && (before.ctime(), before.ctime_nsec()) == (now.ctime(), now.ctime_nsec())
}

pub(crate) fn preserve_metadata(
    original: &File,
    staged: &File,
    source: &Metadata,
) -> io::Result<()> {
    let output = staged.metadata()?;
    if (source.uid(), source.gid()) != (output.uid(), output.gid()) {
        fchown(
            staged,
            Some(Uid::from_raw(source.uid())),
            Some(Gid::from_raw(source.gid())),
        )?;
    }
    staged.set_permissions(Permissions::from_mode(source.mode() & 0o777))?;

    let names_len = match flistxattr_query(original) {
        Ok(0) | Err(Errno::NOTSUP) => return Ok(()),
        Ok(size) if size <= MAX_METADATA_BYTES => size,
        Ok(_) => return Err(invalid(i18n::tr("file metadata exceeds the save limit"))),
        Err(error) => return Err(error.into()),
    };
    let mut remaining = MAX_METADATA_BYTES - names_len;
    let mut names = vec![0; names_len];
    let used = flistxattr(original, &mut names[..])?;
    for name in names[..used].split_inclusive(|byte| *byte == 0) {
        let name = CStr::from_bytes_with_nul(name).map_err(io::Error::other)?;
        if name == c"security.capability" {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                i18n::tr("refusing to replace a file with execution capabilities; use Save As"),
            ));
        }
        let size = fgetxattr_query(original, name)?;
        if size > remaining {
            return Err(invalid(i18n::tr("file metadata exceeds the save limit")));
        }
        let mut value = vec![0; size.max(1)];
        let used = fgetxattr(original, name, &mut value[..])?;
        if used > size {
            return Err(conflict(i18n::tr("file metadata changed while saving")));
        }
        fsetxattr(staged, name, &value[..used], XattrFlags::empty())?;
        remaining -= size;
    }
    Ok(())
}

fn decode(mut bytes: Vec<u8>) -> io::Result<(Encoding, String)> {
    let (encoding, text) = if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        let little_endian = bytes[0] == 0xff;
        let encoding = if little_endian {
            Encoding::Utf16Le
        } else {
            Encoding::Utf16Be
        };
        let mut pairs = bytes[2..].chunks_exact(2);
        if !pairs.remainder().is_empty() {
            return Err(invalid(i18n::tr("invalid UTF-16; use F3 to view")));
        }
        let units: Vec<_> = pairs
            .by_ref()
            .map(|p| {
                if little_endian {
                    u16::from_le_bytes([p[0], p[1]])
                } else {
                    u16::from_be_bytes([p[0], p[1]])
                }
            })
            .collect();
        let text = String::from_utf16(&units)
            .map_err(|_| invalid(i18n::tr("invalid UTF-16; use F3 to view")))?;
        (encoding, text)
    } else {
        let encoding = if bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
            bytes.drain(..3);
            Encoding::Utf8Bom
        } else {
            Encoding::Utf8
        };
        let text = String::from_utf8(bytes)
            .map_err(|_| invalid(i18n::tr("unsupported text encoding; use F3 to view")))?;
        (encoding, text)
    };
    check_text(&text)?;
    Ok((encoding, text))
}

fn write_text(file: &mut File, encoding: Encoding, text: &str) -> io::Result<()> {
    check_text(text)?;
    let size = match encoding {
        Encoding::Utf8 => text.len(),
        Encoding::Utf8Bom => text.len() + 3,
        Encoding::Utf16Le | Encoding::Utf16Be => 2 + 2 * text.encode_utf16().count(),
    };
    if size > MAX_TEXT_BYTES {
        return Err(size_error());
    }
    let mut output = BufWriter::new(file);
    match encoding {
        Encoding::Utf8 => output.write_all(text.as_bytes())?,
        Encoding::Utf8Bom => {
            output.write_all(&[0xef, 0xbb, 0xbf])?;
            output.write_all(text.as_bytes())?;
        }
        Encoding::Utf16Le => {
            output.write_all(&[0xff, 0xfe])?;
            for unit in text.encode_utf16() {
                output.write_all(&unit.to_le_bytes())?;
            }
        }
        Encoding::Utf16Be => {
            output.write_all(&[0xfe, 0xff])?;
            for unit in text.encode_utf16() {
                output.write_all(&unit.to_be_bytes())?;
            }
        }
    }
    output.flush()
}

fn check_text(text: &str) -> io::Result<()> {
    if text.len() > MAX_TEXT_BYTES {
        return Err(size_error());
    }
    if text
        .chars()
        .any(|ch| ch.is_control() && !matches!(ch, '\t' | '\r' | '\n' | '\x0c'))
    {
        return Err(invalid(i18n::tr(
            "text contains unsupported control characters; use F3 to view",
        )));
    }
    Ok(())
}

fn preferred_newline(text: &str) -> &'static str {
    let bytes = text.as_bytes();
    match bytes.iter().position(|byte| matches!(byte, b'\r' | b'\n')) {
        Some(index) if bytes[index..].starts_with(b"\r\n") => "\r\n",
        Some(index) if bytes[index] == b'\r' => "\r",
        _ => "\n",
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn conflict(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::AlreadyExists, message)
}

fn size_error() -> io::Error {
    invalid(i18n::tr(
        "file exceeds the 8 MiB editor limit; use F3 to view",
    ))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn preserves_boms_endings_and_mode_when_saving() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("notes");
        let text = "🙂\r\nfirst\nsecond\rlast";
        for encoding in [
            Encoding::Utf8,
            Encoding::Utf8Bom,
            Encoding::Utf16Le,
            Encoding::Utf16Be,
        ] {
            let mut fixture = File::create(&path)?;
            write_text(&mut fixture, encoding, text)?;
            fixture.set_permissions(Permissions::from_mode(0o640))?;
            let before = fs::read(&path)?;
            let mut document = Document::open(path.clone())?;
            assert_eq!(document.path(), path);
            assert_eq!(document.newline(), "\r\n");
            assert_eq!(document.take_text(), text);
            document.save(text)?;
            assert_eq!(fs::read(&path)?, before);
            assert_eq!(fs::metadata(&path)?.mode() & 0o777, 0o640);

            document.save("edited\n")?;
            assert_eq!(Document::open(path.clone())?.take_text(), "edited\n");
        }
        Ok(())
    }

    #[test]
    fn overwrite_approval_names_the_version_seen_before_confirmation() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("notes");
        fs::write(&path, "original")?;
        let mut document = Document::open(path.clone())?;
        fs::write(&path, "external edit")?;
        assert_eq!(
            document.save("dirty buffer").unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        let approval = document.prepare_overwrite()?;
        fs::write(&path, "a later external edit")?;
        assert_eq!(
            document
                .overwrite(approval, "dirty buffer")
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read_to_string(&path)?, "a later external edit");
        document.overwrite(document.prepare_overwrite()?, "dirty buffer")?;
        assert_eq!(fs::read_to_string(&path)?, "dirty buffer");
        Ok(())
    }

    #[test]
    fn saves_through_verified_symlinks_and_refuses_retargeted_links() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let link = dir.path().join("link");
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        fs::write(&first, "first")?;
        fs::write(&second, "second")?;
        symlink("first", &link)?;
        let mut document = Document::open(link.clone())?;
        document.save("updated")?;
        assert_eq!(fs::read_to_string(&first)?, "updated");
        assert_eq!(fs::read_link(&link)?, Path::new("first"));
        fs::remove_file(&link)?;
        symlink("second", &link)?;
        assert!(document.save("wrong target").is_err());
        assert!(document.prepare_overwrite().is_err());
        assert_eq!(fs::read_to_string(&second)?, "second");
        Ok(())
    }

    #[test]
    fn hard_link_replacement_requires_approval_or_exclusive_save_as() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("source");
        let alias = dir.path().join("alias");
        fs::write(&source, "original")?;
        fs::hard_link(&source, &alias)?;
        let mut document = Document::open(source.clone())?;
        assert_eq!(
            document.save("edited").unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert!(document.save_as("alias".into(), "edited").is_err());
        document.save_as("copy".into(), "edited")?;
        assert_eq!(fs::read_to_string(document.path())?, "edited");
        assert_eq!(fs::read_to_string(&source)?, "original");

        let mut document = Document::open(source.clone())?;
        document.overwrite(document.prepare_overwrite()?, "replaced")?;
        assert_eq!(fs::read_to_string(&source)?, "replaced");
        assert_eq!(fs::read_to_string(&alias)?, "original");
        Ok(())
    }

    #[test]
    fn rejects_invalid_and_oversized_input() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("invalid");
        for bytes in [
            &b"binary\x00"[..],
            &[0xff],
            &[0xff, 0xfe, 0x00],
            &[0xfe, 0xff, 0xd8, 0x00],
        ] {
            fs::write(&path, bytes)?;
            assert!(Document::open(path.clone()).is_err());
        }
        File::create(&path)?.set_len(MAX_TEXT_BYTES as u64 + 1)?;
        assert!(Document::open(path.clone()).is_err());
        assert!(Document::open(dir.path().to_owned()).is_err());

        fs::write(&path, "original")?;
        let mut document = Document::open(path.clone())?;
        assert!(document.save("invalid\0text").is_err());
        assert_eq!(fs::read_to_string(&path)?, "original");
        Ok(())
    }

    #[test]
    fn file_with_special_mode_keeps_its_original_bytes() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("privileged");
        fs::write(&path, "original")?;
        fs::set_permissions(&path, Permissions::from_mode(0o1755))?;
        let mut document = Document::open(path.clone())?;
        assert_eq!(
            document.save("edited").unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(fs::read_to_string(&path)?, "original");
        Ok(())
    }

    #[test]
    fn preserves_supported_extended_attributes() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("notes");
        fs::write(&path, "original")?;
        let file = File::open(&path)?;
        let attr = "user.farma-test";
        match fsetxattr(&file, attr, b"saved", XattrFlags::empty()) {
            Ok(()) => {}
            Err(Errno::NOTSUP) => return Ok(()),
            Err(error) => return Err(error.into()),
        }
        let mut document = Document::open(path.clone())?;
        document.save("edited")?;
        let mut bytes = [0; 5];
        let used = fgetxattr(File::open(path)?, attr, &mut bytes[..])?;
        assert_eq!(&bytes[..used], b"saved");
        Ok(())
    }
}
