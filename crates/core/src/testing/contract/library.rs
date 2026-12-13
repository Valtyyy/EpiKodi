//! Contract of `LibraryRepository` and `EnrichmentRepository`.

use std::sync::Arc;

use super::{START_MS, assert_code, file, local, setup};
use crate::library::{keys, sort_title};
use crate::repository::NOT_FOUND;
use crate::testing::ManualClock;
use crate::{
    AlbumMetadata, ArtworkId, ArtworkKind, ArtworkOwner, Attached, EpisodeMetadata, JobOutcome,
    JobStatus, MediaKind, MovieMetadata, NewArtwork, NewCandidate, NewCredit, NewParent, NewWork,
    NewWorkKind, PARKED_AT_MS, Provider, Repositories, SeriesMetadata, StoredArtwork, WorkKind,
};

fn parent(id: &str, key: String, name: &str, year: Option<i32>) -> NewParent {
    NewParent {
        id: id.into(),
        key,
        name: name.into(),
        sort_name: sort_title(name),
        year,
    }
}

pub(super) fn movie_work(file_id: &str, item_id: &str, title: &str, year: i32) -> NewWork {
    NewWork {
        file_id: file_id.into(),
        item_id: item_id.into(),
        key: keys::movie(title, Some(year)),
        title: title.into(),
        sort_title: sort_title(title),
        duration_ms: None,
        confidence: 0.9,
        kind: NewWorkKind::Movie { year: Some(year) },
    }
}

pub(super) fn episode_work(file_id: &str, show: &str, season: u32, episode: u32) -> NewWork {
    let series_key = keys::series(show, None);
    NewWork {
        file_id: file_id.into(),
        item_id: format!("item-{file_id}"),
        key: keys::episode(&series_key, season, episode),
        title: format!("Épisode {episode}"),
        sort_title: format!("épisode {episode}"),
        duration_ms: None,
        confidence: 0.95,
        kind: NewWorkKind::Episode {
            series: parent(&format!("series-{file_id}"), series_key, show, None),
            season_id: format!("season-{file_id}"),
            season,
            episode,
        },
    }
}

pub(super) fn track_work(
    file_id: &str,
    artist: &str,
    album: &str,
    number: u32,
    title: &str,
) -> NewWork {
    let artist_key = keys::artist(artist);
    let album_key = keys::album(Some(&artist_key), album);
    NewWork {
        file_id: file_id.into(),
        item_id: format!("item-{file_id}"),
        key: keys::track(&album_key, Some(1), Some(number), title),
        title: title.into(),
        sort_title: sort_title(title),
        duration_ms: Some(200_000),
        confidence: 0.95,
        kind: NewWorkKind::Track {
            artist: Some(parent(
                &format!("artist-{file_id}"),
                artist_key.clone(),
                artist,
                None,
            )),
            album_artist: Some(parent(
                &format!("album-artist-{file_id}"),
                artist_key,
                artist,
                None,
            )),
            album: Some(parent(&format!("album-{file_id}"), album_key, album, None)),
            disc: Some(1),
            number: Some(number),
        },
    }
}

pub(super) fn image(kind: ArtworkKind, digit: char) -> NewArtwork {
    NewArtwork {
        kind,
        stored: StoredArtwork {
            id: ArtworkId::parse(&digit.to_string().repeat(64)).unwrap(),
            width: 500,
            height: 750,
        },
        source_url: format!("https://img/{digit}.jpg"),
    }
}

pub(super) async fn with_files(repos: &Repositories, paths: &[(&str, &str)]) {
    repos
        .sources
        .insert(local("s", "Médiathèque"))
        .await
        .unwrap();
    let files: Vec<_> = paths.iter().map(|(id, path)| file(id, path, 1)).collect();
    repos.media.upsert_files("s", 1, &files).await.unwrap();
}

async fn linked(repos: &Repositories, file_id: &str) -> Option<String> {
    repos
        .media
        .list_files("s")
        .await
        .unwrap()
        .into_iter()
        .find(|f| f.id == file_id)
        .and_then(|f| f.media_item_id)
}

