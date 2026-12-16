//! Contract of the read queries of the library (`MediaRepository::list_movies`,
//! `list_series`, `series_detail`, `list_episodes`, `list_artists`, `list_albums`,
//! `album_detail`).

use std::sync::Arc;

use super::library::{episode_work, image, movie_work, track_work, with_files};
use super::{assert_code, setup};
use crate::repository::NOT_FOUND;
use crate::testing::ManualClock;
use crate::{
    AlbumMetadata, AlbumQuery, AlbumSort, ArtistQuery, ArtworkKind, DEFAULT_REVIEW_THRESHOLD,
    EpisodeMetadata, MovieFilter, MovieMetadata, MovieQuery, MovieSort, NewWork, NewWorkKind,
    Repositories, SeriesMetadata, SeriesQuery, SeriesSort, SortOrder,
};

fn query(sort: MovieSort, order: SortOrder, filter: MovieFilter) -> MovieQuery {
    MovieQuery {
        sort,
        order,
        filter,
        limit: 100,
        offset: 0,
    }
}

async fn ids(repos: &Repositories, query: &MovieQuery) -> Vec<String> {
    ids_with(repos, query, DEFAULT_REVIEW_THRESHOLD).await
}

async fn ids_with(repos: &Repositories, query: &MovieQuery, threshold: f64) -> Vec<String> {
    repos
        .media
        .list_movies(query, threshold)
        .await
        .unwrap()
        .items
        .into_iter()
        .map(|row| row.item.id)
        .collect()
}

/// Six movies added 10 ms apart, one at a time, then an episode and a track
/// that must never show up.
///
/// | id | title        | year | confidence |
/// |----|--------------|------|------------|
/// | m1 | The Matrix   | 1999 | 0.9        |
/// | m2 | Alien        | 1979 | 0.9        |
/// | m3 | Zodiac       | 2007 | 0.4        |
/// | m4 | Unknown Film | none | 0.5        |
/// | m5 | Blade Runner | 1982 | 0.6        |
/// | m6 | Alien        | 1986 | 0.9        |
///
/// m2 and m6 share a sort title, which is what the tie-break is tested on.
async fn library<F, Fut>(make: F) -> Repositories
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, clock) = setup(make).await;
    with_files(
        &repos,
        &[
            ("f1", "Films/The Matrix (1999).mkv"),
            ("f2", "Films/Alien (1979).mkv"),
            ("f3", "Films/Zodiac (2007).mkv"),
            ("f4", "Films/Unknown Film.mkv"),
            ("f5", "Films/Blade Runner (1982).mkv"),
            ("f6", "Films/Alien (1986).mkv"),
            ("f7", "Séries/Lost/S01E01.mkv"),
            ("f8", "Musique/Daft Punk/Discovery/03.flac"),
        ],
    )
    .await;
    let mut unknown = movie_work("f4", "m4", "Unknown Film", 0);
    unknown.kind = NewWorkKind::Movie { year: None };
    let works: [NewWork; 6] = [
        movie_work("f1", "m1", "The Matrix", 1999),
        movie_work("f2", "m2", "Alien", 1979),
        NewWork {
            confidence: 0.4,
            ..movie_work("f3", "m3", "Zodiac", 2007)
        },
        NewWork {
            confidence: 0.5,
            ..unknown
        },
        // Exactly on the threshold: not below it, so not flagged.
        NewWork {
            confidence: DEFAULT_REVIEW_THRESHOLD,
            ..movie_work("f5", "m5", "Blade Runner", 1982)
        },
        movie_work("f6", "m6", "Alien", 1986),
    ];
    for work in works {
        repos.library.attach_works(&[work]).await.unwrap();
        clock.advance(10);
    }
    repos
        .library
        .attach_works(&[
            episode_work("f7", "Lost", 1, 1),
            track_work("f8", "Daft Punk", "Discovery", 3, "Digital Love"),
        ])
        .await
        .unwrap();
    repos
}

pub async fn movies_are_sorted_with_stable_ties<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let repos = library(make).await;
    let all = MovieFilter::All;
    for (sort, order, expected) in [
        // Sorted on the title without its article: « The Matrix » is under M.
        // The two « Alien » tie on the title and fall back to the id.
        (
            MovieSort::Title,
            SortOrder::Asc,
            ["m2", "m6", "m5", "m1", "m4", "m3"],
        ),
        (
            MovieSort::Title,
            SortOrder::Desc,
            ["m3", "m4", "m1", "m5", "m2", "m6"],
        ),
        // The movie with no year comes last in both directions.
        (
            MovieSort::Year,
            SortOrder::Asc,
            ["m2", "m5", "m6", "m1", "m3", "m4"],
        ),
        (
            MovieSort::Year,
            SortOrder::Desc,
            ["m3", "m1", "m6", "m5", "m2", "m4"],
        ),
        (
            MovieSort::Added,
            SortOrder::Asc,
            ["m1", "m2", "m3", "m4", "m5", "m6"],
        ),
        (
            MovieSort::Added,
            SortOrder::Desc,
            ["m6", "m5", "m4", "m3", "m2", "m1"],
        ),
    ] {
        assert_eq!(
            ids(&repos, &query(sort, order, all)).await,
            expected,
            "{sort:?} {order:?}"
        );
    }
}

