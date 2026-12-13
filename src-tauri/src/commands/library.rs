use om_core::{
    AlbumDetailView, AlbumQuery, AlbumView, AppError, ArtistQuery, ArtistView, EpisodeView,
    LibraryService, MovieQuery, MovieView, Page, SeriesDetailView, SeriesQuery, SeriesView,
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

/// One page of the artist grid. Database only (C6).
#[tauri::command]
pub async fn list_artists(
    state: State<'_, LibraryService>,
    query: ArtistQuery,
) -> Result<Page<ArtistView>, AppError> {
    state.list_artists(query).await
}

/// One page of albums, those of `query.artist_id` if set. Database only (C6).
#[tauri::command]
pub async fn list_albums(
    state: State<'_, LibraryService>,
    query: AlbumQuery,
) -> Result<Page<AlbumView>, AppError> {
    state.list_albums(query).await
}

#[tauri::command]
pub async fn album_detail(
    state: State<'_, LibraryService>,
    album_id: String,
) -> Result<AlbumDetailView, AppError> {
    state.album_detail(&album_id).await
}
