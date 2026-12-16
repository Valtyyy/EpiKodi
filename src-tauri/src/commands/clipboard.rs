use om_core::AppError;
use tauri::{AppHandle, Runtime};

/// Text of the system clipboard, empty when it holds no text. The TV has no native text
/// field (the virtual keyboard draws its own), so WebKit's own paste never fires there.
#[tauri::command]
pub async fn read_clipboard_text<R: Runtime>(app: AppHandle<R>) -> Result<String, AppError> {
    read_text(&app).await
}

#[cfg(target_os = "linux")]
async fn read_text<R: Runtime>(app: &AppHandle<R>) -> Result<String, AppError> {
    let fail =
        |detail: String| AppError::new("clipboard", format!("presse-papiers illisible ({detail})"));
    let (tx, rx) = tokio::sync::oneshot::channel();
    // GTK objects live on the main thread; the asynchronous request keeps it free while
    // the owner of the clipboard (possibly another process) answers.
    app.run_on_main_thread(move || {
        gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD).request_text(move |_, text| {
            if text.is_none() {
                // Wayland only hands the clipboard to the focused window: tells an empty
                // clipboard apart from one this window was not given.
                eprintln!("presse-papiers : aucun texte reçu de GTK");
            }
            let _ = tx.send(text.map(str::to_owned).unwrap_or_default());
        });
    })
    .map_err(|e| fail(e.to_string()))?;
    rx.await.map_err(|e| fail(e.to_string()))
}

#[cfg(not(target_os = "linux"))]
async fn read_text<R: Runtime>(_app: &AppHandle<R>) -> Result<String, AppError> {
    Ok(String::new())
}
