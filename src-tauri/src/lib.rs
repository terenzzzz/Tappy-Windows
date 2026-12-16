mod autostart;
mod commands;
mod config;
mod device;
mod key_names;
mod local_server;
mod monitor;
mod store;
mod sync;
mod tray;
mod update_check;

use local_server::LocalServer;
use monitor::InputMonitor;
use store::KeyCountStore;
use sync::{ClientAuthLogin, CloudSync};
use tray::TrayController;
use update_check::UpdateCheck;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Listener, Manager, RunEvent, WindowEvent};

pub struct AppState {
    pub store: Arc<KeyCountStore>,
    pub monitor: Arc<InputMonitor>,
    pub cloud_sync: Arc<CloudSync>,
    pub local_server: Arc<LocalServer>,
    pub client_auth: Arc<ClientAuthLogin>,
    pub update_check: Arc<UpdateCheck>,
    pub exiting: AtomicBool,
}

/// Tray menu events run on the UI thread. `app.exit()` may try to close the
/// hidden settings window, whose CloseRequested handler currently only hides it.
pub fn request_exit(app: &AppHandle) {
    if let Some(state) = app.try_state::<AppState>() {
        if state.exiting.swap(true, Ordering::SeqCst) {
            return;
        }
        state.client_auth.cancel();
        state.cloud_sync.stop();
        state.update_check.stop();
        state.monitor.stop();
        state.local_server.stop();
        state.store.flush();
    }
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.destroy();
    }
    std::process::exit(0);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    if !autostart::acquire_single_instance() {
        eprintln!("Tappy: already running");
        return;
    }
    let _ = config::load();
    let _ = device::device_id();
    autostart::apply_default();
    let store = KeyCountStore::new().expect("无法打开本地数据库");
    let monitor = InputMonitor::new(Arc::clone(&store));
    let cloud_sync = CloudSync::new(Arc::clone(&store));
    let local_server = LocalServer::new(Arc::clone(&store), Arc::clone(&monitor));
    let client_auth = ClientAuthLogin::new();
    let update_check = UpdateCheck::new();

    let app_state = AppState {
        store: Arc::clone(&store),
        monitor: Arc::clone(&monitor),
        cloud_sync: Arc::clone(&cloud_sync),
        local_server: Arc::clone(&local_server),
        client_auth: Arc::clone(&client_auth),
        update_check: Arc::clone(&update_check),
        exiting: AtomicBool::new(false),
    };

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .manage(app_state)
        .invoke_handler(tauri::generate_handler![
            commands::get_sync_config,
            commands::save_sync_config,
            commands::get_app_status,
            commands::hide_settings_window,
            commands::start_web_login,
            commands::cancel_web_login,
            commands::logout_sync,
            commands::open_update,
            commands::get_autostart,
            commands::set_autostart,
            commands::sync_now,
        ])
        .setup(move |app| {
            let handle = app.handle().clone();

            // Hide main window on start — tray-only.
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.hide();
                let win = window.clone();
                let close_handle = handle.clone();
                window.on_window_event(move |event| {
                    if let WindowEvent::CloseRequested { api, .. } = event {
                        let exiting = close_handle
                            .try_state::<AppState>()
                            .is_some_and(|state| state.exiting.load(Ordering::SeqCst));
                        if exiting {
                            return;
                        }
                        api.prevent_close();
                        if let Some(state) = close_handle.try_state::<AppState>() {
                            state.client_auth.cancel();
                        }
                        let _ = win.hide();
                    }
                });
            }

            local_server.start();
            cloud_sync.start();
            let _ = monitor.start();
            update_check.set_current_version(app.package_info().version.to_string());
            {
                let handle = handle.clone();
                update_check.set_on_state_change(Arc::new(move || {
                    let _ = handle.emit("tray-refresh", ());
                }));
            }
            update_check.start();

            let tray = TrayController::create(
                &handle,
                Arc::clone(&store),
                Arc::clone(&monitor),
                Arc::clone(&cloud_sync),
                Arc::clone(&update_check),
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
            let refresh_update = Arc::clone(&update_check);
            app.listen("tray-refresh", move |_| {
                if refresh_handle
                    .try_state::<AppState>()
                    .is_some_and(|state| state.exiting.load(Ordering::SeqCst))
                {
                    return;
                }
                if let Some(tray) = refresh_handle.try_state::<parking_lot::Mutex<TrayController>>()
                {
                    tray.lock().update(
                        &refresh_handle,
                        &refresh_store,
                        &refresh_monitor,
                        &refresh_sync,
                        &refresh_update,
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
                    state.exiting.store(true, Ordering::SeqCst);
                    state.client_auth.cancel();
                    state.cloud_sync.stop();
                    state.update_check.stop();
                    state.monitor.stop();
                    state.local_server.stop();
                    state.store.flush();
                }
            }
        });
}