pub async fn movies_are_filtered_by_review<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let repos = library(make).await;
    let review = query(MovieSort::Title, SortOrder::Asc, MovieFilter::NeedsReview);
    // m5 sits on the threshold and is not flagged.
    assert_eq!(ids(&repos, &review).await, ["m4", "m3"]);
    let page = repos
        .media
        .list_movies(&review, DEFAULT_REVIEW_THRESHOLD)
        .await
        .unwrap();
    assert_eq!(page.total, 2);
    assert!(page.items.iter().all(|r| r.item.needs_review(0.6)));

    // A manual correction takes the work out of the list, and a stricter
    // threshold puts the borderline one in.
    repos.library.set_match_locked("m3", true).await.unwrap();
    assert_eq!(ids(&repos, &review).await, ["m4"]);
    let strict = ids_with(&repos, &review, 0.95).await;
    assert_eq!(strict, ["m2", "m6", "m5", "m1", "m4"]);
}

pub async fn movie_pages_do_not_overlap_and_report_the_total<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let repos = library(make).await;
    let base = query(MovieSort::Year, SortOrder::Desc, MovieFilter::All);
    let mut seen = Vec::new();
    for offset in [0, 2, 4] {
        let page = repos
            .media
            .list_movies(
                &MovieQuery {
                    limit: 2,
                    offset,
                    ..base
                },
                DEFAULT_REVIEW_THRESHOLD,
            )
            .await
            .unwrap();
        assert_eq!((page.total, page.offset), (6, u64::from(offset)));
        seen.extend(page.items.into_iter().map(|r| r.item.id));
    }
    assert_eq!(seen, ids(&repos, &base).await);

    // Past the end: no row, but the total is still known.
    let past = repos
        .media
        .list_movies(
            &MovieQuery {
                limit: 2,
                offset: 50,
                ..base
            },
            DEFAULT_REVIEW_THRESHOLD,
        )
        .await
        .unwrap();
    assert!(past.items.is_empty());
    assert_eq!(past.total, 6);

    // The total follows the filter, not the page.
    let flagged = repos
        .media
        .list_movies(
            &MovieQuery {
                limit: 1,
                filter: MovieFilter::NeedsReview,
                ..base
            },
            DEFAULT_REVIEW_THRESHOLD,
        )
        .await
        .unwrap();
    assert_eq!((flagged.items.len(), flagged.total), (1, 2));
}

pub async fn movie_rows_carry_year_poster_and_flags<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let repos = library(make).await;
    repos
        .library
        .apply_movie(
            "m2",
            MovieMetadata {
                tmdb_id: 348,
                title: "Alien, le huitième passager".into(),
                sort_title: "alien, le huitième passager".into(),
                original_title: Some("Alien".into()),
                year: Some(1979),
                overview: Some("Le Nostromo capte un signal.".into()),
                duration_ms: None,
                genres: vec![],
                cast: vec![],
                artwork: vec![
                    image(ArtworkKind::Backdrop, 'b'),
                    image(ArtworkKind::Poster, 'a'),
                ],
            },
        )
        .await
        .unwrap();

    let page = repos
        .media
        .list_movies(
            &query(MovieSort::Title, SortOrder::Asc, MovieFilter::All),
            DEFAULT_REVIEW_THRESHOLD,
        )
        .await
        .unwrap();
    let alien = page.items.iter().find(|r| r.item.id == "m2").unwrap();
    assert_eq!(alien.item.title, "Alien, le huitième passager");
    assert_eq!(alien.year, Some(1979));
    // Each image in its own slot.
    assert_eq!(
        alien.poster_artwork_id.as_deref(),
        Some("a".repeat(64).as_str())
    );
    assert_eq!(
        alien.backdrop_artwork_id.as_deref(),
        Some("b".repeat(64).as_str())
    );
    assert_eq!(
        alien.overview.as_deref(),
        Some("Le Nostromo capte un signal.")
    );
    assert!(!alien.item.watched && !alien.item.favorite);
    assert_eq!(alien.position_ms, None);

    let unknown = page.items.iter().find(|r| r.item.id == "m4").unwrap();
    assert_eq!(
        (
            unknown.year,
            unknown.poster_artwork_id.as_deref(),
            unknown.backdrop_artwork_id.as_deref(),
            unknown.overview.as_deref()
        ),
        (None, None, None, None)
    );
    assert_eq!(unknown.item.match_confidence, Some(0.5));
}

