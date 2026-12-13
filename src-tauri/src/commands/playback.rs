use om_core::{AppError, PlaybackService, PlaybackState, SeekTo};
use tauri::State;

/// The current state, for an interface that (re)subscribes: changes then
/// arrive as `UiEvent::Playback`.
#[tauri::command]
pub async fn get_playback_state(
    state: State<'_, PlaybackService>,
) -> Result<PlaybackState, AppError> {
    Ok(state.state())
}

#[tauri::command]
pub async fn play(
    state: State<'_, PlaybackService>,
    media_item_id: String,
) -> Result<(), AppError> {
    state.play(&media_item_id).await
}

#[tauri::command]
pub async fn pause(state: State<'_, PlaybackService>) -> Result<(), AppError> {
    state.pause().await
}

#[tauri::command]
pub async fn resume(state: State<'_, PlaybackService>) -> Result<(), AppError> {
    state.resume().await
}

#[tauri::command]
pub async fn toggle_pause(state: State<'_, PlaybackService>) -> Result<(), AppError> {
    state.toggle_pause().await
}

#[tauri::command]
pub async fn stop(state: State<'_, PlaybackService>) -> Result<(), AppError> {
    state.stop().await
}

#[tauri::command]
pub async fn seek(state: State<'_, PlaybackService>, to: SeekTo) -> Result<(), AppError> {
    state.seek(to).await
}

#[tauri::command]
pub async fn set_volume(state: State<'_, PlaybackService>, volume: u8) -> Result<(), AppError> {
    state.set_volume(volume).await
}
