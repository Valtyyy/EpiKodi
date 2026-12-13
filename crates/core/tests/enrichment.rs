//! The persistent enrichment queue and its executor (#50): success, back-off,
//! parking without a key, resumption, locks. Offline: fake providers, fake
//! artwork store, manual clock.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use om_core::enrichment::{BACKOFF_BASE_MS, backoff_ms};
use om_core::testing::{
    ManualClock, MemoryArtworkStore, MemoryEnvironment, MemoryMetadataProvider,
    MemoryMusicMetadataProvider, MemoryRepositories, MemorySecretStore, MemorySettingsRepository,
};
use om_core::{
    AppEvent, ArtistRef, ArtworkError, ArtworkKind, ArtworkOwner, AudioTags, CastMember, CoverArt,
    EnrichmentJob, EnrichmentService, EpisodeDetails, EventBus, Genre, JobStatus, LibraryService,
    MetadataError, MovieDetails, MovieSummary, NewMediaFile, NewSource, Provider, ReleaseDetails,
    ReleaseMatch, Repositories, SeasonDetails, SecretKey, SecretValue, SeriesDetails,
    SeriesSummary, SettingsService, SourceHealth, SourceKind, WorkKind,
};

const START_MS: u64 = 1_797_120_000_000;
const ALIEN: &str = "Films/Alien (1979).mkv";
const PILOT: &str = "Séries/Lost/Lost.S01E01.mkv";
const TRACK: &str = "Musique/Daft Punk/Discovery/01 - One More Time.flac";

struct Fixture {
    service: EnrichmentService,
    repos: Repositories,
    clock: Arc<ManualClock>,
    tmdb: Arc<MemoryMetadataProvider>,
    music: Arc<MemoryMusicMetadataProvider>,
    artwork: Arc<MemoryArtworkStore>,
    settings: SettingsService,
    events: EventBus,
}

fn alien() -> (MovieSummary, MovieDetails) {
    (
        MovieSummary {
            id: 348,
            title: "Alien, le huitième passager".into(),
            original_title: "Alien".into(),
            year: Some(1979),
            overview: None,
            poster_url: None,
            popularity: 50.0,
        },
        MovieDetails {
            id: 348,
            title: "Alien, le huitième passager".into(),
            original_title: "Alien".into(),
            overview: Some("Dans l'espace…".into()),
            release_date: Some("1979-05-25".into()),
            year: Some(1979),
            runtime_minutes: Some(117),
            genres: vec![Genre {
                id: 27,
                name: "Horreur".into(),
            }],
            poster_url: Some("https://img/alien-poster.jpg".into()),
            backdrop_url: Some("https://img/alien-backdrop.jpg".into()),
            vote_average: Some(8.1),
            cast: vec![CastMember {
                person_id: 10205,
                name: "Sigourney Weaver".into(),
                character: Some("Ripley".into()),
                order: 0,
                profile_url: None,
            }],
        },
    )
}

fn lost() -> (SeriesSummary, SeriesDetails, SeasonDetails) {
    (
        SeriesSummary {
            id: 4607,
            name: "Lost".into(),
            original_name: "Lost".into(),
            first_air_year: Some(2004),
            overview: None,
            poster_url: None,
            popularity: 80.0,
        },
        SeriesDetails {
            id: 4607,
            name: "Lost : Les Disparus".into(),
            original_name: "Lost".into(),
            overview: Some("Un avion s'écrase…".into()),
            first_air_date: Some("2004-09-22".into()),
            first_air_year: Some(2004),
            genres: vec![Genre {
                id: 18,
                name: "Drame".into(),
            }],
            poster_url: Some("https://img/lost-poster.jpg".into()),
            backdrop_url: None,
            vote_average: None,
            seasons: Vec::new(),
            cast: Vec::new(),
        },
        SeasonDetails {
            series_id: 4607,
            number: 1,
            name: "Saison 1".into(),
            overview: None,
            poster_url: Some("https://img/lost-s1.jpg".into()),
            episodes: vec![EpisodeDetails {
                number: 1,
                name: "Le Réveil".into(),
                overview: Some("Jack se réveille.".into()),
                air_date: Some("2004-09-22".into()),
                runtime_minutes: Some(42),
                still_url: Some("https://img/lost-101.jpg".into()),
            }],
        },
    )
}

