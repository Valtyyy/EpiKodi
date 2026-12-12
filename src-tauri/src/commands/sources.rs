use om_core::{
    AppError, ConnectionTest, ScanReport, ScanService, SecretValue, SourceDraft, SourceRegistry,
    SourceService, SourceStatus, SourceView,
};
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

#[tauri::command]
pub async fn list_sources(state: State<'_, SourceService>) -> Result<Vec<SourceView>, AppError> {
    state.list().await
}

// Passwords are wrapped in `SecretValue` at once so they cannot be logged by
// accident; none of these commands ever returns one (C7).

#[tauri::command]
pub async fn test_source(
    state: State<'_, SourceService>,
    draft: SourceDraft,
    password: Option<String>,
    source_id: Option<String>,
) -> Result<ConnectionTest, AppError> {
    state
        .test(draft, password.map(SecretValue::new), source_id.as_deref())
        .await
}

#[tauri::command]
pub async fn create_source(
    state: State<'_, SourceService>,
    draft: SourceDraft,
    password: Option<String>,
) -> Result<SourceView, AppError> {
    state.create(draft, password.map(SecretValue::new)).await
}

#[tauri::command]
pub async fn update_source(
    state: State<'_, SourceService>,
    source_id: String,
    draft: SourceDraft,
    password: Option<String>,
) -> Result<SourceView, AppError> {
    state
        .update(&source_id, draft, password.map(SecretValue::new))
        .await
}

#[tauri::command]
pub async fn delete_source(
    state: State<'_, SourceService>,
    source_id: String,
) -> Result<(), AppError> {
    state.delete(&source_id).await
}
