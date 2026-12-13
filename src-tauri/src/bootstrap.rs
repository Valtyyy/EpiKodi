//! Composition root: the only file that knows both services and implementations.

use std::path::Path;
use std::sync::Arc;

use infra::{
    DefaultSourceProviderFactory, FileArtworkStore, KeyringSecretStore, LoftyTagReader,
    MusicBrainzProvider, OfflineMetadataProvider, ProcessEnvironment, SystemClock, TmdbProvider,
};
use om_core::{
    AppError, ArtworkStore, Clock, CredentialStore, EnrichmentService, Environment, EventBus,
    HealthPolicy, InputService, LibraryService, MetadataProvider, MusicMetadataProvider,
    PingService, PlaybackService, PlayerEngine, Repositories, ScanService, SecretStore,
    SettingWarning, SettingsService, SettingsView, SourceRegistry, SourceService, UiBridge,
};
use player_mpv::{MpvEngine, MpvOptions, VideoOutput};
use remote_api::LoopbackStreamGateway;
use tauri::Manager;
use tokio::sync::{Semaphore, watch};

use crate::ui_bridge::TauriUiBridge;

/// Sub-directory of the data directory holding the resized images.
const ARTWORK_DIR: &str = "artwork";

/// Every service of the application. Add new services here.
pub struct Services {
    pub artwork: Arc<dyn ArtworkStore>,
    pub enrichment: EnrichmentService,
    pub events: EventBus,
    pub input: InputService,
    pub library: LibraryService,
    pub ping: PingService,
    pub playback: PlaybackService,
    pub registry: SourceRegistry,
    pub scan: ScanService,
    pub settings: SettingsService,
    pub sources: SourceService,
}

/// The network side of enrichment: metadata providers and the image store.
/// Each receives the settings view (language, timeouts, contact, read hot).
pub struct Metadata {
    pub tmdb: Arc<dyn MetadataProvider>,
    pub music: Arc<dyn MusicMetadataProvider>,
    pub artwork: Arc<dyn ArtworkStore>,
}

/// The playback engine as `PlaybackService` gets it.
pub struct Player {
    /// `None` when libmpv could not start: playback commands then fail with
    /// `player_unavailable` (§9).
    pub engine: Option<Arc<dyn PlayerEngine>>,
    /// Whether the video surface draws the video; `false` for good without one.
    pub video_drawn: watch::Receiver<bool>,
}

impl Player {
    pub fn none() -> Self {
        Self {
            engine: None,
            video_drawn: watch::channel(false).1,
        }
    }
}

/// The right to draw the engine's video, for the window.
pub struct Video {
    pub output: VideoOutput,
}

/// `build` with the Tauri implementation of `UiBridge`, plus the libmpv engine, so
/// `lib.rs` never picks a port implementation itself (ADR-0003).
pub async fn build_for_app<R: tauri::Runtime>(
    data_dir: &Path,
    app: tauri::AppHandle<R>,
) -> Result<(Services, Option<Video>), AppError> {
    let ui: Arc<dyn UiBridge> = Arc::new(TauriUiBridge::new(app));
    let (player, video) = start_player();
    let services = build(data_dir, ui, player).await?;
    Ok((services, video))
}

/// §9: the app starts without playback rather than not at all.
fn start_player() -> (Player, Option<Video>) {
    let engine = match MpvEngine::start(MpvOptions::default()) {
        Ok(engine) => engine,
        Err(e) => {
            eprintln!("lecteur indisponible : {e}");
            return (Player::none(), None);
        }
    };
    let output = engine.video_output();
    let video_drawn = engine.video_drawn();
    let engine: Arc<dyn PlayerEngine> = Arc::new(engine);
    let video = output.map(|output| Video { output });
    let player = Player {
        engine: Some(engine),
        video_drawn,
    };
    (player, video)
}

