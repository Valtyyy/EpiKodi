//! In-memory `LibraryRepository` and `EnrichmentRepository`, on the state of
//! [`super::MemoryRepositories`]. Same contract as the SQLite ones.

use std::cmp::{Ordering, Reverse};
use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;

use super::repositories::{Db, Shared};
use crate::repository::{conflict, not_found};
use crate::{
    AlbumDetailView, AlbumMetadata, AlbumQuery, AlbumRow, AlbumSort, AlbumView, AppError,
    ArtistQuery, ArtistRow, ArtistView, ArtworkKind, ArtworkOwner, ArtworkRow, Attached,
    EnrichmentJob, EnrichmentRepository, EpisodeMetadata, EpisodeResume, EpisodeView, JobOutcome,
    JobStatus, LibraryRepository, MatchCandidate, MediaItem, MediaKind, MovieMetadata, MovieQuery,
    MovieRow, MovieSort, NewArtwork, NewCandidate, NewCredit, NewParent, NewWork, NewWorkKind,
    NextEpisode, PARKED_AT_MS, Page, Provider, SeasonRow, SeasonView, SeriesDetailView,
    SeriesMetadata, SeriesQuery, SeriesRow, SeriesSort, SeriesView, SortOrder, TrackView, Work,
    WorkKind,
};

#[derive(Debug, Clone, PartialEq, Eq)]
enum KeyOwner {
    Item(String),
    Series(String),
    Artist(String),
    Album(String),
}

#[derive(Clone)]
struct Movie {
    year: Option<i32>,
    original_title: Option<String>,
    overview: Option<String>,
    tmdb_id: Option<u64>,
}

#[derive(Clone)]
struct Season {
    series_id: String,
    row: SeasonRow,
}

#[derive(Clone)]
struct Episode {
    season_id: String,
    number: u32,
    overview: Option<String>,
    air_date: Option<String>,
}

#[derive(Clone)]
struct Album {
    title: String,
    year: Option<i32>,
    musicbrainz_id: Option<String>,
    artist_id: Option<String>,
}

#[derive(Clone)]
struct Track {
    album_id: Option<String>,
    artist_id: Option<String>,
    disc: Option<u32>,
    number: Option<u32>,
}

/// Owner of genres and cast: a movie's item or a series.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum MetaOwner {
    Item(String),
    Series(String),
}

#[derive(Default, Clone)]
pub(super) struct LibraryDb {
    keys: BTreeMap<String, KeyOwner>,
    movies: BTreeMap<String, Movie>,
    series: BTreeMap<String, SeriesRow>,
    seasons: BTreeMap<String, Season>,
    episodes: BTreeMap<String, Episode>,
    artists: BTreeMap<String, ArtistRow>,
    albums: BTreeMap<String, Album>,
    tracks: BTreeMap<String, Track>,
    genres: BTreeMap<MetaOwner, Vec<String>>,
    cast: BTreeMap<MetaOwner, Vec<NewCredit>>,
    artwork: Vec<(ArtworkOwner, ArtworkRow)>,
    candidates: BTreeMap<String, Vec<MatchCandidate>>,
    jobs: BTreeMap<String, EnrichmentJob>,
}

pub(super) struct Library(pub(super) Arc<Shared>);
pub(super) struct Queue(pub(super) Arc<Shared>);

fn job_id(item_id: &str, provider: Provider) -> String {
    format!("job:{item_id}:{}", provider.as_str())
}

impl LibraryDb {
    fn find(&self, key: &str) -> Option<&KeyOwner> {
        self.keys.get(key)
    }

    fn series_for(&mut self, parent: &NewParent) -> String {
        if let Some(KeyOwner::Series(id)) = self.find(&parent.key) {
            return id.clone();
        }
        self.series.insert(
            parent.id.clone(),
            SeriesRow {
                id: parent.id.clone(),
                title: parent.name.clone(),
                year: parent.year,
                overview: None,
                tmdb_id: None,
            },
        );
        self.keys
            .insert(parent.key.clone(), KeyOwner::Series(parent.id.clone()));
        parent.id.clone()
    }

    fn season_for(&mut self, series_id: &str, number: u32, new_id: &str) -> String {
        if let Some((id, _)) = self
            .seasons
            .iter()
            .find(|(_, s)| s.series_id == series_id && s.row.number == number)
        {
            return id.clone();
        }
        self.seasons.insert(
            new_id.to_owned(),
            Season {
                series_id: series_id.to_owned(),
                row: SeasonRow {
                    id: new_id.to_owned(),
                    number,
                    title: None,
                },
            },
        );
        new_id.to_owned()
    }

    fn artist_for(&mut self, parent: &NewParent) -> String {
        if let Some(KeyOwner::Artist(id)) = self.find(&parent.key) {
            return id.clone();
        }
        self.artists.insert(
            parent.id.clone(),
            ArtistRow {
                id: parent.id.clone(),
                name: parent.name.clone(),
                musicbrainz_id: None,
            },
        );
        self.keys
            .insert(parent.key.clone(), KeyOwner::Artist(parent.id.clone()));
        parent.id.clone()
    }

