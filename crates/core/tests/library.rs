//! Scan then recognition: scanned files become works in the library, offline
//! and without any key, with no duplicate on rescan (#50).

use std::sync::Arc;

use om_core::testing::{
    ManualClock, MemoryRepositories, MemorySourceProvider, MemoryTagReader, RecordingUiBridge,
};
use om_core::{
    AppEvent, AudioTags, DEFAULT_REVIEW_THRESHOLD, EventBus, HealthPolicy, JobStatus,
    LibraryService, MediaFile, MediaKind, MovieFilter, MovieQuery, MovieSort, NewSource, Provider,
    Repositories, ScanService, SeriesQuery, Settings, SettingsView, SourceKind, SourceRegistry,
    Work, WorkKind,
};

// 2026-12-13, so that the current year is known to recognition.
const START_MS: u64 = 1_797_120_000_000;

struct Fixture {
    scan: ScanService,
    library: LibraryService,
    repos: Repositories,
    disk: Arc<MemorySourceProvider>,
    tags: Arc<MemoryTagReader>,
    events: EventBus,
}

async fn fixture() -> Fixture {
    let clock = Arc::new(ManualClock::new(START_MS));
    let repos = MemoryRepositories::new(clock.clone()).repositories();
    repos
        .sources
        .insert(NewSource {
            id: "disk".into(),
            kind: SourceKind::Local,
            name: "Disque".into(),
            location: "/srv/media".into(),
            credential_ref: None,
        })
        .await
        .unwrap();
    let events = EventBus::new();
    let registry = SourceRegistry::new(
        SettingsView::fixed(Settings::default()),
        events.clone(),
        Arc::new(RecordingUiBridge::default()),
        HealthPolicy::default(),
    );
    let disk = Arc::new(MemorySourceProvider::default());
    registry.register("disk", disk.clone());
    let tags = Arc::new(MemoryTagReader::default());
    let library = LibraryService::new(
        repos.media.clone(),
        repos.library.clone(),
        clock.clone(),
        events.clone(),
    );
    let scan = ScanService::new(
        registry,
        repos.sources.clone(),
        repos.media.clone(),
        SettingsView::fixed(Settings::default()),
        clock,
        tags.clone(),
        library.clone(),
    );
    Fixture {
        scan,
        library,
        repos,
        disk,
        tags,
        events,
    }
}

impl Fixture {
    async fn file(&self, rel_path: &str) -> MediaFile {
        self.repos
            .media
            .list_files("disk")
            .await
            .unwrap()
            .into_iter()
            .find(|f| f.rel_path == rel_path)
            .unwrap_or_else(|| panic!("no file {rel_path}"))
    }

    async fn work(&self, rel_path: &str) -> Work {
        let file = self.file(rel_path).await;
        let id = file
            .media_item_id
            .unwrap_or_else(|| panic!("{rel_path} has no work"));
        self.repos.library.work(&id).await.unwrap().unwrap()
    }
}

const ALIEN: &str = "Films/Alien (1979).mkv";
const PILOT: &str = "Séries/Lost/Lost.S01E01.Pilot.mkv";
const SECOND: &str = "Séries/Lost/Lost.S01E02.mkv";
const TRACK: &str = "Musique/Daft Punk/Discovery/03 - Digital Love.flac";

fn put_library(disk: &MemorySourceProvider, tags: &MemoryTagReader) {
    disk.put(ALIEN, b"alien", 1);
    disk.put("Films/Alien (1979).nfo", b"<movie/>", 1);
    disk.put("Films/folder.jpg", b"jpg", 1);
    disk.put(PILOT, b"pilot", 1);
    disk.put(SECOND, b"second", 1);
    disk.put(TRACK, b"flac", 1);
    tags.set(
        TRACK,
        AudioTags {
            title: Some("Digital Love".into()),
            artist: Some("Daft Punk".into()),
            album: Some("Discovery".into()),
            track: Some(3),
            disc: Some(1),
            duration_ms: Some(301_000),
            ..AudioTags::default()
        },
    );
}

