//! SQLite implementation of `LibraryRepository`: works, their parents, their
//! metadata and the recognition keys (`match_key`).

use std::collections::BTreeSet;
use std::sync::Arc;

use async_trait::async_trait;
use om_core::repository::{conflict, not_found};
use om_core::{
    AlbumMetadata, AlbumRow, AppError, ArtistRow, ArtworkKind, ArtworkOwner, ArtworkRow, Attached,
    Clock, EpisodeMetadata, LibraryRepository, MatchCandidate, MediaKind, MovieMetadata,
    NewArtwork, NewCandidate, NewCredit, NewParent, NewWork, NewWorkKind, Provider, SeasonRow,
    SeriesMetadata, SeriesRow, Work, WorkKind,
};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqliteConnection, SqlitePool};

use crate::db::{Violation, db_error, from_sql, to_sql, violation};
use crate::media::{item_from_row, kind_to_sql};

pub struct SqliteLibraryRepository {
    pool: SqlitePool,
    clock: Arc<dyn Clock>,
}

impl SqliteLibraryRepository {
    pub fn new(pool: SqlitePool, clock: Arc<dyn Clock>) -> Self {
        Self { pool, clock }
    }

    fn now(&self) -> i64 {
        to_sql(self.clock.now_ms())
    }
}

fn opt_u32(row: &SqliteRow, column: &str) -> Result<Option<u32>, AppError> {
    Ok(row
        .try_get::<Option<i64>, _>(column)
        .map_err(db_error)?
        .and_then(|v| u32::try_from(v).ok()))
}

fn opt_i32(row: &SqliteRow, column: &str) -> Result<Option<i32>, AppError> {
    Ok(row
        .try_get::<Option<i64>, _>(column)
        .map_err(db_error)?
        .and_then(|v| i32::try_from(v).ok()))
}

fn opt_u64(row: &SqliteRow, column: &str) -> Result<Option<u64>, AppError> {
    Ok(row
        .try_get::<Option<i64>, _>(column)
        .map_err(db_error)?
        .map(from_sql))
}

fn get<'r, T: sqlx::Decode<'r, sqlx::Sqlite> + sqlx::Type<sqlx::Sqlite>>(
    row: &'r SqliteRow,
    column: &str,
) -> Result<T, AppError> {
    row.try_get(column).map_err(db_error)
}

fn kind_from_sql(raw: &str) -> Result<ArtworkKind, AppError> {
    [
        ArtworkKind::Poster,
        ArtworkKind::Backdrop,
        ArtworkKind::Thumb,
        ArtworkKind::Cover,
        ArtworkKind::Photo,
    ]
    .into_iter()
    .find(|k| k.as_str() == raw)
    .ok_or_else(|| db_error(format!("type d'image inconnu : {raw}")))
}

fn provider_from_sql(raw: &str) -> Result<Provider, AppError> {
    Provider::parse(raw).ok_or_else(|| db_error(format!("fournisseur inconnu : {raw}")))
}

