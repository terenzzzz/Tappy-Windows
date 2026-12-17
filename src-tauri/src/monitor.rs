use crate::key_names;
use crate::store::{KeyCountStore, MouseButton};
use parking_lot::Mutex;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

#[cfg(windows)]
use windows::core::w;
#[cfg(windows)]
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
#[cfg(windows)]
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
#[cfg(windows)]
use windows::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER,
    RIDEV_INPUTSINK, RID_INPUT, RIM_TYPEKEYBOARD,
};
#[cfg(windows)]
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MapVirtualKeyW, MAPVK_VSC_TO_VK_EX, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN,
    VK_SHIFT,
};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    PostThreadMessageW, RegisterClassExW, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx,
    UnregisterClassW, HHOOK, HWND_MESSAGE, MSLLHOOKSTRUCT, WH_MOUSE_LL, WM_INPUT,
    WNDCLASSEXW, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_QUIT,
    WM_RBUTTONDOWN, WM_XBUTTONDOWN,
};

pub type StateCallback = Arc<dyn Fn() + Send + Sync>;

const WHEEL_DELTA: i32 = 120;
const DISTANCE_FLUSH_MS: u64 = 250;

pub struct InputMonitor {
    store: Arc<KeyCountStore>,
    is_running: AtomicBool,
    is_paused: AtomicBool,
    last_error: Mutex<Option<String>>,
    on_state_change: Mutex<Option<StateCallback>>,
    pending_distance: AtomicI64,
    #[cfg(windows)]
    stop_flag: Arc<AtomicBool>,
    #[cfg(windows)]
    hook_thread_id: AtomicU32,
}

impl InputMonitor {
    pub fn new(store: Arc<KeyCountStore>) -> Arc<Self> {
        Arc::new(Self {
            store,
            is_running: AtomicBool::new(false),
            is_paused: AtomicBool::new(false),
            last_error: Mutex::new(None),
            on_state_change: Mutex::new(None),
            pending_distance: AtomicI64::new(0),
            #[cfg(windows)]
            stop_flag: Arc::new(AtomicBool::new(false)),
            #[cfg(windows)]
            hook_thread_id: AtomicU32::new(0),
        })
    }

    pub fn set_on_state_change(&self, cb: StateCallback) {
        *self.on_state_change.lock() = Some(cb);
    }

    pub fn is_running(&self) -> bool {
        self.is_running.load(Ordering::Relaxed)
    }

