use om_core::{AppError, SourceRegistry, SourceStatus};
use tauri::State;

/// Initial states for the interface; changes then arrive as `UiEvent::SourceHealth`.
#[tauri::command]
pub async fn get_source_health(
    state: State<'_, SourceRegistry>,
) -> Result<Vec<SourceStatus>, AppError> {
    Ok(state.snapshot())
}