fn discovery() -> (ReleaseMatch, ReleaseDetails) {
    let artist = ArtistRef {
        id: "daft-punk".into(),
        name: "Daft Punk".into(),
    };
    (
        ReleaseMatch {
            release_id: "rel-discovery".into(),
            release_group_id: Some("grp-discovery".into()),
            title: "Discovery".into(),
            artist: artist.clone(),
            artist_credit: "Daft Punk".into(),
            date: Some("2001-03-12".into()),
            year: Some(2001),
            track_count: Some(14),
            score: 100,
        },
        ReleaseDetails {
            release_id: "rel-discovery".into(),
            release_group_id: Some("grp-discovery".into()),
            title: "Discovery".into(),
            artist,
            artist_credit: "Daft Punk".into(),
            date: None,
            year: Some(2001),
            tracks: Vec::new(),
        },
    )
}

async fn fixture() -> Fixture {
    let clock = Arc::new(ManualClock::new(START_MS));
    let repos = MemoryRepositories::new(clock.clone()).repositories();
    let events = EventBus::new();
    repos
        .sources
        .insert(NewSource {
            id: "disk".into(),
            kind: SourceKind::Local,
            name: "Disque".into(),
            location: "/srv".into(),
            credential_ref: None,
        })
        .await
        .unwrap();
    let file = |id: &str, path: &str, tags: Option<AudioTags>| NewMediaFile {
        id: id.into(),
        rel_path: path.into(),
        size: 1,
        mtime_ms: 1,
        audio_tags: tags,
    };
    let tags = AudioTags {
        title: Some("One More Time".into()),
        artist: Some("Daft Punk".into()),
        album: Some("Discovery".into()),
        track: Some(1),
        ..AudioTags::default()
    };
    repos
        .media
        .upsert_files(
            "disk",
            1,
            &[
                file("alien", ALIEN, None),
                file("pilot", PILOT, None),
                file("track", TRACK, Some(tags)),
            ],
        )
        .await
        .unwrap();
    LibraryService::new(
        repos.media.clone(),
        repos.library.clone(),
        clock.clone(),
        events.clone(),
    )
    .recognize_source("disk", 1, &BTreeSet::new())
    .await
    .unwrap();

    let tmdb = Arc::new(MemoryMetadataProvider::default());
    let (summary, details) = alien();
    tmdb.add_movie(summary, details);
    let (summary, details, season) = lost();
    tmdb.add_series(summary, details);
    tmdb.add_season(season);
    let music = Arc::new(MemoryMusicMetadataProvider::default());
    let (found, details) = discovery();
    music.add_release(found, details);
    music.add_cover(
        "rel-discovery",
        CoverArt {
            front_url: "https://img/discovery.jpg".into(),
            thumbnail_url: None,
        },
    );
    let artwork = Arc::new(MemoryArtworkStore::default());
    for url in [
        "https://img/alien-poster.jpg",
        "https://img/alien-backdrop.jpg",
        "https://img/lost-poster.jpg",
        "https://img/lost-s1.jpg",
        "https://img/lost-101.jpg",
        "https://img/discovery.jpg",
    ] {
        artwork.add_source(url, url.as_bytes());
    }
    let settings = SettingsService::load(
        Arc::new(MemorySettingsRepository::default()),
        Arc::new(MemoryEnvironment::default()),
        Arc::new(MemorySecretStore::default()),
    )
    .await;
    let service = EnrichmentService::new(
        repos.library.clone(),
        repos.enrichment.clone(),
        tmdb.clone(),
        music.clone(),
        artwork.clone(),
        clock.clone(),
        events.clone(),
        settings.view(),
    );
    Fixture {
        service,
        repos,
        clock,
        tmdb,
        music,
        artwork,
        settings,
        events,
    }
}