pub async fn attach_creates_works_with_their_parents_and_jobs<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, _) = setup(make).await;
    with_files(
        &repos,
        &[
            ("f1", "Films/Alien (1979).mkv"),
            ("f2", "Séries/Lost/S01E01.mkv"),
            ("f3", "Séries/Lost/S01E02.mkv"),
            ("f4", "Daft Punk/Discovery/03.flac"),
            ("f5", "Daft Punk/Discovery/04.flac"),
        ],
    )
    .await;
    let works = [
        movie_work("f1", "m1", "Alien", 1979),
        episode_work("f2", "Lost", 1, 1),
        episode_work("f3", "Lost", 1, 2),
        track_work("f4", "Daft Punk", "Discovery", 3, "Digital Love"),
        track_work("f5", "Daft Punk", "Discovery", 4, "Harder, Better"),
    ];
    let attached = repos.library.attach_works(&works).await.unwrap();
    assert_eq!(
        attached,
        [
            Attached::Created("m1".into()),
            Attached::Created("item-f2".into()),
            Attached::Created("item-f3".into()),
            Attached::Created("item-f4".into()),
            Attached::Created("item-f5".into()),
        ]
    );
    assert_eq!(linked(&repos, "f1").await.as_deref(), Some("m1"));
    assert_eq!(linked(&repos, "f5").await.as_deref(), Some("item-f5"));

    let movie = repos.library.work("m1").await.unwrap().unwrap();
    assert_eq!(movie.item.kind, MediaKind::Movie);
    assert_eq!(movie.item.title, "Alien");
    assert_eq!(movie.item.match_confidence, Some(0.9));
    assert_eq!(movie.item.added_at_ms, START_MS);
    assert!(matches!(
        movie.kind,
        WorkKind::Movie {
            year: Some(1979),
            tmdb_id: None,
            ..
        }
    ));

    // Both episodes share one series and one season: the first file's ids.
    let e1 = repos.library.work("item-f2").await.unwrap().unwrap();
    let e2 = repos.library.work("item-f3").await.unwrap().unwrap();
    let (
        WorkKind::Episode {
            series: s1,
            season: n1,
            number: 1,
            ..
        },
        WorkKind::Episode {
            series: s2,
            season: n2,
            number: 2,
            ..
        },
    ) = (&e1.kind, &e2.kind)
    else {
        panic!("{e1:?} {e2:?}");
    };
    assert_eq!((s1.id.as_str(), s1.title.as_str()), ("series-f2", "Lost"));
    assert_eq!(s1, s2);
    assert_eq!((n1.id.as_str(), n1.number), ("season-f2", 1));
    assert_eq!(n1, n2);

    let t = repos.library.work("item-f5").await.unwrap().unwrap();
    let WorkKind::Track {
        artist: Some(artist),
        album: Some(album),
        disc: Some(1),
        number: Some(4),
    } = &t.kind
    else {
        panic!("{t:?}");
    };
    // Track artist and album artist have the same key: one row.
    assert_eq!(artist.id, "artist-f4");
    assert_eq!(album.id, "album-f4");
    assert_eq!(
        album.artist.as_ref().map(|a| a.id.as_str()),
        Some("artist-f4")
    );
    assert_eq!(t.item.duration_ms, Some(200_000));

    let tmdb = repos
        .enrichment
        .job("m1", Provider::Tmdb)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (tmdb.status, tmdb.attempts, tmdb.next_attempt_at_ms),
        (JobStatus::Pending, 0, START_MS)
    );
    assert!(
        repos
            .enrichment
            .job("item-f3", Provider::Tmdb)
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        repos
            .enrichment
            .job("item-f4", Provider::MusicBrainz)
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        repos
            .enrichment
            .job("item-f4", Provider::Tmdb)
            .await
            .unwrap()
            .is_none()
    );
}