/// « Reprendre »: only started and unfinished movies, the last played first,
/// each with its position.
pub async fn movies_in_progress_are_listed_by_last_play<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, clock) = setup(make).await;
    with_files(
        &repos,
        &[
            ("f1", "Films/Alien (1979).mkv"),
            ("f2", "Films/Zodiac (2007).mkv"),
            ("f3", "Films/The Matrix (1999).mkv"),
            ("f4", "Films/Heat (1995).mkv"),
        ],
    )
    .await;
    repos
        .library
        .attach_works(&[
            movie_work("f1", "m1", "Alien", 1979),
            movie_work("f2", "m2", "Zodiac", 2007),
            movie_work("f3", "m3", "The Matrix", 1999),
            movie_work("f4", "m4", "Heat", 1995),
        ])
        .await
        .unwrap();
    // m1 played first, then m2; m3 played but finished; m4 never played.
    repos.progress.save("m1", 10_000).await.unwrap();
    clock.advance(10);
    repos.progress.save("m2", 20_000).await.unwrap();
    clock.advance(10);
    repos.progress.save("m3", 30_000).await.unwrap();
    repos.media.set_watched("m3", true).await.unwrap();

    let started = query(
        MovieSort::LastPlayed,
        SortOrder::Desc,
        MovieFilter::InProgress,
    );
    assert_eq!(ids(&repos, &started).await, ["m2", "m1"]);
    let page = repos
        .media
        .list_movies(&started, DEFAULT_REVIEW_THRESHOLD)
        .await
        .unwrap();
    assert_eq!(page.total, 2);
    let positions: Vec<_> = page.items.iter().map(|r| r.position_ms).collect();
    assert_eq!(positions, [Some(20_000), Some(10_000)]);

    // Never played last in either direction, then by title.
    let all = |order| query(MovieSort::LastPlayed, order, MovieFilter::All);
    assert_eq!(
        ids(&repos, &all(SortOrder::Asc)).await,
        ["m1", "m2", "m3", "m4"]
    );
    assert_eq!(
        ids(&repos, &all(SortOrder::Desc)).await,
        ["m3", "m2", "m1", "m4"]
    );
}

pub async fn an_empty_library_lists_nothing<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, _) = setup(make).await;
    let page = repos
        .media
        .list_movies(
            &query(MovieSort::Title, SortOrder::Asc, MovieFilter::All),
            DEFAULT_REVIEW_THRESHOLD,
        )
        .await
        .unwrap();
    assert!(page.items.is_empty());
    assert_eq!(page.total, 0);
}

fn series_query(sort: SeriesSort, order: SortOrder) -> SeriesQuery {
    SeriesQuery {
        sort,
        order,
        limit: 100,
        offset: 0,
    }
}

async fn series_ids(repos: &Repositories, query: &SeriesQuery) -> Vec<String> {
    repos
        .media
        .list_series(query, DEFAULT_REVIEW_THRESHOLD)
        .await
        .unwrap()
        .items
        .into_iter()
        .map(|s| s.id)
        .collect()
}

/// Three shows and a movie that must never show up. Each file is attached on
/// its own, 10 ms apart, so « Lost » entered first, « The Wire » then
/// « Another Show ».
///
/// | file | show         | episode | duration | confidence |
/// |------|--------------|---------|----------|------------|
/// | f1   | Lost         | S01E02  | 60 s     | 0.95       |
/// | f2   | Lost         | S01E03  | 60 s     | 0.95       |
/// | f3   | Lost         | S01E01  | 60 s     | 0.95       |
/// | f4   | Lost         | S02E01  | none     | 0.95       |
/// | f5   | Lost         | S00E01  | none     | 0.95       |
/// | f6   | Another Show | S01E01  | none     | 0.4        |
/// | f7   | The Wire     | S01E01  | none     | 0.95       |
///
/// Ids follow `episode_work`: the first file of a show names its series
/// (`series-f1`, `series-f7`, `series-f6`) and the first of a season names it
/// (`season-f1` is Lost season 1, `season-f4` season 2, `season-f5` the
/// specials); an episode is `item-<file>`.
async fn shows<F, Fut>(make: F) -> Repositories
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, clock) = setup(make).await;
    with_files(
        &repos,
        &[
            ("f1", "Lost/S01E02.mkv"),
            ("f2", "Lost/S01E03.mkv"),
            ("f3", "Lost/S01E01.mkv"),
            ("f4", "Lost/S02E01.mkv"),
            ("f5", "Lost/S00E01.mkv"),
            ("f6", "Another Show/S01E01.mkv"),
            ("f7", "The Wire/S01E01.mkv"),
            ("f8", "Films/Alien (1979).mkv"),
        ],
    )
    .await;
    let timed = |work: NewWork| NewWork {
        duration_ms: Some(60_000),
        ..work
    };
    let works = [
        timed(episode_work("f1", "Lost", 1, 2)),
        timed(episode_work("f2", "Lost", 1, 3)),
        timed(episode_work("f3", "Lost", 1, 1)),
        episode_work("f4", "Lost", 2, 1),
        episode_work("f5", "Lost", 0, 1),
        episode_work("f7", "The Wire", 1, 1),
        NewWork {
            confidence: 0.4,
            ..episode_work("f6", "Another Show", 1, 1)
        },
        movie_work("f8", "m1", "Alien", 1979),
    ];
    for work in works {
        repos.library.attach_works(&[work]).await.unwrap();
        clock.advance(10);
    }
    repos
}