#[tokio::test(start_paused = true)]
async fn a_scan_creates_movies_episodes_and_tracks_offline() {
    let f = fixture().await;
    let mut events = f.events.subscribe();
    put_library(&f.disk, &f.tags);
    let report = f.scan.rescan("disk").await.unwrap();
    assert_eq!(report.added, 6);
    assert_eq!(report.recognized, 4);

    let alien = f.work(ALIEN).await;
    assert_eq!(
        (alien.item.kind, alien.item.title.as_str()),
        (MediaKind::Movie, "Alien")
    );
    assert!(matches!(
        alien.kind,
        WorkKind::Movie {
            year: Some(1979),
            ..
        }
    ));
    assert_eq!(alien.item.match_confidence, Some(0.9));
    assert!(!alien.item.needs_review(DEFAULT_REVIEW_THRESHOLD));

    let pilot = f.work(PILOT).await;
    let second = f.work(SECOND).await;
    let (
        WorkKind::Episode {
            series,
            season,
            number: 1,
            ..
        },
        WorkKind::Episode {
            series: series2,
            season: season2,
            number: 2,
            ..
        },
    ) = (&pilot.kind, &second.kind)
    else {
        panic!("{pilot:?} {second:?}");
    };
    assert_eq!(series.title, "Lost");
    assert_eq!(season.number, 1);
    assert_eq!((series, season), (series2, season2));
    assert_eq!(pilot.item.title, "Pilot");
    assert_eq!(second.item.title, "Épisode 2");

    let track = f.work(TRACK).await;
    let WorkKind::Track {
        artist: Some(artist),
        album: Some(album),
        disc: Some(1),
        number: Some(3),
    } = &track.kind
    else {
        panic!("{track:?}");
    };
    assert_eq!(track.item.title, "Digital Love");
    assert_eq!(track.item.duration_ms, Some(301_000));
    assert_eq!(artist.name, "Daft Punk");
    assert_eq!(album.title, "Discovery");
    assert_eq!(
        album.artist.as_ref().map(|a| a.name.as_str()),
        Some("Daft Punk")
    );

    // Neither audio nor video: kept as files, no work.
    assert_eq!(f.file("Films/Alien (1979).nfo").await.media_item_id, None);
    assert_eq!(f.file("Films/folder.jpg").await.media_item_id, None);

    // Each new work waits in the queue for its provider.
    let job = |id: String, provider| {
        let repos = f.repos.clone();
        async move { repos.enrichment.job(&id, provider).await.unwrap().unwrap() }
    };
    assert_eq!(
        job(alien.item.id.clone(), Provider::Tmdb).await.status,
        JobStatus::Pending
    );
    assert_eq!(
        job(pilot.item.id.clone(), Provider::Tmdb).await.status,
        JobStatus::Pending
    );
    assert_eq!(
        job(track.item.id.clone(), Provider::MusicBrainz)
            .await
            .status,
        JobStatus::Pending
    );
    assert_eq!(
        events.try_recv().unwrap(),
        AppEvent::LibraryChanged {
            source_id: "disk".into()
        }
    );
}