pub async fn attach_reuses_works_by_key_and_leaves_locked_ones<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, _) = setup(make).await;
    with_files(
        &repos,
        &[
            ("a", "Alien.1979.mkv"),
            ("b", "4K/Alien (1979).mkv"),
            ("c", "Autre.mkv"),
        ],
    )
    .await;
    repos
        .library
        .attach_works(&[movie_work("a", "m1", "Alien", 1979)])
        .await
        .unwrap();
    // The same work under another file, and the same file again: no new row.
    let again = repos
        .library
        .attach_works(&[
            movie_work("b", "m2", "ALIEN", 1979),
            movie_work("a", "m3", "Alien", 1979),
        ])
        .await
        .unwrap();
    assert_eq!(
        again,
        [Attached::Reused("m1".into()), Attached::Reused("m1".into())]
    );
    assert!(repos.media.get_item("m2").await.unwrap().is_none());
    assert_eq!(linked(&repos, "b").await.as_deref(), Some("m1"));

    // A locked work keeps its file, whatever recognition says now.
    repos.library.set_match_locked("m1", true).await.unwrap();
    let locked = repos
        .library
        .attach_works(&[movie_work("a", "m4", "Aliens", 1986)])
        .await
        .unwrap();
    assert_eq!(locked, [Attached::Locked("m1".into())]);
    assert!(repos.media.get_item("m4").await.unwrap().is_none());
    assert_eq!(linked(&repos, "a").await.as_deref(), Some("m1"));
    assert!(
        repos
            .media
            .get_item("m1")
            .await
            .unwrap()
            .unwrap()
            .match_locked
    );

    // All or nothing: an unknown file fails the batch.
    assert_code(
        repos
            .library
            .attach_works(&[
                movie_work("c", "m5", "Autre", 2000),
                movie_work("nope", "m6", "Rien", 2000),
            ])
            .await,
        NOT_FOUND,
    );
    assert!(repos.media.get_item("m5").await.unwrap().is_none());
    assert_eq!(linked(&repos, "c").await, None);
    assert_code(
        repos.library.set_match_locked("nope", true).await,
        NOT_FOUND,
    );
}

pub async fn applied_metadata_is_read_back_and_locks_are_respected<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, clock) = setup(make).await;
    with_files(&repos, &[("a", "Alien.1979.mkv"), ("b", "Le.Voyage.mkv")]).await;
    repos
        .library
        .attach_works(&[
            movie_work("a", "m1", "Alien", 1979),
            movie_work("b", "m2", "Le Voyage", 2001),
        ])
        .await
        .unwrap();
    let meta = |title: &str| MovieMetadata {
        tmdb_id: 348,
        title: title.into(),
        sort_title: sort_title(title),
        original_title: Some("Alien".into()),
        year: Some(1979),
        overview: Some("Dans l'espace…".into()),
        duration_ms: Some(117 * 60_000),
        genres: vec!["Horreur".into(), "Science-Fiction".into(), "horreur".into()],
        cast: vec![
            NewCredit {
                tmdb_person_id: 2,
                name: "Tom Skerritt".into(),
                character: Some("Dallas".into()),
                order: 1,
            },
            NewCredit {
                tmdb_person_id: 1,
                name: "Sigourney Weaver".into(),
                character: Some("Ripley".into()),
                order: 0,
            },
        ],
        artwork: vec![
            image(ArtworkKind::Poster, 'a'),
            image(ArtworkKind::Backdrop, 'b'),
        ],
    };
    clock.advance(5);
    assert!(
        repos
            .library
            .apply_movie("m1", meta("Alien, le 8e passager"))
            .await
            .unwrap()
    );
    let work = repos.library.work("m1").await.unwrap().unwrap();
    assert_eq!(work.item.title, "Alien, le 8e passager");
    assert_eq!(work.item.duration_ms, Some(117 * 60_000));
    assert_eq!(work.item.updated_at_ms, START_MS + 5);
    assert!(matches!(
        &work.kind,
        WorkKind::Movie { tmdb_id: Some(348), overview: Some(_), original_title: Some(o), .. } if o == "Alien"
    ));
    assert_eq!(work.genres, ["Horreur", "Science-Fiction"]);
    assert_eq!(work.cast, ["Sigourney Weaver", "Tom Skerritt"]);
    let art = repos
        .library
        .artwork(&ArtworkOwner::Item("m1".into()))
        .await
        .unwrap();
    assert_eq!(art.len(), 2);
    assert_eq!(art[0].kind, ArtworkKind::Backdrop);
    assert_eq!(art[1].artwork_id, "a".repeat(64));
    assert_eq!(art[1].source_url.as_deref(), Some("https://img/a.jpg"));

    // Applied again (a retry): replaced, not doubled.
    assert!(
        repos
            .library
            .apply_movie("m1", meta("Alien"))
            .await
            .unwrap()
    );
    assert_eq!(
        repos
            .library
            .artwork(&ArtworkOwner::Item("m1".into()))
            .await
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        repos.library.work("m1").await.unwrap().unwrap().cast.len(),
        2
    );

    // A locked work is never written.
    repos.library.set_match_locked("m2", true).await.unwrap();
    let before = repos.library.work("m2").await.unwrap();
    assert!(
        !repos
            .library
            .apply_movie("m2", meta("Autre"))
            .await
            .unwrap()
    );
    assert_eq!(repos.library.work("m2").await.unwrap(), before);
    assert!(
        repos
            .library
            .artwork(&ArtworkOwner::Item("m2".into()))
            .await
            .unwrap()
            .is_empty()
    );

    // Wrong kind or unknown work.
    let series = SeriesMetadata {
        tmdb_id: 1,
        title: "x".into(),
        sort_title: "x".into(),
        year: None,
        overview: None,
        genres: vec![],
        cast: vec![],
        artwork: vec![],
    };
    assert_code(repos.library.apply_series("m1", series).await, NOT_FOUND);
    assert_code(
        repos.library.apply_movie("nope", meta("x")).await,
        NOT_FOUND,
    );
}

