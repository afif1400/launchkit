//! Go's `signal.NotifyContext(ctx, os.Interrupt, syscall.SIGTERM)` in
//! cmd/scan.go: the first Ctrl-C or SIGTERM cancels the scan, and default
//! handling comes back so a second one kills the process.

use std::sync::atomic::{AtomicBool, Ordering};

static REQUESTED: AtomicBool = AtomicBool::new(false);

pub fn requested() -> bool {
    REQUESTED.load(Ordering::Relaxed)
}

#[cfg(unix)]
pub fn watch() {
    extern "C" fn on_signal(_: libc::c_int) {
        REQUESTED.store(true, Ordering::Relaxed);
        unsafe {
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            libc::signal(libc::SIGTERM, libc::SIG_DFL);
        }
    }
    let handler = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
    unsafe {
        libc::signal(libc::SIGINT, handler);
        libc::signal(libc::SIGTERM, handler);
    }
}

/// Go maps Ctrl-C and Ctrl-Break to os.Interrupt and the close, logoff and
/// shutdown events to SIGTERM; every one of them cancels the scan.
#[cfg(windows)]
pub fn watch() {
    use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
    unsafe extern "system" fn on_event(_: u32) -> windows_sys::core::BOOL {
        !REQUESTED.swap(true, Ordering::Relaxed) as windows_sys::core::BOOL
    }
    unsafe {
        SetConsoleCtrlHandler(Some(on_event), 1);
    }
}
