//! Threads that the operating system runs after others.

/// Lowers the calling thread, for as long as it runs. Where that isn't
/// possible, it stays as it is.
pub(crate) fn lower_this_thread() {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    // SAFETY: only takes numbers. Here, a process of 0 is the calling thread
    // alone, not all of the program.
    unsafe {
        // About a tenth of the time of a normal thread, if both want one core.
        libc::setpriority(libc::PRIO_PROCESS, 0, 10);
    }
    #[cfg(target_vendor = "apple")]
    // SAFETY: only takes numbers, and is about the calling thread.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
    }
    #[cfg(windows)]
    // SAFETY: the handle always stands for the calling thread, and isn't closed.
    unsafe {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
        };
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}