pub async fn series_episodes_and_albums_are_enriched<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, _) = setup(make).await;
    with_files(
        &repos,
        &[
            ("e1", "Lost/S01E01.mkv"),
            ("e2", "Lost (US)/S01E02.mkv"),
            ("t1", "Daft Punk/Discovery/01.flac"),
        ],
    )
    .await;
    repos
        .library
        .attach_works(&[
            episode_work("e1", "Lost", 1, 1),
            episode_work("e2", "Lost US", 1, 2),
            track_work("t1", "Daft Punk", "Discovery", 1, "One More Time"),
        ])
        .await
        .unwrap();
    let series = SeriesMetadata {
        tmdb_id: 4607,
        title: "Lost : Les Disparus".into(),
        sort_title: "lost : les disparus".into(),
        year: Some(2004),
        overview: Some("Un avion s'écrase…".into()),
        genres: vec!["Drame".into()],
        cast: vec![NewCredit {
            tmdb_person_id: 9,
            name: "Evangeline Lilly".into(),
            character: Some("Kate".into()),
            order: 0,
        }],
        artwork: vec![image(ArtworkKind::Poster, 'c')],
    };
    assert!(
        repos
            .library
            .apply_series("item-e1", series.clone())
            .await
            .unwrap()
    );
    let e1 = repos.library.work("item-e1").await.unwrap().unwrap();
    let WorkKind::Episode { series: s1, .. } = &e1.kind else {
        panic!()
    };
    assert_eq!(
        (s1.title.as_str(), s1.tmdb_id, s1.year),
        ("Lost : Les Disparus", Some(4607), Some(2004))
    );
    assert_eq!(e1.genres, ["Drame"]);
    assert_eq!(e1.cast, ["Evangeline Lilly"]);
    assert_eq!(
        repos
            .library
            .artwork(&ArtworkOwner::Series(s1.id.clone()))
            .await
            .unwrap()
            .len(),
        1
    );

    // "Lost US" is the same show: its episode joins the matched series, and
    // the next file under that name too.
    assert!(repos.library.apply_series("item-e2", series).await.unwrap());
    let e2 = repos.library.work("item-e2").await.unwrap().unwrap();
    let WorkKind::Episode {
        series: s2, season, ..
    } = &e2.kind
    else {
        panic!()
    };
    assert_eq!(s2.id, s1.id);
    assert_eq!(season.number, 1);
    repos
        .media
        .upsert_files("s", 2, &[file("e3", "Lost (US)/S01E03.mkv", 1)])
        .await
        .unwrap();
    repos
        .library
        .attach_works(&[episode_work("e3", "Lost US", 1, 3)])
        .await
        .unwrap();
    let e3 = repos.library.work("item-e3").await.unwrap().unwrap();
    let WorkKind::Episode { series: s3, .. } = &e3.kind else {
        panic!()
    };
    assert_eq!(s3.id, s1.id);

    let episode = EpisodeMetadata {
        title: Some("Le Réveil".into()),
        overview: Some("Jack se réveille.".into()),
        air_date: Some("2004-09-22".into()),
        duration_ms: Some(42 * 60_000),
        season_title: Some("Saison 1".into()),
        season_artwork: vec![image(ArtworkKind::Poster, 'd')],
        artwork: vec![image(ArtworkKind::Thumb, 'e')],
    };
    assert!(
        repos
            .library
            .apply_episode("item-e1", episode)
            .await
            .unwrap()
    );
    let e1 = repos.library.work("item-e1").await.unwrap().unwrap();
    assert_eq!(e1.item.title, "Le Réveil");
    let WorkKind::Episode {
        season,
        overview,
        air_date,
        ..
    } = &e1.kind
    else {
        panic!()
    };
    assert_eq!(season.title.as_deref(), Some("Saison 1"));
    assert_eq!(overview.as_deref(), Some("Jack se réveille."));
    assert_eq!(air_date.as_deref(), Some("2004-09-22"));
    let still = repos
        .library
        .artwork(&ArtworkOwner::Item("item-e1".into()))
        .await
        .unwrap();
    assert_eq!(still[0].kind, ArtworkKind::Thumb);
    assert_eq!(
        repos
            .library
            .artwork(&ArtworkOwner::Season(season.id.clone()))
            .await
            .unwrap()
            .len(),
        1
    );

    let album = AlbumMetadata {
        musicbrainz_id: "rel-1".into(),
        year: Some(2001),
        artist_musicbrainz_id: Some("art-1".into()),
        artwork: vec![image(ArtworkKind::Cover, 'f')],
    };
    assert!(repos.library.apply_album("item-t1", album).await.unwrap());
    let t1 = repos.library.work("item-t1").await.unwrap().unwrap();
    let WorkKind::Track { album: Some(a), .. } = &t1.kind else {
        panic!()
    };
    assert_eq!(
        (a.musicbrainz_id.as_deref(), a.year),
        (Some("rel-1"), Some(2001))
    );
    assert_eq!(
        a.artist.as_ref().and_then(|a| a.musicbrainz_id.as_deref()),
        Some("art-1")
    );
    assert_eq!(
        repos
            .library
            .artwork(&ArtworkOwner::Album(a.id.clone()))
            .await
            .unwrap()[0]
            .kind,
        ArtworkKind::Cover
    );
}

