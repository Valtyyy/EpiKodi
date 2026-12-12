// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // `setlocale` is not thread-safe: set the locale before Tauri starts any
    // thread, and keep GTK's init from resetting `LC_NUMERIC` (ADR-0002 rule 1).
    // SAFETY: first statement of `main`, no other thread exists yet.
    if let Err(e) = unsafe { player_mpv::init_process_locale() } {
        eprintln!("{e}");
    }
    #[cfg(target_os = "linux")]
    gtk::disable_setlocale();
    open_mosaik_lib::run()
}
