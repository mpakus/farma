use crate::i18n;
use std::env;
use std::fs::{self, Permissions};
use std::io::{self, Read, Write as _};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::Duration;

use rustix::fs::{OFlags, fcntl_setfl};
use rustix::process::{Pid, Resource, Rlimit, Signal, getrlimit, kill_process_group, setrlimit};
use tempfile::TempDir;

use super::{
    Budget, MIB, Page, Preview, TEXT_LIMIT, THUMBNAIL_SIZE, helper_image, invalid, text_lines,
};

pub(super) const THUMBNAIL_OUTPUT: usize = 256 * 1024;
pub(super) const METADATA_OUTPUT: usize = 32 * 1024;
const MAX_PDF_PAGE: usize = 10_000;
const WAIT_INTERVAL: Duration = Duration::from_millis(10);

pub(super) fn pdf(input: impl Read, page: usize, budget: &Budget<'_>) -> io::Result<Preview> {
    let (scratch, path) = spool(input, "document.pdf")?;
    let mut preview = Preview::new(i18n::tr("PDF preview"));
    let count = match run(
        "PDFINFO",
        "pdfinfo",
        &scratch,
        |cmd| cmd.arg(&path),
        METADATA_OUTPUT,
        budget,
    ) {
        Ok(output) => String::from_utf8_lossy(&output)
            .lines()
            .find_map(|line| line.strip_prefix("Pages:")?.trim().parse::<usize>().ok())
            .filter(|&pages| pages > 0),
        Err(error) => {
            budget.check()?;
            preview.lines.push(error.to_string());
            None
        }
    }
    .map(|pages| pages.min(MAX_PDF_PAGE));
    let page = page.clamp(1, count.unwrap_or(MAX_PDF_PAGE));
    let label = count.map_or_else(
        || i18n::format("Page {0}", &[&page]),
        |count| i18n::format("Page {0} of {1}", &[&page, &count]),
    );
    preview.lines.insert(0, label);
    preview.page = Some(Page {
        number: page,
        count,
    });
    let page = page.to_string();
    match run(
        "PDFTOTEXT",
        "pdftotext",
        &scratch,
        |cmd| {
            cmd.args(["-f", &page, "-l", &page, "-layout", "-enc", "UTF-8"])
                .arg(&path)
                .arg("-")
        },
        TEXT_LIMIT,
        budget,
    ) {
        Ok(output) => preview
            .lines
            .extend(text_lines(&String::from_utf8_lossy(&output))),
        Err(error) => {
            budget.check()?;
            preview.lines.push(error.to_string());
        }
    }
    let scale = THUMBNAIL_SIZE.to_string();
    let raster = run(
        "PDFTOPPM",
        "pdftoppm",
        &scratch,
        |cmd| {
            cmd.args([
                "-f",
                &page,
                "-l",
                &page,
                "-singlefile",
                "-scale-to",
                &scale,
                "-png",
            ])
            .arg(&path)
        },
        THUMBNAIL_OUTPUT,
        budget,
    )
    .and_then(|bytes| helper_image(bytes, THUMBNAIL_SIZE, false));
    match raster {
        Ok(image) => preview.thumbnail = Some(image),
        Err(error) => {
            budget.check()?;
            preview.lines.push(error.to_string());
        }
    }
    Ok(preview)
}