pub async fn series_are_sorted_with_stable_ties<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let repos = shows(make).await;
    for (sort, order, expected) in [
        // « The Wire » is under W; the movie is not a series.
        (
            SeriesSort::Title,
            SortOrder::Asc,
            ["series-f6", "series-f1", "series-f7"],
        ),
        (
            SeriesSort::Title,
            SortOrder::Desc,
            ["series-f7", "series-f1", "series-f6"],
        ),
        // The date of a series is its first episode's, not its last.
        (
            SeriesSort::Added,
            SortOrder::Asc,
            ["series-f1", "series-f7", "series-f6"],
        ),
        (
            SeriesSort::Added,
            SortOrder::Desc,
            ["series-f6", "series-f7", "series-f1"],
        ),
    ] {
        assert_eq!(
            series_ids(&repos, &series_query(sort, order)).await,
            expected,
            "{sort:?} {order:?}"
        );
    }
}

pub async fn series_rows_carry_counts_poster_and_review<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let repos = shows(make).await;
    repos
        .library
        .apply_series(
            "item-f1",
            SeriesMetadata {
                tmdb_id: 4607,
                title: "Lost : Les Disparus".into(),
                sort_title: "lost : les disparus".into(),
                year: Some(2004),
                overview: None,
                genres: vec![],
                cast: vec![],
                artwork: vec![
                    image(ArtworkKind::Backdrop, 'b'),
                    image(ArtworkKind::Poster, 'c'),
                ],
            },
        )
        .await
        .unwrap();
    repos.media.set_watched("item-f3", true).await.unwrap();
    assert_code(repos.media.set_watched("nope", true).await, NOT_FOUND);

    let page = repos
        .media
        .list_series(
            &series_query(SeriesSort::Title, SortOrder::Asc),
            DEFAULT_REVIEW_THRESHOLD,
        )
        .await
        .unwrap();
    assert_eq!(page.total, 3);
    let lost = page.items.iter().find(|s| s.id == "series-f1").unwrap();
    assert_eq!(lost.title, "Lost : Les Disparus");
    assert_eq!(lost.year, Some(2004));
    // The poster, not the backdrop.
    assert_eq!(lost.poster.as_deref(), Some("c".repeat(64).as_str()));
    // Seasons 0, 1 and 2; five episodes, one watched.
    assert_eq!(
        (lost.season_count, lost.episode_count, lost.unwatched_count),
        (3, 5, 4)
    );
    assert!(!lost.needs_review);

    // One flagged episode is enough to flag the series.
    let another = page.items.iter().find(|s| s.id == "series-f6").unwrap();
    assert!(another.needs_review);
    assert_eq!((another.year, another.poster.as_deref()), (None, None));
    assert_eq!(
        (
            another.season_count,
            another.episode_count,
            another.unwatched_count
        ),
        (1, 1, 1)
    );
    // A manual correction clears the flag.
    repos
        .library
        .set_match_locked("item-f6", true)
        .await
        .unwrap();
    let page = repos
        .media
        .list_series(
            &series_query(SeriesSort::Title, SortOrder::Asc),
            DEFAULT_REVIEW_THRESHOLD,
        )
        .await
        .unwrap();
    assert!(page.items.iter().all(|s| !s.needs_review));
}

pub async fn series_pages_do_not_overlap_and_report_the_total<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let repos = shows(make).await;
    let base = series_query(SeriesSort::Added, SortOrder::Desc);
    let mut seen = Vec::new();
    for offset in [0, 2] {
        let page = repos
            .media
            .list_series(
                &SeriesQuery {
                    limit: 2,
                    offset,
                    ..base
                },
                DEFAULT_REVIEW_THRESHOLD,
            )
            .await
            .unwrap();
        assert_eq!((page.total, page.offset), (3, u64::from(offset)));
        seen.extend(page.items.into_iter().map(|s| s.id));
    }
    assert_eq!(seen, series_ids(&repos, &base).await);

    let past = repos
        .media
        .list_series(
            &SeriesQuery {
                limit: 2,
                offset: 50,
                ..base
            },
            DEFAULT_REVIEW_THRESHOLD,
        )
        .await
        .unwrap();
    assert!(past.items.is_empty());
    assert_eq!(past.total, 3);
}