    fn album_for(&mut self, parent: &NewParent, artist_id: Option<String>) -> String {
        if let Some(KeyOwner::Album(id)) = self.find(&parent.key) {
            return id.clone();
        }
        self.albums.insert(
            parent.id.clone(),
            Album {
                title: parent.name.clone(),
                year: parent.year,
                musicbrainz_id: None,
                artist_id,
            },
        );
        self.keys
            .insert(parent.key.clone(), KeyOwner::Album(parent.id.clone()));
        parent.id.clone()
    }

    fn enqueue(&mut self, item_id: &str, provider: Provider, now: u64) {
        let id = job_id(item_id, provider);
        self.jobs.entry(id.clone()).or_insert(EnrichmentJob {
            id,
            media_item_id: item_id.to_owned(),
            provider,
            status: JobStatus::Pending,
            attempts: 0,
            next_attempt_at_ms: now,
            last_error: None,
            created_at_ms: now,
            updated_at_ms: now,
        });
    }

    fn set_artwork(&mut self, owner: &ArtworkOwner, images: &[NewArtwork]) {
        for image in images {
            self.artwork
                .retain(|(o, row)| !(o == owner && row.kind == image.kind));
            self.artwork.push((
                owner.clone(),
                ArtworkRow {
                    kind: image.kind,
                    artwork_id: image.stored.id.as_str().to_owned(),
                    width: image.stored.width,
                    height: image.stored.height,
                    source_url: Some(image.source_url.clone()),
                },
            ));
        }
    }

    fn set_meta(&mut self, owner: MetaOwner, genres: &[String], cast: &[NewCredit]) {
        let mut names: Vec<String> = Vec::new();
        for genre in genres {
            if !names.iter().any(|n| n.eq_ignore_ascii_case(genre)) {
                names.push(genre.clone());
            }
        }
        self.genres.insert(owner.clone(), names);
        let mut cast = cast.to_vec();
        cast.sort_by_key(|c| c.order);
        self.cast.insert(owner, cast);
    }

    fn artist(&self, id: Option<&String>) -> Option<ArtistRow> {
        id.and_then(|id| self.artists.get(id)).cloned()
    }

    /// Deletes a series nothing points to any more, like the SQLite cascade.
    fn drop_series(&mut self, id: &str) {
        self.series.remove(id);
        let seasons: Vec<String> = self
            .seasons
            .iter()
            .filter(|(_, s)| s.series_id == id)
            .map(|(sid, _)| sid.clone())
            .collect();
        for season in &seasons {
            self.seasons.remove(season);
        }
        self.artwork.retain(|(owner, _)| match owner {
            ArtworkOwner::Series(s) => s != id,
            ArtworkOwner::Season(s) => !seasons.contains(s),
            _ => true,
        });
        self.keys
            .retain(|_, owner| owner != &KeyOwner::Series(id.to_owned()));
        self.genres.remove(&MetaOwner::Series(id.to_owned()));
        self.cast.remove(&MetaOwner::Series(id.to_owned()));
    }
}

/// The item of `item_id`, which must be of `kind`.
fn item_of<'a>(db: &'a Db, item_id: &str, kind: MediaKind) -> Result<&'a MediaItem, AppError> {
    db.items
        .get(item_id)
        .filter(|item| item.kind == kind)
        .ok_or_else(|| not_found("Média", item_id))
}

fn retitle(db: &mut Db, item_id: &str, title: &str, sort_title: &str, now: u64) {
    if let Some(item) = db.items.get_mut(item_id) {
        item.title = title.to_owned();
        item.sort_title = sort_title.to_owned();
        item.updated_at_ms = now;
    }
}

fn fill_duration(db: &mut Db, item_id: &str, duration_ms: Option<u64>) {
    if let Some(item) = db.items.get_mut(item_id)
        && item.duration_ms.is_none()
    {
        item.duration_ms = duration_ms;
    }
}

fn attach(db: &mut Db, work: &NewWork, now: u64) -> Result<Attached, AppError> {
    let file = db
        .files
        .get(&work.file_id)
        .ok_or_else(|| not_found("Fichier", &work.file_id))?;
    if let Some(current) = &file.media_item_id
        && db.items.get(current).is_some_and(|i| i.match_locked)
    {
        return Ok(Attached::Locked(current.clone()));
    }
    let existing = match db.library.find(&work.key) {
        Some(KeyOwner::Item(id)) if db.items.contains_key(id) => Some(id.clone()),
        _ => None,
    };
    let attached = match existing {
        Some(id) => Attached::Reused(id),
        None => {
            if db.items.contains_key(&work.item_id) {
                return Err(conflict("Média", &work.item_id));
            }
            let id = work.item_id.clone();
            db.items.insert(
                id.clone(),
                MediaItem {
                    id: id.clone(),
                    kind: work.media_kind(),
                    title: work.title.clone(),
                    sort_title: work.sort_title.clone(),
                    duration_ms: work.duration_ms,
                    match_locked: false,
                    match_confidence: Some(work.confidence.clamp(0.0, 1.0)),
                    favorite: false,
                    watched: false,
                    added_at_ms: now,
                    updated_at_ms: now,
                },
            );
            let lib = &mut db.library;
            match &work.kind {
                NewWorkKind::Movie { year } => {
                    lib.movies.insert(
                        id.clone(),
                        Movie {
                            year: *year,
                            original_title: None,
                            overview: None,
                            tmdb_id: None,
                        },
                    );
                }
                NewWorkKind::Episode {
                    series,
                    season_id,
                    season,
                    episode,
                } => {
                    let series_id = lib.series_for(series);
                    let season_id = lib.season_for(&series_id, *season, season_id);
                    lib.episodes.insert(
                        id.clone(),
                        Episode {
                            season_id,
                            number: *episode,
                            overview: None,
                            air_date: None,
                        },
                    );
                }
                NewWorkKind::Track {
                    artist,
                    album_artist,
                    album,
                    disc,
                    number,
                } => {
                    let artist_id = artist.as_ref().map(|a| lib.artist_for(a));
                    let album_artist_id = album_artist.as_ref().map(|a| lib.artist_for(a));
                    let album_id = album.as_ref().map(|a| lib.album_for(a, album_artist_id));
                    lib.tracks.insert(
                        id.clone(),
                        Track {
                            album_id,
                            artist_id,
                            disc: *disc,
                            number: *number,
                        },
                    );
                }
            }
            lib.keys
                .insert(work.key.clone(), KeyOwner::Item(id.clone()));
            if let Some(provider) = work.provider() {
                lib.enqueue(&id, provider, now);
            }
            Attached::Created(id)
        }
    };
    let item_id = match &attached {
        Attached::Created(id) | Attached::Reused(id) | Attached::Locked(id) => id.clone(),
    };
    if let Some(file) = db.files.get_mut(&work.file_id) {
        file.media_item_id = Some(item_id);
    }
    Ok(attached)
}

