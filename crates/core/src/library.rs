//! Library population (ARCHITECTURE §4, « Reconnaissance »): turns the files a
//! scan wrote into works (movie, series/season/episode, artist/album/track).
//!
//! Runs after every applied scan, offline and without any key: recognition is
//! pure, and the provider lookups happen later in the enrichment queue, whose
//! jobs `LibraryRepository::attach_works` creates with the works.
//!
//! Works are found again by keys built from what was recognized (normalized
//! names and numbers, `keys`), never from the display title that enrichment
//! may rewrite: a rescan, or a new episode of a renamed series, lands on the
//! same rows.

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::{
    AlbumDetailView, AlbumQuery, AlbumView, AppError, AppEvent, ArtistQuery, ArtistView, Attached,
    AudioTags, Clock, DEFAULT_REVIEW_THRESHOLD, EntryRef, EpisodeView, EventBus, Guess,
    LibraryRepository, MAX_PAGE_SIZE, MediaFile, MediaRepository, MovieQuery, MovieView, NewParent,
    NewWork, NewWorkKind, Page, Recognition, SeriesDetailView, SeriesQuery, SeriesView, recognize,
    year_from_unix_ms,
};

/// Works attached per transaction: bounds how long the write lock is held.
const BATCH_SIZE: usize = 200;

/// What one recognition pass did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RecognitionReport {
    /// Files attached to a work, new or existing.
    pub attached: u64,
    /// Works created, each with its enrichment job queued.
    pub created: u64,
}

pub mod keys {
    //! Dedupe keys. Lowercase alphanumeric words: `Doctor.Who`, `doctor who`
    //! and `Doctor Who` are the same series. Accents are kept, so `Amélie`
    //! and `Amelie` stay apart: merging two works is worse than splitting one,
    //! which the manual correction fixes.

    pub fn normalize(name: &str) -> String {
        let mut out = String::with_capacity(name.len());
        for word in name
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
        {
            if !out.is_empty() {
                out.push(' ');
            }
            out.extend(word.chars().flat_map(char::to_lowercase));
        }
        out
    }

    fn year(year: Option<i32>) -> String {
        year.map(|y| y.to_string()).unwrap_or_default()
    }

    pub fn movie(title: &str, year: Option<i32>) -> String {
        format!("movie:{}:{}", normalize(title), self::year(year))
    }

    pub fn series(name: &str, year: Option<i32>) -> String {
        format!("series:{}:{}", normalize(name), self::year(year))
    }

    pub fn episode(series_key: &str, season: u32, episode: u32) -> String {
        format!("episode:{series_key}:{season}:{episode}")
    }

    pub fn artist(name: &str) -> String {
        format!("artist:{}", normalize(name))
    }

    pub fn album(album_artist_key: Option<&str>, title: &str) -> String {
        format!(
            "album:{}:{}",
            album_artist_key.unwrap_or_default(),
            normalize(title)
        )
    }

    pub fn track(album_key: &str, disc: Option<u32>, number: Option<u32>, title: &str) -> String {
        let n = |v: Option<u32>| v.map(|v| v.to_string()).unwrap_or_default();
        format!(
            "track:{album_key}:{}:{}:{}",
            n(disc),
            n(number),
            normalize(title)
        )
    }

    /// For a work too vague to be the same as another file's: one per file.
    pub fn file(kind: &str, file_id: &str) -> String {
        format!("{kind}:file:{file_id}")
    }
}

/// Sort form of a title: lowercase, without a leading article.
pub fn sort_title(title: &str) -> String {
    const ARTICLES: &[&str] = &["the ", "a ", "an ", "le ", "la ", "les ", "l'", "l’"];
    let lower = title.trim().to_lowercase();
    ARTICLES
        .iter()
        .find_map(|article| {
            lower
                .strip_prefix(article)
                .filter(|rest| !rest.trim().is_empty())
        })
        .unwrap_or(&lower)
        .trim()
        .chars()
        .map(fold_diacritic)
        .collect()
}

/// SQLite and the fakes compare sort keys byte by byte: without folding,
/// « Été 85 » would sort after « Zodiac ». Covers the Latin letters of the
/// languages the interface targets; ligatures fold to their first letter,
/// enough for ordering.
fn fold_diacritic(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'æ' => 'a',
        'ç' => 'c',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ñ' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'œ' => 'o',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'ý' | 'ÿ' => 'y',
        _ => c,
    }
}

struct Inner {
    media: Arc<dyn MediaRepository>,
    library: Arc<dyn LibraryRepository>,
    clock: Arc<dyn Clock>,
    events: EventBus,
}

#[derive(Clone)]
pub struct LibraryService {
    inner: Arc<Inner>,
}

