use crate::config;
use crate::device;
use crate::monitor::InputMonitor;
use crate::store::KeyCountStore;
use crate::sync::{CloudSync, SyncConfig};
use crate::update_check::UpdateCheck;
use std::sync::Arc;
use tauri::{
    menu::{CheckMenuItem, ContextMenu, Menu, MenuItem, PredefinedMenuItem},
    tray::{TrayIcon, TrayIconBuilder},
    AppHandle, Emitter, Wry,
};
use tauri_plugin_opener::OpenerExt;

pub struct TrayController {
    tray: TrayIcon<Wry>,
    version_item: parking_lot::Mutex<MenuItem<Wry>>,
    update_item: parking_lot::Mutex<Option<MenuItem<Wry>>>,
    keys_item: parking_lot::Mutex<MenuItem<Wry>>,
    mouse_item: parking_lot::Mutex<MenuItem<Wry>>,
}

impl TrayController {
    pub fn create(
        app: &AppHandle,
        store: Arc<KeyCountStore>,
        monitor: Arc<InputMonitor>,
        cloud_sync: Arc<CloudSync>,
        update_check: Arc<UpdateCheck>,
    ) -> Result<Self, String> {
        let built = build_menu(app, &store, &monitor, &cloud_sync, &update_check)?;
        let title = tray_title(&store, &update_check);

        let tray = TrayIconBuilder::new()
            .icon(app.default_window_icon().cloned().ok_or("缺少托盘图标")?)
            .tooltip("Tappy")
            .menu(&built.menu)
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
        style_update_row(&tray, &built);
        Ok(Self {
            tray,
            version_item: parking_lot::Mutex::new(built.version_item),
            update_item: parking_lot::Mutex::new(built.update_item),
            keys_item: parking_lot::Mutex::new(built.keys_item),
            mouse_item: parking_lot::Mutex::new(built.mouse_item),
        })
    }

    pub fn update(
        &self,
        app: &AppHandle,
        store: &Arc<KeyCountStore>,
        monitor: &Arc<InputMonitor>,
        cloud_sync: &Arc<CloudSync>,
        update_check: &Arc<UpdateCheck>,
    ) {
        self.update_counts(store, update_check);
        // Replacing the menu while a download is in progress dismisses the open popup,
        // so the percent never stays on screen. The version row is updated in place.
        if update_check.is_applying() {
            return;
        }
        if let Ok(built) = build_menu(app, store, monitor, cloud_sync, update_check) {
            style_update_row(&self.tray, &built);
            let _ = self.tray.set_menu(Some(built.menu));
            *self.version_item.lock() = built.version_item;
            *self.update_item.lock() = built.update_item;
            *self.keys_item.lock() = built.keys_item;
            *self.mouse_item.lock() = built.mouse_item;
        }
    }

    /// Refresh the live counters without replacing the menu.
    /// Replacing the menu while it is open drops the click on Windows.
    pub fn update_counts(&self, store: &Arc<KeyCountStore>, update_check: &Arc<UpdateCheck>) {
        let title = tray_title(store, update_check);
        let _ = self.tray.set_title(Some(&title));
        let _ = self.tray.set_tooltip(Some(&tray_tooltip(store, update_check)));
        let _ = self
            .version_item
            .lock()
            .set_text(version_menu_label(update_check));
        if let Some(item) = self.update_item.lock().as_ref() {
            if let Some(status) = version_status_label(update_check) {
                let _ = item.set_text(&status);
                set_update_hint(&status);
                invalidate_open_menu();
            }
        }
        let _ = self.keys_item.lock().set_text(keys_menu_label(store));
        let _ = self.mouse_item.lock().set_text(mouse_menu_label(store));
    }
}