/// `MediaRepository::list_movies`, with the order the SQL gives: the sort key
/// first, nulls last for the year, then title and id.
pub(super) fn movie_page(
    db: &Db,
    query: &MovieQuery,
    review_threshold: f64,
    progress: &BTreeMap<String, crate::PlaybackProgress>,
) -> Page<MovieRow> {
    let mut rows: Vec<MovieRow> = db
        .items
        .values()
        .filter(|item| item.kind == MediaKind::Movie)
        .filter(|item| match query.filter {
            crate::MovieFilter::All => true,
            crate::MovieFilter::NeedsReview => item.needs_review(review_threshold),
            crate::MovieFilter::InProgress => !item.watched && progress.contains_key(&item.id),
        })
        .map(|item| {
            let owner = ArtworkOwner::Item(item.id.clone());
            let movie = db.library.movies.get(&item.id);
            MovieRow {
                item: item.clone(),
                year: movie.and_then(|m| m.year),
                poster_artwork_id: artwork_id(db, owner.clone(), ArtworkKind::Poster),
                backdrop_artwork_id: artwork_id(db, owner, ArtworkKind::Backdrop),
                overview: movie.and_then(|m| m.overview.clone()),
                position_ms: progress.get(&item.id).map(|p| p.position_ms),
            }
        })
        .collect();
    let played = |row: &MovieRow| progress.get(&row.item.id).map(|p| p.updated_at_ms);
    let directed = |ord: Ordering| match query.order {
        SortOrder::Asc => ord,
        SortOrder::Desc => ord.reverse(),
    };
    rows.sort_by(|a, b| {
        let primary = match query.sort {
            MovieSort::Title => directed(a.item.sort_title.cmp(&b.item.sort_title)),
            MovieSort::Year => match (a.year, b.year) {
                (Some(x), Some(y)) => directed(x.cmp(&y)),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            },
            MovieSort::Added => directed(a.item.added_at_ms.cmp(&b.item.added_at_ms)),
            MovieSort::LastPlayed => match (played(a), played(b)) {
                (Some(x), Some(y)) => directed(x.cmp(&y)),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            },
        };
        primary
            .then_with(|| a.item.sort_title.cmp(&b.item.sort_title))
            .then_with(|| a.item.id.cmp(&b.item.id))
    });
    let total = rows.len() as u64;
    let items = rows
        .into_iter()
        .skip(query.offset as usize)
        .take(query.limit as usize)
        .collect();
    Page {
        items,
        total,
        offset: u64::from(query.offset),
    }
}

fn artwork_id(db: &Db, owner: ArtworkOwner, kind: ArtworkKind) -> Option<String> {
    db.library
        .artwork
        .iter()
        .find(|(o, row)| *o == owner && row.kind == kind)
        .map(|(_, row)| row.artwork_id.clone())
}

/// Season 0 (specials) after the others, as the SQL orders them.
fn season_rank(number: u32) -> (bool, u32) {
    (number == 0, number)
}

/// Episodes of a series with their season, in watching order.
fn series_episodes<'a>(db: &'a Db, series_id: &str) -> Vec<(&'a Season, &'a str, &'a Episode)> {
    let mut rows: Vec<_> = db
        .library
        .episodes
        .iter()
        .filter_map(|(item_id, ep)| {
            let season = db
                .library
                .seasons
                .get(&ep.season_id)
                .filter(|s| s.series_id == series_id)?;
            db.items
                .contains_key(item_id)
                .then_some((season, item_id.as_str(), ep))
        })
        .collect();
    rows.sort_by(|a, b| {
        season_rank(a.0.row.number)
            .cmp(&season_rank(b.0.row.number))
            .then(a.2.number.cmp(&b.2.number))
            .then(a.1.cmp(b.1))
    });
    rows
}

