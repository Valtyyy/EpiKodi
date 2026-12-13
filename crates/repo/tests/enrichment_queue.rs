//! The enrichment queue survives a restart (#50): works and jobs written by a
//! first process, one of them interrupted mid-run, are picked up by the next
//! one from the database file.

use std::collections::BTreeSet;
use std::sync::Arc;

use om_core::testing::{
    ManualClock, MemoryArtworkStore, MemoryMetadataProvider, MemoryMusicMetadataProvider,
};
use om_core::{
    EnrichmentService, EventBus, JobStatus, LibraryService, MetadataError, MovieDetails,
    MovieSummary, NewMediaFile, NewSource, Provider, Repositories, Settings, SettingsView,
    SourceKind, WorkKind,
};

const START_MS: u64 = 1_797_120_000_000;

fn executor(
    repos: &Repositories,
    tmdb: Arc<MemoryMetadataProvider>,
    clock: Arc<ManualClock>,
) -> EnrichmentService {
    EnrichmentService::new(
        repos.library.clone(),
        repos.enrichment.clone(),
        tmdb,
        Arc::new(MemoryMusicMetadataProvider::default()),
        Arc::new(MemoryArtworkStore::default()),
        clock,
        EventBus::new(),
        SettingsView::fixed(Settings::default()),
    )
}

fn movie(id: u64, title: &str, year: i32) -> (MovieSummary, MovieDetails) {
    (
        MovieSummary {
            id,
            title: title.into(),
            original_title: title.into(),
            year: Some(year),
            overview: None,
            poster_url: None,
            popularity: 1.0,
        },
        MovieDetails {
            id,
            title: title.into(),
            original_title: title.into(),
            overview: Some("…".into()),
            release_date: None,
            year: Some(year),
            runtime_minutes: Some(100),
            genres: Vec::new(),
            poster_url: None,
            backdrop_url: None,
            vote_average: None,
            cast: Vec::new(),
        },
    )
}

#[tokio::test]
async fn jobs_and_their_back_off_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("open-mosaik.db");
    let clock = Arc::new(ManualClock::new(START_MS));

    let items = {
        let repos = om_repo::open(&path, clock.clone()).await.unwrap();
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
        let files: Vec<_> = ["Alien (1979).mkv", "Heat (1995).mkv", "Ran (1985).mkv"]
            .iter()
            .enumerate()
            .map(|(i, path)| NewMediaFile {
                id: format!("f{i}"),
                rel_path: (*path).into(),
                size: 1,
                mtime_ms: 1,
                audio_tags: None,
            })
            .collect();
        repos.media.upsert_files("disk", 1, &files).await.unwrap();
        // Offline and without a key: the works exist all the same.
        let library = LibraryService::new(
            repos.media.clone(),
            repos.library.clone(),
            clock.clone(),
            EventBus::new(),
        );
        let report = library
            .recognize_source("disk", 1, &BTreeSet::new())
            .await
            .unwrap();
        assert_eq!(report.created, 3);

        // The network is down: one job backs off.
        let down = Arc::new(MemoryMetadataProvider::default());
        down.fail_with(MetadataError::Unreachable("hors ligne".into()));
        executor(&repos, down, clock.clone()).run_due().await;
        // Then the process dies with a job claimed.
        repos
            .enrichment
            .claim_due(Provider::Tmdb, START_MS)
            .await
            .unwrap()
            .unwrap();
        let mut items = Vec::new();
        for file in repos.media.list_files("disk").await.unwrap() {
            items.push(file.media_item_id.unwrap());
        }
        items
    };

    let repos = om_repo::open(&path, clock.clone()).await.unwrap();
    let states = |repos: Repositories, items: Vec<String>| async move {
        let mut states = Vec::new();
        for item in items {
            let job = repos
                .enrichment
                .job(&item, Provider::Tmdb)
                .await
                .unwrap()
                .unwrap();
            states.push((job.status, job.attempts));
        }
        states
    };
    let mut before = states(repos.clone(), items.clone()).await;
    before.sort_by_key(|(status, attempts)| (*attempts, status.as_str()));
    assert_eq!(
        before,
        [
            (JobStatus::Pending, 0),
            (JobStatus::Running, 0),
            (JobStatus::Pending, 1)
        ]
    );

    let tmdb = Arc::new(MemoryMetadataProvider::default());
    for (id, title, year) in [
        (348, "Alien", 1979),
        (949, "Heat", 1995),
        (11645, "Ran", 1985),
    ] {
        let (summary, details) = movie(id, title, year);
        tmdb.add_movie(summary, details);
    }
    let service = executor(&repos, tmdb, clock.clone());
    service.start().await;
    service.run_due().await;
    for item in &items {
        let job = repos
            .enrichment
            .job(item, Provider::Tmdb)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(job.status, JobStatus::Done, "{item}");
        let work = repos.library.work(item).await.unwrap().unwrap();
        assert!(
            matches!(
                work.kind,
                WorkKind::Movie {
                    tmdb_id: Some(_),
                    ..
                }
            ),
            "{work:?}"
        );
    }
}
