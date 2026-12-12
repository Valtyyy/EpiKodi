//! Alone in its binary: the locale is process-wide state.

use std::ffi::CStr;

use player_mpv::{MpvEngine, MpvOptions};

fn numeric_locale() -> String {
    // SAFETY: query only; the pointer is read before any other setlocale call.
    unsafe {
        let ptr = libc::setlocale(libc::LC_NUMERIC, std::ptr::null());
        CStr::from_ptr(ptr).to_string_lossy().into_owned()
    }
}

#[test]
fn mpv_starts_after_gtk_changed_the_numeric_locale() {
    // What `gtk_init` does through `setlocale(LC_ALL, "")`. `C.UTF-8` is enough:
    // mpv 0.37 refuses anything but the exact string "C" (0.40 does not, hence
    // the check on the locale itself after startup).
    // SAFETY: single test in this binary, no other thread uses the locale.
    let changed = unsafe { !libc::setlocale(libc::LC_NUMERIC, c"C.UTF-8".as_ptr()).is_null() };
    if changed {
        assert_eq!(numeric_locale(), "C.UTF-8");
    } else {
        eprintln!("C.UTF-8 locale unavailable: only checking that mpv starts");
    }

    let engine = MpvEngine::start(MpvOptions::default()).expect("mpv starts");
    assert_eq!(numeric_locale(), "C");
    drop(engine);
}
