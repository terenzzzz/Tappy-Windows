use crate::config;
use crate::device;
use crate::sync::SyncConfig;
use crate::AppState;
use serde::Serialize;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncConfigDto {
    pub enabled: bool,
    pub server_url: String,
    pub api_key: String,
    pub username: String,
    pub api_base_url: String,
    pub dashboard_url: String,
    pub device_id: String,
    pub device_name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppStatusDto {
    pub today_total: i64,
    pub today_mouse_clicks: i64,
    pub today_mouse_scroll: i64,
    pub today_mouse_distance_px: i64,
    pub monitoring: bool,
    pub paused: bool,
    pub sync_enabled: bool,
    pub last_sync_at: Option<u64>,
    pub last_error: Option<String>,
    pub local_api_port: u16,
    pub device_id: String,
    pub update_version: Option<String>,
    pub update_notes: Option<String>,
    pub update_applying: bool,
    pub update_installing: bool,
    pub update_progress: Option<u8>,
    pub update_error: Option<String>,
}

#[tauri::command]
pub fn get_sync_config() -> SyncConfigDto {
    let cfg = SyncConfig::load();
    SyncConfigDto {
        enabled: cfg.enabled,
        server_url: cfg.server_url,
        api_key: cfg.api_key,
        username: cfg.username,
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
    let pasted = api_key.trim().to_string();
    // Editing the key away from the logged-in value drops the display name.
    if pasted != cfg.api_key.trim() {
        cfg.username.clear();
    }
    cfg.api_key = pasted;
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
    let update = state.update_check.available();
    let update_notes = update.as_ref().and_then(|item| {
        let notes = item.notes.trim();
        if notes.is_empty() {
            None
        } else {
            Some(notes.to_string())
        }
    });
    AppStatusDto {
        today_total: state.store.today_total(),
        today_mouse_clicks: state.store.today_mouse_clicks(),
        today_mouse_scroll: state.store.today_mouse_scroll(),
        today_mouse_distance_px: state.store.today_mouse_distance_px(),
        monitoring: state.monitor.is_running(),
        paused: state.monitor.is_paused(),
        sync_enabled: cfg.enabled,
        last_sync_at: state.cloud_sync.last_sync_at(),
        last_error: state.cloud_sync.last_error(),
        local_api_port: state.local_server.port(),
        device_id: device::device_id().to_string(),
        update_version: update.as_ref().map(|item| item.version.clone()),
        update_notes,
        update_applying: state.update_check.is_downloading(),
        update_installing: state.update_check.is_installing(),
        update_progress: state.update_check.progress_percent(),
        update_error: state.update_check.apply_error(),
    }
}

#[tauri::command]
pub fn hide_settings_window(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    state.client_auth.cancel();
    crate::hide_main_window(&app);
    Ok(())
}

#[tauri::command]
pub async fn start_web_login(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<crate::sync::client_auth::LoginSuccess, String> {
    let auth = Arc::clone(&state.client_auth);
    let app_for_open = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || auth.start(&app_for_open))
        .await
        .map_err(|_| "登录失败，请重试".to_string())?
        .map_err(|e| e.user_message())?;

    let mut cfg = SyncConfig::load();
    cfg.enabled = true;
    cfg.server_url = config::api_base_url().to_string();
    cfg.api_key = result.api_key.clone();
    cfg.username = result.username.clone();
    cfg.save()?;

    let sync = Arc::clone(&state.cloud_sync);
    std::thread::spawn(move || {
        sync.sync_now();
    });
    let _ = app.emit("tray-refresh", ());
    Ok(result)
}

#[tauri::command]
pub fn cancel_web_login(state: State<'_, AppState>) {
    state.client_auth.cancel();
}

#[tauri::command]
pub fn open_update(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    state.update_check.begin_apply(app)
}

#[tauri::command]
pub fn logout_sync(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let mut cfg = SyncConfig::load();
    cfg.api_key.clear();
    cfg.username.clear();
    cfg.save()?;
    // Not ready anymore: clear a stale sync error before the tray refreshes.
    state.cloud_sync.sync_now();
    let _ = app.emit("tray-refresh", ());
    Ok(())
}

#[tauri::command]
pub fn get_autostart() -> bool {
    crate::autostart::is_enabled()
}

#[tauri::command]
pub fn set_autostart(app: AppHandle, enabled: bool) -> Result<(), String> {
    crate::autostart::set_enabled(enabled)?;
    let _ = app.emit("tray-refresh", ());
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