    pub fn is_paused(&self) -> bool {
        self.is_paused.load(Ordering::Relaxed)
    }

    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().clone()
    }

    pub fn toggle_paused(&self) {
        let was_paused = self.is_paused.fetch_xor(true, Ordering::Relaxed);
        let now_paused = !was_paused;
        if now_paused {
            self.flush_pending_distance();
            #[cfg(windows)]
            if let Some(state) = HOOK_STATE.lock().as_mut() {
                state.last_mouse = None;
                state.distance_remainder = 0.0;
                state.wheel_remainder = 0;
            }
        }
        self.notify();
    }

    #[cfg(windows)]
    pub fn start(self: &Arc<Self>) -> bool {
        if self.is_running.load(Ordering::Relaxed) {
            self.notify();
            return true;
        }

        self.stop_flag.store(false, Ordering::SeqCst);
        self.pending_distance.store(0, Ordering::Relaxed);
        let monitor = Arc::clone(self);

        thread::spawn(move || {
            let thread_id = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
            monitor.hook_thread_id.store(thread_id, Ordering::SeqCst);

            *HOOK_STATE.lock() = Some(HookState {
                monitor: Arc::clone(&monitor),
                pressed: HashSet::new(),
                last_mouse: None,
                distance_remainder: 0.0,
                wheel_remainder: 0,
            });

            // 键盘使用 Raw Input（而不是 WH_KEYBOARD_LL）：低级键盘钩子在游戏里容易被
            // 系统因超时静默摘除，或被反作弊 / 管理员权限游戏拦截；Raw Input 不受影响。
            let keyboard_window = match create_raw_keyboard_window() {
                Ok(hwnd) => hwnd,
                Err(err) => {
                    monitor.fail_start(format!("无法创建按键监听: {err}"));
                    return;
                }
            };

            let mouse = unsafe {
                SetWindowsHookExW(
                    WH_MOUSE_LL,
                    Some(low_level_mouse_proc),
                    HINSTANCE::default(),
                    0,
                )
            };
            let mouse = match mouse {
                Ok(hook) => hook,
                Err(err) => {
                    destroy_raw_keyboard_window(keyboard_window);
                    monitor.fail_start(format!("无法创建鼠标监听: {err}"));
                    return;
                }
            };

            monitor.is_running.store(true, Ordering::Relaxed);
            monitor.is_paused.store(false, Ordering::Relaxed);
            *monitor.last_error.lock() = None;
            monitor.notify();

            let flusher = {
                let monitor = Arc::clone(&monitor);
                thread::spawn(move || {
                    while !monitor.stop_flag.load(Ordering::SeqCst) {
                        thread::sleep(Duration::from_millis(DISTANCE_FLUSH_MS));
                        if monitor.stop_flag.load(Ordering::SeqCst) {
                            break;
                        }
                        monitor.flush_pending_distance();
                    }
                    monitor.flush_pending_distance();
                })
            };

            while !monitor.stop_flag.load(Ordering::SeqCst) {
                let mut msg = windows::Win32::UI::WindowsAndMessaging::MSG::default();
                let result = unsafe { GetMessageW(&mut msg, None, 0, 0) };
                if result.0 == 0 || result.0 == -1 {
                    break;
                }
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }

            destroy_raw_keyboard_window(keyboard_window);
            let _ = unsafe { UnhookWindowsHookEx(mouse) };
            monitor.stop_flag.store(true, Ordering::SeqCst);
            let _ = flusher.join();
            monitor.flush_pending_distance();
            monitor.is_running.store(false, Ordering::Relaxed);
            monitor.hook_thread_id.store(0, Ordering::SeqCst);
            *HOOK_STATE.lock() = None;
            monitor.notify();
        });

        true
    }

    #[cfg(not(windows))]
    pub fn start(self: &Arc<Self>) -> bool {
        *self.last_error.lock() = Some("仅支持 Windows".into());
        self.notify();
        false
    }

    pub fn stop(&self) {
        #[cfg(windows)]
        {
            self.stop_flag.store(true, Ordering::SeqCst);
            let tid = self.hook_thread_id.load(Ordering::SeqCst);
            if tid != 0 {
                unsafe {
                    let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
                }
            }
            for _ in 0..100 {
                if self.hook_thread_id.load(Ordering::SeqCst) == 0 {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
        }
        self.flush_pending_distance();
        self.is_running.store(false, Ordering::Relaxed);
        self.notify();
    }

    #[cfg(windows)]
    fn fail_start(&self, message: String) {
        *self.last_error.lock() = Some(message);
        self.is_running.store(false, Ordering::Relaxed);
        self.hook_thread_id.store(0, Ordering::SeqCst);
        *HOOK_STATE.lock() = None;
        self.notify();
    }

    fn flush_pending_distance(&self) {
        let pixels = self.pending_distance.swap(0, Ordering::SeqCst);
        if pixels > 0 {
            self.store.record_mouse_distance(pixels);
        }
    }

    fn notify(&self) {
        if let Some(cb) = self.on_state_change.lock().as_ref() {
            cb();
        }
    }
}

#[cfg(windows)]
struct HookState {
    monitor: Arc<InputMonitor>,
    pressed: HashSet<i32>,
    last_mouse: Option<(i32, i32)>,
    distance_remainder: f64,
    wheel_remainder: i32,
}

#[cfg(windows)]
static HOOK_STATE: Mutex<Option<HookState>> = Mutex::new(None);

#[cfg(windows)]
#[cfg(windows)]
const RAW_KEY_BREAK: u16 = 0x01;
#[cfg(windows)]
const RAW_KEY_E0: u16 = 0x02;

#[cfg(windows)]
fn create_raw_keyboard_window() -> Result<HWND, String> {
    unsafe {
        let instance = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(raw_keyboard_wnd_proc),
            hInstance: instance.into(),
            lpszClassName: w!("TappyRawKeyboardSink"),
            ..Default::default()
        };
        // 重复注册（重新开始统计）会返回 0，窗口类已存在时直接复用即可。
        RegisterClassExW(&class);

        let hwnd = CreateWindowExW(
            Default::default(),
            w!("TappyRawKeyboardSink"),
            w!("Tappy Keyboard"),
            Default::default(),
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            None,
            instance,
            None,
        )
        .map_err(|e| e.to_string())?;

        let device = RAWINPUTDEVICE {
            usUsagePage: 0x01, // Generic desktop
            usUsage: 0x06,     // Keyboard
            dwFlags: RIDEV_INPUTSINK, // 即使游戏在前台也能收到
            hwndTarget: hwnd,
        };
        if let Err(e) = RegisterRawInputDevices(
            &[device],
            std::mem::size_of::<RAWINPUTDEVICE>() as u32,
        ) {
            let _ = DestroyWindow(hwnd);
            return Err(e.to_string());
        }
        Ok(hwnd)
    }
}