/// `MediaRepository::list_series`.
pub(super) fn series_page(db: &Db, query: &SeriesQuery, review_threshold: f64) -> Page<SeriesView> {
    // (view, sort title, date added)
    let mut rows: Vec<(SeriesView, String, u64)> = db
        .library
        .series
        .values()
        .filter_map(|series| {
            let episodes = series_episodes(db, &series.id);
            if episodes.is_empty() {
                return None;
            }
            let items: Vec<&MediaItem> = episodes.iter().map(|(_, id, _)| &db.items[*id]).collect();
            let seasons: std::collections::BTreeSet<&str> =
                episodes.iter().map(|(s, _, _)| s.row.id.as_str()).collect();
            let view = SeriesView {
                id: series.id.clone(),
                title: series.title.clone(),
                year: series.year,
                poster: artwork_id(
                    db,
                    ArtworkOwner::Series(series.id.clone()),
                    ArtworkKind::Poster,
                ),
                backdrop: artwork_id(
                    db,
                    ArtworkOwner::Series(series.id.clone()),
                    ArtworkKind::Backdrop,
                ),
                overview: series.overview.clone(),
                season_count: seasons.len() as u32,
                episode_count: items.len() as u32,
                unwatched_count: items.iter().filter(|i| !i.watched).count() as u32,
                needs_review: items.iter().any(|i| i.needs_review(review_threshold)),
            };
            let added = items.iter().map(|i| i.added_at_ms).min().unwrap_or(0);
            Some((view, crate::library::sort_title(&series.title), added))
        })
        .collect();
    let directed = |ord: Ordering| match query.order {
        SortOrder::Asc => ord,
        SortOrder::Desc => ord.reverse(),
    };
    rows.sort_by(|a, b| {
        let primary = match query.sort {
            SeriesSort::Title => directed(a.1.cmp(&b.1)),
            SeriesSort::Added => directed(a.2.cmp(&b.2)),
        };
        primary
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.0.id.cmp(&b.0.id))
    });
    let total = rows.len() as u64;
    let items = rows
        .into_iter()
        .skip(query.offset as usize)
        .take(query.limit as usize)
        .map(|(view, _, _)| view)
        .collect();
    Page {
        items,
        total,
        offset: u64::from(query.offset),
    }
}

/// `MediaRepository::series_detail`.
pub(super) fn series_detail(
    db: &Db,
    series_id: &str,
    progress: &BTreeMap<String, crate::PlaybackProgress>,
) -> Option<SeriesDetailView> {
    let series = db.library.series.get(series_id)?;
    let episodes = series_episodes(db, series_id);
    let mut seasons: Vec<SeasonView> = Vec::new();
    for (season, item_id, _) in &episodes {
        let watched = db.items[*item_id].watched;
        match seasons.last_mut() {
            Some(last) if last.id == season.row.id => {
                last.episode_count += 1;
                last.unwatched_count += u32::from(!watched);
            }
            _ => seasons.push(SeasonView {
                id: season.row.id.clone(),
                number: season.row.number,
                title: season.row.title.clone(),
                poster: artwork_id(
                    db,
                    ArtworkOwner::Season(season.row.id.clone()),
                    ArtworkKind::Poster,
                ),
                episode_count: 1,
                unwatched_count: u32::from(!watched),
            }),
        }
    }
    // The episode left off most recently, else the first unwatched one, as the SQL orders them.
    let unwatched = || episodes.iter().filter(|(_, id, _)| !db.items[*id].watched);
    let started_at = |id: &str| {
        progress
            .get(id)
            .filter(|p| p.position_ms > 0)
            .map(|p| p.updated_at_ms)
    };
    let next_episode = unwatched()
        .filter_map(|row| started_at(row.1).map(|at| (row, at)))
        .min_by_key(|(_, at)| Reverse(*at))
        .map(|(row, _)| row)
        .or_else(|| unwatched().next())
        .map(|(season, id, _)| NextEpisode {
            season_id: season.row.id.clone(),
            media_item_id: (*id).to_owned(),
        });
    Some(SeriesDetailView {
        id: series.id.clone(),
        title: series.title.clone(),
        year: series.year,
        overview: series.overview.clone(),
        poster: artwork_id(
            db,
            ArtworkOwner::Series(series.id.clone()),
            ArtworkKind::Poster,
        ),
        backdrop: artwork_id(
            db,
            ArtworkOwner::Series(series.id.clone()),
            ArtworkKind::Backdrop,
        ),
        seasons,
        next_episode,
    })
}