/// Builds the service graph with the real port implementations.
///
/// §9: the app must start. If the database file cannot be opened, every
/// repository lives in a throw-away in-memory database and the user is warned
/// that changes will not be kept. Only a broken SQLite build, where even that
/// fails, stops the startup.
pub async fn build(
    data_dir: &Path,
    ui: Arc<dyn UiBridge>,
    player: Player,
) -> Result<Services, AppError> {
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let (repos, warnings) = match open_database(data_dir, clock.clone()).await {
        Ok(repos) => (repos, Vec::new()),
        Err(e) => {
            let warning = SettingWarning {
                key: "storage".into(),
                message: format!(
                    "Base de données inaccessible : {}. Les modifications ne seront pas conservées.",
                    e.message
                ),
            };
            (om_repo::open_in_memory(clock).await?, vec![warning])
        }
    };
    // One keyring, seen through its two ports (ADR-0010).
    let keyring = Arc::new(KeyringSecretStore::new());
    let env: Arc<dyn Environment> = Arc::new(ProcessEnvironment);
    // Next to the database, in the data directory and not the XDG cache: the
    // images must outlive a cache purge so the library stays usable offline.
    let artwork_root = data_dir.join(ARTWORK_DIR);
    let secrets: Arc<dyn SecretStore> = keyring.clone();
    let provider_env = env.clone();
    Ok(assemble(
        repos,
        env,
        keyring.clone(),
        keyring,
        ui,
        warnings,
        // §9: without an HTTP client the app still starts, with the images
        // already on disk, no new downloads and the enrichment jobs kept for
        // a later start.
        move |settings| Metadata {
            tmdb: match TmdbProvider::new(secrets, provider_env, settings.clone()) {
                Ok(tmdb) => Arc::new(tmdb),
                Err(e) => {
                    eprintln!("enrichissement TMDB indisponible : {e}");
                    Arc::new(OfflineMetadataProvider)
                }
            },
            music: match MusicBrainzProvider::new(settings.clone()) {
                Ok(music) => Arc::new(music),
                Err(e) => {
                    eprintln!("enrichissement MusicBrainz indisponible : {e}");
                    Arc::new(OfflineMetadataProvider)
                }
            },
            artwork: match FileArtworkStore::new(artwork_root.clone(), settings.clone()) {
                Ok(store) => Arc::new(store),
                Err(e) => {
                    eprintln!("téléchargement des images indisponible : {e}");
                    Arc::new(FileArtworkStore::offline(artwork_root, settings))
                }
            },
        },
        player,
    )
    .await)
}

async fn open_database(data_dir: &Path, clock: Arc<dyn Clock>) -> Result<Repositories, AppError> {
    std::fs::create_dir_all(data_dir)
        .map_err(|e| AppError::new("storage", format!("dossier de données inaccessible ({e})")))?;
    om_repo::open(&data_dir.join("open-mosaik.db"), clock).await
}

/// Wires services from already-built ports; tests call it with fakes.
/// The library repositories are opened here at startup and handed to their
/// services as those services are added (EPIC 05 onwards). `metadata`
/// receives the settings view because the providers and the store read the
/// network timeout, language and contact from it.
#[allow(clippy::too_many_arguments)]
async fn assemble(
    repos: Repositories,
    env: Arc<dyn Environment>,
    secrets: Arc<dyn SecretStore>,
    credentials: Arc<dyn CredentialStore>,
    ui: Arc<dyn UiBridge>,
    warnings: Vec<SettingWarning>,
    metadata: impl FnOnce(SettingsView) -> Metadata,
    player: Player,
) -> Services {
    let events = EventBus::new();
    let settings =
        SettingsService::load_with_warnings(repos.settings, env, secrets, warnings).await;
    let registry = SourceRegistry::new(
        settings.view(),
        events.clone(),
        ui.clone(),
        HealthPolicy::default(),
    );
    // Shared by every local walk and the audio tags: bounded by the scan
    // parallelism read at startup.
    let walk_permits = Arc::new(Semaphore::new(
        settings.view().current().scan_parallelism as usize,
    ));
    let sources = SourceService::new(
        repos.sources.clone(),
        credentials.clone(),
        registry.clone(),
        Arc::new(DefaultSourceProviderFactory::new(
            credentials,
            walk_permits.clone(),
        )),
        Arc::new(SystemClock),
        settings.view(),
    );
    sources.register_stored().await;
    let library = LibraryService::new(
        repos.media.clone(),
        repos.library.clone(),
        Arc::new(SystemClock),
        events.clone(),
    );
    // Share files reach mpv through the loopback gateway, never as `smb://`
    // (ADR-0004 §2). It binds 127.0.0.1 at the first share played: a failed
    // bind refuses that play with `smb_playback_unavailable`, not the startup.
    let playback = PlaybackService::new(
        player.engine,
        player.video_drawn,
        repos.media.clone(),
        repos.progress.clone(),
        repos.sources.clone(),
        registry.clone(),
        Some(Arc::new(LoopbackStreamGateway::new())),
        settings.view(),
        Arc::new(SystemClock),
        ui.clone(),
    );
    let scan = ScanService::new(
        registry.clone(),
        repos.sources,
        repos.media,
        settings.view(),
        Arc::new(SystemClock),
        Arc::new(LoftyTagReader::new(walk_permits)),
        library.clone(),
    );
    let Metadata {
        tmdb,
        music,
        artwork,
    } = metadata(settings.view());
    // Started by `lib.rs` once every service is managed (`run`).
    let enrichment = EnrichmentService::new(
        repos.library,
        repos.enrichment,
        tmdb,
        music,
        artwork.clone(),
        Arc::new(SystemClock),
        events.clone(),
        settings.view(),
    );
    Services {
        artwork,
        enrichment,
        input: InputService::new(ui),
        library,
        ping: PingService::new(Arc::new(SystemClock), events.clone()),
        playback,
        registry,
        scan,
        settings,
        sources,
        events,
    }
}

