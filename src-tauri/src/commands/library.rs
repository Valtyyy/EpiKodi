use om_core::{
    AppError, EpisodeView, LibraryService, MovieQuery, MovieView, Page, SeriesDetailView,
    SeriesQuery, SeriesView,
};
use tauri::State;

/// One page of the movie grid. Reads the database only, so it answers offline
/// and while a source is down (C6).
#[tauri::command]
pub async fn list_movies(
    state: State<'_, LibraryService>,
    query: MovieQuery,
) -> Result<Page<MovieView>, AppError> {
    state.list_movies(query).await
}

/// One page of the series grid. Database only (C6).
#[tauri::command]
pub async fn list_series(
    state: State<'_, LibraryService>,
    query: SeriesQuery,
) -> Result<Page<SeriesView>, AppError> {
    state.list_series(query).await
}

#[tauri::command]
pub async fn series_detail(
    state: State<'_, LibraryService>,
    series_id: String,
) -> Result<SeriesDetailView, AppError> {
    state.series_detail(&series_id).await
}

#[tauri::command]
pub async fn list_episodes(
    state: State<'_, LibraryService>,
    season_id: String,
) -> Result<Vec<EpisodeView>, AppError> {
    state.list_episodes(&season_id).await
}
