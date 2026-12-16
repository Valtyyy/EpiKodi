mod artwork_scheme;
mod bootstrap;
mod commands;
mod ui_bridge;
#[cfg(target_os = "linux")]
mod video_surface;

use om_core::{EnrichmentService, PlaybackService, ScanService, SettingsService, SourceRegistry};
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

/// Smallest inner size the window can be resized to, in logical pixels.
const MIN_WINDOW_WIDTH: f64 = 960.0;
const MIN_WINDOW_HEIGHT: f64 = 540.0;

/// Longest the exit waits for the playback position to be stored.
const SHUTDOWN_FLUSH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    artwork_scheme::register(tauri::Builder::default())
        .setup(|app| {
            // Services first, window after: the window only appears once every
            // service is available in state.
            let data_dir = app.path().app_data_dir()?;
            let (services, video) = tauri::async_runtime::block_on(bootstrap::build_for_app(
                &data_dir,
                app.handle().clone(),
            ))
            .map_err(|e| e.message)?;
            bootstrap::register(app, services);
            tauri::async_runtime::spawn(
                app.state::<SourceRegistry>().inner().clone().run_monitor(),
            );
            // Startup and periodic scans (`library.scan_on_startup`, `scan_interval_min`).
            tauri::async_runtime::spawn(app.state::<ScanService>().inner().clone().run_periodic());
            // Enrichment queue: resumes the jobs of the previous run, then
            // follows scans, key changes and the network (§4).
            tauri::async_runtime::spawn(app.state::<EnrichmentService>().inner().clone().run());
            // The shared playback state follows the engine, before the window
            // can load anything.
            tauri::async_runtime::spawn(app.state::<PlaybackService>().inner().clone().run());

            let mut view = app.state::<SettingsService>().view();
            let window =
                WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                    .fullscreen(false)
                    .decorations(view.current().window_decorations)
                    .inner_size(1280.0, 720.0)
                    .min_inner_size(MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT)
                    // The video is drawn under the webview (ADR-0002 rule 7).
                    .transparent(true)
                    .build()?;
            if let Some(video) = video {
                show_video(
                    &window,
                    video,
                    app.state::<PlaybackService>().inner().clone(),
                );
            }

            // Hot-apply `interface.window_decorations`: no restart needed (C7).
            tauri::async_runtime::spawn(async move {
                let mut applied = view.current().window_decorations;
                loop {
                    let wanted = view.changed().await.window_decorations;
                    if wanted != applied {
                        match window.set_decorations(wanted) {
                            Ok(()) => applied = wanted,
                            Err(e) => eprintln!("cannot apply window decorations: {e}"),
                        }
                    }
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::clipboard::read_clipboard_text,
            commands::input::send_input,
            commands::library::album_detail,
            commands::library::list_albums,
            commands::library::list_artists,
            commands::library::list_episodes,
            commands::library::list_movies,
            commands::library::list_series,
            commands::library::series_detail,
            commands::ping::ping,
            commands::playback::get_playback_state,
            commands::playback::play,
            commands::playback::pause,
            commands::playback::resume,
            commands::playback::toggle_pause,
            commands::playback::stop,
            commands::playback::seek,
            commands::playback::set_volume,
            commands::settings::get_settings,
            commands::settings::update_settings,
            commands::settings::set_secret,
            commands::settings::clear_secret,
            commands::sources::get_source_health,
            commands::sources::rescan_source,
            commands::sources::list_sources,
            commands::sources::test_source,
            commands::sources::create_source,
            commands::sources::update_source,
            commands::sources::delete_source,
            commands::window::toggle_fullscreen,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                // No new job starts once the app quits; one cut short is
                // recovered at the next start.
                if let Some(enrichment) = app.try_state::<EnrichmentService>() {
                    enrichment.shutdown();
                }
                if let Some(playback) = app.try_state::<PlaybackService>() {
                    let playback = playback.inner().clone();
                    // Closing must not lose the position (§5.1): the exit
                    // waits for it to be stored, but a stuck database never
                    // keeps the app from quitting.
                    tauri::async_runtime::block_on(async move {
                        if tokio::time::timeout(SHUTDOWN_FLUSH_TIMEOUT, playback.shutdown())
                            .await
                            .is_err()
                        {
                            eprintln!("playback: position not stored before exit");
                        }
                    });
                }
            }
        });
}

fn show_video<R: tauri::Runtime>(
    window: &tauri::WebviewWindow<R>,
    video: bootstrap::Video,
    playback: PlaybackService,
) {
    let bootstrap::Video { output } = video;
    #[cfg(target_os = "linux")]
    video_surface::install(window, output);
    #[cfg(not(target_os = "linux"))]
    let _ = (window, output);

    // Development only, until the playback screen (#64) can start a work: the
    // load waits for the surface's render context in the engine. Through the
    // service, so the state follows this load (no work, no title).
    #[cfg(debug_assertions)]
    if let Ok(path) = std::env::var("OPEN_MOSAIK_DEV_PLAY") {
        tauri::async_runtime::spawn(async move {
            let mut states = playback.subscribe();
            let target = match om_core::PlayTarget::file(path) {
                Ok(target) => target,
                Err(e) => return eprintln!("OPEN_MOSAIK_DEV_PLAY : {e}"),
            };
            if let Err(e) = playback.play_file(target).await {
                return eprintln!("OPEN_MOSAIK_DEV_PLAY : {}", e.message);
            }
            if let Ok(state) = states
                .wait_for(|s| s.status == om_core::PlaybackStatus::Error)
                .await
                && let Some(error) = &state.error
            {
                eprintln!("OPEN_MOSAIK_DEV_PLAY : {}", error.message);
            }
        });
    }
    #[cfg(not(debug_assertions))]
    let _ = playback;
}
