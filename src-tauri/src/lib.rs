mod commands;
mod config;
mod device;
mod key_names;
mod local_server;
mod monitor;
mod store;
mod sync;
mod tray;

use local_server::LocalServer;
use monitor::InputMonitor;
use store::KeyCountStore;
use sync::CloudSync;
use tray::TrayController;

use std::sync::Arc;
use tauri::{Emitter, Listener, Manager, RunEvent, WindowEvent};

pub struct AppState {
    pub store: Arc<KeyCountStore>,
    pub monitor: Arc<InputMonitor>,
    pub cloud_sync: Arc<CloudSync>,
    pub local_server: Arc<LocalServer>,
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = config::load();
    let _ = device::device_id();
    let store = KeyCountStore::new().expect("无法打开本地数据库");
    let monitor = InputMonitor::new(Arc::clone(&store));
    let cloud_sync = CloudSync::new(Arc::clone(&store));
    let local_server = LocalServer::new(Arc::clone(&store), Arc::clone(&monitor));

    let app_state = AppState {
        store: Arc::clone(&store),
        monitor: Arc::clone(&monitor),
        cloud_sync: Arc::clone(&cloud_sync),
        local_server: Arc::clone(&local_server),
    };

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .manage(app_state)
        .invoke_handler(tauri::generate_handler![
            commands::get_sync_config,
            commands::save_sync_config,
            commands::get_app_status,
            commands::hide_settings_window,
            commands::sync_now,
        ])
        .setup(move |app| {
            let handle = app.handle().clone();

            // Hide main window on start — tray-only.
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.hide();
                let win = window.clone();
                window.on_window_event(move |event| {
                    if let WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        let _ = win.hide();
                    }
                });
            }

            local_server.start();
            cloud_sync.start();
            let _ = monitor.start();

            let tray = TrayController::create(
                &handle,
                Arc::clone(&store),
                Arc::clone(&monitor),
                Arc::clone(&cloud_sync),
            )?;
            app.manage(parking_lot::Mutex::new(tray));

            // Refresh tray when counts / monitor / sync state change.
            {
                let handle = handle.clone();
                store.set_on_total_change(Arc::new(move |_total| {
                    let _ = handle.emit("tray-refresh", ());
                }));
            }
            {
                let handle = handle.clone();
                monitor.set_on_state_change(Arc::new(move || {
                    let _ = handle.emit("tray-refresh", ());
                }));
            }
            {
                let handle = handle.clone();
                cloud_sync.set_on_state_change(Arc::new(move || {
                    let _ = handle.emit("tray-refresh", ());
                }));
            }

            let refresh_handle = handle.clone();
            let refresh_store = Arc::clone(&store);
            let refresh_monitor = Arc::clone(&monitor);
            let refresh_sync = Arc::clone(&cloud_sync);
            app.listen("tray-refresh", move |_| {
                if let Some(tray) = refresh_handle.try_state::<parking_lot::Mutex<TrayController>>()
                {
                    tray.lock().update(
                        &refresh_handle,
                        &refresh_store,
                        &refresh_monitor,
                        &refresh_sync,
                    );
                }
            });

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app_handle, event| {
            if let RunEvent::ExitRequested { .. } = event {
                if let Some(state) = app_handle.try_state::<AppState>() {
                    state.store.flush();
                    state.cloud_sync.sync_now();
                    state.cloud_sync.stop();
                    state.monitor.stop();
                    state.local_server.stop();
                }
            }
        });
}
