mod bootstrap;
mod commands;
mod ui_bridge;

use om_core::{ScanService, SettingsService, SourceRegistry};
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

/// Smallest inner size the window can be resized to, in logical pixels.
const MIN_WINDOW_WIDTH: f64 = 960.0;
const MIN_WINDOW_HEIGHT: f64 = 540.0;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            // Services first, window after: the window only appears once every
            // service is available in state.
            let data_dir = app.path().app_data_dir()?;
            let services = tauri::async_runtime::block_on(bootstrap::build_for_app(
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

            let mut view = app.state::<SettingsService>().view();
            let window =
                WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                    .fullscreen(false)
                    .decorations(view.current().window_decorations)
                    .inner_size(1280.0, 720.0)
                    .min_inner_size(MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT)
                    .build()?;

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
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
