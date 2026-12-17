//! Per-user login autostart via HKCU Run. No admin elevation.
//! Default is on. An explicit off is saved so a later launch does not turn it back on.

use crate::store::database::Database;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "Tappy";

#[derive(Debug, Serialize, Deserialize)]
struct Preference {
    enabled: bool,
}

pub fn is_enabled() -> bool {
    // 管理员模式下自启由计划任务负责，登记表里没有 Run 项。
    if crate::elevation::admin_enabled() {
        return load_preference().unwrap_or(true);
    }
    match stored_command() {
        Ok(Some(value)) => !value.trim().is_empty(),
        _ => false,
    }
}

pub fn set_enabled(enabled: bool) -> Result<(), String> {
    save_preference(enabled)?;
    sync(enabled)
}

/// First launch (or missing preference) turns autostart on. An explicit off stays off.
pub fn apply_default() {
    let enabled = load_preference().unwrap_or(true);
    if load_preference().is_none() {
        let _ = save_preference(true);
    }
    let _ = sync(enabled);
}

/// 按当前偏好重新同步自启方式（普通模式用 HKCU Run，管理员模式用计划任务）。
pub fn resync() {
    let _ = sync(load_preference().unwrap_or(true));
}

fn sync(enabled: bool) -> Result<(), String> {
    if crate::elevation::admin_enabled() {
        // 管理员模式：只靠计划任务，去掉 Run 项，避免登录时再弹 UAC。
        write_registry(false)?;
        if crate::elevation::is_elevated() {
            if enabled {
                crate::elevation::create_task()?;
            } else {
                crate::elevation::delete_task();
            }
        }
        Ok(())
    } else {
        if crate::elevation::is_elevated() {
            crate::elevation::delete_task();
        }
        write_registry(enabled)
    }
}

fn write_registry(enabled: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        let key = run_key()?;
        if enabled {
            key.set_value(VALUE_NAME, &launch_command()?)
                .map_err(|e| format!("无法写入开机自启：{e}"))
        } else {
            match key.delete_value(VALUE_NAME) {
                Ok(()) => Ok(()),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(err) => Err(format!("无法关闭开机自启：{err}")),
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = enabled;
        Err("仅支持 Windows".into())
    }
}

fn preference_path() -> PathBuf {
    Database::support_directory().join("autostart.json")
}

fn load_preference() -> Option<bool> {
    let data = std::fs::read_to_string(preference_path()).ok()?;
    serde_json::from_str::<Preference>(&data)
        .ok()
        .map(|pref| pref.enabled)
}

fn save_preference(enabled: bool) -> Result<(), String> {
    let dir = Database::support_directory();
    std::fs::create_dir_all(&dir).map_err(|e| format!("无法保存开机自启设置：{e}"))?;
    let data = serde_json::to_string_pretty(&Preference { enabled })
        .map_err(|e| format!("无法保存开机自启设置：{e}"))?;
    std::fs::write(preference_path(), data).map_err(|e| format!("无法保存开机自启设置：{e}"))
}

fn launch_command() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("找不到程序路径：{e}"))?;
    Ok(quote_path(&exe))
}

fn quote_path(path: &Path) -> String {
    format!("\"{}\"", path.to_string_lossy())
}

fn same_command(stored: &str, current: &str) -> bool {
    normalize_command(stored) == normalize_command(current)
}

fn normalize_command(raw: &str) -> String {
    raw.trim()
        .trim_matches('"')
        .replace('/', "\\")
        .to_lowercase()
}

#[cfg(windows)]
fn run_key() -> Result<winreg::RegKey, String> {
    winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey_with_flags(RUN_SUBKEY, winreg::enums::KEY_READ | winreg::enums::KEY_WRITE)
        .map_err(|e| format!("无法打开开机启动项：{e}"))
}

#[cfg(windows)]
fn stored_command() -> Result<Option<String>, String> {
    match run_key()?.get_value::<String, _>(VALUE_NAME) {
        Ok(value) => Ok(Some(value)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.to_string()),
    }
}

#[cfg(not(windows))]
fn stored_command() -> Result<Option<String>, String> {
    Ok(None)
}

/// False when another Tappy process already holds the instance mutex.
#[cfg(windows)]
pub fn acquire_single_instance() -> bool {
    use std::sync::atomic::{AtomicIsize, Ordering};
    use windows::core::w;
    use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;

    static INSTANCE_MUTEX: AtomicIsize = AtomicIsize::new(0);

    use windows::Win32::Foundation::ERROR_ACCESS_DENIED;

    // 从普通权限切到管理员权限（或反过来）时，旧实例还在退出中，等它释放互斥体。
    let handoff = std::env::args().any(|arg| arg == crate::elevation::ELEVATED_ARG);
    let attempts = if handoff { 60 } else { 1 };

    for attempt in 0..attempts {
        let acquired = unsafe {
            match CreateMutexW(None, true, w!("Local\\com.tappy.windows")) {
                Ok(handle) => {
                    if GetLastError() == ERROR_ALREADY_EXISTS {
                        let _ = CloseHandle(handle);
                        false
                    } else {
                        INSTANCE_MUTEX.store(handle.0 as isize, Ordering::SeqCst);
                        return true;
                    }
                }
                // 管理员实例创建的互斥体，普通权限进程打不开，同样说明已有实例在运行。
                Err(err) => {
                    if err.code() == ERROR_ACCESS_DENIED.to_hresult() {
                        false
                    } else {
                        return true;
                    }
                }
            }
        };
        if !acquired && attempt + 1 < attempts {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    false
}

#[cfg(not(windows))]
pub fn acquire_single_instance() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_path_survives_spaces() {
        let path = PathBuf::from(r"C:\Users\Jane Doe\Programs\Tappy\tappy.exe");
        assert_eq!(
            quote_path(&path),
            r#""C:\Users\Jane Doe\Programs\Tappy\tappy.exe""#
        );
    }

    #[test]
    fn command_compare_ignores_quotes_and_case() {
        assert!(same_command(
            r#""C:\Local\Programs\Tappy\tappy.exe""#,
            r"c:\local\programs\tappy\tappy.exe"
        ));
        assert!(!same_command(
            r#""C:\Local\Programs\Tappy\tappy.exe""#,
            r#""C:\Other\tappy.exe""#
        ));
    }
}