impl Fixture {
    async fn item(&self, rel_path: &str) -> String {
        self.repos
            .media
            .list_files("disk")
            .await
            .unwrap()
            .into_iter()
            .find(|f| f.rel_path == rel_path)
            .and_then(|f| f.media_item_id)
            .unwrap()
    }

    async fn job(&self, rel_path: &str) -> EnrichmentJob {
        let item = self.item(rel_path).await;
        let provider = if rel_path == TRACK {
            Provider::MusicBrainz
        } else {
            Provider::Tmdb
        };
        self.repos
            .enrichment
            .job(&item, provider)
            .await
            .unwrap()
            .unwrap()
    }

    fn tmdb_calls(&self) -> usize {
        self.tmdb.calls().len()
    }
}

/// Lets the spawned executor run until it waits again. Time is paused, so
/// this only advances tokio's clock, never the `ManualClock`.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(10)).await;
}

#[tokio::test]
async fn due_jobs_write_metadata_and_artwork() {
    let f = fixture().await;
    f.service.run_due().await;
    for path in [ALIEN, PILOT, TRACK] {
        let job = f.job(path).await;
        assert_eq!((job.status, job.attempts), (JobStatus::Done, 1), "{path}");
    }

    let movie = f
        .repos
        .library
        .work(&f.item(ALIEN).await)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(movie.item.title, "Alien, le huitième passager");
    assert_eq!(movie.item.duration_ms, Some(117 * 60_000));
    assert!(matches!(
        movie.kind,
        WorkKind::Movie {
            tmdb_id: Some(348),
            ..
        }
    ));
    assert_eq!(movie.genres, ["Horreur"]);
    assert_eq!(movie.cast, ["Sigourney Weaver"]);
    let art = f
        .repos
        .library
        .artwork(&ArtworkOwner::Item(movie.item.id.clone()))
        .await
        .unwrap();
    let kinds: Vec<_> = art.iter().map(|a| a.kind).collect();
    assert_eq!(kinds, [ArtworkKind::Backdrop, ArtworkKind::Poster]);
    // The recorded id is the store's: the TV reads the image back with it.
    for row in &art {
        let id = om_core::ArtworkId::parse(&row.artwork_id).unwrap();
        assert!(f.artwork_exists(&id).await);
    }

    let pilot = f
        .repos
        .library
        .work(&f.item(PILOT).await)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pilot.item.title, "Le Réveil");
    let WorkKind::Episode {
        series,
        season,
        overview,
        ..
    } = &pilot.kind
    else {
        panic!()
    };
    assert_eq!(
        (series.title.as_str(), series.tmdb_id),
        ("Lost : Les Disparus", Some(4607))
    );
    assert_eq!(season.title.as_deref(), Some("Saison 1"));
    assert_eq!(overview.as_deref(), Some("Jack se réveille."));
    assert_eq!(pilot.genres, ["Drame"]);
    for owner in [
        ArtworkOwner::Series(series.id.clone()),
        ArtworkOwner::Season(season.id.clone()),
        ArtworkOwner::Item(pilot.item.id.clone()),
    ] {
        assert_eq!(
            f.repos.library.artwork(&owner).await.unwrap().len(),
            1,
            "{owner:?}"
        );
    }

    let track = f
        .repos
        .library
        .work(&f.item(TRACK).await)
        .await
        .unwrap()
        .unwrap();
    let WorkKind::Track {
        album: Some(album), ..
    } = &track.kind
    else {
        panic!()
    };
    assert_eq!(album.musicbrainz_id.as_deref(), Some("rel-discovery"));
    assert_eq!(album.year, Some(2001));
    let cover = f
        .repos
        .library
        .artwork(&ArtworkOwner::Album(album.id.clone()))
        .await
        .unwrap();
    assert_eq!(cover[0].kind, ArtworkKind::Cover);
    assert_eq!(
        f.music.calls(),
        [
            "search_releases:Daft Punk:Discovery",
            "cover_art:rel-discovery"
        ]
    );

    // Done jobs are not run again.
    let calls = f.tmdb_calls();
    f.service.run_due().await;
    assert_eq!(f.tmdb_calls(), calls);
}