impl LibraryService {
    pub fn new(
        media: Arc<dyn MediaRepository>,
        library: Arc<dyn LibraryRepository>,
        clock: Arc<dyn Clock>,
        events: EventBus,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                media,
                library,
                clock,
                events,
            }),
        }
    }

    /// Recognizes the present files of a source that have no work yet, plus
    /// `modified` ones (their tags or name may say something else now), and
    /// attaches each to its work. `generation` is the scan's: with the file id
    /// it makes the ids of new rows unique. Files that are neither audio nor
    /// video are skipped; a file whose work is `match_locked` is left alone.
    /// Publishes `AppEvent::LibraryChanged` when works were created, which
    /// wakes the enrichment queue.
    pub async fn recognize_source(
        &self,
        source_id: &str,
        generation: u64,
        modified: &BTreeSet<String>,
    ) -> Result<RecognitionReport, AppError> {
        let current_year = year_from_unix_ms(self.inner.clock.now_ms());
        let files = self.inner.media.list_files(source_id).await?;
        let mut works = Vec::new();
        for file in files.iter().filter(|f| {
            f.missing_since_ms.is_none() && (f.media_item_id.is_none() || modified.contains(&f.id))
        }) {
            let Ok(entry) = EntryRef::new(file.rel_path.as_str()) else {
                continue;
            };
            let tags = if file.has_audio_tags {
                self.inner.media.audio_tags(&file.id).await?
            } else {
                None
            };
            if let Some(recognition) = recognize(&entry, tags.as_ref(), current_year) {
                works.push(new_work(file, &entry, generation, recognition));
            }
        }

        let mut report = RecognitionReport::default();
        for batch in works.chunks(BATCH_SIZE) {
            for attached in self.inner.library.attach_works(batch).await? {
                match attached {
                    Attached::Created(_) => {
                        report.created += 1;
                        report.attached += 1;
                    }
                    Attached::Reused(_) => report.attached += 1,
                    Attached::Locked(_) => {}
                }
            }
        }
        if report.created > 0 {
            self.inner.events.publish(AppEvent::LibraryChanged {
                source_id: source_id.to_owned(),
            });
        }
        Ok(report)
    }

    /// One page of the movie grid. Reads the database only: no provider, no
    /// source (C6), so it answers offline and while a source is down.
    pub async fn list_movies(&self, query: MovieQuery) -> Result<Page<MovieView>, AppError> {
        let query = MovieQuery {
            limit: query.limit.clamp(1, MAX_PAGE_SIZE),
            ..query
        };
        let page = self
            .inner
            .media
            .list_movies(&query, DEFAULT_REVIEW_THRESHOLD)
            .await?;
        Ok(page.map(|row| MovieView::new(row, DEFAULT_REVIEW_THRESHOLD)))
    }

    /// One page of the series grid. Database only, like [`Self::list_movies`].
    pub async fn list_series(&self, query: SeriesQuery) -> Result<Page<SeriesView>, AppError> {
        let query = SeriesQuery {
            limit: query.limit.clamp(1, MAX_PAGE_SIZE),
            ..query
        };
        self.inner
            .media
            .list_series(&query, DEFAULT_REVIEW_THRESHOLD)
            .await
    }

    /// A series and its seasons. `not_found` if the series does not exist.
    pub async fn series_detail(&self, series_id: &str) -> Result<SeriesDetailView, AppError> {
        self.inner
            .media
            .series_detail(series_id)
            .await?
            .ok_or_else(|| crate::repository::not_found("Série", series_id))
    }

    /// The episodes of a season, with where each one was left off.
    pub async fn list_episodes(&self, season_id: &str) -> Result<Vec<EpisodeView>, AppError> {
        self.inner
            .media
            .list_episodes(season_id, DEFAULT_REVIEW_THRESHOLD)
            .await
    }

    /// One page of the artist grid. Database only, like [`Self::list_movies`].
    pub async fn list_artists(&self, query: ArtistQuery) -> Result<Page<ArtistView>, AppError> {
        let query = ArtistQuery {
            limit: query.limit.clamp(1, MAX_PAGE_SIZE),
            ..query
        };
        self.inner.media.list_artists(&query).await
    }

    /// One page of albums, those of one artist if `artist_id` is set.
    pub async fn list_albums(&self, query: AlbumQuery) -> Result<Page<AlbumView>, AppError> {
        let query = AlbumQuery {
            limit: query.limit.clamp(1, MAX_PAGE_SIZE),
            ..query
        };
        self.inner.media.list_albums(&query).await
    }

    /// An album and its tracks. `not_found` if the album does not exist.
    pub async fn album_detail(&self, album_id: &str) -> Result<AlbumDetailView, AppError> {
        self.inner
            .media
            .album_detail(album_id)
            .await?
            .ok_or_else(|| crate::repository::not_found("Album", album_id))
    }
}

