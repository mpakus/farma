use std::io;

#[allow(unsafe_code)]
pub(crate) fn check(pid: u32, limit: u64, message: &'static str) -> io::Result<()> {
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
    if filled == size && unsafe { info.assume_init() }.pti_resident_size > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            crate::i18n::tr(message),
        ));
    }
    Ok(())
}