/// Puts every service in Tauri state. The destructuring has no `..` on purpose:
/// a new field in `Services` that is not managed here does not compile.
pub fn register<R: tauri::Runtime>(app: &impl Manager<R>, services: Services) {
    let Services {
        artwork,
        enrichment,
        events,
        input,
        library,
        ping,
        playback,
        registry,
        scan,
        settings,
        sources,
    } = services;

    app.manage(artwork);
    app.manage(enrichment);
    app.manage(events);
    app.manage(input);
    app.manage(library);
    app.manage(ping);
    app.manage(playback);
    app.manage(registry);
    app.manage(scan);
    app.manage(settings);
    app.manage(sources);
}

#[cfg(test)]
mod tests {
    use super::*;
    use om_core::testing::{
        ManualClock, MemoryArtworkStore, MemoryCredentialStore, MemoryEnvironment,
        MemoryMetadataProvider, MemoryMusicMetadataProvider, MemoryRepositories, MemorySecretStore,
        RecordingUiBridge,
    };

    fn fakes(_: SettingsView) -> Metadata {
        Metadata {
            tmdb: Arc::new(MemoryMetadataProvider::default()),
            music: Arc::new(MemoryMusicMetadataProvider::default()),
            artwork: Arc::new(MemoryArtworkStore::default()),
        }
    }
    use om_core::{SourceHealth, SourceKind};

    #[tokio::test]
    async fn every_service_is_managed_after_register() {
        let app = tauri::test::mock_app();
        let services = assemble(
            MemoryRepositories::new(Arc::new(ManualClock::new(0))).repositories(),
            Arc::new(MemoryEnvironment::default()),
            Arc::new(MemorySecretStore::default()),
            Arc::new(MemoryCredentialStore::default()),
            Arc::new(RecordingUiBridge::default()),
            Vec::new(),
            fakes,
            Player::none(),
        )
        .await;
        register(&app, services);

        // Extend this list for every service added to `Services`.
        assert!(
            app.try_state::<Arc<dyn ArtworkStore>>().is_some(),
            "ArtworkStore"
        );
        assert!(
            app.try_state::<EnrichmentService>().is_some(),
            "EnrichmentService"
        );
        assert!(app.try_state::<EventBus>().is_some(), "EventBus");
        assert!(app.try_state::<InputService>().is_some(), "InputService");
        assert!(
            app.try_state::<LibraryService>().is_some(),
            "LibraryService"
        );
        assert!(app.try_state::<PingService>().is_some(), "PingService");
        assert!(
            app.try_state::<PlaybackService>().is_some(),
            "PlaybackService"
        );
        assert!(app.try_state::<ScanService>().is_some(), "ScanService");
        assert!(
            app.try_state::<SettingsService>().is_some(),
            "SettingsService"
        );
        assert!(
            app.try_state::<SourceRegistry>().is_some(),
            "SourceRegistry"
        );
        assert!(app.try_state::<SourceService>().is_some(), "SourceService");
    }

