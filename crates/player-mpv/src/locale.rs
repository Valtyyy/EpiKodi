//! `LC_NUMERIC=C`, required by `mpv_create` (ARCHITECTURE §5.1, ADR-0002 rule 1).

use std::ffi::CStr;

use crate::StartError;

/// GTK's init calls `setlocale(LC_ALL, "")`, which takes `LC_NUMERIC` from the
/// user (`fr_FR` writes `0,5`). mpv 0.37 (Ubuntu 24.04) then refuses to start;
/// 0.40 (Debian 13) starts anyway, but the rule holds for every version
/// (ADR-0002 rule 1). Restores `C` and checks it held.
///
/// `setlocale` changes the whole process and is not thread-safe: call it at
/// startup, after GTK and before any thread that formats numbers with libc.
pub fn ensure_c_numeric() -> Result<(), StartError> {
    // SAFETY: both strings are NUL-terminated literals; the returned pointer is
    // read at once, before any other `setlocale` call can invalidate it.
    let current = unsafe {
        libc::setlocale(libc::LC_NUMERIC, c"C".as_ptr());
        let ptr = libc::setlocale(libc::LC_NUMERIC, std::ptr::null());
        (!ptr.is_null()).then(|| CStr::from_ptr(ptr).to_string_lossy().into_owned())
    };
    match current.as_deref() {
        Some("C") => Ok(()),
        other => Err(StartError::Locale(other.unwrap_or("?").to_owned())),
    }
}
