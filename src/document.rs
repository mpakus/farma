use crate::{encoding::Encoding, i18n};
use std::ffi::CStr;
use std::fs::{self, File, Metadata, OpenOptions, Permissions};
use std::io::{self, Read, Write};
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

pub(crate) struct Document {
    path: PathBuf,
    target: PathBuf,
    base: Option<Metadata>,
    replaced: Option<(u64, u64)>,
    pub(crate) encoding: Encoding,
    newline: &'static str,
    text: String,
}

pub(crate) struct Overwrite {
    target: PathBuf,
    base: Metadata,
}

impl Document {
    #[cfg(test)]
    pub(crate) fn open(path: PathBuf) -> io::Result<Self> {
        Self::open_as(path, None)
    }

    pub(crate) fn open_as(path: PathBuf, selected: Option<Encoding>) -> io::Result<Self> {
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
        let detected = Encoding::detect(&bytes);
        // Reopening chooses a decoder. Only Save As changes the file's signature.
        let encoding = match selected.unwrap_or(detected) {
            Encoding::Utf8 if selected.is_none() => Encoding::guess_without_bom(&bytes),
            Encoding::Utf8 | Encoding::Utf8Bom if detected == Encoding::Utf8Bom => detected,
            Encoding::Utf8Bom => Encoding::Utf8,
            Encoding::Utf16Le | Encoding::Utf16LeRaw if detected == Encoding::Utf16Le => detected,
            Encoding::Utf16Le => Encoding::Utf16LeRaw,
            Encoding::Utf16Be | Encoding::Utf16BeRaw if detected == Encoding::Utf16Be => detected,
            Encoding::Utf16Be => Encoding::Utf16BeRaw,
            other => other,
        };
        let text = if matches!(encoding, Encoding::Utf8 | Encoding::Utf8Bom) {
            bytes.drain(..encoding.bom().len());
            String::from_utf8(bytes).ok()
        } else {
            encoding.strict(&bytes).map(std::borrow::Cow::into_owned)
        };
        let text = text.ok_or_else(|| invalid(i18n::tr("Invalid text for this encoding")))?;
        check_text(&text)?;
        Ok(Self {
            path,
            target,
            base: Some(base),
            replaced: None,
            encoding,
            newline: preferred_newline(&text, "\n"),
            text,
        })
    }