fn tray_title(store: &Arc<KeyCountStore>, update_check: &Arc<UpdateCheck>) -> String {
    if update_check.is_installing() {
        return "安装中…".into();
    }
    if update_check.is_downloading() {
        return match update_check.progress_percent() {
            Some(percent) => format!("↓{percent}%"),
            None => "↓…".into(),
        };
    }
    format!(
        "{} · {}",
        format_count(store.today_total()),
        format_count(store.today_mouse_clicks())
    )
}

fn tray_tooltip(store: &Arc<KeyCountStore>, update_check: &Arc<UpdateCheck>) -> String {
    let counts = format!(
        "今日 {} 次 · 鼠标 {} 击",
        format_count(store.today_total()),
        format_count(store.today_mouse_clicks())
    );
    if update_check.is_installing() {
        format!("Tappy — {counts} · 正在安装更新")
    } else if update_check.is_downloading() {
        format!("Tappy — {counts} · 正在下载更新")
    } else if let Some(update) = update_check.available() {
        format!("Tappy — {counts} · 有新版本 {}", update.version)
    } else {
        format!("Tappy — {counts}")
    }
}

fn version_menu_label(update_check: &UpdateCheck) -> String {
    format!("Tappy {}", update_check.current_version())
}

fn version_status_label(update_check: &UpdateCheck) -> Option<String> {
    if update_check.is_installing() {
        let version = update_check
            .ui_version()
            .unwrap_or_else(|| "新版本".into());
        return Some(format!("正在安装 {version}…"));
    }
    if update_check.is_downloading() {
        let version = update_check
            .ui_version()
            .unwrap_or_else(|| "新版本".into());
        return Some(match update_check.progress_percent() {
            Some(percent) => format!("正在下载 {version}… {percent}%"),
            None => format!("正在下载 {version}…"),
        });
    }
    update_check.available().map(|update| {
        if update_check.apply_error().is_some() {
            format!("有新版本 {} — 点击重试", update.version)
        } else {
            format!("有新版本 {} — 点击更新", update.version)
        }
    })
}

fn keys_menu_label(store: &KeyCountStore) -> String {
    format!("今日按键 {} 次", format_count(store.today_total()))
}

fn mouse_menu_label(store: &KeyCountStore) -> String {
    format!(
        "今日鼠标 {} 击 · 滚轮 {}",
        format_count(store.today_mouse_clicks()),
        format_count(store.today_mouse_scroll())
    )
}

