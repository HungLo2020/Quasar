//! Threads that the operating system runs after others.
use std::io;

/// What [`JobPoolConfig::background`](crate::JobPoolConfig::background) means:
/// about a tenth of the time of a normal thread, if both want one core.
pub(crate) const BACKGROUND: u8 = 10;

/// Makes the operating system run the calling thread after others, for as long
/// as the thread lives. `by` goes from 0, which changes nothing, to 19, which
/// gives others nearly everything.
///
/// On Linux and Android that is the niceness of the thread. Others only have a
/// few steps:
///
/// | `by` | Windows | Apple |
/// |---|---|---|
/// | 1 to 10 | below normal | utility |
/// | 11 to 18 | lowest | background, which slows its files too |
/// | 19 | idle | background |
///
/// There is no way back: Linux doesn't let a program raise a thread again. Call
/// it on threads of your own or in [`JobPool::with_start`](crate::JobPool::with_start),
/// not in a job, whose thread runs other jobs later.
///
/// # Errors
///
/// If `by` is more than 19, if the system refuses, such as for a thread that is
/// lower already, or with [`io::ErrorKind::Unsupported`] on other systems. The
/// thread then stays as it was.
pub fn lower_this_thread(by: u8) -> io::Result<()> {
    match by {
        0 => Ok(()),
        1..=19 => lower(by),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a thread can be lowered by 19 at most",
        )),
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn lower(by: u8) -> io::Result<()> {
    // SAFETY: only takes numbers. Here, a process of 0 is the calling thread
    // alone, not all of the program.
    match unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, by.into()) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

#[cfg(target_vendor = "apple")]
fn lower(by: u8) -> io::Result<()> {
    let class = match by {
        ..=10 => libc::qos_class_t::QOS_CLASS_UTILITY,
        _ => libc::qos_class_t::QOS_CLASS_BACKGROUND,
    };
    // SAFETY: only takes numbers, and is about the calling thread.
    match unsafe { libc::pthread_set_qos_class_self_np(class, 0) } {
        0 => Ok(()),
        error => Err(io::Error::from_raw_os_error(error)),
    }
}

#[cfg(windows)]
fn lower(by: u8) -> io::Result<()> {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_IDLE,
        THREAD_PRIORITY_LOWEST,
    };
    let step = match by {
        ..=10 => THREAD_PRIORITY_BELOW_NORMAL,
        ..=18 => THREAD_PRIORITY_LOWEST,
        _ => THREAD_PRIORITY_IDLE,
    };
    // SAFETY: the handle always stands for the calling thread, and isn't closed.
    match unsafe { SetThreadPriority(GetCurrentThread(), step) } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple",
    windows
)))]
fn lower(_: u8) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