    pub(crate) fn new_file(path: PathBuf) -> io::Result<Self> {
        let path = std::path::absolute(path)?;
        let name = path
            .file_name()
            .ok_or_else(|| invalid(i18n::tr("enter a file name")))?;
        let target = fs::canonicalize(path.parent().expect("named file has a parent"))?.join(name);
        match fs::symlink_metadata(&target) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
            Ok(_) => return Err(conflict(i18n::tr("file changed on disk"))),
        }
        Ok(Self {
            path,
            target,
            base: None,
            replaced: None,
            encoding: Encoding::Utf8,
            newline: "\n",
            text: String::new(),
        })
    }

    pub(crate) fn matches_source(&self, encoding: Option<Encoding>) -> bool {
        encoding.is_none_or(|e| self.encoding == e)
            && self.base.as_ref().is_some_and(|base| {
                fs::metadata(&self.path).is_ok_and(|current| same_version(base, &current))
            })
    }

    pub(crate) fn is_new(&self) -> bool {
        self.base.is_none()
    }

    pub(crate) fn take_replaced_id(&mut self) -> Option<(u64, u64)> {
        self.replaced.take()
    }

    pub(crate) fn disk_id(&self) -> Option<(u64, u64)> {
        self.base.as_ref().map(|m| (m.dev(), m.ino()))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn take_text(&mut self) -> String {
        std::mem::take(&mut self.text)
    }

    pub(crate) fn set_newline(&mut self, newline: &'static str) {
        self.newline = newline;
    }

    pub(crate) fn newline(&self) -> &'static str {
        self.newline
    }

    pub(crate) fn save(&mut self, text: &str) -> io::Result<()> {
        self.save_in_place(text, self.encoding)
    }

    fn save_in_place(&mut self, text: &str, encoding: Encoding) -> io::Result<()> {
        let Some(base) = self.base.clone() else {
            return self.publish_new(self.path.clone(), text, encoding);
        };
        if base.nlink() > 1 {
            return Err(conflict(i18n::tr("save would detach this hard link")));
        }
        self.replace(text, &base, encoding)
    }

    pub(crate) fn prepare_overwrite(&self) -> io::Result<Overwrite> {
        if self.is_new() {
            return Err(conflict(i18n::tr("file changed on disk")));
        }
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
        self.replace(text, &base, self.encoding)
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

    fn replace(&mut self, text: &str, expected: &Metadata, encoding: Encoding) -> io::Result<()> {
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
        let bytes = encoded_text(encoding, text)?;
        let (mut staged, directory) = start_stage(parent)?;
        staged.write_all(encoding.bom())?;
        staged.write_all(&bytes)?;
        preserve_metadata(&original, staged.as_file(), expected)?;
        staged.as_file().sync_all()?;
        check_parent(parent, &directory)?;
        if !same_version(expected, &self.current_target()?.metadata()?) {
            return Err(conflict(i18n::tr("file changed while saving")));
        }
        let published = staged.persist(&self.target).map_err(|error| error.error)?;
        self.base = Some(published.metadata()?);
        self.replaced = Some((expected.dev(), expected.ino()));
        self.encoding = encoding;
        self.newline = preferred_newline(text, self.newline);
        // Rename has committed even if this filesystem cannot sync directories.
        let _ = directory.sync_all();
        Ok(())
    }

    pub(crate) fn save_as(
        &mut self,
        path: PathBuf,
        text: &str,
        encoding: Encoding,
    ) -> io::Result<()> {
        if path.as_os_str().is_empty() {
            return self.save_in_place(text, encoding);
        }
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
        if path == self.path {
            return self.save_in_place(text, encoding);
        }
        self.publish_new(path, text, encoding)
    }

    fn publish_new(&mut self, path: PathBuf, text: &str, encoding: Encoding) -> io::Result<()> {
        let parent = path.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, i18n::tr("invalid save path"))
        })?;
        let name = path.file_name().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, i18n::tr("enter a file name"))
        })?;
        let actual_parent = fs::canonicalize(parent)?;
        let target = actual_parent.join(name);
        if path == self.path && target != self.target {
            return Err(conflict(i18n::tr(
                "destination directory link changed while saving",
            )));
        }
        let bytes = encoded_text(encoding, text)?;
        let (mut staged, directory) = start_stage(&actual_parent)?;
        staged.write_all(encoding.bom())?;
        staged.write_all(&bytes)?;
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
        self.base = Some(published.metadata()?);
        self.path = path;
        self.target = target;
        self.encoding = encoding;
        self.newline = preferred_newline(text, self.newline);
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

fn encoded_text(encoding: Encoding, text: &str) -> io::Result<std::borrow::Cow<'_, [u8]>> {
    check_text(text)?;
    let bytes = encoding.encode(text)?;
    if bytes.len() + encoding.bom().len() > MAX_TEXT_BYTES {
        return Err(size_error());
    }
    Ok(bytes)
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

