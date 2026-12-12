//! Alone in its binary: the locale is process-wide state.

use std::ffi::CStr;

use player_mpv::{MpvEngine, MpvOptions, StartError, init_process_locale};

fn numeric_locale() -> String {
    // SAFETY: query only; the pointer is read before any other setlocale call.
    unsafe {
        let ptr = libc::setlocale(libc::LC_NUMERIC, std::ptr::null());
        CStr::from_ptr(ptr).to_string_lossy().into_owned()
    }
}

#[test]
fn mpv_refuses_a_non_c_numeric_locale_until_it_is_initialised() {
    // What `gtk_init` would do through `setlocale(LC_ALL, "")`. `C.UTF-8` is
    // enough: mpv 0.37 refuses anything but the exact string "C".
    // SAFETY: single test in this binary, no other thread uses the locale.
    let changed = unsafe { !libc::setlocale(libc::LC_NUMERIC, c"C.UTF-8".as_ptr()).is_null() };
    if changed {
        assert_eq!(numeric_locale(), "C.UTF-8");
        // The engine never calls `setlocale` itself: it only checks.
        assert_eq!(
            MpvEngine::start(MpvOptions::default()).err(),
            Some(StartError::Locale("C.UTF-8".into()))
        );
        assert_eq!(numeric_locale(), "C.UTF-8");
    } else {
        eprintln!("C.UTF-8 locale unavailable: only checking that mpv starts");
    }

    // SAFETY: as above, no other thread uses the locale.
    unsafe { init_process_locale() }.expect("LC_NUMERIC=C");
    assert_eq!(numeric_locale(), "C");
    let engine = MpvEngine::start(MpvOptions::default()).expect("mpv starts");
    drop(engine);
}