#[cfg(windows)]
fn destroy_raw_keyboard_window(hwnd: HWND) {
    unsafe {
        let device = RAWINPUTDEVICE {
            usUsagePage: 0x01,
            usUsage: 0x06,
            dwFlags: windows::Win32::UI::Input::RIDEV_REMOVE,
            hwndTarget: HWND::default(),
        };
        let _ = RegisterRawInputDevices(
            &[device],
            std::mem::size_of::<RAWINPUTDEVICE>() as u32,
        );
        let _ = DestroyWindow(hwnd);
        if let Ok(instance) = GetModuleHandleW(None) {
            let _ = UnregisterClassW(w!("TappyRawKeyboardSink"), instance);
        }
    }
}

#[cfg(windows)]
unsafe extern "system" fn raw_keyboard_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_INPUT {
        handle_raw_input(HRAWINPUT(lparam.0 as _));
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

#[cfg(windows)]
unsafe fn handle_raw_input(handle: HRAWINPUT) {
    let mut raw = std::mem::MaybeUninit::<RAWINPUT>::zeroed();
    let mut size = std::mem::size_of::<RAWINPUT>() as u32;
    let copied = GetRawInputData(
        handle,
        RID_INPUT,
        Some(raw.as_mut_ptr() as *mut _),
        &mut size,
        std::mem::size_of::<RAWINPUTHEADER>() as u32,
    );
    if copied == u32::MAX || copied == 0 {
        return;
    }
    let raw = raw.assume_init();
    if raw.header.dwType != RIM_TYPEKEYBOARD.0 {
        return;
    }

    let kb = raw.data.keyboard;
    let vkey = kb.VKey as i32;
    // 0xFF 是特殊/伪造事件；E0+0x2A 是小键盘/方向键产生的伪 Shift。
    if vkey == 0xFF || (kb.MakeCode == 0x2A && kb.Flags & RAW_KEY_E0 != 0) {
        return;
    }

    // Raw Input 对 Shift / Ctrl / Alt 只给通用 VK，这里还原成左右键，和原来的统计口径一致。
    let extended = kb.Flags & RAW_KEY_E0 != 0;
    let vk = match vkey {
        0x10 => {
            let mapped = MapVirtualKeyW(kb.MakeCode as u32, MAPVK_VSC_TO_VK_EX) as i32;
            if mapped == 0xA0 || mapped == 0xA1 {
                mapped
            } else {
                0xA0
            }
        }
        0x11 => {
            if extended {
                0xA3
            } else {
                0xA2
            }
        }
        0x12 => {
            if extended {
                0xA5
            } else {
                0xA4
            }
        }
        other => other,
    };

    handle_key(vk, kb.Flags & RAW_KEY_BREAK == 0);
}

#[cfg(windows)]
fn handle_key(vk: i32, is_down: bool) {
    let record = {
        let mut guard = HOOK_STATE.lock();
        if let Some(state) = guard.as_mut() {
            if is_down {
                let is_repeat = state.pressed.contains(&vk);
                state.pressed.insert(vk);
                if !is_repeat && !state.monitor.is_paused() {
                    Some((Arc::clone(&state.monitor.store), vk))
                } else {
                    None
                }
            } else {
                state.pressed.remove(&vk);
                None
            }
        } else {
            None
        }
    };

    if let Some((store, vk)) = record {
        store.record(vk);
        let ctrl = key_down(VK_CONTROL.0 as i32);
        let alt = key_down(VK_MENU.0 as i32);
        let shift = key_down(VK_SHIFT.0 as i32);
        let win = key_down(VK_LWIN.0 as i32) || key_down(VK_RWIN.0 as i32);
        if let Some((id, name)) = key_names::combo(ctrl, alt, shift, win, vk) {
            store.record_combo(id, name);
        }
    }
}

#[cfg(windows)]
unsafe extern "system" fn low_level_mouse_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 {
        let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        let msg = wparam.0 as u32;
        let x = info.pt.x;
        let y = info.pt.y;

        let action = {
            let mut guard = HOOK_STATE.lock();
            guard.as_mut().and_then(|state| {
                if state.monitor.is_paused() {
                    if is_mouse_motion(msg) {
                        state.last_mouse = Some((x, y));
                        state.distance_remainder = 0.0;
                    }
                    return None;
                }
                match msg {
                    WM_LBUTTONDOWN => Some(MouseAction::Click(MouseButton::Left)),
                    WM_RBUTTONDOWN => Some(MouseAction::Click(MouseButton::Right)),
                    WM_MBUTTONDOWN => Some(MouseAction::Click(MouseButton::Middle)),
                    WM_XBUTTONDOWN => Some(MouseAction::Click(xbutton_kind(info.mouseData))),
                    WM_MOUSEWHEEL => {
                        let delta = wheel_delta(info.mouseData);
                        let (steps, up, next) = apply_wheel(state.wheel_remainder, delta);
                        state.wheel_remainder = next;
                        if steps > 0 {
                            Some(MouseAction::Scroll { up, steps })
                        } else {
                            None
                        }
                    }
                    WM_MOUSEMOVE => {
                        if let Some((px, py)) = state.last_mouse {
                            let (whole, remainder) = distance_pixels(
                                state.distance_remainder,
                                (x - px) as f64,
                                (y - py) as f64,
                            );
                            state.distance_remainder = remainder;
                            if whole > 0 {
                                state.monitor.pending_distance.fetch_add(whole, Ordering::Relaxed);
                            }
                        }
                        state.last_mouse = Some((x, y));
                        None
                    }
                    _ => None,
                }
            })
        };

        if let Some(action) = action {
            let store = {
                let guard = HOOK_STATE.lock();
                guard.as_ref().map(|state| Arc::clone(&state.monitor.store))
            };
            if let Some(store) = store {
                match action {
                    MouseAction::Click(button) => store.record_mouse_click(button),
                    MouseAction::Scroll { up, steps } => {
                        store.record_mouse_scroll(up, steps as i64);
                    }
                }
            }
        }
    }

    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

#[cfg(windows)]
enum MouseAction {
    Click(MouseButton),
    Scroll { up: bool, steps: u32 },
}

#[cfg(windows)]
fn is_mouse_motion(msg: u32) -> bool {
    msg == WM_MOUSEMOVE
}

#[cfg(windows)]
fn key_down(vk: i32) -> bool {
    unsafe { GetAsyncKeyState(vk) as u16 & 0x8000 != 0 }
}

/// XBUTTON1 is Back, XBUTTON2 is Forward — same mapping as the macOS client.
pub(crate) fn xbutton_kind(mouse_data: u32) -> MouseButton {
    match mouse_data >> 16 {
        0x0001 => MouseButton::Back,
        0x0002 => MouseButton::Forward,
        _ => MouseButton::Other,
    }
}

pub(crate) fn wheel_delta(mouse_data: u32) -> i32 {
    (mouse_data >> 16) as i16 as i32
}

/// Accumulate high-resolution wheel deltas into notches of [`WHEEL_DELTA`].
/// Positive steps scroll up.
pub(crate) fn apply_wheel(remainder: i32, delta: i32) -> (u32, bool, i32) {
    let combined = remainder.saturating_add(delta);
    let steps = combined / WHEEL_DELTA;
    let next = combined % WHEEL_DELTA;
    if steps > 0 {
        (steps as u32, true, next)
    } else if steps < 0 {
        ((-steps) as u32, false, next)
    } else {
        (0, true, next)
    }
}

pub(crate) fn distance_pixels(remainder: f64, dx: f64, dy: f64) -> (i64, f64) {
    let distance = (dx * dx + dy * dy).sqrt() + remainder;
    if !distance.is_finite() || distance < 0.0 {
        return (0, 0.0);
    }
    let whole = distance.floor() as i64;
    (whole, distance - whole as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_notches_accumulate_partial_deltas() {
        let (steps, up, rem) = apply_wheel(0, 80);
        assert_eq!((steps, up, rem), (0, true, 80));
        let (steps, up, rem) = apply_wheel(rem, 80);
        assert_eq!((steps, up, rem), (1, true, 40));
        let (steps, up, rem) = apply_wheel(0, -240);
        assert_eq!((steps, up, rem), (2, false, 0));
        let (steps, up, rem) = apply_wheel(-40, -80);
        assert_eq!((steps, up, rem), (1, false, 0));
    }

    #[test]
    fn distance_keeps_subpixel_remainder() {
        let (whole, rem) = distance_pixels(0.0, 3.2, 0.0);
        assert_eq!(whole, 3);
        assert!((rem - 0.2).abs() < 1e-9);
        let (whole, _) = distance_pixels(0.9, 0.2, 0.0);
        assert_eq!(whole, 1);
        assert_eq!(distance_pixels(0.0, f64::NAN, 1.0).0, 0);
    }

    #[test]
    fn xbuttons_match_macos() {
        assert_eq!(xbutton_kind(0x0001 << 16), MouseButton::Back);
        assert_eq!(xbutton_kind(0x0002 << 16), MouseButton::Forward);
        assert_eq!(xbutton_kind(0x0003 << 16), MouseButton::Other);
        assert_eq!(wheel_delta(0x0078 << 16), 120);
        assert_eq!(wheel_delta(((-120i16) as u16 as u32) << 16), -120);
    }
}
