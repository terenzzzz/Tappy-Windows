use crate::config;
use crate::device;
use crate::monitor::InputMonitor;
use crate::store::KeyCountStore;
use crate::sync::{CloudSync, SyncConfig};
use crate::update_check::UpdateCheck;
use std::sync::Arc;
use tauri::{
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem},
    tray::{TrayIcon, TrayIconBuilder},
    AppHandle, Emitter, Manager, Wry,
};
use tauri_plugin_opener::OpenerExt;

pub struct TrayController {
    tray: TrayIcon<Wry>,
}

impl TrayController {
    pub fn create(
        app: &AppHandle,
        store: Arc<KeyCountStore>,
        monitor: Arc<InputMonitor>,
        cloud_sync: Arc<CloudSync>,
        update_check: Arc<UpdateCheck>,
    ) -> Result<Self, String> {
        let menu = build_menu(app, &store, &monitor, &cloud_sync, &update_check)?;
        let title = format_count(store.today_total());

        let tray = TrayIconBuilder::new()
            .icon(app.default_window_icon().cloned().ok_or("缺少托盘图标")?)
            .tooltip("Tappy")
            .menu(&menu)
            .show_menu_on_left_click(true)
            .on_menu_event({
                let monitor = Arc::clone(&monitor);
                let cloud_sync = Arc::clone(&cloud_sync);
                let update_check = Arc::clone(&update_check);
                move |app, event| {
                    handle_menu_event(app, &event.id().0, &monitor, &cloud_sync, &update_check);
                }
            })
            .build(app)
            .map_err(|e| e.to_string())?;

        let _ = tray.set_title(Some(&title));
        Ok(Self { tray })
    }

    pub fn update(
        &self,
        app: &AppHandle,
        store: &Arc<KeyCountStore>,
        monitor: &Arc<InputMonitor>,
        cloud_sync: &Arc<CloudSync>,
        update_check: &Arc<UpdateCheck>,
    ) {
        let title = format_count(store.today_total());
        let tooltip = if update_check.is_applying() {
            format!("Tappy — 今日 {title} 次 · 正在下载更新")
        } else if let Some(update) = update_check.available() {
            format!("Tappy — 今日 {title} 次 · 有新版本 {}", update.version)
        } else {
            format!("Tappy — 今日 {title} 次")
        };
        let _ = self.tray.set_title(Some(&title));
        let _ = self.tray.set_tooltip(Some(&tooltip));
        if let Ok(menu) = build_menu(app, store, monitor, cloud_sync, update_check) {
            let _ = self.tray.set_menu(Some(menu));
        }
    }
}

fn format_count(value: i64) -> String {
    let s = value.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out.chars().rev().collect()
}