/// `MediaRepository::list_episodes`.
pub(super) fn season_episodes(
    db: &Db,
    season_id: &str,
    review_threshold: f64,
    progress: &BTreeMap<String, crate::PlaybackProgress>,
) -> Result<Vec<EpisodeView>, AppError> {
    if !db.library.seasons.contains_key(season_id) {
        return Err(not_found("Saison", season_id));
    }
    let mut rows: Vec<EpisodeView> = db
        .library
        .episodes
        .iter()
        .filter(|(_, ep)| ep.season_id == season_id)
        .filter_map(|(item_id, ep)| {
            let item = db.items.get(item_id)?;
            Some(EpisodeView {
                id: item.id.clone(),
                number: ep.number,
                title: item.title.clone(),
                overview: ep.overview.clone(),
                still: artwork_id(db, ArtworkOwner::Item(item.id.clone()), ArtworkKind::Thumb),
                duration_ms: item.duration_ms,
                watched: item.watched,
                needs_review: item.needs_review(review_threshold),
                resume: progress.get(&item.id).map(|p| EpisodeResume {
                    position_ms: p.position_ms,
                    duration_ms: item.duration_ms,
                }),
            })
        })
        .collect();
    // Same ties as the SQL: the work's sort title, then its id.
    let sort_title = |view: &EpisodeView| db.items[&view.id].sort_title.as_str();
    rows.sort_by(|a, b| {
        a.number
            .cmp(&b.number)
            .then_with(|| sort_title(a).cmp(sort_title(b)))
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(rows)
}

/// Tracks of an album that still have their work, with the sort key of the SQL.
fn album_tracks<'a>(db: &'a Db, album_id: &str) -> Vec<(&'a str, &'a Track)> {
    db.library
        .tracks
        .iter()
        .filter(|(item_id, t)| {
            t.album_id.as_deref() == Some(album_id) && db.items.contains_key(*item_id)
        })
        .map(|(item_id, t)| (item_id.as_str(), t))
        .collect()
}

fn album_view(db: &Db, id: &str, album: &Album, track_count: usize) -> AlbumView {
    let artist = db.library.artist(album.artist_id.as_ref());
    AlbumView {
        id: id.to_owned(),
        title: album.title.clone(),
        year: album.year,
        cover: artwork_id(db, ArtworkOwner::Album(id.to_owned()), ArtworkKind::Cover),
        track_count: track_count as u32,
        artist_id: artist.as_ref().map(|a| a.id.clone()),
        artist_name: artist.map(|a| a.name),
    }
}

fn paginate<T>(rows: Vec<T>, offset: u32, limit: u32) -> Page<T> {
    let total = rows.len() as u64;
    Page {
        items: rows
            .into_iter()
            .skip(offset as usize)
            .take(limit as usize)
            .collect(),
        total,
        offset: u64::from(offset),
    }
}

/// `MediaRepository::list_artists`.
pub(super) fn artist_page(db: &Db, query: &ArtistQuery) -> Page<ArtistView> {
    let mut rows: Vec<(ArtistView, String)> = db
        .library
        .artists
        .values()
        .filter_map(|artist| {
            let albums: Vec<(&String, &Album, usize)> = db
                .library
                .albums
                .iter()
                .filter(|(_, a)| a.artist_id.as_deref() == Some(artist.id.as_str()))
                .map(|(id, a)| (id, a, album_tracks(db, id).len()))
                .filter(|(_, _, n)| *n > 0)
                .collect();
            if albums.is_empty() {
                return None;
            }
            // First album by title that has a cover, as the SQL.
            let mut by_title: Vec<_> = albums.iter().collect();
            by_title.sort_by(|a, b| {
                crate::library::sort_title(&a.1.title)
                    .cmp(&crate::library::sort_title(&b.1.title))
                    .then(a.0.cmp(b.0))
            });
            let cover = by_title.iter().find_map(|(id, _, _)| {
                artwork_id(db, ArtworkOwner::Album((*id).clone()), ArtworkKind::Cover)
            });
            let view = ArtistView {
                id: artist.id.clone(),
                name: artist.name.clone(),
                album_count: albums.len() as u32,
                track_count: albums.iter().map(|(_, _, n)| *n as u32).sum(),
                cover,
            };
            Some((view, crate::library::sort_title(&artist.name)))
        })
        .collect();
    rows.sort_by(|a, b| {
        let primary = match query.order {
            SortOrder::Asc => a.1.cmp(&b.1),
            SortOrder::Desc => b.1.cmp(&a.1),
        };
        primary.then_with(|| a.0.id.cmp(&b.0.id))
    });
    paginate(
        rows.into_iter().map(|(v, _)| v).collect(),
        query.offset,
        query.limit,
    )
}

/// `MediaRepository::list_albums`.
pub(super) fn album_page(db: &Db, query: &AlbumQuery) -> Page<AlbumView> {
    let mut rows: Vec<(AlbumView, String)> = db
        .library
        .albums
        .iter()
        .filter(|(_, a)| {
            query
                .artist_id
                .as_ref()
                .is_none_or(|id| a.artist_id.as_ref() == Some(id))
        })
        .filter_map(|(id, album)| {
            let n = album_tracks(db, id).len();
            (n > 0).then(|| {
                (
                    album_view(db, id, album, n),
                    crate::library::sort_title(&album.title),
                )
            })
        })
        .collect();
    let directed = |ord: Ordering| match query.order {
        SortOrder::Asc => ord,
        SortOrder::Desc => ord.reverse(),
    };
    rows.sort_by(|a, b| {
        let primary = match query.sort {
            AlbumSort::Title => directed(a.1.cmp(&b.1)),
            AlbumSort::Year => match (a.0.year, b.0.year) {
                (Some(x), Some(y)) => directed(x.cmp(&y)),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            },
        };
        primary
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.0.id.cmp(&b.0.id))
    });
    paginate(
        rows.into_iter().map(|(v, _)| v).collect(),
        query.offset,
        query.limit,
    )
}

