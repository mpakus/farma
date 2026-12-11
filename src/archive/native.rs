//! Read-only system libarchive adapter. All disk writes go through the host's Stage.
#![allow(unsafe_code)]

use super::{Format, MAX_ENTRIES, MAX_SCAN, MemberInfo, MemberTime, Visit, invalid, member_path};
use crate::i18n;
use libloading::Library;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::ptr::{self, NonNull};

// Values from libarchive 3's archive.h.
const RAW: c_int = 0x90000;
const RAR: c_int = 0xd0000;
const SEVEN_ZIP: c_int = 0xe0000;
const RAR5: c_int = 0x0010_0000;
const BZIP2: c_int = 2;
const XZ: c_int = 6;

type Handle = *mut c_void;

macro_rules! archive_api {
    ($($name:ident($($arg:ty),*) -> $ret:ty;)+) => {
        struct Api {
            $($name: unsafe extern "C" fn($($arg),*) -> $ret,)+
            _library: Library,
        }
        impl Api {
            fn load() -> io::Result<Self> {
                let unavailable = |_| invalid("This format needs the system libarchive 3 runtime.");
                #[cfg(target_os = "macos")]
                let name = "/usr/lib/libarchive.2.dylib";
                #[cfg(target_os = "linux")]
                let name = "libarchive.so.13";
                // SAFETY: load the platform ABI only in the decoder worker. Signatures
                // below match archive.h / archive_entry.h. Api owns the library for
                // the entire lifetime of every copied function pointer and handle.
                unsafe {
                    let lib = Library::new(name).map_err(unavailable)?;
                    Ok(Self {
                        $($name: *lib.get(concat!(stringify!($name), "\0").as_bytes()).map_err(unavailable)?,)+
                        _library: lib,
                    })
                }
            }
        }
    };
}
archive_api! {
    archive_read_new() -> Handle;
    archive_read_free(Handle) -> c_int;
    archive_read_support_format_by_code(Handle, c_int) -> c_int;
    archive_read_support_filter_by_code(Handle, c_int) -> c_int;
    archive_read_open_fd(Handle, c_int, usize) -> c_int;
    archive_filter_code(Handle, c_int) -> c_int;
    archive_filter_count(Handle) -> c_int;
    archive_read_next_header(Handle, *mut Handle) -> c_int;
    archive_read_data(Handle, *mut c_void, usize) -> isize;
    archive_error_string(Handle) -> *const c_char;
    archive_entry_pathname(Handle) -> *const c_char;
    archive_entry_filetype(Handle) -> libc::mode_t;
    archive_entry_hardlink(Handle) -> *const c_char;
    archive_entry_is_encrypted(Handle) -> c_int;
    archive_entry_size_is_set(Handle) -> c_int;
    archive_entry_size(Handle) -> i64;
    archive_entry_mtime_is_set(Handle) -> c_int;
    archive_entry_mtime(Handle) -> libc::time_t;
    archive_read_has_encrypted_entries(Handle) -> c_int;
}

pub(super) fn prepare_worker() {
    // SAFETY: called once during dedicated single-threaded worker startup. RAR
    // and 7z convert Unicode names to the C locale's encoding for pathname().
    unsafe {
        libc::setlocale(
            libc::LC_CTYPE,
            if cfg!(target_os = "macos") {
                c"en_US.UTF-8".as_ptr()
            } else {
                c"C.UTF-8".as_ptr()
            },
        );
    }
}

struct Reader<'a> {
    api: &'a Api,
    handle: NonNull<c_void>,
    _file: &'a File,
}

impl Drop for Reader<'_> {
    fn drop(&mut self) {
        // SAFETY: this uniquely owned handle came from archive_read_new.
        unsafe {
            (self.api.archive_read_free)(self.handle.as_ptr());
        }
    }
}

impl Reader<'_> {
    fn error(&self) -> io::Error {
        // SAFETY: libarchive owns this optional NUL-terminated message until its next call.
        let ptr = unsafe { (self.api.archive_error_string)(self.handle.as_ptr()) };
        if ptr.is_null() {
            return invalid("Invalid archive or unsupported archive variant.");
        }
        let detail = unsafe { CStr::from_ptr(ptr) }.to_string_lossy();
        let lower = detail.to_ascii_lowercase();
        if ["encrypt", "password", "passphrase"]
            .iter()
            .any(|word| lower.contains(word))
        {
            invalid("Encrypted archives are not supported.")
        } else {
            io::Error::other(i18n::format(
                "Invalid or unsupported archive: {0}",
                &[&detail],
            ))
        }
    }

    fn check(&self, status: c_int) -> io::Result<()> {
        if status == 0 {
            Ok(())
        } else {
            Err(self.error())
        }
    }

    fn next(&mut self) -> io::Result<Option<Handle>> {
        let mut entry = ptr::null_mut();
        // SAFETY: entry is writable. Its pointee is owned by the reader until next().
        let status =
            unsafe { (self.api.archive_read_next_header)(self.handle.as_ptr(), &raw mut entry) };
        if status == 1 {
            return Ok(None);
        } // ARCHIVE_EOF
        self.check(status)?;
        NonNull::new(entry)
            .map(|entry| Some(entry.as_ptr()))
            .ok_or_else(|| invalid("Invalid archive or unsupported archive variant."))
    }
}