fn build_menu(
    app: &AppHandle,
    store: &Arc<KeyCountStore>,
    monitor: &Arc<InputMonitor>,
    cloud_sync: &Arc<CloudSync>,
    update_check: &Arc<UpdateCheck>,
) -> Result<Menu<Wry>, String> {
    let menu = Menu::new(app).map_err(|e| e.to_string())?;
    let total = format_count(store.today_total());

    menu.append(
        &MenuItem::with_id(app, "today", format!("今日 {total} 次"), false, None::<&str>)
            .map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    if update_check.is_applying() {
        let label = match update_check.progress_percent() {
            Some(percent) => format!("正在下载新版本… {percent}%"),
            None => "正在下载新版本…".into(),
        };
        menu.append(
            &MenuItem::with_id(app, "open_update", label, false, None::<&str>)
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    } else if let Some(update) = update_check.available() {
        let label = if update_check.apply_error().is_some() {
            format!("有新版本 {}（安装失败，点击重试）", update.version)
        } else {
            format!("有新版本 {}（点击安装）", update.version)
        };
        menu.append(
            &MenuItem::with_id(app, "open_update", label, true, None::<&str>)
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    }
    menu.append(&PredefinedMenuItem::separator(app).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;

    if !monitor.is_running() {
        let status_title = if let Some(err) = monitor.last_error() {
            format!("状态：{err}")
        } else {
            "状态：未在监听".into()
        };
        menu.append(
            &MenuItem::with_id(app, "status", status_title, false, None::<&str>)
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        menu.append(
            &MenuItem::with_id(app, "restart_monitor", "重新开始统计", true, None::<&str>)
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        menu.append(&PredefinedMenuItem::separator(app).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    } else {
        let pause_title = if monitor.is_paused() {
            "继续统计"
        } else {
            "暂停统计"
        };
        menu.append(
            &MenuItem::with_id(app, "toggle_pause", pause_title, true, None::<&str>)
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        menu.append(&PredefinedMenuItem::separator(app).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    }

    let config = SyncConfig::load();
    let sync_title = if !config.enabled {
        "云同步：关闭".into()
    } else if let Some(err) = cloud_sync.last_error() {
        let short = if err.chars().count() > 40 {
            format!("{}…", err.chars().take(40).collect::<String>())
        } else {
            err
        };
        format!("云同步：失败（{short}）")
    } else if cloud_sync.last_sync_at().is_some() {
        "云同步：已开启".into()
    } else {
        "云同步：等待首次同步".into()
    };

    menu.append(
        &MenuItem::with_id(app, "sync_status", sync_title, false, None::<&str>)
            .map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    menu.append(
        &MenuItem::with_id(
            app,
            "copy_device_name",
            format!("设备名：{}（点击复制）", device::device_name()),
            true,
            None::<&str>,
        )
        .map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    menu.append(
        &MenuItem::with_id(
            app,
            "copy_device_id",
            format!("设备 ID：{}（点击复制）", device::device_id()),
            true,
            None::<&str>,
        )
        .map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    menu.append(
        &MenuItem::with_id(app, "sync_settings", "云同步设置…", true, None::<&str>)
            .map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    menu.append(
        &MenuItem::with_id(app, "sync_now", "立即同步", true, None::<&str>)
            .map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    menu.append(&PredefinedMenuItem::separator(app).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    menu.append(
        &MenuItem::with_id(app, "open_dashboard", "打开仪表盘", true, None::<&str>)
            .map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    menu.append(&PredefinedMenuItem::separator(app).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    menu.append(
        &CheckMenuItem::with_id(
            app,
            "toggle_autostart",
            "开机自启",
            true,
            crate::autostart::is_enabled(),
            None::<&str>,
        )
        .map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    menu.append(
        &MenuItem::with_id(app, "quit", "退出 Tappy", true, None::<&str>)
            .map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;

    Ok(menu)
}

fn handle_menu_event(
    app: &AppHandle,
    id: &str,
    monitor: &Arc<InputMonitor>,
    cloud_sync: &Arc<CloudSync>,
    update_check: &Arc<UpdateCheck>,
) {
    match id {
        "toggle_pause" => {
            monitor.toggle_paused();
            let _ = app.emit("tray-refresh", ());
        }
        "restart_monitor" => {
            let _ = monitor.start();
            let _ = app.emit("tray-refresh", ());
        }
        "copy_device_name" => {
            let name = device::device_name();
            if let Ok(mut clipboard) = arboard::Clipboard::new() {
                let _ = clipboard.set_text(name);
            }
        }
        "copy_device_id" => {
            let id = device::device_id().to_string();
            if let Ok(mut clipboard) = arboard::Clipboard::new() {
                let _ = clipboard.set_text(id);
            }
        }
        "sync_settings" => {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.set_focus();
                let _ = app.emit("open-settings", ());
            }
        }
        "sync_now" => {
            let sync = Arc::clone(cloud_sync);
            std::thread::spawn(move || {
                sync.sync_now();
            });
        }
        "open_dashboard" => {
            let _ = app
                .opener()
                .open_url(config::dashboard_url(), None::<&str>);
        }
        "open_update" => {
            if let Err(err) = update_check.begin_apply(app.clone()) {
                eprintln!("Tappy update: {err}");
            }
        }
        "toggle_autostart" => {
            let next = !crate::autostart::is_enabled();
            if let Err(err) = crate::autostart::set_enabled(next) {
                eprintln!("Tappy autostart: {err}");
            }
            let _ = app.emit("tray-refresh", ());
        }
        "quit" => {
            crate::request_exit(app);
        }
        _ => {}
    }
}