pub(super) fn scratch() -> io::Result<TempDir> {
    tempfile::Builder::new()
        .prefix("farma-preview-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir()
}

fn spool(mut input: impl Read, name: &str) -> io::Result<(TempDir, std::path::PathBuf)> {
    let scratch = scratch()?;
    let path = scratch.path().join(name);
    let mut file = fs::File::create(&path)?;
    io::copy(&mut input, &mut file)?;
    file.flush()?;
    Ok((scratch, path))
}

struct Running(Child, bool);

impl Drop for Running {
    fn drop(&mut self) {
        if self.1 {
            return;
        }
        if let Ok(pid) = i32::try_from(self.0.id())
            && let Some(group) = Pid::from_raw(pid)
        {
            let _ = kill_process_group(group, Signal::KILL);
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(super) fn run(
    name: &str,
    default: &str,
    scratch: &TempDir,
    args: impl FnOnce(&mut Command) -> &mut Command,
    limit: usize,
    budget: &Budget<'_>,
) -> io::Result<Vec<u8>> {
    budget.check()?;
    let variable = format!("FARMA_{name}");
    let mut command = match env::var_os(&variable) {
        Some(executable) if executable.is_empty() => return Err(missing(default)),
        Some(executable) if !Path::new(&executable).is_absolute() => {
            return Err(invalid(&i18n::format(
                "{0} must be an absolute executable path",
                &[&variable],
            )));
        }
        Some(executable) => Command::new(executable),
        None => Command::new(default),
    };
    command
        .process_group(0)
        .current_dir(scratch.path())
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    constrain(&mut command);
    let child = args(&mut command).spawn().map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            missing(default)
        } else {
            io::Error::new(
                error.kind(),
                i18n::format("{0} could not start: {1}", &[&default, &error]),
            )
        }
    })?;
    let mut child = Running(child, false);
    let mut stdout = child.0.stdout.take().expect("piped preview stdout");
    fcntl_setfl(&stdout, OFlags::NONBLOCK)?;
    let mut output = Vec::new();
    let mut bytes = [0; 8192];
    loop {
        budget.check()?;
        #[cfg(target_os = "macos")]
        check_resident_memory(child.0.id())?;
        match stdout.read(&mut bytes) {
            Ok(0) => break,
            Ok(read) if output.len() + read <= limit => output.extend_from_slice(&bytes[..read]),
            Ok(_) => {
                return Err(invalid(&i18n::format(
                    "{0} output exceeds the preview limit",
                    &[&default],
                )));
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => thread::sleep(WAIT_INTERVAL),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    loop {
        budget.check()?;
        #[cfg(target_os = "macos")]
        check_resident_memory(child.0.id())?;
        if let Some(status) = child.0.try_wait()? {
            child.1 = true;
            return if status.success() {
                Ok(output)
            } else {
                Err(io::Error::other(i18n::format(
                    "{0} failed ({1})",
                    &[&default, &status],
                )))
            };
        }
        thread::sleep(WAIT_INTERVAL);
    }
}

fn missing(tool: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        i18n::format("{0} not installed", &[&tool]),
    )
}

#[allow(unsafe_code)]
fn constrain(command: &mut Command) {
    let limits = [
        #[cfg(target_os = "linux")]
        (Resource::As, 2 * 1024 * MIB),
        (Resource::Cpu, 6),
        (Resource::Core, 0),
    ]
    .map(|(resource, cap)| {
        let limit = getrlimit(resource);
        (
            resource,
            Rlimit {
                current: Some(limit.current.map_or(cap, |current| current.min(cap))),
                maximum: Some(limit.maximum.map_or(cap, |maximum| maximum.min(cap))),
            },
        )
    });
    // This callback runs after fork and before exec. It only invokes setrlimit,
    // which uses the OS syscall without allocation or process-global locks.
    unsafe {
        command.pre_exec(move || {
            for (resource, limit) in limits {
                setrlimit(resource, limit)?;
            }
            Ok(())
        });
    }
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn check_resident_memory(pid: u32) -> io::Result<()> {
    let pid = i32::try_from(pid).map_err(io::Error::other)?;
    let size =
        i32::try_from(std::mem::size_of::<libc::proc_taskinfo>()).expect("process info size");
    let mut info = std::mem::MaybeUninit::<libc::proc_taskinfo>::uninit();
    // Darwin rejects RLIMIT_AS. Sample the helper's resident memory instead.
    // proc_pidinfo fills exactly this structure on success.
    let filled = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTASKINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if filled == size && unsafe { info.assume_init() }.pti_resident_size > 512 * MIB {
        return Err(invalid(i18n::tr(
            "decoder exceeded the preview memory limit",
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::time::Instant;

    #[test]
    fn helpers_have_bounded_output() -> io::Result<()> {
        let scratch = tempfile::tempdir()?;
        let budget = Budget {
            cancel: &AtomicBool::new(false),
            deadline: Instant::now() + Duration::from_secs(2),
        };
        let error = run(
            "TEST_SH",
            "sh",
            &scratch,
            |cmd| cmd.args(["-c", "printf 123456789"]),
            8,
            &budget,
        )
        .unwrap_err();
        assert!(error.to_string().contains("output exceeds"), "{error}");
        Ok(())
    }
}