/// `MediaRepository::album_detail`.
pub(super) fn album_detail(db: &Db, album_id: &str) -> Option<AlbumDetailView> {
    let album = db.library.albums.get(album_id)?;
    let mut tracks = album_tracks(db, album_id);
    // Numbered tracks by disc then number; the others after, by title.
    tracks.sort_by(|a, b| {
        let key = |(id, t): &(&str, &Track)| {
            (
                t.number.is_none(),
                t.disc.unwrap_or(1),
                t.number,
                db.items[*id].sort_title.clone(),
                id.to_string(),
            )
        };
        key(a).cmp(&key(b))
    });
    let views = tracks
        .iter()
        .map(|(id, t)| TrackView {
            id: (*id).to_owned(),
            disc: t.disc,
            number: t.number,
            title: db.items[*id].title.clone(),
            duration_ms: db.items[*id].duration_ms,
            artist_name: db.library.artist(t.artist_id.as_ref()).map(|a| a.name),
        })
        .collect();
    Some(AlbumDetailView {
        album: album_view(db, album_id, album, tracks.len()),
        tracks: views,
    })
}

fn work_of(db: &Db, item_id: &str) -> Option<Work> {
    let item = db.items.get(item_id)?.clone();
    let lib = &db.library;
    let meta = |owner: MetaOwner| {
        let genres = lib.genres.get(&owner).cloned().unwrap_or_default();
        let cast = lib
            .cast
            .get(&owner)
            .map(|c| c.iter().map(|c| c.name.clone()).collect())
            .unwrap_or_default();
        (genres, cast)
    };
    let (kind, (genres, cast)) = match item.kind {
        MediaKind::Movie => {
            let m = lib.movies.get(item_id)?;
            let kind = WorkKind::Movie {
                year: m.year,
                original_title: m.original_title.clone(),
                overview: m.overview.clone(),
                tmdb_id: m.tmdb_id,
            };
            (kind, meta(MetaOwner::Item(item_id.to_owned())))
        }
        MediaKind::Episode => {
            let e = lib.episodes.get(item_id)?;
            let season = lib.seasons.get(&e.season_id)?;
            let series = lib.series.get(&season.series_id)?.clone();
            let owner = MetaOwner::Series(series.id.clone());
            let kind = WorkKind::Episode {
                series,
                season: season.row.clone(),
                number: e.number,
                overview: e.overview.clone(),
                air_date: e.air_date.clone(),
            };
            (kind, meta(owner))
        }
        MediaKind::Track => {
            let t = lib.tracks.get(item_id)?;
            let album = t.album_id.as_ref().and_then(|id| {
                lib.albums.get(id).map(|a| AlbumRow {
                    id: id.clone(),
                    title: a.title.clone(),
                    year: a.year,
                    musicbrainz_id: a.musicbrainz_id.clone(),
                    artist: lib.artist(a.artist_id.as_ref()),
                })
            });
            let kind = WorkKind::Track {
                artist: lib.artist(t.artist_id.as_ref()),
                album,
                disc: t.disc,
                number: t.number,
            };
            (kind, (Vec::new(), Vec::new()))
        }
    };
    Some(Work {
        item,
        kind,
        genres,
        cast,
    })
}

#[async_trait]
impl LibraryRepository for Library {
    async fn attach_works(&self, works: &[NewWork]) -> Result<Vec<Attached>, AppError> {
        self.0
            .write(|db, now| works.iter().map(|w| attach(db, w, now)).collect())
    }

    async fn work(&self, item_id: &str) -> Result<Option<Work>, AppError> {
        Ok(self.0.read(|db| work_of(db, item_id)))
    }

    async fn set_match_locked(&self, item_id: &str, locked: bool) -> Result<(), AppError> {
        self.0.write(|db, now| {
            let item = db
                .items
                .get_mut(item_id)
                .ok_or_else(|| not_found("Média", item_id))?;
            item.match_locked = locked;
            item.updated_at_ms = now;
            Ok(())
        })
    }

    async fn apply_movie(&self, item_id: &str, meta: MovieMetadata) -> Result<bool, AppError> {
        self.0.write(|db, now| {
            if item_of(db, item_id, MediaKind::Movie)?.match_locked {
                return Ok(false);
            }
            retitle(db, item_id, &meta.title, &meta.sort_title, now);
            fill_duration(db, item_id, meta.duration_ms);
            let lib = &mut db.library;
            if let Some(movie) = lib.movies.get_mut(item_id) {
                movie.tmdb_id = Some(meta.tmdb_id);
                movie.year = meta.year.or(movie.year);
                movie.original_title = meta.original_title.clone();
                movie.overview = meta.overview.clone();
            }
            lib.set_meta(
                MetaOwner::Item(item_id.to_owned()),
                &meta.genres,
                &meta.cast,
            );
            lib.set_artwork(&ArtworkOwner::Item(item_id.to_owned()), &meta.artwork);
            Ok(true)
        })
    }