/// Ids of the rows a file may create: unique, since a file is recognized at
/// most once per scan generation.
struct Ids<'a> {
    file_id: &'a str,
    generation: u64,
}

impl Ids<'_> {
    fn id(&self, prefix: &str) -> String {
        format!("{prefix}:{}:{}", self.file_id, self.generation)
    }

    fn parent(&self, prefix: &str, key: String, name: &str, year: Option<i32>) -> NewParent {
        NewParent {
            id: self.id(prefix),
            key,
            name: name.to_owned(),
            sort_name: sort_title(name),
            year,
        }
    }
}

fn new_work(file: &MediaFile, entry: &EntryRef, generation: u64, rec: Recognition) -> NewWork {
    let ids = Ids {
        file_id: &file.id,
        generation,
    };
    let (key, title, duration_ms, kind) = match rec.guess {
        Guess::Movie { title, year } => {
            let year = year.map(i32::from);
            let key = if keys::normalize(&title).is_empty() {
                keys::file("movie", &file.id)
            } else {
                keys::movie(&title, year)
            };
            (key, title, None, NewWorkKind::Movie { year })
        }
        Guess::Episode {
            show,
            season,
            episode,
            title,
            year,
            ..
        } => {
            let year = year.map(i32::from);
            let series_key = if keys::normalize(&show).is_empty() {
                keys::file("series", &file.id)
            } else {
                keys::series(&show, year)
            };
            let key = keys::episode(&series_key, season, episode);
            let title = title
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| format!("Épisode {episode}"));
            let series = ids.parent("series", series_key, &show, year);
            let kind = NewWorkKind::Episode {
                series,
                season_id: ids.id("season"),
                season,
                episode,
            };
            (key, title, None, kind)
        }
        Guess::Track(tags) => track(file, entry, &ids, tags),
    };
    NewWork {
        file_id: file.id.clone(),
        item_id: ids.id("item"),
        key,
        sort_title: sort_title(&title),
        title,
        duration_ms,
        confidence: rec.confidence,
        kind,
    }
}

type Track = (String, String, Option<u64>, NewWorkKind);

fn track(file: &MediaFile, entry: &EntryRef, ids: &Ids<'_>, tags: AudioTags) -> Track {
    let title = tags
        .title
        .clone()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| file_stem(entry));
    let artist_of = |prefix: &str, name: &Option<String>| {
        name.as_deref()
            .filter(|n| !keys::normalize(n).is_empty())
            .map(|n| ids.parent(prefix, keys::artist(n), n, None))
    };
    let artist = artist_of("artist", &tags.artist);
    let album_artist = artist_of("album-artist", &tags.album_artist);
    let album = tags
        .album
        .as_deref()
        .filter(|a| !keys::normalize(a).is_empty())
        .map(|a| {
            let key = keys::album(album_artist.as_ref().map(|p| p.key.as_str()), a);
            ids.parent("album", key, a, None)
        });
    // Without an album, nothing tells two tracks of the same name apart.
    let key = match &album {
        Some(album) if !keys::normalize(&title).is_empty() => {
            keys::track(&album.key, tags.disc, tags.track, &title)
        }
        _ => keys::file("track", &file.id),
    };
    let kind = NewWorkKind::Track {
        artist,
        album_artist,
        album,
        disc: tags.disc,
        number: tags.track,
    };
    (key, title, tags.duration_ms, kind)
}

fn file_stem(entry: &EntryRef) -> String {
    let name = entry.components().last().unwrap_or_default();
    name.rsplit_once('.')
        .map_or(name, |(stem, _)| stem)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_ignore_case_and_separators() {
        assert_eq!(keys::normalize("Doctor.Who"), "doctor who");
        assert_eq!(keys::normalize("  The_Office (US) "), "the office us");
        assert_eq!(keys::normalize("Amélie"), "amélie");
        assert_eq!(
            keys::series("Doctor.Who", Some(2005)),
            keys::series("doctor who", Some(2005))
        );
        assert_ne!(
            keys::series("Doctor Who", Some(2005)),
            keys::series("Doctor Who", None)
        );
    }

    #[test]
    fn sort_titles_drop_a_leading_article() {
        assert_eq!(sort_title("The Matrix"), "matrix");
        assert_eq!(sort_title("Le Voyage"), "voyage");
        assert_eq!(sort_title("L'Odyssée"), "odyssee");
        assert_eq!(sort_title("The"), "the");
        assert_eq!(sort_title("Alien"), "alien");
    }

    #[test]
    fn accented_titles_sort_with_their_base_letter() {
        assert_eq!(sort_title("Été 85"), "ete 85");
        assert!(sort_title("Élémentaire") < sort_title("Zodiac"));
        assert_eq!(sort_title("Œdipe"), "odipe");
    }
}