    #[tokio::test]
    async fn stored_local_and_smb_sources_are_registered() {
        let repos = MemoryRepositories::new(Arc::new(ManualClock::new(0))).repositories();
        for (id, kind, location) in [
            ("films", SourceKind::Local, "/media/films"),
            ("nas", SourceKind::Smb, "smb://nas/Media"),
        ] {
            repos
                .sources
                .insert(om_core::NewSource {
                    id: id.into(),
                    kind,
                    name: id.into(),
                    location: location.into(),
                    credential_ref: None,
                })
                .await
                .unwrap();
        }
        let services = assemble(
            repos,
            Arc::new(MemoryEnvironment::default()),
            Arc::new(MemorySecretStore::default()),
            Arc::new(MemoryCredentialStore::default()),
            Arc::new(RecordingUiBridge::default()),
            Vec::new(),
            fakes,
            Player::none(),
        )
        .await;
        assert!(services.registry.provider("films").is_some());
        // Registered, not probed yet: the monitor is not running in this test.
        assert_eq!(services.registry.health("nas"), Some(SourceHealth::Online));
    }

    /// The command a scan's works are read back through: the same state the
    /// interface gets, with the scan's recognition and no network.
    #[tokio::test]
    async fn list_movies_command_reads_what_the_scan_recognized() {
        let dir = std::env::temp_dir().join(format!("om-movies-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Films")).unwrap();
        std::fs::write(dir.join("Films").join("Alien (1979).mkv"), b"x").unwrap();
        let repos = MemoryRepositories::new(Arc::new(ManualClock::new(0))).repositories();
        repos
            .sources
            .insert(om_core::NewSource {
                id: "films".into(),
                kind: SourceKind::Local,
                name: "Films".into(),
                location: dir.to_string_lossy().into_owned(),
                credential_ref: None,
            })
            .await
            .unwrap();
        let app = tauri::test::mock_app();
        let services = assemble(
            repos,
            Arc::new(MemoryEnvironment::default()),
            Arc::new(MemorySecretStore::default()),
            Arc::new(MemoryCredentialStore::default()),
            Arc::new(RecordingUiBridge::default()),
            Vec::new(),
            fakes,
            Player::none(),
        )
        .await;
        let scan = services.scan.clone();
        register(&app, services);
        scan.rescan("films").await.unwrap();
        std::fs::remove_dir_all(&dir).unwrap();

        let query = om_core::MovieQuery {
            sort: Default::default(),
            order: Default::default(),
            filter: Default::default(),
            limit: 10,
            offset: 0,
        };
        let page = crate::commands::library::list_movies(app.state(), query)
            .await
            .unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(
            (page.items[0].title.as_str(), page.items[0].year),
            ("Alien", Some(1979))
        );
    }

    /// The scan is wired to recognition, and recognition to the queue.
    #[tokio::test]
    async fn a_scanned_file_becomes_a_queued_work() {
        let dir = std::env::temp_dir().join(format!("om-library-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Films")).unwrap();
        std::fs::write(dir.join("Films").join("Alien (1979).mkv"), b"x").unwrap();
        let repos = MemoryRepositories::new(Arc::new(ManualClock::new(0))).repositories();
        repos
            .sources
            .insert(om_core::NewSource {
                id: "films".into(),
                kind: SourceKind::Local,
                name: "Films".into(),
                location: dir.to_string_lossy().into_owned(),
                credential_ref: None,
            })
            .await
            .unwrap();
        let services = assemble(
            repos.clone(),
            Arc::new(MemoryEnvironment::default()),
            Arc::new(MemorySecretStore::default()),
            Arc::new(MemoryCredentialStore::default()),
            Arc::new(RecordingUiBridge::default()),
            Vec::new(),
            fakes,
            Player::none(),
        )
        .await;
        let report = services.scan.rescan("films").await;
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(report.unwrap().recognized, 1);
        let file = &repos.media.list_files("films").await.unwrap()[0];
        let item = file.media_item_id.as_deref().unwrap();
        assert_eq!(
            repos.media.get_item(item).await.unwrap().unwrap().title,
            "Alien"
        );
        let job = repos
            .enrichment
            .job(item, om_core::Provider::Tmdb)
            .await
            .unwrap();
        assert!(job.is_some());
    }