pub async fn series_detail_lists_seasons_and_the_episode_to_resume<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let repos = shows(make).await;
    repos
        .library
        .apply_series(
            "item-f1",
            SeriesMetadata {
                tmdb_id: 4607,
                title: "Lost : Les Disparus".into(),
                sort_title: "lost : les disparus".into(),
                year: Some(2004),
                overview: Some("Un avion s'écrase…".into()),
                genres: vec![],
                cast: vec![],
                artwork: vec![
                    image(ArtworkKind::Backdrop, 'b'),
                    image(ArtworkKind::Poster, 'c'),
                ],
            },
        )
        .await
        .unwrap();
    repos
        .library
        .apply_episode(
            "item-f1",
            EpisodeMetadata {
                title: None,
                overview: None,
                air_date: None,
                duration_ms: None,
                season_title: Some("Saison 1".into()),
                season_artwork: vec![image(ArtworkKind::Poster, 'd')],
                artwork: vec![],
            },
        )
        .await
        .unwrap();

    let detail = repos
        .media
        .series_detail("series-f1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(detail.title, "Lost : Les Disparus");
    assert_eq!(detail.year, Some(2004));
    assert_eq!(detail.overview.as_deref(), Some("Un avion s'écrase…"));
    assert_eq!(detail.poster.as_deref(), Some("c".repeat(64).as_str()));
    assert_eq!(detail.backdrop.as_deref(), Some("b".repeat(64).as_str()));
    // By number, the specials last.
    let seasons: Vec<_> = detail
        .seasons
        .iter()
        .map(|s| (s.id.as_str(), s.number, s.episode_count, s.unwatched_count))
        .collect();
    assert_eq!(
        seasons,
        [
            ("season-f1", 1, 3, 3),
            ("season-f4", 2, 1, 1),
            ("season-f5", 0, 1, 1)
        ]
    );
    assert_eq!(detail.seasons[0].title.as_deref(), Some("Saison 1"));
    assert_eq!(
        detail.seasons[0].poster.as_deref(),
        Some("d".repeat(64).as_str())
    );
    assert_eq!(detail.seasons[1].poster, None);

    // Resume where the viewer left off, in watching order: S01E01 is item-f3.
    let next = |detail: &crate::SeriesDetailView| {
        detail
            .next_episode
            .as_ref()
            .map(|n| (n.season_id.clone(), n.media_item_id.clone()))
    };
    assert_eq!(next(&detail), Some(("season-f1".into(), "item-f3".into())));
    // An episode left off part way wins over an earlier one never started, even a special;
    // a position at 0 is not a start.
    repos.progress.save("item-f5", 0).await.unwrap();
    let detail = repos
        .media
        .series_detail("series-f1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(next(&detail), Some(("season-f1".into(), "item-f3".into())));
    repos.progress.save("item-f2", 30_000).await.unwrap();
    let detail = repos
        .media
        .series_detail("series-f1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(next(&detail), Some(("season-f1".into(), "item-f2".into())));
    repos.progress.clear("item-f2").await.unwrap();
    repos.progress.clear("item-f5").await.unwrap();
    repos.media.set_watched("item-f3", true).await.unwrap();
    let detail = repos
        .media
        .series_detail("series-f1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(next(&detail), Some(("season-f1".into(), "item-f1".into())));
    assert_eq!(detail.seasons[0].unwatched_count, 2);
    for id in ["item-f1", "item-f2"] {
        repos.media.set_watched(id, true).await.unwrap();
    }
    let detail = repos
        .media
        .series_detail("series-f1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(next(&detail), Some(("season-f4".into(), "item-f4".into())));
    // The specials only come up when nothing else is left.
    repos.media.set_watched("item-f4", true).await.unwrap();
    let detail = repos
        .media
        .series_detail("series-f1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(next(&detail), Some(("season-f5".into(), "item-f5".into())));
    repos.media.set_watched("item-f5", true).await.unwrap();
    let detail = repos
        .media
        .series_detail("series-f1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(next(&detail), None);

    assert_eq!(repos.media.series_detail("nope").await.unwrap(), None);
}

pub async fn episodes_are_ordered_with_their_progress<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let repos = shows(make).await;
    repos
        .library
        .apply_episode(
            "item-f3",
            EpisodeMetadata {
                title: Some("Pilote".into()),
                overview: Some("Le vol 815.".into()),
                air_date: None,
                duration_ms: None,
                season_title: None,
                season_artwork: vec![],
                artwork: vec![
                    image(ArtworkKind::Backdrop, 'b'),
                    image(ArtworkKind::Thumb, 'e'),
                ],
            },
        )
        .await
        .unwrap();
    repos.progress.save("item-f3", 25_000).await.unwrap();
    repos.progress.save("item-f4", 5_000).await.unwrap();
    repos.media.set_watched("item-f2", true).await.unwrap();

    let episodes = repos
        .media
        .list_episodes("season-f1", DEFAULT_REVIEW_THRESHOLD)
        .await
        .unwrap();
    // By episode number, not by file or insertion order.
    let ids: Vec<_> = episodes.iter().map(|e| (e.number, e.id.as_str())).collect();
    assert_eq!(ids, [(1, "item-f3"), (2, "item-f1"), (3, "item-f2")]);

    let pilot = &episodes[0];
    assert_eq!(pilot.title, "Pilote");
    assert_eq!(pilot.overview.as_deref(), Some("Le vol 815."));
    // The still, not the backdrop.
    assert_eq!(pilot.still.as_deref(), Some("e".repeat(64).as_str()));
    assert_eq!(pilot.duration_ms, Some(60_000));
    // Position from the progress table, duration from the work.
    let resume = pilot.resume.as_ref().unwrap();
    assert_eq!(
        (resume.position_ms, resume.duration_ms),
        (25_000, Some(60_000))
    );
    assert!(!pilot.watched && !pilot.needs_review);

    // Another episode's progress does not leak in; a watched one is flagged so.
    assert_eq!(
        (episodes[1].resume.as_ref(), episodes[1].watched),
        (None, false)
    );
    assert_eq!(episodes[1].still, None);
    assert!(episodes[2].watched);

    // Progress of an episode with no known duration still comes back.
    let season2 = repos
        .media
        .list_episodes("season-f4", DEFAULT_REVIEW_THRESHOLD)
        .await
        .unwrap();
    let resume = season2[0].resume.as_ref().unwrap();
    assert_eq!((resume.position_ms, resume.duration_ms), (5_000, None));

    repos.progress.clear("item-f3").await.unwrap();
    let again = repos
        .media
        .list_episodes("season-f1", DEFAULT_REVIEW_THRESHOLD)
        .await
        .unwrap();
    assert_eq!(again[0].resume, None);

    // The flag follows the work, not the season.
    let another = repos
        .media
        .list_episodes("season-f6", DEFAULT_REVIEW_THRESHOLD)
        .await
        .unwrap();
    assert!(another[0].needs_review);

    assert_code(
        repos
            .media
            .list_episodes("nope", DEFAULT_REVIEW_THRESHOLD)
            .await,
        NOT_FOUND,
    );
}

pub async fn an_empty_library_has_no_series<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, _) = setup(make).await;
    let page = repos
        .media
        .list_series(
            &series_query(SeriesSort::Title, SortOrder::Asc),
            DEFAULT_REVIEW_THRESHOLD,
        )
        .await
        .unwrap();
    assert!(page.items.is_empty());
    assert_eq!(page.total, 0);
    assert_eq!(repos.media.series_detail("series").await.unwrap(), None);
}

/// A track of `track_work`, retagged: disc and number (`None` for an untagged
/// one), duration, and the album artist (`None` makes a compilation, whose
/// tracks keep their own artist).
fn tagged(
    mut work: NewWork,
    disc: Option<u32>,
    number: Option<u32>,
    duration_ms: Option<u64>,
    compilation: bool,
) -> NewWork {
    if let NewWorkKind::Track {
        album_artist,
        album,
        disc: d,
        number: n,
        ..
    } = &mut work.kind
    {
        *d = disc;
        *n = number;
        if compilation {
            *album_artist = None;
            // The key of an album carries its album artist's.
            if let Some(album) = album {
                album.key = crate::library::keys::album(None, &album.name);
            }
        }
    }
    work.duration_ms = duration_ms;
    // Tags that say little make a work of their own, never merged with another.
    work.key = crate::library::keys::file("track", &work.file_id);
    work
}

/// Tracks of three artists and a compilation.
///
/// | file | artist    | album       | disc | no   | title                 | duration |
/// |------|-----------|-------------|------|------|-----------------------|----------|
/// | f1   | Daft Punk | Discovery   | 1    | 2    | Aerodynamic           | 200 s    |
/// | f2   | Daft Punk | Discovery   | 1    | 1    | One More Time         | none     |
/// | f3   | Daft Punk | Discovery   | 2    | 1    | Bonus                 | 200 s    |
/// | f4   | Daft Punk | Discovery   | none | none | Zeta                  | 200 s    |
/// | f5   | Daft Punk | Discovery   | none | none | Alpha                 | 200 s    |
/// | f6   | Daft Punk | Homework    | 1    | 1    | Revolution 909        | 200 s    |
/// | f7   | Air       | Moon Safari | 1    | 1    | La femme d'argent     | 200 s    |
/// | f8   | Air       | Now Hits    | 1    | 1    | Kelly Watch the Stars | 200 s    |
/// | f9   | Daft Punk | Now Hits    | 1    | 2    | Da Funk               | 200 s    |
///
/// « Now Hits » has no album artist. A movie and a track outside any album
/// must never show up. An album is `album-<first file>`.
async fn music<F, Fut>(make: F) -> Repositories
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, _) = setup(make).await;
    with_files(
        &repos,
        &[
            ("f1", "Daft Punk/Discovery/02.flac"),
            ("f2", "Daft Punk/Discovery/01.flac"),
            ("f3", "Daft Punk/Discovery/d2-01.flac"),
            ("f4", "Daft Punk/Discovery/zeta.flac"),
            ("f5", "Daft Punk/Discovery/alpha.flac"),
            ("f6", "Daft Punk/Homework/01.flac"),
            ("f7", "Air/Moon Safari/01.flac"),
            ("f8", "Hits/01.flac"),
            ("f9", "Hits/02.flac"),
            ("f10", "Singles/loose.flac"),
            ("f11", "Films/Alien (1979).mkv"),
        ],
    )
    .await;
    let dp = "Daft Punk";
    let works = [
        tagged(
            track_work("f1", dp, "Discovery", 2, "Aerodynamic"),
            Some(1),
            Some(2),
            Some(200_000),
            false,
        ),
        tagged(
            track_work("f2", dp, "Discovery", 1, "One More Time"),
            Some(1),
            Some(1),
            None,
            false,
        ),
        tagged(
            track_work("f3", dp, "Discovery", 1, "Bonus"),
            Some(2),
            Some(1),
            Some(200_000),
            false,
        ),
        tagged(
            track_work("f4", dp, "Discovery", 1, "Zeta"),
            None,
            None,
            Some(200_000),
            false,
        ),
        tagged(
            track_work("f5", dp, "Discovery", 1, "Alpha"),
            None,
            None,
            Some(200_000),
            false,
        ),
        tagged(
            track_work("f6", dp, "Homework", 1, "Revolution 909"),
            Some(1),
            Some(1),
            Some(200_000),
            false,
        ),
        tagged(
            track_work("f7", "Air", "Moon Safari", 1, "La femme d'argent"),
            Some(1),
            Some(1),
            Some(200_000),
            false,
        ),
        tagged(
            track_work("f8", "Air", "Now Hits", 1, "Kelly Watch the Stars"),
            Some(1),
            Some(1),
            Some(200_000),
            true,
        ),
        tagged(
            track_work("f9", dp, "Now Hits", 2, "Da Funk"),
            Some(1),
            Some(2),
            Some(200_000),
            true,
        ),
    ];
    repos.library.attach_works(&works).await.unwrap();
    let mut loose = tagged(
        track_work("f10", "Nobody", "Nothing", 1, "Loose"),
        None,
        None,
        None,
        false,
    );
    if let NewWorkKind::Track { album, .. } = &mut loose.kind {
        *album = None;
    }
    repos
        .library
        .attach_works(&[loose, movie_work("f11", "m1", "Alien", 1979)])
        .await
        .unwrap();
    repos
}

fn artist_query(order: SortOrder) -> ArtistQuery {
    ArtistQuery {
        order,
        limit: 100,
        offset: 0,
    }
}

fn album_query(artist_id: Option<&str>, sort: AlbumSort, order: SortOrder) -> AlbumQuery {
    AlbumQuery {
        artist_id: artist_id.map(str::to_owned),
        sort,
        order,
        limit: 100,
        offset: 0,
    }
}

async fn album_titles(repos: &Repositories, query: &AlbumQuery) -> Vec<String> {
    repos
        .media
        .list_albums(query)
        .await
        .unwrap()
        .items
        .into_iter()
        .map(|a| a.title)
        .collect()
}

async fn artist_id(repos: &Repositories, name: &str) -> String {
    repos
        .media
        .list_artists(&artist_query(SortOrder::Asc))
        .await
        .unwrap()
        .items
        .into_iter()
        .find(|a| a.name == name)
        .unwrap()
        .id
}

fn album_meta(mbid: &str, year: Option<i32>, cover: Option<char>) -> AlbumMetadata {
    AlbumMetadata {
        musicbrainz_id: mbid.into(),
        year,
        artist_musicbrainz_id: None,
        artwork: cover
            .map(|c| vec![image(ArtworkKind::Cover, c)])
            .unwrap_or_default(),
    }
}

pub async fn artists_are_sorted_with_counts_and_a_cover<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let repos = music(make).await;
    let page = repos
        .media
        .list_artists(&artist_query(SortOrder::Asc))
        .await
        .unwrap();
    // Only album artists: the compilation's tracks do not count for Air, and
    // the loose track's artist is not listed.
    let summary: Vec<_> = page
        .items
        .iter()
        .map(|a| {
            (
                a.name.as_str(),
                a.album_count,
                a.track_count,
                a.cover.clone(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [("Air", 1, 1, None), ("Daft Punk", 2, 6, None)],
        "{page:?}"
    );
    assert_eq!(page.total, 2);
    let desc = repos
        .media
        .list_artists(&artist_query(SortOrder::Desc))
        .await
        .unwrap();
    assert_eq!(
        desc.items
            .iter()
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>(),
        ["Daft Punk", "Air"]
    );

    // Homework has the only cover, then Discovery gets one and comes first by title.
    repos
        .library
        .apply_album("item-f6", album_meta("hw", Some(1997), Some('a')))
        .await
        .unwrap();
    let cover = |repos: &Repositories| {
        let repos = repos.media.clone();
        async move {
            repos
                .list_artists(&artist_query(SortOrder::Asc))
                .await
                .unwrap()
                .items
                .into_iter()
                .find(|a| a.name == "Daft Punk")
                .unwrap()
                .cover
        }
    };
    assert_eq!(
        cover(&repos).await.as_deref(),
        Some("a".repeat(64).as_str())
    );
    repos
        .library
        .apply_album("item-f1", album_meta("disc", Some(2001), Some('b')))
        .await
        .unwrap();
    assert_eq!(
        cover(&repos).await.as_deref(),
        Some("b".repeat(64).as_str())
    );
}

pub async fn artist_pages_do_not_overlap_and_report_the_total<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let repos = music(make).await;
    let mut seen = Vec::new();
    for offset in 0..3 {
        let page = repos
            .media
            .list_artists(&ArtistQuery {
                order: SortOrder::Asc,
                limit: 1,
                offset,
            })
            .await
            .unwrap();
        assert_eq!((page.total, page.offset), (2, u64::from(offset)));
        seen.extend(page.items.into_iter().map(|a| a.name));
    }
    assert_eq!(seen, ["Air", "Daft Punk"]);
}

pub async fn albums_are_listed_with_counts_cover_and_artist<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let repos = music(make).await;
    repos
        .library
        .apply_album("item-f1", album_meta("disc", Some(2001), Some('b')))
        .await
        .unwrap();
    let dp = artist_id(&repos, "Daft Punk").await;

    let page = repos
        .media
        .list_albums(&album_query(None, AlbumSort::Title, SortOrder::Asc))
        .await
        .unwrap();
    assert_eq!(page.total, 4);
    let summary: Vec<_> = page
        .items
        .iter()
        .map(|a| (a.title.as_str(), a.track_count, a.artist_name.as_deref()))
        .collect();
    assert_eq!(
        summary,
        [
            ("Discovery", 5, Some("Daft Punk")),
            ("Homework", 1, Some("Daft Punk")),
            ("Moon Safari", 1, Some("Air")),
            // A compilation has no artist.
            ("Now Hits", 2, None),
        ]
    );
    let discovery = &page.items[0];
    assert_eq!(discovery.year, Some(2001));
    assert_eq!(discovery.cover.as_deref(), Some("b".repeat(64).as_str()));
    assert_eq!(discovery.artist_id.as_deref(), Some(dp.as_str()));
    assert_eq!(
        (page.items[1].year, page.items[1].cover.as_deref()),
        (None, None)
    );
    assert_eq!(page.items[3].artist_id, None);

    assert_eq!(
        album_titles(
            &repos,
            &album_query(None, AlbumSort::Title, SortOrder::Desc)
        )
        .await,
        ["Now Hits", "Moon Safari", "Homework", "Discovery"]
    );
    // One artist's albums only.
    assert_eq!(
        album_titles(
            &repos,
            &album_query(Some(&dp), AlbumSort::Title, SortOrder::Asc)
        )
        .await,
        ["Discovery", "Homework"]
    );
    let none = repos
        .media
        .list_albums(&album_query(Some("nope"), AlbumSort::Title, SortOrder::Asc))
        .await
        .unwrap();
    assert_eq!((none.items.len(), none.total), (0, 0));
}

pub async fn albums_are_sorted_by_year_with_unknown_years_last<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let repos = music(make).await;
    repos
        .library
        .apply_album("item-f1", album_meta("disc", Some(2001), None))
        .await
        .unwrap();
    repos
        .library
        .apply_album("item-f6", album_meta("hw", Some(1997), None))
        .await
        .unwrap();
    // Moon Safari and Now Hits have no year: last, by title, in either order.
    assert_eq!(
        album_titles(&repos, &album_query(None, AlbumSort::Year, SortOrder::Asc)).await,
        ["Homework", "Discovery", "Moon Safari", "Now Hits"]
    );
    assert_eq!(
        album_titles(&repos, &album_query(None, AlbumSort::Year, SortOrder::Desc)).await,
        ["Discovery", "Homework", "Moon Safari", "Now Hits"]
    );
}