impl Fixture {
    async fn artwork_exists(&self, id: &om_core::ArtworkId) -> bool {
        use om_core::ArtworkStore;
        self.artwork.exists(id).await.unwrap()
    }
}

#[tokio::test]
async fn a_network_failure_backs_off_then_succeeds() {
    let f = fixture().await;
    f.tmdb
        .fail_with(MetadataError::Unreachable("connexion impossible".into()));
    // Returns at once: nothing waits on the network.
    f.service.run_due().await;
    // One job probed the provider and failed; its lane waits instead of
    // failing every other job in turn.
    assert_eq!(f.tmdb_calls(), 1);
    let failed = f.job(ALIEN).await;
    assert_eq!(
        (
            failed.status,
            failed.attempts,
            failed.next_attempt_at_ms,
            failed.last_error.as_deref()
        ),
        (
            JobStatus::Pending,
            1,
            START_MS + BACKOFF_BASE_MS,
            Some("metadata_unreachable")
        )
    );
    assert_eq!(f.job(PILOT).await.attempts, 0);
    // The other lane is not affected.
    assert_eq!(f.job(TRACK).await.status, JobStatus::Done);

    f.clock.advance(BACKOFF_BASE_MS - 1);
    f.service.run_due().await;
    assert_eq!(f.tmdb_calls(), 1);

    // Still down: the back-off doubles.
    f.clock.advance(1);
    f.service.run_due().await;
    assert_eq!(f.tmdb_calls(), 2);
    let probed = f.job(PILOT).await;
    assert_eq!(probed.attempts, 1);
    f.clock.advance(backoff_ms(2) - 1);
    f.service.run_due().await;
    assert_eq!(f.tmdb_calls(), 2);

    f.tmdb.succeed();
    f.clock.advance(1);
    f.service.run_due().await;
    assert_eq!(f.job(ALIEN).await.status, JobStatus::Done);
    assert_eq!(f.job(PILOT).await.status, JobStatus::Done);
    let movie = f
        .repos
        .library
        .work(&f.item(ALIEN).await)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        movie.kind,
        WorkKind::Movie {
            tmdb_id: Some(348),
            ..
        }
    ));
}

#[tokio::test]
async fn an_unreachable_image_retries_the_whole_job() {
    let f = fixture().await;
    f.artwork.fail_with(ArtworkError::Unreachable("dns".into()));
    f.service.run_due().await;
    let job = f.job(ALIEN).await;
    assert_eq!(
        (job.status, job.last_error.as_deref()),
        (JobStatus::Pending, Some("artwork_unreachable"))
    );
    // Nothing half-written: the movie is applied with its images or not at all.
    let movie = f
        .repos
        .library
        .work(&f.item(ALIEN).await)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(movie.kind, WorkKind::Movie { tmdb_id: None, .. }));

    f.artwork.succeed();
    f.clock.advance(BACKOFF_BASE_MS);
    f.service.run_due().await;
    assert_eq!(f.job(ALIEN).await.status, JobStatus::Done);
}

#[tokio::test]
async fn a_missing_image_is_skipped_not_retried() {
    let f = fixture().await;
    let (mut summary, mut details) = alien();
    summary.id = 1;
    details.id = 1;
    details.poster_url = Some("https://img/gone.jpg".into());
    let tmdb = MemoryMetadataProvider::default();
    tmdb.add_movie(summary, details);
    let service = EnrichmentService::new(
        f.repos.library.clone(),
        f.repos.enrichment.clone(),
        Arc::new(tmdb),
        f.music.clone(),
        f.artwork.clone(),
        f.clock.clone(),
        f.events.clone(),
        f.settings.view(),
    );
    service.run_due().await;
    assert_eq!(f.job(ALIEN).await.status, JobStatus::Done);
    let art = f
        .repos
        .library
        .artwork(&ArtworkOwner::Item(f.item(ALIEN).await))
        .await
        .unwrap();
    assert_eq!(art.len(), 1, "the backdrop only");
}