impl Read for Reader<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        // SAFETY: bytes is writable for exactly bytes.len() bytes. The handle is open.
        let count = unsafe {
            (self.api.archive_read_data)(
                self.handle.as_ptr(),
                bytes.as_mut_ptr().cast(),
                bytes.len(),
            )
        };
        usize::try_from(count).map_err(|_| self.error())
    }
}

pub(super) fn visit(file: &File, format: Format, member: &mut Visit<'_>) -> io::Result<()> {
    // Cap native decoder dictionaries and metadata allocations in this isolated worker.
    #[cfg(target_os = "linux")]
    {
        use rustix::process::{Resource, getrlimit, setrlimit};
        let mut limit = getrlimit(Resource::As);
        let cap = 1024 * 1024 * 1024;
        limit.current = Some(limit.current.map_or(cap, |old| old.min(cap)));
        setrlimit(Resource::As, limit)?;
    }
    let (codec, filter) = match format {
        Format::TarXz => (RAW, XZ),
        Format::TarBz2 => (RAW, BZIP2),
        Format::SevenZip => (SEVEN_ZIP, 0),
        Format::Rar => {
            let mut signature = [0; 8];
            file.read_exact_at(&mut signature, 0)?;
            (
                if &signature == b"Rar!\x1a\x07\x01\x00" {
                    super::rar5::check(file)?;
                    RAR5
                } else {
                    // Legacy main header follows the seven-byte signature; bit 0 marks a volume.
                    let mut main = [0; 5];
                    file.read_exact_at(&mut main, 7)?;
                    if signature[..7] != *b"Rar!\x1a\x07\x00" || main[2] != 0x73 {
                        return Err(invalid("Invalid archive or unsupported archive variant."));
                    }
                    if main[3] & 1 != 0 {
                        return Err(invalid("Multi-volume archives are not supported."));
                    }
                    RAR
                },
                0,
            )
        }
        _ => unreachable!("native decoder format"),
    };
    let api = Api::load()?;
    // SAFETY: no arguments; nonnull result is immediately owned by Reader.
    let handle =
        NonNull::new(unsafe { (api.archive_read_new)() }).ok_or_else(io::Error::last_os_error)?;
    let mut reader = Reader {
        api: &api,
        handle,
        _file: file,
    };
    let ptr = handle.as_ptr();
    // SAFETY: all calls use the live handle and the fd kept open by Reader.
    unsafe {
        reader.check((api.archive_read_support_format_by_code)(ptr, codec))?;
        if filter != 0 {
            // ARCHIVE_WARN can indicate an external command fallback. Require a native codec.
            reader.check((api.archive_read_support_filter_by_code)(ptr, filter))?;
        }
        reader.check((api.archive_read_open_fd)(ptr, file.as_raw_fd(), 64 * 1024))?;
        if (api.archive_filter_code)(ptr, 0) != filter
            || (api.archive_filter_count)(ptr) != if filter == 0 { 1 } else { 2 }
        {
            return Err(invalid("Invalid archive or unsupported archive variant."));
        }
    }
    if codec == RAW {
        reader
            .next()?
            .ok_or_else(|| invalid("Invalid archive or unsupported archive variant."))?;
        return super::visit_tar(reader, member);
    }
    visit_entries(&mut reader, member)
}

fn visit_entries(reader: &mut Reader<'_>, member: &mut Visit<'_>) -> io::Result<()> {
    let api = reader.api;
    let mut remaining = MAX_SCAN;
    let mut count = 0;
    while let Some(entry) = reader.next()? {
        count += 1;
        if count > MAX_ENTRIES {
            return Err(invalid("archive has too many entries"));
        }
        // SAFETY: entry belongs to the current header. Copy all metadata and path
        // bytes before the reader advances. No archive-controlled path is opened.
        let (path, info) = unsafe {
            if (api.archive_entry_is_encrypted)(entry) != 0 {
                return Err(invalid("Encrypted archives are not supported."));
            }
            let kind = (api.archive_entry_filetype)(entry);
            let directory = kind == libc::S_IFDIR;
            if (!directory && kind != libc::S_IFREG)
                || !(api.archive_entry_hardlink)(entry).is_null()
            {
                continue;
            }
            let name = (api.archive_entry_pathname)(entry);
            if name.is_null() {
                return Err(invalid(
                    "archive contains an invalid or oversized member name",
                ));
            }
            let path = member_path(CStr::from_ptr(name).to_bytes())?;
            if directory && path.as_os_str().is_empty() {
                continue;
            }
            let size = if directory {
                0
            } else {
                u64::try_from((api.archive_entry_size)(entry))
                    .ok()
                    .filter(|_| (api.archive_entry_size_is_set)(entry) != 0)
                    .ok_or_else(|| invalid("Invalid archive or unsupported archive variant."))?
            };
            remaining = remaining
                .checked_sub(size)
                .ok_or_else(|| invalid("archive scan exceeds its byte limit"))?;
            let modified = u64::try_from((api.archive_entry_mtime)(entry))
                .ok()
                .filter(|_| (api.archive_entry_mtime_is_set)(entry) != 0)
                .map(MemberTime::Unix);
            (
                path,
                MemberInfo {
                    directory,
                    size,
                    modified,
                },
            )
        };
        member(&path, info, reader)?;
    }
    // SAFETY: reader remains live after EOF. Some codecs report encryption only at the end.
    if unsafe { (api.archive_read_has_encrypted_entries)(reader.handle.as_ptr()) } > 0 {
        return Err(invalid("Encrypted archives are not supported."));
    }
    Ok(())
}