pub async fn album_pages_do_not_overlap_and_report_the_total<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let repos = music(make).await;
    let mut seen = Vec::new();
    for offset in [0, 3] {
        let page = repos
            .media
            .list_albums(&AlbumQuery {
                limit: 3,
                offset,
                ..album_query(None, AlbumSort::Title, SortOrder::Asc)
            })
            .await
            .unwrap();
        assert_eq!((page.total, page.offset), (4, u64::from(offset)));
        seen.extend(page.items.into_iter().map(|a| a.title));
    }
    assert_eq!(seen, ["Discovery", "Homework", "Moon Safari", "Now Hits"]);
}

pub async fn album_detail_orders_tracks_and_puts_untagged_last<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let repos = music(make).await;
    let detail = repos.media.album_detail("album-f1").await.unwrap().unwrap();
    assert_eq!(detail.album.title, "Discovery");
    assert_eq!(detail.album.track_count, 5);
    assert_eq!(detail.album.artist_name.as_deref(), Some("Daft Punk"));
    let tracks: Vec<_> = detail
        .tracks
        .iter()
        .map(|t| {
            (
                t.id.as_str(),
                t.disc,
                t.number,
                t.title.as_str(),
                t.duration_ms,
            )
        })
        .collect();
    // By disc then number; untagged tracks after, by title.
    assert_eq!(
        tracks,
        [
            ("item-f2", Some(1), Some(1), "One More Time", None),
            ("item-f1", Some(1), Some(2), "Aerodynamic", Some(200_000)),
            ("item-f3", Some(2), Some(1), "Bonus", Some(200_000)),
            ("item-f5", None, None, "Alpha", Some(200_000)),
            ("item-f4", None, None, "Zeta", Some(200_000)),
        ]
    );
    assert_eq!(detail.tracks[0].artist_name.as_deref(), Some("Daft Punk"));

    // A compilation keeps each track's own artist.
    let hits = repos.media.album_detail("album-f8").await.unwrap().unwrap();
    assert_eq!(hits.album.artist_id, None);
    let artists: Vec<_> = hits
        .tracks
        .iter()
        .map(|t| t.artist_name.as_deref())
        .collect();
    assert_eq!(artists, [Some("Air"), Some("Daft Punk")]);

    assert_eq!(repos.media.album_detail("nope").await.unwrap(), None);
}

pub async fn an_empty_library_has_no_music<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, _) = setup(make).await;
    let artists = repos
        .media
        .list_artists(&artist_query(SortOrder::Asc))
        .await
        .unwrap();
    assert_eq!((artists.items.len(), artists.total), (0, 0));
    let albums = repos
        .media
        .list_albums(&album_query(None, AlbumSort::Title, SortOrder::Asc))
        .await
        .unwrap();
    assert_eq!((albums.items.len(), albums.total), (0, 0));
    assert_eq!(repos.media.album_detail("album").await.unwrap(), None);
}