    async fn apply_series(&self, item_id: &str, meta: SeriesMetadata) -> Result<bool, AppError> {
        self.0.write(|db, _| {
            if item_of(db, item_id, MediaKind::Episode)?.match_locked {
                return Ok(false);
            }
            let lib = &mut db.library;
            let episode = lib
                .episodes
                .get(item_id)
                .ok_or_else(|| not_found("Épisode", item_id))?
                .clone();
            let series_id = lib.seasons[&episode.season_id].series_id.clone();
            let twin = lib
                .series
                .values()
                .find(|s| s.id != series_id && s.tmdb_id == Some(meta.tmdb_id))
                .map(|s| s.id.clone());
            if let Some(twin) = twin {
                let number = lib.seasons[&episode.season_id].row.number;
                let season = lib.season_for(&twin, number, &format!("{twin}:s{number}"));
                if let Some(e) = lib.episodes.get_mut(item_id) {
                    e.season_id = season;
                }
                for owner in lib.keys.values_mut() {
                    if *owner == KeyOwner::Series(series_id.clone()) {
                        *owner = KeyOwner::Series(twin.clone());
                    }
                }
                let seasons: Vec<&String> = lib
                    .seasons
                    .iter()
                    .filter(|(_, s)| s.series_id == series_id)
                    .map(|(id, _)| id)
                    .collect();
                let emptied = !lib
                    .episodes
                    .values()
                    .any(|e| seasons.contains(&&e.season_id));
                if emptied {
                    lib.drop_series(&series_id);
                }
                return Ok(true);
            }
            if let Some(series) = lib.series.get_mut(&series_id) {
                series.title = meta.title.clone();
                series.year = meta.year.or(series.year);
                series.overview = meta.overview.clone();
                series.tmdb_id = Some(meta.tmdb_id);
            }
            lib.set_meta(
                MetaOwner::Series(series_id.clone()),
                &meta.genres,
                &meta.cast,
            );
            lib.set_artwork(&ArtworkOwner::Series(series_id), &meta.artwork);
            Ok(true)
        })
    }

    async fn apply_episode(&self, item_id: &str, meta: EpisodeMetadata) -> Result<bool, AppError> {
        self.0.write(|db, now| {
            if item_of(db, item_id, MediaKind::Episode)?.match_locked {
                return Ok(false);
            }
            if let Some(title) = &meta.title {
                retitle(db, item_id, title, &crate::library::sort_title(title), now);
            }
            fill_duration(db, item_id, meta.duration_ms);
            let lib = &mut db.library;
            let Some(episode) = lib.episodes.get_mut(item_id) else {
                return Err(not_found("Épisode", item_id));
            };
            episode.overview = meta.overview.clone();
            episode.air_date = meta.air_date.clone();
            let season_id = episode.season_id.clone();
            if let Some(title) = &meta.season_title
                && let Some(season) = lib.seasons.get_mut(&season_id)
            {
                season.row.title = Some(title.clone());
            }
            lib.set_artwork(&ArtworkOwner::Season(season_id), &meta.season_artwork);
            lib.set_artwork(&ArtworkOwner::Item(item_id.to_owned()), &meta.artwork);
            Ok(true)
        })
    }

    async fn apply_album(&self, item_id: &str, meta: AlbumMetadata) -> Result<bool, AppError> {
        self.0.write(|db, _| {
            if item_of(db, item_id, MediaKind::Track)?.match_locked {
                return Ok(false);
            }
            let lib = &mut db.library;
            let album_id = lib
                .tracks
                .get(item_id)
                .and_then(|t| t.album_id.clone())
                .ok_or_else(|| not_found("Album", item_id))?;
            let taken = lib.albums.iter().any(|(id, a)| {
                *id != album_id && a.musicbrainz_id.as_deref() == Some(&meta.musicbrainz_id)
            });
            let album = lib
                .albums
                .get_mut(&album_id)
                .ok_or_else(|| not_found("Album", &album_id))?;
            if !taken {
                album.musicbrainz_id = Some(meta.musicbrainz_id.clone());
            }
            album.year = meta.year.or(album.year);
            let artist_id = album.artist_id.clone();
            if let (Some(artist_id), Some(mbid)) = (artist_id, &meta.artist_musicbrainz_id) {
                let taken = lib.artists.values().any(|a| {
                    a.id != artist_id && a.musicbrainz_id.as_deref() == Some(mbid.as_str())
                });
                if !taken && let Some(artist) = lib.artists.get_mut(&artist_id) {
                    artist.musicbrainz_id = Some(mbid.clone());
                }
            }
            lib.set_artwork(&ArtworkOwner::Album(album_id), &meta.artwork);
            Ok(true)
        })
    }

    async fn save_candidates(
        &self,
        item_id: &str,
        candidates: &[NewCandidate],
    ) -> Result<(), AppError> {
        self.0.write(|db, _| {
            if !db.items.contains_key(item_id) {
                return Err(not_found("Média", item_id));
            }
            let list = db.library.candidates.entry(item_id.to_owned()).or_default();
            list.retain(|c| !candidates.iter().any(|n| n.provider == c.provider));
            for c in candidates {
                list.retain(|old| {
                    !(old.provider == c.provider && old.external_id == c.external_id)
                });
                list.push(MatchCandidate {
                    provider: c.provider,
                    external_id: c.external_id.clone(),
                    title: c.title.clone(),
                    year: c.year,
                    score: c.score.clamp(0.0, 1.0),
                });
            }
            Ok(())
        })
    }

