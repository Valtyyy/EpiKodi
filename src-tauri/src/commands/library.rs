use om_core::{AppError, LibraryService, MovieQuery, MovieView, Page};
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