    /// From a scanned local file to the engine, through the command, the
    /// registered local provider and the library: mpv gets the absolute path.
    #[tokio::test]
    async fn play_command_loads_the_absolute_path_of_a_scanned_file() {
        use om_core::testing::ScriptedPlayerEngine;
        use om_core::{PlayerCommand, PlayerEvent};

        let dir = std::env::temp_dir().join(format!("om-play-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Films")).unwrap();
        std::fs::write(dir.join("Films").join("Alien (1979).mkv"), b"x").unwrap();
        let repos = MemoryRepositories::new(Arc::new(ManualClock::new(0))).repositories();
        repos
            .sources
            .insert(om_core::NewSource {
                id: "films".into(),
                kind: SourceKind::Local,
                name: "Films".into(),
                location: dir.to_string_lossy().into_owned(),
                credential_ref: None,
            })
            .await
            .unwrap();
        let engine = Arc::new(ScriptedPlayerEngine::default());
        let app = tauri::test::mock_app();
        let services = assemble(
            repos.clone(),
            Arc::new(MemoryEnvironment::default()),
            Arc::new(MemorySecretStore::default()),
            Arc::new(MemoryCredentialStore::default()),
            Arc::new(RecordingUiBridge::default()),
            Vec::new(),
            fakes,
            Player {
                engine: Some(engine.clone()),
                video_drawn: tokio::sync::watch::channel(true).1,
            },
        )
        .await;
        services.scan.rescan("films").await.unwrap();
        tokio::spawn(services.playback.clone().run());
        register(&app, services);
        let item = repos.media.list_files("films").await.unwrap()[0]
            .media_item_id
            .clone()
            .unwrap();

        let played = crate::commands::playback::play(app.state(), item).await;
        let expected = dir
            .join("Films")
            .join("Alien (1979).mkv")
            .canonicalize()
            .unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        played.unwrap();
        let Some(PlayerCommand::Load { load, target, .. }) = engine.commands().pop() else {
            panic!("{:?}", engine.commands());
        };
        assert_eq!(target.to_mpv_arg(), expected.to_str().unwrap());

        engine.emit(PlayerEvent::FileLoaded(load));
        let mut states = app.state::<PlaybackService>().subscribe();
        let state = states.wait_for(|s| s.is_open()).await.unwrap().clone();
        assert_eq!(state.title.as_deref(), Some("Alien"));
        let snapshot = crate::commands::playback::get_playback_state(app.state())
            .await
            .unwrap();
        assert!(snapshot.video_active);
    }
}

#[cfg(test)]
mod fallback_tests {
    use super::*;
    use om_core::testing::RecordingUiBridge;

    #[tokio::test]
    async fn unopenable_database_falls_back_with_a_storage_warning() {
        // A regular file where the data directory should be: creation fails.
        let blocker = std::env::temp_dir().join(format!("om-blocker-{}", std::process::id()));
        std::fs::write(&blocker, b"x").unwrap();
        let services = build(
            &blocker.join("sub"),
            Arc::new(RecordingUiBridge::default()),
            Player::none(),
        )
        .await
        .unwrap();
        let snapshot = services.settings.snapshot().await;
        std::fs::remove_file(&blocker).unwrap();
        let w = snapshot
            .warnings
            .iter()
            .find(|w| w.key == "storage")
            .unwrap();
        assert!(
            w.message
                .contains("Les modifications ne seront pas conservées")
        );
    }
}

#[cfg(test)]
mod artwork_tests {
    use super::*;
    use om_core::ArtworkKind;
    use om_core::testing::RecordingUiBridge;

    /// A 1x1 red PNG.
    const PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8,
        0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92, 0xef, 0x00, 0x00, 0x00,
        0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    #[tokio::test]
    async fn real_store_keeps_images_in_the_data_directory() {
        let dir = std::env::temp_dir().join(format!("om-artwork-{}", std::process::id()));
        let services = build(&dir, Arc::new(RecordingUiBridge::default()), Player::none())
            .await
            .unwrap();
        let stored = services
            .artwork
            .store_bytes(ArtworkKind::Poster, PNG.to_vec())
            .await
            .unwrap();
        let on_disk = dir.join("artwork").join(format!("{}.jpg", stored.id));
        let found = on_disk.is_file();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(found, "{}", on_disk.display());
    }
}
