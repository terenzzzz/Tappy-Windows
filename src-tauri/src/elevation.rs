//! 管理员模式：让 Tappy 以管理员权限运行，才能统计以管理员身份运行的游戏（如英雄联盟）里的按键。
//!
//! 开启后：
//! - 手动启动时，若已有“最高权限计划任务”，通过任务静默提权，没有则弹一次 UAC。
//! - 开机自启改用计划任务（登录时以最高权限启动，不弹 UAC），不再使用 HKCU Run。

use crate::store::database::Database;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::process::{Command, Stdio};

pub const ELEVATED_ARG: &str = "--elevated";
const TASK_NAME: &str = "Tappy";

#[derive(Debug, Serialize, Deserialize)]
struct Preference {
    enabled: bool,
}

fn preference_path() -> PathBuf {
    Database::support_directory().join("admin_mode.json")
}

/// 是否开启了管理员模式。默认开启；用户在托盘里关闭（或拒绝了 UAC）后会保存为关闭。
pub fn admin_enabled() -> bool {
    std::fs::read_to_string(preference_path())
        .ok()
        .and_then(|data| serde_json::from_str::<Preference>(&data).ok())
        .map(|pref| pref.enabled)
        .unwrap_or(true)
}

pub fn set_admin_enabled(enabled: bool) -> Result<(), String> {
    let dir = Database::support_directory();
    std::fs::create_dir_all(&dir).map_err(|e| format!("无法保存管理员模式设置：{e}"))?;
    let data = serde_json::to_string_pretty(&Preference { enabled })
        .map_err(|e| format!("无法保存管理员模式设置：{e}"))?;
    std::fs::write(preference_path(), data).map_err(|e| format!("无法保存管理员模式设置：{e}"))
}

#[cfg(windows)]
pub fn is_elevated() -> bool {
    use std::ffi::c_void;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut returned = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

#[cfg(not(windows))]
pub fn is_elevated() -> bool {
    false
}

/// 通过 UAC 以管理员身份重新启动自己。用户同意并成功启动返回 true。
#[cfg(windows)]
pub fn relaunch_elevated() -> bool {
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let file = HSTRING::from(exe.to_string_lossy().as_ref());
    let args = HSTRING::from(ELEVATED_ARG);
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("runas"),
            PCWSTR(file.as_ptr()),
            PCWSTR(args.as_ptr()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    result.0 as isize > 32
}

#[cfg(not(windows))]
pub fn relaunch_elevated() -> bool {
    false
}

/// 启动时调用：开启了管理员模式但当前不是管理员时，交给管理员实例并返回 true（当前进程应退出）。
pub fn handoff_if_needed() -> bool {
    if !admin_enabled() || is_elevated() {
        return false;
    }
    // 计划任务 / UAC 拉起的进程带这个参数，避免提权失败时来回循环。
    if std::env::args().any(|arg| arg == ELEVATED_ARG) {
        return false;
    }
    if task_exists() && run_task() {
        return true;
    }
    if relaunch_elevated() {
        return true;
    }
    // 用户拒绝了 UAC：记为关闭，按普通模式继续运行（不再每次启动都弹窗），
    // 之后可在托盘菜单里手动重新开启。
    let _ = set_admin_enabled(false);
    false
}

fn schtasks() -> Command {
    let mut cmd = Command::new("schtasks");
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

pub fn task_exists() -> bool {
    schtasks()
        .args(["/Query", "/TN", TASK_NAME])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn run_task() -> bool {
    schtasks()
        .args(["/Run", "/TN", TASK_NAME])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// 创建“登录时以最高权限启动”的计划任务。需要管理员权限。
pub fn create_task() -> Result<(), String> {
    if !is_elevated() {
        return Err("需要管理员权限才能创建开机任务".into());
    }
    let exe = std::env::current_exe().map_err(|e| format!("找不到程序路径：{e}"))?;
    let user = format!(
        "{}\\{}",
        std::env::var("USERDOMAIN").unwrap_or_default(),
        std::env::var("USERNAME").unwrap_or_default()
    );
    let xml = task_xml(&user, &exe.to_string_lossy());

    let mut bytes: Vec<u8> = vec![0xFF, 0xFE];
    for unit in xml.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    let path = std::env::temp_dir().join("tappy-task.xml");
    std::fs::write(&path, bytes).map_err(|e| format!("无法写入任务文件：{e}"))?;

    let status = schtasks()
        .args(["/Create", "/TN", TASK_NAME, "/XML"])
        .arg(&path)
        .arg("/F")
        .status();
    let _ = std::fs::remove_file(&path);
    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("创建开机任务失败（{s}）")),
        Err(e) => Err(format!("创建开机任务失败：{e}")),
    }
}

pub fn delete_task() {
    if task_exists() {
        let _ = schtasks().args(["/Delete", "/TN", TASK_NAME, "/F"]).status();
    }
}

fn task_xml(user: &str, exe: &str) -> String {
    let user = xml_escape(user);
    let exe = xml_escape(exe);
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Tappy 开机自启（管理员模式）</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{user}</UserId>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{exe}</Command>
      <Arguments>{ELEVATED_ARG}</Arguments>
    </Exec>
  </Actions>
</Task>
"#
    )
}

fn xml_escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_xml_escapes_and_targets_exe() {
        let xml = task_xml(r"PC\a&b", r"C:\Program Files\Tappy\tappy.exe");
        assert!(xml.contains("PC\\a&amp;b"));
        assert!(xml.contains(r"<Command>C:\Program Files\Tappy\tappy.exe</Command>"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(xml.contains("<Arguments>--elevated</Arguments>"));
    }
}