pub async fn candidates_are_kept_per_provider<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, _) = setup(make).await;
    with_files(&repos, &[("a", "Dune.mkv")]).await;
    repos
        .library
        .attach_works(&[movie_work("a", "m1", "Dune", 2021)])
        .await
        .unwrap();
    let candidate = |id: &str, year: i32, score: f64| NewCandidate {
        provider: Provider::Tmdb,
        external_id: id.into(),
        title: "Dune".into(),
        year: Some(year),
        score,
        payload: serde_json::json!({ "overview": "…" }),
    };
    repos
        .library
        .save_candidates(
            "m1",
            &[candidate("841", 1984, 0.9), candidate("438631", 2021, 0.95)],
        )
        .await
        .unwrap();
    let ids =
        |c: Vec<crate::MatchCandidate>| c.into_iter().map(|c| c.external_id).collect::<Vec<_>>();
    assert_eq!(
        ids(repos.library.candidates("m1").await.unwrap()),
        ["438631", "841"]
    );
    // A new search replaces the provider's previous candidates.
    repos
        .library
        .save_candidates("m1", &[candidate("1", 2000, 0.5)])
        .await
        .unwrap();
    assert_eq!(ids(repos.library.candidates("m1").await.unwrap()), ["1"]);
    assert_code(repos.library.save_candidates("nope", &[]).await, NOT_FOUND);
    assert!(repos.library.candidates("nope").await.unwrap().is_empty());
}

