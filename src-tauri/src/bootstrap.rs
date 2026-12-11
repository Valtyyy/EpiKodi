//! Composition root: the only file that knows both services and implementations.

use std::path::Path;
use std::sync::Arc;

use infra::{
    KeyringSecretStore, LocalFolderProvider, LoftyTagReader, ProcessEnvironment, SystemClock,
};
use om_core::{
    AppError, Clock, Environment, EventBus, HealthPolicy, InputService, PingService, Repositories,
    ScanService, SecretStore, SettingWarning, SettingsService, SourceKind, SourceRegistry,
    SourceRepository, UiBridge,
};
use tauri::Manager;
use tokio::sync::Semaphore;

use crate::ui_bridge::TauriUiBridge;

/// Every service of the application. Add new services here.
pub struct Services {
    pub events: EventBus,
    pub input: InputService,
    pub ping: PingService,
    pub scan: ScanService,
    pub settings: SettingsService,
    pub sources: SourceRegistry,
}

/// `build` with the Tauri implementation of `UiBridge`, so `lib.rs` never picks a port
/// implementation itself (ADR-0003).
pub async fn build_for_app<R: tauri::Runtime>(
    data_dir: &Path,
    app: tauri::AppHandle<R>,
) -> Result<Services, AppError> {
    build(data_dir, Arc::new(TauriUiBridge::new(app))).await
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
    Ok(assemble(
        repos,
        Arc::new(ProcessEnvironment),
        Arc::new(KeyringSecretStore::new()),
        ui,
        warnings,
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
/// services as those services are added (EPIC 05 onwards).
async fn assemble(
    repos: Repositories,
    env: Arc<dyn Environment>,
    secrets: Arc<dyn SecretStore>,
    ui: Arc<dyn UiBridge>,
    warnings: Vec<SettingWarning>,
) -> Services {
    let events = EventBus::new();
    let settings =
        SettingsService::load_with_warnings(repos.settings, env, secrets, warnings).await;
    let sources = SourceRegistry::new(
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
    register_local_sources(&sources, repos.sources.as_ref(), &walk_permits).await;
    let scan = ScanService::new(
        sources.clone(),
        repos.sources,
        repos.media,
        settings.view(),
        Arc::new(SystemClock),
        Arc::new(LoftyTagReader::new(walk_permits)),
    );
    Services {
        input: InputService::new(ui),
        ping: PingService::new(Arc::new(SystemClock), events.clone()),
        scan,
        settings,
        sources,
        events,
    }
}

/// Registers a provider for every stored local folder. SMB (#39) and
/// extension sources register theirs when those providers exist. An
/// unreadable source table leaves the registry empty: the app still starts.
async fn register_local_sources(
    registry: &SourceRegistry,
    repo: &dyn SourceRepository,
    walk_permits: &Arc<Semaphore>,
) {
    match repo.list().await {
        Ok(stored) => {
            for source in stored.into_iter().filter(|s| s.kind == SourceKind::Local) {
                let provider = LocalFolderProvider::new(source.location, Arc::clone(walk_permits));
                registry.register(source.id, Arc::new(provider));
            }
        }
        Err(e) => eprintln!("cannot load sources: {}", e.message),
    }
}

/// Puts every service in Tauri state. The destructuring has no `..` on purpose:
/// a new field in `Services` that is not managed here does not compile.
pub fn register<R: tauri::Runtime>(app: &impl Manager<R>, services: Services) {
    let Services {
        events,
        input,
        ping,
        scan,
        settings,
        sources,
    } = services;

    app.manage(events);
    app.manage(input);
    app.manage(ping);
    app.manage(scan);
    app.manage(settings);
    app.manage(sources);
}

#[cfg(test)]
mod tests {
    use super::*;
    use om_core::testing::{
        ManualClock, MemoryEnvironment, MemoryRepositories, MemorySecretStore, RecordingUiBridge,
    };

    #[tokio::test]
    async fn every_service_is_managed_after_register() {
        let app = tauri::test::mock_app();
        let services = assemble(
            MemoryRepositories::new(Arc::new(ManualClock::new(0))).repositories(),
            Arc::new(MemoryEnvironment::default()),
            Arc::new(MemorySecretStore::default()),
            Arc::new(RecordingUiBridge::default()),
            Vec::new(),
        )
        .await;
        register(&app, services);

        // Extend this list for every service added to `Services`.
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
    }

    #[tokio::test]
    async fn stored_local_sources_are_registered() {
        let repos = MemoryRepositories::new(Arc::new(ManualClock::new(0))).repositories();
        repos
            .sources
            .insert(om_core::NewSource {
                id: "films".into(),
                kind: SourceKind::Local,
                name: "Films".into(),
                location: "/media/films".into(),
                credential_ref: None,
            })
            .await
            .unwrap();
        let services = assemble(
            repos,
            Arc::new(MemoryEnvironment::default()),
            Arc::new(MemorySecretStore::default()),
            Arc::new(RecordingUiBridge::default()),
            Vec::new(),
        )
        .await;
        assert!(services.sources.provider("films").is_some());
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
