//! Composition root: the only file that knows both services and implementations.

use std::path::Path;
use std::sync::Arc;

use infra::{
    DefaultSourceProviderFactory, FileArtworkStore, KeyringSecretStore, LoftyTagReader,
    ProcessEnvironment, SystemClock,
};
use om_core::{
    AppError, ArtworkStore, Clock, CredentialStore, Environment, EventBus, HealthPolicy,
    InputService, PingService, PlayerEngine, Repositories, ScanService, SecretStore,
    SettingWarning, SettingsService, SettingsView, SourceRegistry, SourceService, UiBridge,
};
use player_mpv::{MpvEngine, MpvOptions, VideoOutput};
use tauri::Manager;
use tokio::sync::Semaphore;

use crate::ui_bridge::TauriUiBridge;

/// Sub-directory of the data directory holding the resized images.
const ARTWORK_DIR: &str = "artwork";

/// Every service of the application. Add new services here.
pub struct Services {
    pub artwork: Arc<dyn ArtworkStore>,
    pub events: EventBus,
    pub input: InputService,
    pub ping: PingService,
    pub registry: SourceRegistry,
    pub scan: ScanService,
    pub settings: SettingsService,
    pub sources: SourceService,
}

/// The playback engine and the right to draw its video, for the window.
pub struct Video {
    pub engine: Arc<dyn PlayerEngine>,
    pub output: VideoOutput,
}

/// `build` with the Tauri implementation of `UiBridge`, plus the libmpv engine, so
/// `lib.rs` never picks a port implementation itself (ADR-0003).
pub async fn build_for_app<R: tauri::Runtime>(
    data_dir: &Path,
    app: tauri::AppHandle<R>,
) -> Result<(Services, Option<Video>), AppError> {
    let ui: Arc<dyn UiBridge> = Arc::new(TauriUiBridge::new(app));
    let services = build(data_dir, ui.clone()).await?;
    Ok((services, start_player(ui)))
}

/// §9: the app starts without playback rather than not at all.
fn start_player(ui: Arc<dyn UiBridge>) -> Option<Video> {
    let engine = match MpvEngine::start(MpvOptions::default()) {
        Ok(engine) => engine,
        Err(e) => {
            eprintln!("lecteur indisponible : {e}");
            return None;
        }
    };
    let output = engine.video_output()?;
    let video_drawn = engine.video_drawn();
    let engine: Arc<dyn PlayerEngine> = Arc::new(engine);
    tauri::async_runtime::spawn(om_core::report_playback_activity(
        engine.subscribe(),
        video_drawn,
        ui,
    ));
    Some(Video { engine, output })
}

/// Builds the service graph with the real port implementations.
///
/// §9: the app must start. If the database file cannot be opened, every
/// repository lives in a throw-away in-memory database and the user is warned
/// that changes will not be kept. Only a broken SQLite build, where even that
/// fails, stops the startup.
pub async fn build(data_dir: &Path, ui: Arc<dyn UiBridge>) -> Result<Services, AppError> {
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
    // Next to the database, in the data directory and not the XDG cache: the
    // images must outlive a cache purge so the library stays usable offline.
    let artwork_root = data_dir.join(ARTWORK_DIR);
    Ok(assemble(
        repos,
        Arc::new(ProcessEnvironment),
        keyring.clone(),
        keyring,
        ui,
        warnings,
        // §9: without an HTTP client the app still starts, with the images
        // already on disk and no new downloads.
        move |settings| match FileArtworkStore::new(artwork_root.clone(), settings.clone()) {
            Ok(store) => Arc::new(store),
            Err(e) => {
                eprintln!("téléchargement des images indisponible : {e}");
                Arc::new(FileArtworkStore::offline(artwork_root, settings))
            }
        },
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
/// services as those services are added (EPIC 05 onwards). `artwork` receives
/// the settings view because the store reads the network timeout from it.
async fn assemble(
    repos: Repositories,
    env: Arc<dyn Environment>,
    secrets: Arc<dyn SecretStore>,
    credentials: Arc<dyn CredentialStore>,
    ui: Arc<dyn UiBridge>,
    warnings: Vec<SettingWarning>,
    artwork: impl FnOnce(SettingsView) -> Arc<dyn ArtworkStore>,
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
    let scan = ScanService::new(
        registry.clone(),
        repos.sources,
        repos.media,
        settings.view(),
        Arc::new(SystemClock),
        Arc::new(LoftyTagReader::new(walk_permits)),
    );
    let artwork = artwork(settings.view());
    Services {
        artwork,
        input: InputService::new(ui),
        ping: PingService::new(Arc::new(SystemClock), events.clone()),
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
        events,
        input,
        ping,
        registry,
        scan,
        settings,
        sources,
    } = services;

    app.manage(artwork);
    app.manage(events);
    app.manage(input);
    app.manage(ping);
    app.manage(registry);
    app.manage(scan);
    app.manage(settings);
    app.manage(sources);
}

#[cfg(test)]
mod tests {
    use super::*;
    use om_core::testing::MemoryArtworkStore;
    use om_core::testing::{
        ManualClock, MemoryCredentialStore, MemoryEnvironment, MemoryRepositories,
        MemorySecretStore, RecordingUiBridge,
    };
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
            |_| Arc::new(MemoryArtworkStore::default()),
        )
        .await;
        register(&app, services);

        // Extend this list for every service added to `Services`.
        assert!(
            app.try_state::<Arc<dyn ArtworkStore>>().is_some(),
            "ArtworkStore"
        );
        assert!(app.try_state::<EventBus>().is_some(), "EventBus");
        assert!(app.try_state::<InputService>().is_some(), "InputService");
        assert!(app.try_state::<PingService>().is_some(), "PingService");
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
            |_| Arc::new(MemoryArtworkStore::default()),
        )
        .await;
        assert!(services.registry.provider("films").is_some());
        // Registered, not probed yet: the monitor is not running in this test.
        assert_eq!(services.registry.health("nas"), Some(SourceHealth::Online));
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
        let services = build(&blocker.join("sub"), Arc::new(RecordingUiBridge::default()))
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
        let services = build(&dir, Arc::new(RecordingUiBridge::default()))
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
