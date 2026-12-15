use crate::key_names;
use crate::store::KeyCountStore;
use parking_lot::Mutex;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread;

#[cfg(windows)]
use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
#[cfg(windows)]
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx, HHOOK,
    KBDLLHOOKSTRUCT, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

pub type StateCallback = Arc<dyn Fn() + Send + Sync>;

pub struct InputMonitor {
    store: Arc<KeyCountStore>,
    is_running: AtomicBool,
    is_paused: AtomicBool,
    last_error: Mutex<Option<String>>,
    on_state_change: Mutex<Option<StateCallback>>,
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
        self.is_paused.fetch_xor(true, Ordering::Relaxed);
        self.notify();
    }

    #[cfg(windows)]
    pub fn start(self: &Arc<Self>) -> bool {
        if self.is_running.load(Ordering::Relaxed) {
            self.notify();
            return true;
        }

        self.stop_flag.store(false, Ordering::SeqCst);
        let monitor = Arc::clone(self);
        let stop_flag = Arc::clone(&self.stop_flag);

        thread::spawn(move || {
            let thread_id = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
            monitor.hook_thread_id.store(thread_id, Ordering::SeqCst);

            *HOOK_STATE.lock() = Some(HookState {
                monitor: Arc::clone(&monitor),
                pressed: HashSet::new(),
            });

            let hook = unsafe {
                SetWindowsHookExW(
                    WH_KEYBOARD_LL,
                    Some(low_level_keyboard_proc),
                    HINSTANCE::default(),
                    0,
                )
            };

            let hook = match hook {
                Ok(h) => h,
                Err(e) => {
                    *monitor.last_error.lock() = Some(format!("无法创建按键监听: {e}"));
                    monitor.is_running.store(false, Ordering::Relaxed);
                    monitor.hook_thread_id.store(0, Ordering::SeqCst);
                    monitor.notify();
                    *HOOK_STATE.lock() = None;
                    return;
                }
            };

            monitor.is_running.store(true, Ordering::Relaxed);
            monitor.is_paused.store(false, Ordering::Relaxed);
            *monitor.last_error.lock() = None;
            monitor.notify();

            while !stop_flag.load(Ordering::SeqCst) {
                let mut msg = windows::Win32::UI::WindowsAndMessaging::MSG::default();
                let result = unsafe { GetMessageW(&mut msg, None, 0, 0) };
                if result.0 == 0 || result.0 == -1 {
                    break;
                }
            }

            let _ = unsafe { UnhookWindowsHookEx(hook) };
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
        }
        self.is_running.store(false, Ordering::Relaxed);
        self.notify();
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
}

#[cfg(windows)]
static HOOK_STATE: Mutex<Option<HookState>> = Mutex::new(None);

#[cfg(windows)]
unsafe extern "system" fn low_level_keyboard_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 {
        let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let vk = info.vkCode as i32;
        let msg = wparam.0 as u32;

        let mut guard = HOOK_STATE.lock();
        if let Some(state) = guard.as_mut() {
            match msg {
                WM_KEYDOWN | WM_SYSKEYDOWN => {
                    let is_repeat = state.pressed.contains(&vk);
                    state.pressed.insert(vk);

                    if !is_repeat && !state.monitor.is_paused() {
                        let store = Arc::clone(&state.monitor.store);
                        let paused = state.monitor.is_paused();
                        drop(guard);

                        if !paused {
                            store.record(vk);
                            let ctrl = key_down(VK_CONTROL.0 as i32);
                            let alt = key_down(VK_MENU.0 as i32);
                            let shift = key_down(VK_SHIFT.0 as i32);
                            let win = key_down(VK_LWIN.0 as i32) || key_down(VK_RWIN.0 as i32);
                            if let Some((id, name)) = key_names::combo(ctrl, alt, shift, win, vk) {
                                store.record_combo(id, name);
                            }
                        }

                        return CallNextHookEx(HHOOK::default(), code, wparam, lparam);
                    }
                }
                WM_KEYUP | WM_SYSKEYUP => {
                    state.pressed.remove(&vk);
                }
                _ => {}
            }
        }
    }

    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

#[cfg(windows)]
fn key_down(vk: i32) -> bool {
    unsafe { GetAsyncKeyState(vk) as u16 & 0x8000 != 0 }
}