#[tokio::test(start_paused = true)]
async fn a_rescan_creates_no_duplicate() {
    let f = fixture().await;
    put_library(&f.disk, &f.tags);
    f.scan.rescan("disk").await.unwrap();
    let alien = f.work(ALIEN).await;
    let pilot = f.work(PILOT).await;

    let mut events = f.events.subscribe();
    let again = f.scan.rescan("disk").await.unwrap();
    assert_eq!(again.recognized, 0);
    assert_eq!(f.work(ALIEN).await, alien);
    assert!(events.try_recv().is_err(), "nothing new to enrich");

    // Another copy of a known movie, and a new episode of a known series,
    // join the existing rows.
    f.disk.put("Films 4K/Alien.1979.2160p.mkv", b"alien 4k", 1);
    f.disk.put("Séries/Lost/lost.s01e03.mkv", b"third", 1);
    let report = f.scan.rescan("disk").await.unwrap();
    assert_eq!(report.recognized, 2);
    assert_eq!(
        f.work("Films 4K/Alien.1979.2160p.mkv").await.item.id,
        alien.item.id
    );
    let third = f.work("Séries/Lost/lost.s01e03.mkv").await;
    let (
        WorkKind::Episode {
            series: a,
            season: s,
            ..
        },
        WorkKind::Episode {
            series: b,
            season: t,
            number: 3,
            ..
        },
    ) = (&pilot.kind, &third.kind)
    else {
        panic!("{third:?}");
    };
    assert_eq!((&a.id, &s.id), (&b.id, &t.id));
}

#[tokio::test(start_paused = true)]
async fn a_low_confidence_match_is_flagged_for_review() {
    let f = fixture().await;
    f.disk.put("Films/Blade.Runner.2049.1080p.mkv", b"x", 1);
    f.scan.rescan("disk").await.unwrap();
    let work = f.work("Films/Blade.Runner.2049.1080p.mkv").await;
    assert_eq!(work.item.title, "Blade Runner 2049");
    assert!(work.item.needs_review(DEFAULT_REVIEW_THRESHOLD));
    // Still enriched: the provider may well find it.
    let job = f
        .repos
        .enrichment
        .job(&work.item.id, Provider::Tmdb)
        .await
        .unwrap();
    assert!(job.is_some());
}

