use om_core::{AppError, ScanReport, ScanService, SourceRegistry, SourceStatus};
use tauri::State;

/// Initial states for the interface; changes then arrive as `UiEvent::SourceHealth`.
#[tauri::command]
pub async fn get_source_health(
    state: State<'_, SourceRegistry>,
) -> Result<Vec<SourceStatus>, AppError> {
    Ok(state.snapshot())
}

/// Manual trigger: scans the source, writes the result, then purges the files
/// whose grace period ended. A failed listing writes nothing.
#[tauri::command]
pub async fn rescan_source(
    state: State<'_, ScanService>,
    source_id: String,
) -> Result<ScanReport, AppError> {
    Ok(state.rescan(&source_id).await?)
}
