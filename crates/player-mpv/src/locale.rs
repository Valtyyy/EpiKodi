//! `LC_NUMERIC=C`, required by `mpv_create` (ARCHITECTURE §5.1, ADR-0002 rule 1).

use std::ffi::CStr;

use crate::StartError;

/// Sets the process locale: the user's for every category, as GTK's init would,
/// then `LC_NUMERIC=C` for mpv (`fr_FR` writes `0,5`; mpv 0.37 on Ubuntu 24.04
/// then refuses to start, 0.40 starts anyway, the rule holds for every version).
///
/// Call it first thing in `main`, then `gtk::disable_setlocale()` so GTK's init
/// does not undo it. `MpvEngine::start` only checks the result.
///
/// # Safety
///
/// `setlocale` is not thread-safe: no other thread may exist yet. Later, with
/// the tokio runtime and WebKit threads running, it would race their reads of
/// the locale data it frees.
pub unsafe fn init_process_locale() -> Result<(), StartError> {
    // SAFETY: NUL-terminated literals; no other thread, per the contract above.
    unsafe {
        libc::setlocale(libc::LC_ALL, c"".as_ptr());
        libc::setlocale(libc::LC_NUMERIC, c"C".as_ptr());
    }
    check_c_numeric()
}

/// Fails unless `LC_NUMERIC` is `C`. Only queries the locale, so it may run once
/// threads exist, as long as nothing calls `setlocale` to change it anymore.
pub fn check_c_numeric() -> Result<(), StartError> {
    // SAFETY: a query; the returned pointer is copied at once.
    let current = unsafe {
        let ptr = libc::setlocale(libc::LC_NUMERIC, std::ptr::null());
        (!ptr.is_null()).then(|| CStr::from_ptr(ptr).to_string_lossy().into_owned())
    };
    match current.as_deref() {
        Some("C") => Ok(()),
        other => Err(StartError::Locale(other.unwrap_or("?").to_owned())),
    }
}