#[tokio::test(start_paused = true)]
async fn scanned_movies_are_browsable_from_the_database_alone() {
    let f = fixture().await;
    f.disk.put(ALIEN, b"alien", 1);
    f.disk.put("Films/Blade.Runner.2049.1080p.mkv", b"x", 1);
    put_library(&f.disk, &f.tags);
    f.scan.rescan("disk").await.unwrap();
    // The source goes away: browsing never asks it (C6).
    f.disk.set_unreachable(true);

    let query = MovieQuery {
        sort: MovieSort::Title,
        order: Default::default(),
        filter: MovieFilter::All,
        limit: 50,
        offset: 0,
    };
    let page = f.library.list_movies(query).await.unwrap();
    let titles: Vec<_> = page
        .items
        .iter()
        .map(|m| (m.title.as_str(), m.year))
        .collect();
    assert_eq!(titles, [("Alien", Some(1979)), ("Blade Runner 2049", None)]);
    assert_eq!(page.total, 2);
    assert_eq!(
        page.items
            .iter()
            .map(|m| m.needs_review)
            .collect::<Vec<_>>(),
        [false, true]
    );
    assert!(page.items.iter().all(|m| m.poster.is_none()));

    let flagged = f
        .library
        .list_movies(MovieQuery {
            filter: MovieFilter::NeedsReview,
            ..query
        })
        .await
        .unwrap();
    assert_eq!(flagged.total, 1);
    assert_eq!(flagged.items[0].title, "Blade Runner 2049");

    // The page size is bounded whatever the caller asks for.
    let huge = f
        .library
        .list_movies(MovieQuery {
            limit: u32::MAX,
            ..query
        })
        .await
        .unwrap();
    assert_eq!(huge.items.len(), 2);
    let none = f
        .library
        .list_movies(MovieQuery { limit: 0, ..query })
        .await
        .unwrap();
    assert_eq!(none.items.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn series_service_clamps_pages_and_reports_unknown_ids() {
    let f = fixture().await;
    let query = SeriesQuery {
        sort: Default::default(),
        order: Default::default(),
        limit: u32::MAX,
        offset: 0,
    };
    let page = f.library.list_series(query).await.unwrap();
    assert_eq!(page.total, 0);
    assert_eq!(
        f.library.series_detail("nope").await.unwrap_err().code,
        "not_found"
    );
    assert_eq!(
        f.library.list_episodes("nope").await.unwrap_err().code,
        "not_found"
    );
}

#[tokio::test(start_paused = true)]
async fn music_service_clamps_pages_and_reports_unknown_albums() {
    let f = fixture().await;
    let artists = f
        .library
        .list_artists(om_core::ArtistQuery {
            order: Default::default(),
            limit: u32::MAX,
            offset: 0,
        })
        .await
        .unwrap();
    assert_eq!(artists.total, 0);
    let albums = f
        .library
        .list_albums(om_core::AlbumQuery {
            artist_id: None,
            sort: Default::default(),
            order: Default::default(),
            limit: 0,
            offset: 0,
        })
        .await
        .unwrap();
    assert_eq!(albums.total, 0);
    assert_eq!(
        f.library.album_detail("nope").await.unwrap_err().code,
        "not_found"
    );
}

#[tokio::test(start_paused = true)]
async fn a_locked_work_is_never_touched_by_a_rescan() {
    let f = fixture().await;
    f.disk.put(ALIEN, b"alien", 1);
    f.scan.rescan("disk").await.unwrap();
    let alien = f.work(ALIEN).await;
    f.repos
        .library
        .set_match_locked(&alien.item.id, true)
        .await
        .unwrap();
    let locked = f.work(ALIEN).await;

    // Modified files are recognized again: a locked one keeps its work as is.
    f.disk.put(ALIEN, b"alien, director's cut", 2);
    let report = f.scan.rescan("disk").await.unwrap();
    assert_eq!(report.modified, 1);
    assert_eq!(report.recognized, 0);
    assert_eq!(f.work(ALIEN).await, locked);
}

#[tokio::test(start_paused = true)]
async fn a_retagged_file_moves_to_its_new_work() {
    let f = fixture().await;
    f.disk.put(TRACK, b"flac", 1);
    f.scan.rescan("disk").await.unwrap();
    let before = f.work(TRACK).await;
    assert_eq!(before.item.title, "Digital Love");

    f.disk.put(TRACK, b"flac, retagged", 2);
    f.tags.set(
        TRACK,
        AudioTags {
            title: Some("Something About Us".into()),
            ..AudioTags::default()
        },
    );
    f.scan.rescan("disk").await.unwrap();
    let after = f.work(TRACK).await;
    assert_eq!(after.item.title, "Something About Us");
    assert_ne!(after.item.id, before.item.id);
}

#[tokio::test(start_paused = true)]
async fn a_failed_recognition_does_not_fail_the_scan_and_is_retried() {
    let f = fixture().await;
    f.disk.put(ALIEN, b"alien", 1);
    let memory = MemoryRepositories::new(Arc::new(ManualClock::new(START_MS)));
    // Recognition reads through a repository that cannot write.
    memory.set_fail_writes(true);
    let failing = LibraryService::new(
        f.repos.media.clone(),
        memory.repositories().library,
        Arc::new(ManualClock::new(START_MS)),
        EventBus::new(),
    );
    let registry = SourceRegistry::new(
        SettingsView::fixed(Settings::default()),
        EventBus::new(),
        Arc::new(RecordingUiBridge::default()),
        HealthPolicy::default(),
    );
    registry.register("disk", f.disk.clone());
    let scan = ScanService::new(
        registry,
        f.repos.sources.clone(),
        f.repos.media.clone(),
        SettingsView::fixed(Settings::default()),
        Arc::new(ManualClock::new(START_MS)),
        f.tags.clone(),
        failing,
    );
    let report = scan.rescan("disk").await.unwrap();
    assert_eq!((report.added, report.recognized), (1, 0));
    assert_eq!(f.file(ALIEN).await.media_item_id, None);

    // The next scan picks the file up: it still has no work.
    assert_eq!(f.scan.rescan("disk").await.unwrap().recognized, 1);
    assert!(f.file(ALIEN).await.media_item_id.is_some());
}
