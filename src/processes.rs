//! Read-only F11 process snapshots. A PID alone never identifies a row.
use crate::{
    cli_panel::entry,
    i18n::{format, tr},
    panels::display_path,
};
use serde_json::Value;
use std::{
    cmp::Reverse,
    ffi::{CStr, OsStr},
    io,
    os::unix::ffi::OsStrExt,
    path::Path,
};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as system;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as system;

pub(crate) const ID: &str = "org.farma.processes";
pub(crate) const FLAG: &str = "--processes-provider";

struct Process {
    pid: u32,
    start: u64,
    name: String,
    parent: u32,
    #[cfg(target_os = "macos")]
    uid: u32,
    cpu_ms: u64,
    rss: u64,
    threads: u64,
}

impl Process {
    fn id(&self) -> String {
        format!("{}:{}", self.pid, self.start)
    }
}

fn expired() -> io::Error {
    io::Error::other(tr("Process entry expired. Reopen the process list."))
}

fn invalid() -> io::Error {
    io::Error::other(tr("Invalid process request."))
}

fn display(bytes: &[u8]) -> String {
    display_path(Path::new(OsStr::from_bytes(bytes)))
}

fn list(dir: &str) -> io::Result<Vec<Value>> {
    if !dir.is_empty() {
        return Err(invalid());
    }
    let mut processes = Vec::new();
    for pid in system::pids()? {
        if pid != std::process::id()
            && let Some(process) = system::sample(pid)
        {
            processes.push(process);
            if processes.len() > 10_000 {
                return Err(io::Error::other(tr("Too many processes to display.")));
            }
        }
    }
    processes.sort_unstable_by_key(|p| Reverse((p.start, p.pid)));
    Ok(processes
        .into_iter()
        .map(|p| {
            let label = format("{0} · {1}", &[&p.pid, &p.name]);
            entry(&p.id(), &label, false)
        })
        .collect())
}

#[allow(unsafe_code)]
fn owner(uid: u32) -> String {
    let mut buffer = [0_u8; 16384];
    let mut record = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut result = std::ptr::null_mut();
    // SAFETY: Both output pointers are writable and the backing buffer remains
    // alive until the returned account name has been copied.
    let status = unsafe {
        libc::getpwuid_r(
            uid,
            record.as_mut_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &raw mut result,
        )
    };
    if status != 0 || result.is_null() {
        return uid.to_string();
    }
    // SAFETY: A successful non-null result supplies a terminated pw_name.
    let name = unsafe { CStr::from_ptr((*result).pw_name) };
    format!("{} ({uid})", display(name.to_bytes()))
}

fn clock(seconds: u64) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

fn read(id: &str) -> io::Result<Vec<u8>> {
    let (pid, _) = id.split_once(':').ok_or_else(invalid)?;
    let pid = pid
        .parse::<u32>()
        .ok()
        .filter(|&pid| pid > 0 && i32::try_from(pid).is_ok())
        .ok_or_else(invalid)?;
    let before = system::sample(pid)
        .filter(|p| p.id() == id)
        .ok_or_else(expired)?;
    let (uid, executable, elapsed) = system::details(&before).ok_or_else(expired)?;
    let account = owner(uid);
    // Path and owner lookups can race an exit or PID reuse.
    let p = system::sample(pid)
        .filter(|p| p.start == before.start)
        .ok_or_else(expired)?;
    let cpu = format!("{}.{:03}", clock(p.cpu_ms / 1000), p.cpu_ms % 1000);
    Ok(format(
        "PID: {0}\nExecutable: {1}\nOwner: {2}\nParent PID: {3}\nElapsed: {4}\nCPU time: {5}\nResident memory: {6} KiB\nThreads: {7}\n",
        &[&pid, &executable.unwrap_or(p.name), &account, &p.parent, &clock(elapsed), &cpu, &(p.rss / 1024), &p.threads],
    ).into_bytes())
}

pub(crate) fn worker() -> io::Result<()> {
    crate::cli_panel::worker(list, read, invalid)
}
