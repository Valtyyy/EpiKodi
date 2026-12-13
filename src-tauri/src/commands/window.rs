use om_core::AppError;
use tauri::{Runtime, WebviewWindow};

/// Same toggle as F11 on the TV, for the interface and the remote.
#[tauri::command]
pub fn toggle_fullscreen<R: Runtime>(window: WebviewWindow<R>) -> Result<(), AppError> {
    let fail = |e: tauri::Error| AppError::new("window", format!("plein écran impossible ({e})"));
    let fullscreen = window.is_fullscreen().map_err(fail)?;
    window.set_fullscreen(!fullscreen).map_err(fail)
}
