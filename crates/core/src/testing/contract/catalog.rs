//! Contract of the read queries of the library (`MediaRepository::list_movies`).

use std::sync::Arc;

use super::library::{episode_work, image, movie_work, track_work, with_files};
use super::setup;
use crate::testing::ManualClock;
use crate::{
    ArtworkKind, DEFAULT_REVIEW_THRESHOLD, MovieFilter, MovieMetadata, MovieQuery, MovieSort,
    NewWork, NewWorkKind, Repositories, SortOrder,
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
                overview: None,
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
    // The poster, not the backdrop.
    assert_eq!(
        alien.poster_artwork_id.as_deref(),
        Some("a".repeat(64).as_str())
    );
    assert!(!alien.item.watched && !alien.item.favorite);

    let unknown = page.items.iter().find(|r| r.item.id == "m4").unwrap();
    assert_eq!(
        (unknown.year, unknown.poster_artwork_id.as_deref()),
        (None, None)
    );
    assert_eq!(unknown.item.match_confidence, Some(0.5));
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