/// Kind and lock of a work, `not_found` if it is not a work of `kind`.
async fn locked(
    conn: &mut SqliteConnection,
    item_id: &str,
    kind: MediaKind,
) -> Result<bool, AppError> {
    let row = sqlx::query("SELECT kind, match_locked FROM media_item WHERE id = ?1")
        .bind(item_id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(db_error)?
        .ok_or_else(|| not_found("Média", item_id))?;
    if get::<&str>(&row, "kind")? != kind_to_sql(kind) {
        return Err(not_found("Média", item_id));
    }
    get(&row, "match_locked")
}

async fn key_owner(
    conn: &mut SqliteConnection,
    key: &str,
    column: &'static str,
) -> Result<Option<String>, AppError> {
    let sql = match column {
        "media_item_id" => "SELECT media_item_id FROM match_key WHERE key = ?1",
        "series_id" => "SELECT series_id FROM match_key WHERE key = ?1",
        "artist_id" => "SELECT artist_id FROM match_key WHERE key = ?1",
        _ => "SELECT album_id FROM match_key WHERE key = ?1",
    };
    Ok(sqlx::query_scalar::<_, Option<String>>(sql)
        .bind(key)
        .fetch_optional(&mut *conn)
        .await
        .map_err(db_error)?
        .flatten())
}

async fn add_key(
    conn: &mut SqliteConnection,
    key: &str,
    column: &'static str,
    id: &str,
) -> Result<(), AppError> {
    let sql = match column {
        "media_item_id" => "INSERT INTO match_key (key, media_item_id) VALUES (?1, ?2)",
        "series_id" => "INSERT INTO match_key (key, series_id) VALUES (?1, ?2)",
        "artist_id" => "INSERT INTO match_key (key, artist_id) VALUES (?1, ?2)",
        _ => "INSERT INTO match_key (key, album_id) VALUES (?1, ?2)",
    };
    sqlx::query(sql)
        .bind(key)
        .bind(id)
        .execute(&mut *conn)
        .await
        .map_err(db_error)?;
    Ok(())
}

fn on_insert<'a>(what: &'static str, id: &'a str) -> impl FnOnce(sqlx::Error) -> AppError + 'a {
    move |e| match violation(&e) {
        Some(Violation::Unique) => conflict(what, id),
        _ => db_error(e),
    }
}

async fn series_for(conn: &mut SqliteConnection, parent: &NewParent) -> Result<String, AppError> {
    if let Some(id) = key_owner(conn, &parent.key, "series_id").await? {
        return Ok(id);
    }
    sqlx::query("INSERT INTO series (id, title, sort_title, year) VALUES (?1, ?2, ?3, ?4)")
        .bind(&parent.id)
        .bind(&parent.name)
        .bind(&parent.sort_name)
        .bind(parent.year.map(i64::from))
        .execute(&mut *conn)
        .await
        .map_err(on_insert("Série", &parent.id))?;
    add_key(conn, &parent.key, "series_id", &parent.id).await?;
    Ok(parent.id.clone())
}

async fn season_for(
    conn: &mut SqliteConnection,
    series_id: &str,
    number: u32,
    new_id: &str,
) -> Result<String, AppError> {
    let found: Option<String> =
        sqlx::query_scalar("SELECT id FROM season WHERE series_id = ?1 AND number = ?2")
            .bind(series_id)
            .bind(i64::from(number))
            .fetch_optional(&mut *conn)
            .await
            .map_err(db_error)?;
    if let Some(id) = found {
        return Ok(id);
    }
    sqlx::query("INSERT INTO season (id, series_id, number) VALUES (?1, ?2, ?3)")
        .bind(new_id)
        .bind(series_id)
        .bind(i64::from(number))
        .execute(&mut *conn)
        .await
        .map_err(on_insert("Saison", new_id))?;
    Ok(new_id.to_owned())
}

async fn artist_for(conn: &mut SqliteConnection, parent: &NewParent) -> Result<String, AppError> {
    if let Some(id) = key_owner(conn, &parent.key, "artist_id").await? {
        return Ok(id);
    }
    sqlx::query("INSERT INTO artist (id, name, sort_name) VALUES (?1, ?2, ?3)")
        .bind(&parent.id)
        .bind(&parent.name)
        .bind(&parent.sort_name)
        .execute(&mut *conn)
        .await
        .map_err(on_insert("Artiste", &parent.id))?;
    add_key(conn, &parent.key, "artist_id", &parent.id).await?;
    Ok(parent.id.clone())
}

async fn album_for(
    conn: &mut SqliteConnection,
    parent: &NewParent,
    artist_id: Option<&str>,
) -> Result<String, AppError> {
    if let Some(id) = key_owner(conn, &parent.key, "album_id").await? {
        return Ok(id);
    }
    sqlx::query(
        "INSERT INTO album (id, artist_id, title, sort_title, year) VALUES (?1, ?2, ?3, ?4, ?5)",
    )
    .bind(&parent.id)
    .bind(artist_id)
    .bind(&parent.name)
    .bind(&parent.sort_name)
    .bind(parent.year.map(i64::from))
    .execute(&mut *conn)
    .await
    .map_err(on_insert("Album", &parent.id))?;
    add_key(conn, &parent.key, "album_id", &parent.id).await?;
    Ok(parent.id.clone())
}

/// Search context of a work (`media_fts.context`): the series, the artist
/// and the album, which only this repository knows.
async fn set_search_context(
    conn: &mut SqliteConnection,
    item_id: &str,
    context: &str,
) -> Result<(), AppError> {
    sqlx::query("UPDATE media_fts SET context = ?2 WHERE media_item_id = ?1")
        .bind(item_id)
        .bind(context)
        .execute(&mut *conn)
        .await
        .map_err(db_error)?;
    Ok(())
}

async fn create(conn: &mut SqliteConnection, work: &NewWork, now: i64) -> Result<(), AppError> {
    let id = &work.item_id;
    sqlx::query(
        "INSERT INTO media_item (id, kind, title, sort_title, duration_ms, match_confidence, \
         added_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
    )
    .bind(id)
    .bind(kind_to_sql(work.media_kind()))
    .bind(&work.title)
    .bind(&work.sort_title)
    .bind(work.duration_ms.map(to_sql))
    .bind(work.confidence.clamp(0.0, 1.0))
    .bind(now)
    .execute(&mut *conn)
    .await
    .map_err(on_insert("Média", id))?;
    match &work.kind {
        NewWorkKind::Movie { year } => {
            sqlx::query("INSERT INTO movie (media_item_id, year) VALUES (?1, ?2)")
                .bind(id)
                .bind(year.map(i64::from))
                .execute(&mut *conn)
                .await
                .map_err(db_error)?;
        }
        NewWorkKind::Episode {
            series,
            season_id,
            season,
            episode,
        } => {
            let series_id = series_for(conn, series).await?;
            let season_id = season_for(conn, &series_id, *season, season_id).await?;
            sqlx::query(
                "INSERT INTO episode (media_item_id, season_id, number) VALUES (?1, ?2, ?3)",
            )
            .bind(id)
            .bind(&season_id)
            .bind(i64::from(*episode))
            .execute(&mut *conn)
            .await
            .map_err(db_error)?;
            set_search_context(conn, id, &series.name).await?;
        }
        NewWorkKind::Track {
            artist,
            album_artist,
            album,
            disc,
            number,
        } => {
            let artist_id = match artist {
                Some(a) => Some(artist_for(conn, a).await?),
                None => None,
            };
            let album_artist_id = match album_artist {
                Some(a) => Some(artist_for(conn, a).await?),
                None => None,
            };
            let album_id = match album {
                Some(a) => Some(album_for(conn, a, album_artist_id.as_deref()).await?),
                None => None,
            };
            sqlx::query(
                "INSERT INTO track (media_item_id, album_id, artist_id, disc, number) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )
            .bind(id)
            .bind(&album_id)
            .bind(&artist_id)
            .bind(disc.map(i64::from))
            .bind(number.map(i64::from))
            .execute(&mut *conn)
            .await
            .map_err(db_error)?;
            let context: Vec<&str> = [artist, album_artist, album]
                .into_iter()
                .flatten()
                .map(|p| p.name.as_str())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            set_search_context(conn, id, &context.join(" ")).await?;
        }
    }
    add_key(conn, &work.key, "media_item_id", id).await?;
    if let Some(provider) = work.provider() {
        crate::enrichment::insert_job(conn, id, provider, now).await?;
    }
    Ok(())
}

async fn attach(
    conn: &mut SqliteConnection,
    work: &NewWork,
    now: i64,
) -> Result<Attached, AppError> {
    let current: Option<Option<String>> =
        sqlx::query_scalar("SELECT media_item_id FROM media_file WHERE id = ?1")
            .bind(&work.file_id)
            .fetch_optional(&mut *conn)
            .await
            .map_err(db_error)?;
    let Some(current) = current else {
        return Err(not_found("Fichier", &work.file_id));
    };
    if let Some(current) = current {
        let is_locked: Option<bool> =
            sqlx::query_scalar("SELECT match_locked FROM media_item WHERE id = ?1")
                .bind(&current)
                .fetch_optional(&mut *conn)
                .await
                .map_err(db_error)?;
        if is_locked == Some(true) {
            return Ok(Attached::Locked(current));
        }
    }
    let attached = match key_owner(conn, &work.key, "media_item_id").await? {
        Some(id) => Attached::Reused(id),
        None => {
            create(conn, work, now).await?;
            Attached::Created(work.item_id.clone())
        }
    };
    let (Attached::Created(item_id) | Attached::Reused(item_id) | Attached::Locked(item_id)) =
        &attached;
    sqlx::query("UPDATE media_file SET media_item_id = ?2 WHERE id = ?1")
        .bind(&work.file_id)
        .bind(item_id)
        .execute(&mut *conn)
        .await
        .map_err(db_error)?;
    Ok(attached)
}

#[derive(Clone, Copy)]
enum MetaOwner<'a> {
    Item(&'a str),
    Series(&'a str),
}

async fn set_meta(
    conn: &mut SqliteConnection,
    owner: MetaOwner<'_>,
    genres: &[String],
    cast: &[NewCredit],
) -> Result<(), AppError> {
    let (id, clear_genres, link_genre, clear_cast, add_credit, tag) = match owner {
        MetaOwner::Item(id) => (
            id,
            "DELETE FROM genre_link WHERE media_item_id = ?1",
            "INSERT OR IGNORE INTO genre_link (genre_id, media_item_id) VALUES (?2, ?1)",
            "DELETE FROM credit WHERE media_item_id = ?1 AND job = 'actor'",
            "INSERT INTO credit (id, person_id, media_item_id, job, character, ord) \
             VALUES (?2, ?3, ?1, 'actor', ?4, ?5)",
            "item",
        ),
        MetaOwner::Series(id) => (
            id,
            "DELETE FROM genre_link WHERE series_id = ?1",
            "INSERT OR IGNORE INTO genre_link (genre_id, series_id) VALUES (?2, ?1)",
            "DELETE FROM credit WHERE series_id = ?1 AND job = 'actor'",
            "INSERT INTO credit (id, person_id, series_id, job, character, ord) \
             VALUES (?2, ?3, ?1, 'actor', ?4, ?5)",
            "series",
        ),
    };
    sqlx::query(clear_genres)
        .bind(id)
        .execute(&mut *conn)
        .await
        .map_err(db_error)?;
    for genre in genres {
        let genre_id: i64 = sqlx::query_scalar(
            "INSERT INTO genre (name) VALUES (?1) \
             ON CONFLICT (name) DO UPDATE SET name = genre.name RETURNING id",
        )
        .bind(genre)
        .fetch_one(&mut *conn)
        .await
        .map_err(db_error)?;
        sqlx::query(link_genre)
            .bind(id)
            .bind(genre_id)
            .execute(&mut *conn)
            .await
            .map_err(db_error)?;
    }
    sqlx::query(clear_cast)
        .bind(id)
        .execute(&mut *conn)
        .await
        .map_err(db_error)?;
    for (index, credit) in cast.iter().enumerate() {
        let tmdb_id = to_sql(credit.tmdb_person_id);
        let person_id: String = sqlx::query_scalar(
            "INSERT INTO person (id, name, tmdb_id) VALUES (?1, ?2, ?3) \
             ON CONFLICT (tmdb_id) WHERE tmdb_id IS NOT NULL DO UPDATE SET name = excluded.name \
             RETURNING id",
        )
        .bind(format!("tmdb-person-{}", credit.tmdb_person_id))
        .bind(&credit.name)
        .bind(tmdb_id)
        .fetch_one(&mut *conn)
        .await
        .map_err(db_error)?;
        sqlx::query(add_credit)
            .bind(id)
            .bind(format!("credit:{tag}:{id}:{index}"))
            .bind(&person_id)
            .bind(&credit.character)
            .bind(i64::from(credit.order))
            .execute(&mut *conn)
            .await
            .map_err(db_error)?;
    }
    Ok(())
}

fn owner_sql(owner: &ArtworkOwner) -> (&str, &'static str, &'static str, &'static str) {
    match owner {
        ArtworkOwner::Item(id) => (
            id,
            "item",
            "INSERT OR REPLACE INTO artwork (id, media_item_id, kind, hash, width, height, \
             source_url) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            "SELECT kind, hash, width, height, source_url FROM artwork \
             WHERE media_item_id = ?1 ORDER BY kind",
        ),
        ArtworkOwner::Series(id) => (
            id,
            "series",
            "INSERT OR REPLACE INTO artwork (id, series_id, kind, hash, width, height, \
             source_url) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            "SELECT kind, hash, width, height, source_url FROM artwork \
             WHERE series_id = ?1 ORDER BY kind",
        ),
        ArtworkOwner::Season(id) => (
            id,
            "season",
            "INSERT OR REPLACE INTO artwork (id, season_id, kind, hash, width, height, \
             source_url) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            "SELECT kind, hash, width, height, source_url FROM artwork \
             WHERE season_id = ?1 ORDER BY kind",
        ),
        ArtworkOwner::Album(id) => (
            id,
            "album",
            "INSERT OR REPLACE INTO artwork (id, album_id, kind, hash, width, height, \
             source_url) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            "SELECT kind, hash, width, height, source_url FROM artwork \
             WHERE album_id = ?1 ORDER BY kind",
        ),
    }
}

/// One image per owner and kind: the row id says so, and a retry replaces it.
async fn set_artwork(
    conn: &mut SqliteConnection,
    owner: &ArtworkOwner,
    images: &[NewArtwork],
) -> Result<(), AppError> {
    let (id, tag, insert, _) = owner_sql(owner);
    for image in images {
        sqlx::query(insert)
            .bind(format!("{tag}:{id}:{}", image.kind.as_str()))
            .bind(id)
            .bind(image.kind.as_str())
            .bind(image.stored.id.as_str())
            .bind(i64::from(image.stored.width.max(1)))
            .bind(i64::from(image.stored.height.max(1)))
            .bind(&image.source_url)
            .execute(&mut *conn)
            .await
            .map_err(db_error)?;
    }
    Ok(())
}

async fn retitle(
    conn: &mut SqliteConnection,
    item_id: &str,
    title: &str,
    sort_title: &str,
    now: i64,
) -> Result<(), AppError> {
    sqlx::query("UPDATE media_item SET title = ?2, sort_title = ?3, updated_at = ?4 WHERE id = ?1")
        .bind(item_id)
        .bind(title)
        .bind(sort_title)
        .bind(now)
        .execute(&mut *conn)
        .await
        .map_err(db_error)?;
    Ok(())
}

/// The duration read from the file wins over the provider's runtime.
async fn fill_duration(
    conn: &mut SqliteConnection,
    item_id: &str,
    duration_ms: Option<u64>,
) -> Result<(), AppError> {
    sqlx::query("UPDATE media_item SET duration_ms = COALESCE(duration_ms, ?2) WHERE id = ?1")
        .bind(item_id)
        .bind(duration_ms.map(to_sql))
        .execute(&mut *conn)
        .await
        .map_err(db_error)?;
    Ok(())
}

async fn artist_row(
    conn: &mut SqliteConnection,
    id: Option<String>,
) -> Result<Option<ArtistRow>, AppError> {
    let Some(id) = id else { return Ok(None) };
    let row = sqlx::query("SELECT id, name, musicbrainz_id FROM artist WHERE id = ?1")
        .bind(&id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(db_error)?;
    row.map(|row| {
        Ok(ArtistRow {
            id: get(&row, "id")?,
            name: get(&row, "name")?,
            musicbrainz_id: get(&row, "musicbrainz_id")?,
        })
    })
    .transpose()
}

async fn names(
    conn: &mut SqliteConnection,
    sql: &'static str,
    owner_id: &str,
) -> Result<Vec<String>, AppError> {
    sqlx::query_scalar(sql)
        .bind(owner_id)
        .fetch_all(&mut *conn)
        .await
        .map_err(db_error)
}

const ITEM_GENRES: &str = "SELECT g.name FROM genre_link l JOIN genre g ON g.id = l.genre_id \
                           WHERE l.media_item_id = ?1 ORDER BY l.rowid";
const SERIES_GENRES: &str = "SELECT g.name FROM genre_link l JOIN genre g ON g.id = l.genre_id \
                             WHERE l.series_id = ?1 ORDER BY l.rowid";
const ITEM_CAST: &str = "SELECT p.name FROM credit c JOIN person p ON p.id = c.person_id \
                         WHERE c.media_item_id = ?1 AND c.job = 'actor' ORDER BY c.ord, c.rowid";
const SERIES_CAST: &str = "SELECT p.name FROM credit c JOIN person p ON p.id = c.person_id \
                           WHERE c.series_id = ?1 AND c.job = 'actor' ORDER BY c.ord, c.rowid";

async fn work(conn: &mut SqliteConnection, item_id: &str) -> Result<Option<Work>, AppError> {
    let Some(row) = sqlx::query(concat!(
        "SELECT ",
        crate::media::item_columns!(),
        " FROM media_item WHERE id = ?1"
    ))
    .bind(item_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(db_error)?
    else {
        return Ok(None);
    };
    let item = item_from_row(&row)?;
    let (kind, genres, cast) = match item.kind {
        MediaKind::Movie => {
            let Some(m) = sqlx::query(
                "SELECT year, original_title, overview, tmdb_id FROM movie WHERE media_item_id = ?1",
            )
            .bind(item_id)
            .fetch_optional(&mut *conn)
            .await
            .map_err(db_error)?
            else {
                return Ok(None);
            };
            let kind = WorkKind::Movie {
                year: opt_i32(&m, "year")?,
                original_title: get(&m, "original_title")?,
                overview: get(&m, "overview")?,
                tmdb_id: opt_u64(&m, "tmdb_id")?,
            };
            let genres = names(conn, ITEM_GENRES, item_id).await?;
            let cast = names(conn, ITEM_CAST, item_id).await?;
            (kind, genres, cast)
        }
        MediaKind::Episode => {
            let Some(e) = sqlx::query(
                "SELECT e.number, e.overview, e.air_date, s.id AS season_id, \
                 s.number AS season_number, s.title AS season_title, r.id AS series_id, \
                 r.title AS series_title, r.year, r.overview AS series_overview, r.tmdb_id \
                 FROM episode e JOIN season s ON s.id = e.season_id \
                 JOIN series r ON r.id = s.series_id WHERE e.media_item_id = ?1",
            )
            .bind(item_id)
            .fetch_optional(&mut *conn)
            .await
            .map_err(db_error)?
            else {
                return Ok(None);
            };
            let series = SeriesRow {
                id: get(&e, "series_id")?,
                title: get(&e, "series_title")?,
                year: opt_i32(&e, "year")?,
                overview: get(&e, "series_overview")?,
                tmdb_id: opt_u64(&e, "tmdb_id")?,
            };
            let genres = names(conn, SERIES_GENRES, &series.id).await?;
            let cast = names(conn, SERIES_CAST, &series.id).await?;
            let kind = WorkKind::Episode {
                season: SeasonRow {
                    id: get(&e, "season_id")?,
                    number: opt_u32(&e, "season_number")?.unwrap_or_default(),
                    title: get(&e, "season_title")?,
                },
                series,
                number: opt_u32(&e, "number")?.unwrap_or_default(),
                overview: get(&e, "overview")?,
                air_date: get(&e, "air_date")?,
            };
            (kind, genres, cast)
        }
        MediaKind::Track => {
            let Some(t) = sqlx::query(
                "SELECT album_id, artist_id, disc, number FROM track WHERE media_item_id = ?1",
            )
            .bind(item_id)
            .fetch_optional(&mut *conn)
            .await
            .map_err(db_error)?
            else {
                return Ok(None);
            };
            let artist = artist_row(conn, get(&t, "artist_id")?).await?;
            let album_id: Option<String> = get(&t, "album_id")?;
            let album = match album_id {
                Some(album_id) => {
                    let a = sqlx::query(
                        "SELECT id, title, year, musicbrainz_id, artist_id FROM album WHERE id = ?1",
                    )
                    .bind(&album_id)
                    .fetch_one(&mut *conn)
                    .await
                    .map_err(db_error)?;
                    Some(AlbumRow {
                        id: get(&a, "id")?,
                        title: get(&a, "title")?,
                        year: opt_i32(&a, "year")?,
                        musicbrainz_id: get(&a, "musicbrainz_id")?,
                        artist: artist_row(conn, get(&a, "artist_id")?).await?,
                    })
                }
                None => None,
            };
            let kind = WorkKind::Track {
                artist,
                album,
                disc: opt_u32(&t, "disc")?,
                number: opt_u32(&t, "number")?,
            };
            (kind, Vec::new(), Vec::new())
        }
    };
    Ok(Some(Work {
        item,
        kind,
        genres,
        cast,
    }))
}

#[async_trait]
impl LibraryRepository for SqliteLibraryRepository {
    async fn attach_works(&self, works: &[NewWork]) -> Result<Vec<Attached>, AppError> {
        // IMMEDIATE: reads then writes, see `SqliteMediaRepository::upsert_files`.
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(db_error)?;
        let now = self.now();
        let mut attached = Vec::with_capacity(works.len());
        for work in works {
            attached.push(attach(&mut tx, work, now).await?);
        }
        tx.commit().await.map_err(db_error)?;
        Ok(attached)
    }

    async fn work(&self, item_id: &str) -> Result<Option<Work>, AppError> {
        let mut conn = self.pool.acquire().await.map_err(db_error)?;
        work(&mut conn, item_id).await
    }

    async fn set_match_locked(&self, item_id: &str, locked: bool) -> Result<(), AppError> {
        let done =
            sqlx::query("UPDATE media_item SET match_locked = ?2, updated_at = ?3 WHERE id = ?1")
                .bind(item_id)
                .bind(locked)
                .bind(self.now())
                .execute(&self.pool)
                .await
                .map_err(db_error)?;
        if done.rows_affected() == 0 {
            return Err(not_found("Média", item_id));
        }
        Ok(())
    }

    async fn apply_movie(&self, item_id: &str, meta: MovieMetadata) -> Result<bool, AppError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(db_error)?;
        if locked(&mut tx, item_id, MediaKind::Movie).await? {
            return Ok(false);
        }
        retitle(&mut tx, item_id, &meta.title, &meta.sort_title, self.now()).await?;
        fill_duration(&mut tx, item_id, meta.duration_ms).await?;
        sqlx::query(
            "UPDATE movie SET tmdb_id = ?2, year = COALESCE(?3, year), original_title = ?4, \
             overview = ?5 WHERE media_item_id = ?1",
        )
        .bind(item_id)
        .bind(to_sql(meta.tmdb_id))
        .bind(meta.year.map(i64::from))
        .bind(&meta.original_title)
        .bind(&meta.overview)
        .execute(&mut *tx)
        .await
        .map_err(db_error)?;
        set_meta(&mut tx, MetaOwner::Item(item_id), &meta.genres, &meta.cast).await?;
        set_artwork(
            &mut tx,
            &ArtworkOwner::Item(item_id.to_owned()),
            &meta.artwork,
        )
        .await?;
        tx.commit().await.map_err(db_error)?;
        Ok(true)
    }

    async fn apply_series(&self, item_id: &str, meta: SeriesMetadata) -> Result<bool, AppError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(db_error)?;
        if locked(&mut tx, item_id, MediaKind::Episode).await? {
            return Ok(false);
        }
        let row = sqlx::query(
            "SELECT s.series_id, s.number FROM episode e JOIN season s ON s.id = e.season_id \
             WHERE e.media_item_id = ?1",
        )
        .bind(item_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_error)?
        .ok_or_else(|| not_found("Épisode", item_id))?;
        let series_id: String = get(&row, "series_id")?;
        let number = opt_u32(&row, "number")?.unwrap_or_default();
        let tmdb_id = to_sql(meta.tmdb_id);

        let twin: Option<String> =
            sqlx::query_scalar("SELECT id FROM series WHERE tmdb_id = ?1 AND id <> ?2")
                .bind(tmdb_id)
                .bind(&series_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(db_error)?;
        if let Some(twin) = twin {
            let season = season_for(&mut tx, &twin, number, &format!("{twin}:s{number}")).await?;
            sqlx::query("UPDATE episode SET season_id = ?2 WHERE media_item_id = ?1")
                .bind(item_id)
                .bind(&season)
                .execute(&mut *tx)
                .await
                .map_err(db_error)?;
            sqlx::query("UPDATE match_key SET series_id = ?2 WHERE series_id = ?1")
                .bind(&series_id)
                .bind(&twin)
                .execute(&mut *tx)
                .await
                .map_err(db_error)?;
            sqlx::query(
                "DELETE FROM series WHERE id = ?1 AND NOT EXISTS (SELECT 1 FROM episode e \
                 JOIN season s ON s.id = e.season_id WHERE s.series_id = ?1)",
            )
            .bind(&series_id)
            .execute(&mut *tx)
            .await
            .map_err(db_error)?;
            tx.commit().await.map_err(db_error)?;
            return Ok(true);
        }

        sqlx::query(
            "UPDATE series SET title = ?2, sort_title = ?3, year = COALESCE(?4, year), \
             overview = ?5, tmdb_id = ?6 WHERE id = ?1",
        )
        .bind(&series_id)
        .bind(&meta.title)
        .bind(&meta.sort_title)
        .bind(meta.year.map(i64::from))
        .bind(&meta.overview)
        .bind(tmdb_id)
        .execute(&mut *tx)
        .await
        .map_err(db_error)?;
        set_meta(
            &mut tx,
            MetaOwner::Series(&series_id),
            &meta.genres,
            &meta.cast,
        )
        .await?;
        set_artwork(
            &mut tx,
            &ArtworkOwner::Series(series_id.clone()),
            &meta.artwork,
        )
        .await?;
        tx.commit().await.map_err(db_error)?;
        Ok(true)
    }

    async fn apply_episode(&self, item_id: &str, meta: EpisodeMetadata) -> Result<bool, AppError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(db_error)?;
        if locked(&mut tx, item_id, MediaKind::Episode).await? {
            return Ok(false);
        }
        if let Some(title) = &meta.title {
            let sort = om_core::library::sort_title(title);
            retitle(&mut tx, item_id, title, &sort, self.now()).await?;
        }
        fill_duration(&mut tx, item_id, meta.duration_ms).await?;
        let season_id: String = sqlx::query_scalar(
            "UPDATE episode SET overview = ?2, air_date = ?3 WHERE media_item_id = ?1 \
             RETURNING season_id",
        )
        .bind(item_id)
        .bind(&meta.overview)
        .bind(&meta.air_date)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_error)?
        .ok_or_else(|| not_found("Épisode", item_id))?;
        if let Some(title) = &meta.season_title {
            sqlx::query("UPDATE season SET title = ?2 WHERE id = ?1")
                .bind(&season_id)
                .bind(title)
                .execute(&mut *tx)
                .await
                .map_err(db_error)?;
        }
        set_artwork(
            &mut tx,
            &ArtworkOwner::Season(season_id),
            &meta.season_artwork,
        )
        .await?;
        set_artwork(
            &mut tx,
            &ArtworkOwner::Item(item_id.to_owned()),
            &meta.artwork,
        )
        .await?;
        tx.commit().await.map_err(db_error)?;
        Ok(true)
    }

    async fn apply_album(&self, item_id: &str, meta: AlbumMetadata) -> Result<bool, AppError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(db_error)?;
        if locked(&mut tx, item_id, MediaKind::Track).await? {
            return Ok(false);
        }
        let album_id: String = sqlx::query_scalar::<_, Option<String>>(
            "SELECT album_id FROM track WHERE media_item_id = ?1",
        )
        .bind(item_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_error)?
        .flatten()
        .ok_or_else(|| not_found("Album", item_id))?;
        sqlx::query(
            "UPDATE album SET musicbrainz_id = ?2 WHERE id = ?1 AND NOT EXISTS \
             (SELECT 1 FROM album WHERE musicbrainz_id = ?2 AND id <> ?1)",
        )
        .bind(&album_id)
        .bind(&meta.musicbrainz_id)
        .execute(&mut *tx)
        .await
        .map_err(db_error)?;
        let artist_id: Option<String> = sqlx::query_scalar(
            "UPDATE album SET year = COALESCE(?2, year) WHERE id = ?1 RETURNING artist_id",
        )
        .bind(&album_id)
        .bind(meta.year.map(i64::from))
        .fetch_one(&mut *tx)
        .await
        .map_err(db_error)?;
        if let (Some(artist_id), Some(mbid)) = (artist_id, &meta.artist_musicbrainz_id) {
            sqlx::query(
                "UPDATE artist SET musicbrainz_id = ?2 WHERE id = ?1 AND NOT EXISTS \
                 (SELECT 1 FROM artist WHERE musicbrainz_id = ?2 AND id <> ?1)",
            )
            .bind(&artist_id)
            .bind(mbid)
            .execute(&mut *tx)
            .await
            .map_err(db_error)?;
        }
        set_artwork(&mut tx, &ArtworkOwner::Album(album_id), &meta.artwork).await?;
        tx.commit().await.map_err(db_error)?;
        Ok(true)
    }

    async fn save_candidates(
        &self,
        item_id: &str,
        candidates: &[NewCandidate],
    ) -> Result<(), AppError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(db_error)?;
        let exists = sqlx::query("SELECT 1 FROM media_item WHERE id = ?1")
            .bind(item_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_error)?;
        if exists.is_none() {
            return Err(not_found("Média", item_id));
        }
        let providers: BTreeSet<Provider> = candidates.iter().map(|c| c.provider).collect();
        for provider in providers {
            sqlx::query("DELETE FROM match_candidate WHERE media_item_id = ?1 AND provider = ?2")
                .bind(item_id)
                .bind(provider.as_str())
                .execute(&mut *tx)
                .await
                .map_err(db_error)?;
        }
        let now = self.now();
        for c in candidates {
            sqlx::query(
                "INSERT OR REPLACE INTO match_candidate \
                 (id, media_item_id, provider, external_id, title, year, score, payload, created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )
            .bind(format!("{item_id}:{}:{}", c.provider.as_str(), c.external_id))
            .bind(item_id)
            .bind(c.provider.as_str())
            .bind(&c.external_id)
            .bind(&c.title)
            .bind(c.year.map(i64::from))
            .bind(c.score.clamp(0.0, 1.0))
            .bind(c.payload.to_string())
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(db_error)?;
        }
        tx.commit().await.map_err(db_error)
    }

    async fn candidates(&self, item_id: &str) -> Result<Vec<MatchCandidate>, AppError> {
        sqlx::query(
            "SELECT provider, external_id, title, year, score FROM match_candidate \
             WHERE media_item_id = ?1 ORDER BY score DESC, external_id",
        )
        .bind(item_id)
        .fetch_all(&self.pool)
        .await
        .map_err(db_error)?
        .iter()
        .map(|row| {
            Ok(MatchCandidate {
                provider: provider_from_sql(get(row, "provider")?)?,
                external_id: get(row, "external_id")?,
                title: get(row, "title")?,
                year: opt_i32(row, "year")?,
                score: get(row, "score")?,
            })
        })
        .collect()
    }

    async fn artwork(&self, owner: &ArtworkOwner) -> Result<Vec<ArtworkRow>, AppError> {
        let (id, _, _, select) = owner_sql(owner);
        sqlx::query(select)
            .bind(id)
            .fetch_all(&self.pool)
            .await
            .map_err(db_error)?
            .iter()
            .map(|row| {
                Ok(ArtworkRow {
                    kind: kind_from_sql(get(row, "kind")?)?,
                    artwork_id: get(row, "hash")?,
                    width: opt_u32(row, "width")?.unwrap_or(1),
                    height: opt_u32(row, "height")?.unwrap_or(1),
                    source_url: get(row, "source_url")?,
                })
            })
            .collect()
    }
}