fn preferred_newline(text: &str, fallback: &'static str) -> &'static str {
    let bytes = text.as_bytes();
    match bytes.iter().position(|byte| matches!(byte, b'\r' | b'\n')) {
        Some(index) if bytes[index..].starts_with(b"\r\n") => "\r\n",
        Some(index) if bytes[index] == b'\r' => "\r",
        Some(_) => "\n",
        None => fallback,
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
            fixture.write_all(encoding.bom())?;
            fixture.write_all(&encoding.encode(text)?)?;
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
    fn opening_with_a_unicode_decoder_preserves_the_source_signature() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("text");
        let text = "Я🙂\r\n";
        for (plain, signed) in [
            (Encoding::Utf8, Encoding::Utf8Bom),
            (Encoding::Utf16LeRaw, Encoding::Utf16Le),
            (Encoding::Utf16BeRaw, Encoding::Utf16Be),
        ] {
            for actual in [plain, signed] {
                let mut bytes = actual.bom().to_vec();
                bytes.extend_from_slice(&actual.encode(text)?);
                fs::write(&path, &bytes)?;
                for selected in [plain, signed] {
                    let mut document = Document::open_as(path.clone(), Some(selected))?;
                    assert_eq!(document.encoding, actual);
                    assert_eq!(document.take_text(), text);
                    document.save(text)?;
                    assert_eq!(fs::read(&path)?, bytes);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn conversion_only_updates_encoding_after_a_successful_publish() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("notes");
        // Windows-1251: "Привет" and a mix of the three line endings.
        let original = b"\xcf\xf0\xe8\xe2\xe5\xf2\r\nA\nB\r";
        fs::write(&path, original)?;
        let mut document = Document::open_as(path.clone(), Some(Encoding::Windows1251))?;
        let text = document.take_text();
        assert_eq!(text, "Привет\r\nA\nB\r");
        let occupied = dir.path().join("occupied");
        fs::write(&occupied, b"keep")?;
        for destination in [PathBuf::new(), "new".into()] {
            assert!(
                document
                    .save_as(destination, "🙂", Encoding::Cp866)
                    .is_err()
            );
        }
        assert!(
            document
                .save_as(occupied.clone(), &text, Encoding::Utf8Bom)
                .is_err()
        );
        assert_eq!(document.encoding, Encoding::Windows1251);
        assert_eq!(document.path(), path);
        assert_eq!(fs::read(&path)?, original);
        assert_eq!(fs::read(occupied)?, b"keep");
        assert!(!dir.path().join("new").exists());
        document.save_as(PathBuf::new(), &text, Encoding::Cp866)?;
        let oem = b"\x8f\xe0\xa8\xa2\xa5\xe2\r\nA\nB\r";
        assert_eq!(fs::read(&path)?, oem);
        document.save_as("copy".into(), &text, Encoding::Utf8Bom)?;
        assert_eq!(document.encoding, Encoding::Utf8Bom);
        document.save("Привет!")?;
        assert_eq!(
            fs::read(document.path())?,
            [Encoding::Utf8Bom.bom(), "Привет!".as_bytes()].concat()
        );
        assert_eq!(fs::read(&path)?, oem);
        Ok(())
    }

    #[test]
    fn in_place_conversion_checks_file_identity_and_hard_links() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("note");
        fs::write(&path, "original")?;
        let mut document = Document::open(path.clone())?;
        fs::write(&path, "outside edit")?;
        assert!(
            document
                .save_as(PathBuf::new(), "original", Encoding::Utf16Be)
                .is_err()
        );
        assert_eq!(fs::read(&path)?, b"outside edit");
        fs::hard_link(&path, dir.path().join("alias"))?;
        let mut document = Document::open(path.clone())?;
        assert!(
            document
                .save_as(path.clone(), "edited", Encoding::Utf16Be)
                .is_err()
        );
        assert!(
            document
                .save_as("alias".into(), "edited", Encoding::Utf16Be)
                .is_err()
        );
        assert_eq!(fs::read(&path)?, b"outside edit");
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
        assert!(
            document
                .save_as("alias".into(), "edited", Encoding::Utf8)
                .is_err()
        );
        document.save_as("copy".into(), "edited", Encoding::Utf8)?;
        assert_eq!(fs::read_to_string(document.path())?, "edited");
        assert_eq!(fs::read_to_string(&source)?, "original");

        let mut document = Document::open(source.clone())?;
        document.overwrite(document.prepare_overwrite()?, "replaced")?;
        assert_eq!(fs::read_to_string(&source)?, "replaced");
        assert_eq!(fs::read_to_string(&alias)?, "original");
        Ok(())
    }

    #[test]
    fn guesses_legacy_text_after_long_ascii_prefix_and_honors_manual_override() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("legacy.txt");
        let text = format!("{}\r\nПривет мир\n", "a".repeat(70_000));
        for encoding in [Encoding::Windows1251, Encoding::Cp866] {
            let bytes = encoding.encode(&text)?;
            fs::write(&path, &bytes)?;
            let mut document = Document::open(path.clone())?;
            assert_eq!(document.encoding, encoding);
            assert_eq!(document.take_text(), text);
            document.save(&text)?;
            assert_eq!(fs::read(&path)?, bytes.as_ref());
            assert!(Document::open_as(path.clone(), Some(Encoding::Utf8)).is_err());
        }
        Ok(())
    }

    #[test]
    fn rejects_invalid_and_oversized_input() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("invalid");
        for bytes in [
            &b"binary\x00"[..],
            b"bad\x00data",
            b"\x00\x00\x00\x00",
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