pub async fn the_queue_claims_due_jobs_and_records_outcomes<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, clock) = setup(make).await;
    with_files(&repos, &[("a", "A.mkv"), ("b", "B.mkv"), ("c", "C.mkv")]).await;
    repos
        .library
        .attach_works(&[movie_work("a", "m1", "A", 2000)])
        .await
        .unwrap();
    clock.advance(10);
    repos
        .library
        .attach_works(&[
            movie_work("b", "m2", "B", 2000),
            movie_work("c", "m3", "C", 2000),
        ])
        .await
        .unwrap();
    let q = &repos.enrichment;
    // Already queued: no second job, no reset.
    q.enqueue("m1", Provider::Tmdb).await.unwrap();
    assert_code(q.enqueue("nope", Provider::Tmdb).await, NOT_FOUND);
    assert_eq!(q.next_due_at(Provider::Tmdb).await.unwrap(), Some(START_MS));
    assert_eq!(q.next_due_at(Provider::MusicBrainz).await.unwrap(), None);

    // Not due before its date; the oldest due first.
    assert_eq!(
        q.claim_due(Provider::Tmdb, START_MS - 1).await.unwrap(),
        None
    );
    let first = q
        .claim_due(Provider::Tmdb, START_MS + 10)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (first.media_item_id.as_str(), first.status),
        ("m1", JobStatus::Running)
    );
    assert_eq!(
        q.claim_due(Provider::MusicBrainz, START_MS + 10)
            .await
            .unwrap(),
        None
    );

    q.finish(
        &first.id,
        JobOutcome::Retry {
            at_ms: START_MS + 1_000,
            error: "metadata_unreachable".into(),
        },
    )
    .await
    .unwrap();
    let job = q.job("m1", Provider::Tmdb).await.unwrap().unwrap();
    assert_eq!(
        (
            job.status,
            job.attempts,
            job.next_attempt_at_ms,
            job.last_error.as_deref()
        ),
        (
            JobStatus::Pending,
            1,
            START_MS + 1_000,
            Some("metadata_unreachable")
        )
    );

    let second = q
        .claim_due(Provider::Tmdb, START_MS + 10)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(second.media_item_id, "m2");
    q.finish(&second.id, JobOutcome::Done).await.unwrap();
    let third = q
        .claim_due(Provider::Tmdb, START_MS + 10)
        .await
        .unwrap()
        .unwrap();
    q.finish(
        &third.id,
        JobOutcome::Failed {
            error: "metadata_not_found".into(),
        },
    )
    .await
    .unwrap();
    let done = q.job("m2", Provider::Tmdb).await.unwrap().unwrap();
    assert_eq!(
        (done.status, done.attempts, done.last_error),
        (JobStatus::Done, 1, None)
    );
    assert_eq!(
        q.job("m3", Provider::Tmdb).await.unwrap().unwrap().status,
        JobStatus::Failed
    );
    assert_eq!(
        q.next_due_at(Provider::Tmdb).await.unwrap(),
        Some(START_MS + 1_000)
    );

    // Parked: pending, never due, no attempt counted, until woken.
    assert_eq!(
        q.park_pending(Provider::Tmdb, "metadata_disabled")
            .await
            .unwrap(),
        1
    );
    let parked = q.job("m1", Provider::Tmdb).await.unwrap().unwrap();
    assert!(parked.is_parked());
    assert_eq!(
        (parked.attempts, parked.next_attempt_at_ms),
        (1, PARKED_AT_MS)
    );
    assert_eq!(q.next_due_at(Provider::Tmdb).await.unwrap(), None);
    assert_eq!(
        q.claim_due(Provider::Tmdb, u64::MAX - 1).await.unwrap(),
        None
    );
    // The network coming back does not lift a parking.
    assert_eq!(
        q.wake(Provider::Tmdb, START_MS + 20, false).await.unwrap(),
        0
    );
    assert_eq!(q.next_due_at(Provider::Tmdb).await.unwrap(), None);
    assert_eq!(
        q.wake(Provider::Tmdb, START_MS + 20, true).await.unwrap(),
        1
    );
    assert_eq!(
        q.next_due_at(Provider::Tmdb).await.unwrap(),
        Some(START_MS + 20)
    );

    // A job left running by a crash goes back to pending.
    let running = q
        .claim_due(Provider::Tmdb, START_MS + 20)
        .await
        .unwrap()
        .unwrap();
    q.finish(
        &running.id,
        JobOutcome::Parked {
            error: "metadata_invalid_key".into(),
        },
    )
    .await
    .unwrap();
    assert!(
        q.job("m1", Provider::Tmdb)
            .await
            .unwrap()
            .unwrap()
            .is_parked()
    );
    q.wake(Provider::Tmdb, START_MS + 30, true).await.unwrap();
    q.claim_due(Provider::Tmdb, START_MS + 30)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(q.recover().await.unwrap(), 1);
    let back = q.job("m1", Provider::Tmdb).await.unwrap().unwrap();
    assert_eq!(
        (back.status, back.next_attempt_at_ms),
        (JobStatus::Pending, START_MS + 30)
    );
    assert_code(q.finish("nope", JobOutcome::Done).await, NOT_FOUND);
}