    async fn candidates(&self, item_id: &str) -> Result<Vec<MatchCandidate>, AppError> {
        let mut all = self.0.read(|db| {
            db.library
                .candidates
                .get(item_id)
                .cloned()
                .unwrap_or_default()
        });
        all.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.external_id.cmp(&b.external_id))
        });
        Ok(all)
    }

    async fn artwork(&self, owner: &ArtworkOwner) -> Result<Vec<ArtworkRow>, AppError> {
        let mut rows: Vec<ArtworkRow> = self.0.read(|db| {
            db.library
                .artwork
                .iter()
                .filter(|(o, _)| o == owner)
                .map(|(_, row)| row.clone())
                .collect()
        });
        rows.sort_by_key(|r| r.kind.as_str());
        Ok(rows)
    }
}

#[async_trait]
impl EnrichmentRepository for Queue {
    async fn enqueue(&self, item_id: &str, provider: Provider) -> Result<(), AppError> {
        self.0.write(|db, now| {
            if !db.items.contains_key(item_id) {
                return Err(not_found("Média", item_id));
            }
            db.library.enqueue(item_id, provider, now);
            Ok(())
        })
    }

    async fn job(
        &self,
        item_id: &str,
        provider: Provider,
    ) -> Result<Option<EnrichmentJob>, AppError> {
        Ok(self
            .0
            .read(|db| db.library.jobs.get(&job_id(item_id, provider)).cloned()))
    }

    async fn claim_due(
        &self,
        provider: Provider,
        now_ms: u64,
    ) -> Result<Option<EnrichmentJob>, AppError> {
        self.0.write(|db, now| {
            let due = db
                .library
                .jobs
                .values()
                .filter(|j| {
                    j.provider == provider
                        && j.status == JobStatus::Pending
                        && j.next_attempt_at_ms <= now_ms
                        && j.next_attempt_at_ms < PARKED_AT_MS
                })
                .min_by(|a, b| {
                    (a.next_attempt_at_ms, a.created_at_ms, &a.id).cmp(&(
                        b.next_attempt_at_ms,
                        b.created_at_ms,
                        &b.id,
                    ))
                })
                .map(|j| j.id.clone());
            Ok(due.and_then(|id| {
                let job = db.library.jobs.get_mut(&id)?;
                job.status = JobStatus::Running;
                job.updated_at_ms = now;
                Some(job.clone())
            }))
        })
    }

    async fn finish(&self, job_id: &str, outcome: JobOutcome) -> Result<(), AppError> {
        self.0.write(|db, now| {
            let job = db
                .library
                .jobs
                .get_mut(job_id)
                .ok_or_else(|| not_found("Tâche", job_id))?;
            job.updated_at_ms = now;
            match outcome {
                JobOutcome::Done => {
                    job.status = JobStatus::Done;
                    job.attempts += 1;
                    job.last_error = None;
                }
                JobOutcome::Failed { error } => {
                    job.status = JobStatus::Failed;
                    job.attempts += 1;
                    job.last_error = Some(error);
                }
                JobOutcome::Retry { at_ms, error } => {
                    job.status = JobStatus::Pending;
                    job.attempts += 1;
                    job.next_attempt_at_ms = at_ms.min(PARKED_AT_MS - 1);
                    job.last_error = Some(error);
                }
                JobOutcome::Parked { error } => {
                    job.status = JobStatus::Pending;
                    job.next_attempt_at_ms = PARKED_AT_MS;
                    job.last_error = Some(error);
                }
            }
            Ok(())
        })
    }

    async fn next_due_at(&self, provider: Provider) -> Result<Option<u64>, AppError> {
        Ok(self.0.read(|db| {
            db.library
                .jobs
                .values()
                .filter(|j| j.provider == provider && j.status == JobStatus::Pending)
                .map(|j| j.next_attempt_at_ms)
                .filter(|&at| at < PARKED_AT_MS)
                .min()
        }))
    }

    async fn park_pending(&self, provider: Provider, error: &str) -> Result<u64, AppError> {
        self.0.write(|db, now| {
            let mut count = 0;
            for job in db.library.jobs.values_mut() {
                if job.provider == provider
                    && job.status == JobStatus::Pending
                    && job.next_attempt_at_ms != PARKED_AT_MS
                {
                    job.next_attempt_at_ms = PARKED_AT_MS;
                    job.last_error = Some(error.to_owned());
                    job.updated_at_ms = now;
                    count += 1;
                }
            }
            Ok(count)
        })
    }

    async fn wake(&self, provider: Provider, now_ms: u64, parked: bool) -> Result<u64, AppError> {
        self.0.write(|db, now| {
            let mut count = 0;
            for job in db.library.jobs.values_mut() {
                if job.provider == provider
                    && job.status == JobStatus::Pending
                    && job.next_attempt_at_ms > now_ms
                    && (parked || !job.is_parked())
                {
                    job.next_attempt_at_ms = now_ms;
                    job.updated_at_ms = now;
                    count += 1;
                }
            }
            Ok(count)
        })
    }

    async fn recover(&self) -> Result<u64, AppError> {
        self.0.write(|db, now| {
            let mut count = 0;
            for job in db.library.jobs.values_mut() {
                if job.status == JobStatus::Running {
                    job.status = JobStatus::Pending;
                    job.updated_at_ms = now;
                    count += 1;
                }
            }
            Ok(count)
        })
    }
}
