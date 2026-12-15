use crate::config;
use crate::device;
use crate::sync::SyncConfig;
use crate::AppState;
use serde::Serialize;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncConfigDto {
    pub enabled: bool,
    pub server_url: String,
    pub api_key: String,
    pub api_base_url: String,
    pub dashboard_url: String,
    pub device_id: String,
    pub device_name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppStatusDto {
    pub today_total: i64,
    pub monitoring: bool,
    pub paused: bool,
    pub sync_enabled: bool,
    pub last_sync_at: Option<u64>,
    pub last_error: Option<String>,
    pub local_api_port: u16,
    pub device_id: String,
}

#[tauri::command]
pub fn get_sync_config() -> SyncConfigDto {
    let cfg = SyncConfig::load();
    SyncConfigDto {
        enabled: cfg.enabled,
        server_url: cfg.server_url,
        api_key: cfg.api_key,
        api_base_url: config::api_base_url().to_string(),
        dashboard_url: config::dashboard_url().to_string(),
        device_id: device::device_id().to_string(),
        device_name: device::device_name(),
    }
}

#[tauri::command]
pub fn save_sync_config(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
    api_key: String,
) -> Result<(), String> {
    let mut cfg = SyncConfig::load();
    cfg.enabled = enabled;
    cfg.server_url = config::api_base_url().to_string();
    cfg.api_key = api_key.trim().to_string();
    cfg.save()?;

    let sync = Arc::clone(&state.cloud_sync);
    std::thread::spawn(move || {
        sync.sync_now();
    });
    let _ = app.emit("tray-refresh", ());
    Ok(())
}

#[tauri::command]
pub fn get_app_status(state: State<'_, AppState>) -> AppStatusDto {
    let cfg = SyncConfig::load();
    AppStatusDto {
        today_total: state.store.today_total(),
        monitoring: state.monitor.is_running(),
        paused: state.monitor.is_paused(),
        sync_enabled: cfg.enabled,
        last_sync_at: state.cloud_sync.last_sync_at(),
        last_error: state.cloud_sync.last_error(),
        local_api_port: state.local_server.port(),
        device_id: device::device_id().to_string(),
    }
}

#[tauri::command]
pub fn hide_settings_window(app: AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("main") {
        window.hide().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub fn sync_now(state: State<'_, AppState>) -> Result<(), String> {
    let sync = Arc::clone(&state.cloud_sync);
    std::thread::spawn(move || {
        sync.sync_now();
    });
    Ok(())
}
