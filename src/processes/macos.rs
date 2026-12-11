//! libproc supplies both the creation timestamp and resource counters.
#![allow(unsafe_code)]
use super::{Process, display};
use std::{io, mem::MaybeUninit, time::SystemTime};

pub(super) fn pids() -> io::Result<Vec<u32>> {
    let mut ids = vec![0_u32; 1024];
    loop {
        let size = i32::try_from(size_of_val(ids.as_slice())).map_err(io::Error::other)?;
        // SAFETY: libproc writes at most size bytes into the writable PID array.
        let count = unsafe { libc::proc_listallpids(ids.as_mut_ptr().cast(), size) };
        if count <= 0 {
            return Err(io::Error::last_os_error());
        }
        let count = count.cast_unsigned() as usize;
        if count < ids.len() {
            ids.truncate(count);
            return Ok(ids);
        }
        ids.resize(ids.len() * 2, 0);
    }
}

#[cfg(target_arch = "x86_64")]
fn kernel_number(key: &std::ffi::CStr) -> Option<u64> {
    let mut value = 0_u64;
    let mut size = size_of::<u64>();
    // SAFETY: sysctlbyname reads a terminated key and writes up to eight
    // bytes. On little-endian x86 a four-byte int fills the low half.
    let result = unsafe {
        libc::sysctlbyname(
            key.as_ptr(),
            (&raw mut value).cast(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (result == 0 && matches!(size, 4 | 8)).then_some(value)
}

#[allow(deprecated)]
fn timebase() -> Option<(u64, u64)> {
    // Rosetta emulates an Intel Mach clock, but libproc returns host ticks.
    #[cfg(target_arch = "x86_64")]
    if kernel_number(c"sysctl.proc_translated") == Some(1) {
        let hz = kernel_number(c"hw.tbfrequency")?;
        return (hz != 0).then_some((1_000_000_000, hz));
    }
    let mut scale = libc::mach_timebase_info { numer: 0, denom: 0 };
    // SAFETY: scale is a writable timebase structure for the duration of the call.
    if unsafe { libc::mach_timebase_info(&raw mut scale) } != 0 || scale.denom == 0 {
        return None;
    }
    Some((u64::from(scale.numer), u64::from(scale.denom)))
}

fn cpu_ms(ticks: u64) -> Option<u64> {
    static SCALE: std::sync::LazyLock<Option<(u64, u64)>> = std::sync::LazyLock::new(timebase);
    let (numer, denom) = (*SCALE)?;
    let nanos = u128::from(ticks) * u128::from(numer) / u128::from(denom);
    u64::try_from(nanos / 1_000_000).ok()
}

pub(super) fn sample(pid: u32) -> Option<Process> {
    let mut info = MaybeUninit::<libc::proc_taskallinfo>::uninit();
    let size = i32::try_from(size_of::<libc::proc_taskallinfo>()).ok()?;
    // SAFETY: the selected flavor writes one proc_taskallinfo. Only accept
    // a complete record, since the process may disappear during enumeration.
    let written = unsafe {
        libc::proc_pidinfo(
            i32::try_from(pid).ok()?,
            libc::PROC_PIDTASKALLINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if written != size {
        return None;
    }
    // SAFETY: the exact byte count above confirms a complete initialized record.
    let libc::proc_taskallinfo { pbsd, ptinfo } = unsafe { info.assume_init() };
    if pbsd.pbi_pid != pid || pbsd.pbi_status == libc::SZOMB {
        return None;
    }
    let name = if pbsd.pbi_name[0] == 0 {
        &pbsd.pbi_comm[..]
    } else {
        &pbsd.pbi_name[..]
    };
    let bytes: Vec<u8> = name
        .iter()
        .copied()
        .take_while(|&c| c != 0)
        .map(i8::cast_unsigned)
        .collect();
    Some(Process {
        pid,
        name: display(&bytes),
        parent: pbsd.pbi_ppid,
        uid: pbsd.pbi_uid,
        start: pbsd.pbi_start_tvsec * 1_000_000 + pbsd.pbi_start_tvusec,
        cpu_ms: cpu_ms(
            ptinfo
                .pti_total_user
                .saturating_add(ptinfo.pti_total_system),
        )?,
        threads: u64::try_from(ptinfo.pti_threadnum).ok()?,
        rss: ptinfo.pti_resident_size,
    })
}

pub(super) fn details(p: &Process) -> Option<(u32, Option<String>, u64)> {
    let mut path = [0_u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: the writable path buffer has the advertised capacity.
    let count = unsafe {
        libc::proc_pidpath(
            i32::try_from(p.pid).ok()?,
            path.as_mut_ptr().cast(),
            libc::PROC_PIDPATHINFO_MAXSIZE.cast_unsigned(),
        )
    };
    let executable = usize::try_from(count)
        .ok()
        .filter(|&n| n > 0)
        .and_then(|n| path.get(..n))
        .map(display);
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()?;
    let elapsed = now.saturating_sub(std::time::Duration::from_micros(p.start));
    Some((p.uid, executable, elapsed.as_secs()))
}