#[tokio::test(start_paused = true)]
async fn without_a_key_jobs_park_then_resume_when_one_is_saved() {
    let f = fixture().await;
    f.tmdb.fail_with(MetadataError::Disabled);
    let executor = tokio::spawn(f.service.clone().run());
    settle().await;

    // One call found the feature off: every TMDB job waits, none failed.
    assert_eq!(f.tmdb_calls(), 1);
    for path in [ALIEN, PILOT] {
        let job = f.job(path).await;
        assert!(job.is_parked(), "{path}: {job:?}");
        assert_eq!(job.attempts, 0);
        assert_eq!(job.last_error.as_deref(), Some("metadata_disabled"));
    }
    assert_eq!(f.job(TRACK).await.status, JobStatus::Done);

    // Parked jobs cost nothing while waiting, however long.
    f.clock.advance(24 * 60 * 60 * 1_000);
    tokio::time::sleep(Duration::from_secs(60 * 60)).await;
    assert_eq!(f.tmdb_calls(), 1);

    // The network coming back does not bring a key: they stay parked.
    f.events.publish(AppEvent::SourceHealthChanged {
        source_id: "nas".into(),
        health: SourceHealth::Online,
    });
    settle().await;
    assert_eq!(f.tmdb_calls(), 1);
    assert!(f.job(ALIEN).await.is_parked());

    // Saving the key resumes them, without a restart.
    f.tmdb.succeed();
    f.settings
        .set_secret(SecretKey::TmdbApiKey, SecretValue::new("cle-tmdb"))
        .await
        .unwrap();
    settle().await;
    assert_eq!(f.job(ALIEN).await.status, JobStatus::Done);
    assert_eq!(f.job(PILOT).await.status, JobStatus::Done);

    f.service.shutdown();
    settle().await;
    assert!(executor.is_finished());
}

#[tokio::test(start_paused = true)]
async fn a_source_back_online_resumes_backed_off_jobs() {
    let f = fixture().await;
    f.tmdb
        .fail_with(MetadataError::Unreachable("hors ligne".into()));
    let executor = tokio::spawn(f.service.clone().run());
    settle().await;
    assert_eq!(f.job(ALIEN).await.attempts, 1);

    // The network is back: no need to wait for the back-off to end.
    f.tmdb.succeed();
    f.events.publish(AppEvent::SourceHealthChanged {
        source_id: "nas".into(),
        health: SourceHealth::Online,
    });
    settle().await;
    assert_eq!(f.job(ALIEN).await.status, JobStatus::Done);
    assert_eq!(f.job(PILOT).await.status, JobStatus::Done);
    f.service.shutdown();
    let _ = executor.await;
}

#[tokio::test(start_paused = true)]
async fn new_works_wake_the_executor() {
    let f = fixture().await;
    f.service.run_due().await;
    let executor = tokio::spawn(f.service.clone().run());
    settle().await;

    let file = NewMediaFile {
        id: "new".into(),
        rel_path: "Films/Alien.1979.Directors.Cut.mkv".into(),
        size: 2,
        mtime_ms: 2,
        audio_tags: None,
    };
    f.repos
        .media
        .upsert_files("disk", 2, &[file])
        .await
        .unwrap();
    // A second copy of a known movie creates no work and no job.
    let library = LibraryService::new(
        f.repos.media.clone(),
        f.repos.library.clone(),
        f.clock.clone(),
        f.events.clone(),
    );
    let report = library
        .recognize_source("disk", 2, &BTreeSet::new())
        .await
        .unwrap();
    assert_eq!((report.attached, report.created), (1, 0));

    f.repos
        .media
        .upsert_files(
            "disk",
            3,
            &[NewMediaFile {
                id: "other".into(),
                rel_path: "Films/Aliens (1986).mkv".into(),
                size: 3,
                mtime_ms: 3,
                audio_tags: None,
            }],
        )
        .await
        .unwrap();
    let calls = f.tmdb_calls();
    library
        .recognize_source("disk", 3, &BTreeSet::new())
        .await
        .unwrap();
    settle().await;
    // Aliens is unknown to the fake: searched, then failed for good.
    assert!(f.tmdb_calls() > calls);
    let job = f.job("Films/Aliens (1986).mkv").await;
    assert_eq!(
        (job.status, job.last_error.as_deref()),
        (JobStatus::Failed, Some("metadata_not_found"))
    );
    f.service.shutdown();
    let _ = executor.await;
}

