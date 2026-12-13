mod artwork_scheme;
mod bootstrap;
mod commands;
mod ui_bridge;
#[cfg(target_os = "linux")]
mod video_surface;

use om_core::{EnrichmentService, ScanService, SettingsService, SourceRegistry};
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

/// Smallest inner size the window can be resized to, in logical pixels.
const MIN_WINDOW_WIDTH: f64 = 960.0;
const MIN_WINDOW_HEIGHT: f64 = 540.0;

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
                show_video(&window, video);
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
            commands::input::send_input,
            commands::library::album_detail,
            commands::library::list_albums,
            commands::library::list_artists,
            commands::library::list_episodes,
            commands::library::list_movies,
            commands::library::list_series,
            commands::library::series_detail,
            commands::ping::ping,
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
            // No new job starts once the app quits; one cut short is
            // recovered at the next start.
            if let tauri::RunEvent::Exit = event
                && let Some(enrichment) = app.try_state::<EnrichmentService>()
            {
                enrichment.shutdown();
            }
        });
}

fn show_video<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>, video: bootstrap::Video) {
    let bootstrap::Video { engine, output } = video;
    // Tauri state keeps the engine alive for the whole run: dropping its last
    // reference stops the `mpv` thread. `PlaybackService` (#58) will take it from here.
    window.manage(engine.clone());
    #[cfg(target_os = "linux")]
    video_surface::install(window, output);
    #[cfg(not(target_os = "linux"))]
    let _ = output;

    // Development only, until `PlaybackService` (#58) and the playback screen
    // (#64): the load waits for the surface's render context in the engine.
    #[cfg(debug_assertions)]
    if let Ok(path) = std::env::var("OPEN_MOSAIK_DEV_PLAY") {
        let mut events = engine.subscribe();
        tauri::async_runtime::spawn(async move {
            while let Ok(event) = events.recv().await {
                if let om_core::PlayerEvent::Error(message) = event {
                    eprintln!("OPEN_MOSAIK_DEV_PLAY : {message}");
                }
            }
        });
        tauri::async_runtime::spawn(async move {
            let command =
                om_core::PlayTarget::file(path).map(|target| om_core::PlayerCommand::Load {
                    target,
                    start_s: None,
                });
            let result = match command {
                Ok(command) => engine.send(command).await,
                Err(e) => Err(e),
            };
            if let Err(e) = result {
                eprintln!("OPEN_MOSAIK_DEV_PLAY : {e}");
            }
        });
    }
}