struct BuiltMenu {
    menu: Menu<Wry>,
    version_item: MenuItem<Wry>,
    update_item: Option<MenuItem<Wry>>,
    keys_item: MenuItem<Wry>,
    mouse_item: MenuItem<Wry>,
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
) -> Result<BuiltMenu, String> {
    let menu = Menu::new(app).map_err(|e| e.to_string())?;
    // Enabled so Windows draws them in the normal (black) text color. Disabled items are gray.
    // Clicks on these rows do nothing except the version row, which starts an update.
    let version_item = MenuItem::with_id(
        app,
        "version",
        version_menu_label(update_check),
        true,
        None::<&str>,
    )
    .map_err(|e| e.to_string())?;
    let keys_item = MenuItem::with_id(app, "today", keys_menu_label(store), true, None::<&str>)
        .map_err(|e| e.to_string())?;
    let mouse_item = MenuItem::with_id(
        app,
        "today_mouse",
        mouse_menu_label(store),
        true,
        None::<&str>,
    )
    .map_err(|e| e.to_string())?;

    menu.append(&version_item).map_err(|e| e.to_string())?;
    let update_item = if let Some(status) = version_status_label(update_check) {
        let item = MenuItem::with_id(app, "open_update", status, true, None::<&str>)
            .map_err(|e| e.to_string())?;
        menu.append(&item).map_err(|e| e.to_string())?;
        Some(item)
    } else {
        None
    };
    append_separator(app, &menu)?;

    menu.append(&keys_item).map_err(|e| e.to_string())?;
    menu.append(&mouse_item).map_err(|e| e.to_string())?;
    append_separator(app, &menu)?;

    menu.append(
        &MenuItem::with_id(
            app,
            "copy_device_name",
            format!("设备： {}", device::device_name()),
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
            format!("设备 ID： {}", device::device_id()),
            true,
            None::<&str>,
        )
        .map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    append_separator(app, &menu)?;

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
        append_separator(app, &menu)?;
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
        append_separator(app, &menu)?;
    }

    let config = SyncConfig::load();
    let sync_title = if !config.enabled {
        "云同步： 关闭".into()
    } else if let Some(err) = cloud_sync.last_error() {
        let short = if err.chars().count() > 40 {
            format!("{}…", err.chars().take(40).collect::<String>())
        } else {
            err
        };
        format!("云同步： 失败（{short}）")
    } else if cloud_sync.last_sync_at().is_some() {
        "云同步： 已开启".into()
    } else {
        "云同步： 等待首次同步".into()
    };

    menu.append(
        &MenuItem::with_id(app, "sync_status", sync_title, false, None::<&str>)
            .map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    menu.append(
        &MenuItem::with_id(
            app,
            "sync_settings",
            "云同步设置…",
            true,
            None::<&str>,
        )
        .map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    menu.append(
        &MenuItem::with_id(app, "sync_now", "立即同步", true, None::<&str>)
            .map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    append_separator(app, &menu)?;
    menu.append(
        &MenuItem::with_id(
            app,
            "open_dashboard",
            "打开仪表盘",
            true,
            None::<&str>,
        )
        .map_err(|e| e.to_string())?,
    )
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
        &CheckMenuItem::with_id(
            app,
            "toggle_admin",
            "管理员模式（统计游戏内按键）",
            true,
            crate::elevation::admin_enabled() && crate::elevation::is_elevated(),
            None::<&str>,
        )
        .map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    append_separator(app, &menu)?;
    menu.append(
        &MenuItem::with_id(app, "quit", "退出 Tappy", true, None::<&str>)
            .map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;

    Ok(BuiltMenu {
        menu,
        version_item,
        update_item,
        keys_item,
        mouse_item,
    })
}

fn append_separator(app: &AppHandle, menu: &Menu<Wry>) -> Result<(), String> {
    menu.append(&PredefinedMenuItem::separator(app).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())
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
            crate::show_main_window(app);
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
        "version" | "open_update" => {
            if update_check.is_applying() || update_check.available().is_none() {
                return;
            }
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
        "toggle_admin" => {
            let enable = !(crate::elevation::admin_enabled() && crate::elevation::is_elevated());
            if let Err(err) = crate::elevation::set_admin_enabled(enable) {
                eprintln!("Tappy admin mode: {err}");
            } else if enable && !crate::elevation::is_elevated() {
                // 弹 UAC，同意后新的管理员实例接手，当前实例退出。
                if crate::elevation::relaunch_elevated() {
                    crate::request_exit(app);
                    return;
                }
                // 用户拒绝了 UAC：保持原状。
                let _ = crate::elevation::set_admin_enabled(false);
            } else {
                // 已经是管理员：直接切换自启方式（开启时建任务，关闭时删任务并恢复 Run 项）。
                crate::autostart::resync();
            }
            let _ = app.emit("tray-refresh", ());
        }
        "quit" => {
            crate::request_exit(app);
        }
        _ => {}
    }
}

struct UpdateHint {
    command_id: u32,
    text: String,
    alert: bool,
}

static UPDATE_HINT: parking_lot::Mutex<UpdateHint> = parking_lot::Mutex::new(UpdateHint {
    command_id: 0,
    text: String::new(),
    alert: false,
});

fn set_update_hint(text: &str) {
    let mut hint = UPDATE_HINT.lock();
    hint.text = text.to_string();
    hint.alert = text.starts_with("有新版本");
}

fn style_update_row(tray: &TrayIcon<Wry>, built: &BuiltMenu) {
    let Some(item) = &built.update_item else {
        UPDATE_HINT.lock().command_id = 0;
        return;
    };
    let text = item.text().unwrap_or_default();
    set_update_hint(&text);
    let Ok(raw_menu) = built.menu.hpopupmenu() else {
        return;
    };
    let _ = tray.with_inner_tray_icon(move |icon| {
        let handle = icon.window_handle();
        let hwnd_bits = unsafe { std::mem::transmute_copy::<_, isize>(&handle) };
        install_update_hint_draw(hwnd_bits, raw_menu);
    });
}

#[cfg(windows)]
fn install_update_hint_draw(hwnd_bits: isize, raw_menu: isize) {
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        CreateFontIndirectW, DeleteObject, DrawTextW, FillRect, GetDC, GetSysColor, GetSysColorBrush,
        GetTextExtentPoint32W, ReleaseDC, SelectObject, SetBkMode, SetTextColor, COLOR_MENUHILIGHT,
        COLOR_MENU, COLOR_MENUTEXT, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, HDC, HFONT,
        TRANSPARENT,
    };
    use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODT_MENU, ODS_SELECTED};
    use windows::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, DefWindowProcW, GetMenuItemInfoW, GetSystemMetrics, SetMenuItemInfoW,
        SetWindowLongPtrW, SystemParametersInfoW, GWLP_WNDPROC, HMENU, MENUITEMINFOW,
        MFT_OWNERDRAW, MIIM_FTYPE, MIIM_ID, NONCLIENTMETRICSW, SM_CXEDGE, SM_CXMENUCHECK, SM_CYMENU,
        SPI_GETNONCLIENTMETRICS, WM_DRAWITEM, WM_MEASUREITEM,
    };

    static INSTALLED: AtomicBool = AtomicBool::new(false);
    static PREV_WNDPROC: AtomicIsize = AtomicIsize::new(0);

    unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if msg == WM_MEASUREITEM && measure_hint(lparam) {
            return LRESULT(1);
        }
        if msg == WM_DRAWITEM && draw_hint(lparam) {
            return LRESULT(1);
        }
        let prev = PREV_WNDPROC.load(Ordering::Acquire);
        if prev != 0 {
            type RawWndProc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;
            let proc: RawWndProc = std::mem::transmute(prev);
            return CallWindowProcW(Some(proc), hwnd, msg, wparam, lparam);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    unsafe fn measure_hint(lparam: LPARAM) -> bool {
        let measure = &mut *(lparam.0 as *mut MEASUREITEMSTRUCT);
        if measure.CtlType != ODT_MENU {
            return false;
        }
        let hint = UPDATE_HINT.lock();
        if hint.command_id == 0 || measure.itemID != hint.command_id {
            return false;
        }
        let screen = GetDC(None);
        let font = menu_font();
        let old = SelectObject(screen, font);
        let width = text_width(screen, &hint.text);
        SelectObject(screen, old);
        let _ = ReleaseDC(None, screen);
        let _ = DeleteObject(font);
        let inset = menu_text_inset();
        measure.itemWidth = (inset as u32) + width + 16;
        measure.itemHeight = GetSystemMetrics(SM_CYMENU).max(22) as u32;
        true
    }

    unsafe fn draw_hint(lparam: LPARAM) -> bool {
        let draw = &*(lparam.0 as *mut DRAWITEMSTRUCT);
        if draw.CtlType != ODT_MENU {
            return false;
        }
        let hint = UPDATE_HINT.lock();
        if hint.command_id == 0 || draw.itemID != hint.command_id {
            return false;
        }
        let selected = (draw.itemState.0 & ODS_SELECTED.0) != 0;
        // System menu colors only. A themed hot state paints a full-width blue bar.
        let brush = GetSysColorBrush(if selected { COLOR_MENUHILIGHT } else { COLOR_MENU });
        let _ = FillRect(draw.hDC, &draw.rcItem, brush);

        let font = menu_font();
        let old = SelectObject(draw.hDC, font);
        let _ = SetBkMode(draw.hDC, TRANSPARENT);
        let mut rect = draw.rcItem;
        rect.left += menu_text_inset();
        rect.right -= 12;
        let color = if hint.alert {
            COLORREF(0x0026_26DC)
        } else {
            COLORREF(GetSysColor(COLOR_MENUTEXT))
        };
        draw_text(draw.hDC, &hint.text, rect, color);
        SelectObject(draw.hDC, old);
        let _ = DeleteObject(font);
        true
    }

    unsafe fn menu_text_inset() -> i32 {
        // Native items start after the shared check column. Owner-draw rects include it.
        GetSystemMetrics(SM_CXMENUCHECK) + GetSystemMetrics(SM_CXEDGE) + 4
    }

    unsafe fn text_width(hdc: HDC, text: &str) -> u32 {
        if text.is_empty() {
            return 0;
        }
        let wide: Vec<u16> = text.encode_utf16().collect();
        let mut size = windows::Win32::Foundation::SIZE::default();
        let _ = GetTextExtentPoint32W(hdc, &wide, &mut size);
        size.cx.max(0) as u32
    }

    unsafe fn draw_text(hdc: HDC, text: &str, mut rect: RECT, color: COLORREF) {
        if text.is_empty() {
            return;
        }
        let _ = SetTextColor(hdc, color);
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let _ = DrawTextW(hdc, &mut wide, &mut rect, DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_LEFT);
    }

    unsafe fn menu_font() -> HFONT {
        let mut metrics = NONCLIENTMETRICSW {
            cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32,
            ..std::mem::zeroed()
        };
        if SystemParametersInfoW(
            SPI_GETNONCLIENTMETRICS,
            metrics.cbSize,
            Some(&mut metrics as *mut _ as _),
            windows::Win32::UI::WindowsAndMessaging::SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
        {
            let font = CreateFontIndirectW(&metrics.lfMenuFont);
            if !font.is_invalid() {
                return font;
            }
        }
        HFONT(windows::Win32::Graphics::Gdi::GetStockObject(windows::Win32::Graphics::Gdi::DEFAULT_GUI_FONT).0)
    }

    let hwnd = HWND(hwnd_bits as *mut core::ffi::c_void);
    let hmenu = HMENU(raw_menu as *mut core::ffi::c_void);
    unsafe {
        if !INSTALLED.swap(true, Ordering::AcqRel) {
            let prev = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, wnd_proc as *const () as isize);
            if prev == 0 {
                INSTALLED.store(false, Ordering::Release);
            } else {
                PREV_WNDPROC.store(prev, Ordering::Release);
            }
        }
        let mut info = MENUITEMINFOW {
            cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_ID,
            ..std::mem::zeroed()
        };
        // Version is position 0. The hint, when present, is the next item.
        if GetMenuItemInfoW(hmenu, 1, true, &mut info).is_ok() {
            let command_id = info.wID;
            info.fMask = MIIM_FTYPE;
            info.fType = MFT_OWNERDRAW;
            if SetMenuItemInfoW(hmenu, 1, true, &info).is_ok() {
                UPDATE_HINT.lock().command_id = command_id;
            }
        }
    }
}

#[cfg(windows)]
fn invalidate_open_menu() {
    use windows::Win32::Graphics::Gdi::InvalidateRect;
    use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
    use windows::core::{w, PCWSTR};
    unsafe {
        if let Ok(hwnd) = FindWindowW(w!("#32768"), PCWSTR::null()) {
            if !hwnd.0.is_null() {
                let _ = InvalidateRect(hwnd, None, true);
            }
        }
    }
}

#[cfg(not(windows))]
fn install_update_hint_draw(_: isize, _: isize) {}

#[cfg(not(windows))]
fn invalidate_open_menu() {}