#[tokio::test]
async fn a_locked_work_is_never_enriched() {
    let f = fixture().await;
    let item = f.item(ALIEN).await;
    f.repos.library.set_match_locked(&item, true).await.unwrap();
    let before = f.repos.library.work(&item).await.unwrap();
    f.service.run_due().await;
    assert_eq!(f.job(ALIEN).await.status, JobStatus::Done);
    assert_eq!(f.repos.library.work(&item).await.unwrap(), before);
    assert!(
        !f.tmdb
            .calls()
            .iter()
            .any(|c| c.starts_with("search_movies"))
    );
}

#[tokio::test]
async fn an_ambiguous_search_keeps_candidates_and_applies_nothing() {
    let f = fixture().await;
    let tmdb = MemoryMetadataProvider::default();
    for (id, year) in [(1, 1979), (2, 1979)] {
        let (mut summary, mut details) = alien();
        summary.id = id;
        summary.title = "Alien".into();
        summary.year = Some(year);
        details.id = id;
        tmdb.add_movie(summary, details);
    }
    let service = EnrichmentService::new(
        f.repos.library.clone(),
        f.repos.enrichment.clone(),
        Arc::new(tmdb),
        f.music.clone(),
        f.artwork.clone(),
        f.clock.clone(),
        f.events.clone(),
        f.settings.view(),
    );
    service.run_due().await;
    let item = f.item(ALIEN).await;
    assert_eq!(f.job(ALIEN).await.status, JobStatus::Done);
    let candidates = f.repos.library.candidates(&item).await.unwrap();
    assert_eq!(candidates.len(), 2);
    assert_eq!(candidates[0].provider, Provider::Tmdb);
    let movie = f.repos.library.work(&item).await.unwrap().unwrap();
    assert_eq!(movie.item.title, "Alien");
    assert!(matches!(movie.kind, WorkKind::Movie { tmdb_id: None, .. }));
}

#[tokio::test]
async fn an_invalid_key_parks_like_a_missing_one() {
    let f = fixture().await;
    f.tmdb.fail_with(MetadataError::InvalidKey);
    f.service.run_due().await;
    let job = f.job(ALIEN).await;
    assert!(job.is_parked());
    assert_eq!(job.last_error.as_deref(), Some("metadata_invalid_key"));
    // Woken by a resume (key saved), it runs again.
    f.tmdb.succeed();
    f.service.resume(Provider::Tmdb).await;
    f.service.run_due().await;
    assert_eq!(f.job(ALIEN).await.status, JobStatus::Done);
}

#[tokio::test]
async fn startup_recovers_jobs_left_running() {
    let f = fixture().await;
    // A crash after the claim: the job stays running.
    let claimed = f
        .repos
        .enrichment
        .claim_due(Provider::Tmdb, START_MS)
        .await
        .unwrap()
        .unwrap();
    f.service.run_due().await;
    let stuck = f
        .repos
        .enrichment
        .job(&claimed.media_item_id, Provider::Tmdb)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stuck.status, JobStatus::Running);

    f.service.start().await;
    f.service.run_due().await;
    let job = f
        .repos
        .enrichment
        .job(&claimed.media_item_id, Provider::Tmdb)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(job.status, JobStatus::Done);
}
