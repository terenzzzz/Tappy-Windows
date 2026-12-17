//! Asks the API which desktop build is current. Clicking the prompt downloads
//! the installer, quits this process, silently overwrites the install, then relaunches.

use crate::config;
use parking_lot::Mutex;
use serde::Deserialize;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use url::Url;

const FIRST_DELAY: Duration = Duration::from_secs(8);
const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
const MAX_DOWNLOAD: u64 = 100 * 1024 * 1024;

pub type StateCallback = Arc<dyn Fn() + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvailableUpdate {
    pub version: String,
    pub url: String,
    pub notes: String,
}

pub struct UpdateCheck {
    current: Mutex<String>,
    available: Mutex<Option<AvailableUpdate>>,
    on_state_change: Mutex<Option<StateCallback>>,
    stop_flag: Arc<AtomicBool>,
    applying: AtomicBool,
    installing: AtomicBool,
    received: AtomicU64,
    total: Mutex<Option<u64>>,
    apply_error: Mutex<Option<String>>,
    /// Last reported percent. `-1` means nothing yet, `-2` means indeterminate.
    last_reported: Mutex<i16>,
    last_progress_at: Mutex<Option<Instant>>,
}

impl UpdateCheck {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            current: Mutex::new(String::new()),
            available: Mutex::new(None),
            on_state_change: Mutex::new(None),
            stop_flag: Arc::new(AtomicBool::new(false)),
            applying: AtomicBool::new(false),
            installing: AtomicBool::new(false),
            received: AtomicU64::new(0),
            total: Mutex::new(None),
            apply_error: Mutex::new(None),
            last_reported: Mutex::new(-1),
            last_progress_at: Mutex::new(None),
        })
    }

    pub fn set_current_version(&self, version: impl Into<String>) {
        *self.current.lock() = version.into();
    }

    pub fn current_version(&self) -> String {
        let version = self.current.lock().clone();
        let version = version.trim();
        if version.is_empty() {
            env!("CARGO_PKG_VERSION").to_string()
        } else {
            version.to_string()
        }
    }

    pub fn set_on_state_change(&self, cb: StateCallback) {
        *self.on_state_change.lock() = Some(cb);
    }

    pub fn available(&self) -> Option<AvailableUpdate> {
        self.available.lock().clone()
    }

    pub fn is_applying(&self) -> bool {
        self.applying.load(Ordering::SeqCst)
    }

    pub fn is_downloading(&self) -> bool {
        self.is_applying() && !self.is_installing()
    }

    pub fn is_installing(&self) -> bool {
        self.installing.load(Ordering::SeqCst)
    }

    pub fn ui_version(&self) -> Option<String> {
        self.available().map(|item| item.version)
    }

    pub fn progress_percent(&self) -> Option<u8> {
        download_percent(self.received.load(Ordering::Relaxed), *self.total.lock())
    }

    pub fn apply_error(&self) -> Option<String> {
        self.apply_error.lock().clone()
    }

    pub fn start(self: &Arc<Self>) {
        self.stop_flag.store(false, Ordering::SeqCst);
        let check = Arc::clone(self);
        thread::spawn(move || {
            sleep_interruptible(&check.stop_flag, FIRST_DELAY);
            while !check.stop_flag.load(Ordering::SeqCst) {
                check.check_now();
                sleep_interruptible(&check.stop_flag, CHECK_INTERVAL);
            }
        });
    }

    pub fn stop(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);
    }

    pub fn begin_apply(self: &Arc<Self>, app: AppHandle) -> Result<(), String> {
        let Some(update) = self.available() else {
            return Err("没有可用的更新".into());
        };
        if !is_public_http_url(&update.url) {
            return Err("下载地址无效".into());
        }
        if self.applying.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        self.installing.store(false, Ordering::SeqCst);
        self.received.store(0, Ordering::Relaxed);
        *self.total.lock() = None;
        *self.apply_error.lock() = None;
        *self.last_reported.lock() = -1;
        *self.last_progress_at.lock() = None;
        self.publish(&app);

        let this = Arc::clone(self);
        let user_agent = user_agent(&self.current.lock());
        thread::spawn(move || {
            match download_installer(&update, &user_agent, |received, total| {
                this.note_progress(&app, received, total);
            }) {
                Ok(installer) => {
                    let (install_dir, relaunch) = match install_paths() {
                        Ok(paths) => paths,
                        Err(err) => {
                            this.fail(&app, err);
                            return;
                        }
                    };
                    this.installing.store(true, Ordering::SeqCst);
                    this.publish(&app);
                    if let Err(err) = launch_silent_install(&installer, &install_dir, &relaunch) {
                        this.fail(&app, err);
                        return;
                    }
                    crate::request_exit(&app);
                }
                Err(err) => this.fail(&app, err),
            }
        });
        Ok(())
    }

    fn fail(&self, app: &AppHandle, err: String) {
        eprintln!("Tappy update: {err}");
        *self.apply_error.lock() = Some(err);
        self.installing.store(false, Ordering::SeqCst);
        self.applying.store(false, Ordering::SeqCst);
        self.publish(app);
    }

    fn note_progress(&self, app: &AppHandle, received: u64, total: Option<u64>) {
        self.received.store(received, Ordering::Relaxed);
        *self.total.lock() = total;
        let percent = download_percent(received, total);
        let now = Instant::now();
        let elapsed = self
            .last_progress_at
            .lock()
            .map(|at| now.duration_since(at).as_millis())
            .unwrap_or(u128::MAX);
        let mut last = self.last_reported.lock();
        if !should_report_progress(*last, percent, elapsed) {
            return;
        }
        *last = match percent {
            Some(value) => value as i16,
            None => -2,
        };
        drop(last);
        *self.last_progress_at.lock() = Some(now);
        self.publish(app);
    }

    fn publish(&self, app: &AppHandle) {
        self.notify();
        let _ = app.emit("update-progress", ());
    }

    fn check_now(&self) {
        if self.is_applying() {
            return;
        }
        let current = self.current.lock().clone();
        if current.trim().is_empty() {
            return;
        }
        match fetch_release(&current) {
            Ok(Fetch::None) => self.set_available(None),
            Ok(Fetch::Release(release)) => {
                if is_newer_version(&release.version, &current) && is_public_http_url(&release.url)
                {
                    self.set_available(Some(AvailableUpdate {
                        version: release.version,
                        url: release.url,
                        notes: release.notes,
                    }));
                } else {
                    self.set_available(None);
                }
            }
            Err(err) => {
                // Keep a previously discovered update so a transient failure does not hide it.
                eprintln!("Tappy update check: {err}");
            }
        }
    }

    fn set_available(&self, next: Option<AvailableUpdate>) {
        let changed = {
            let mut guard = self.available.lock();
            if *guard == next {
                false
            } else {
                *guard = next;
                true
            }
        };
        if changed {
            self.notify();
        }
    }

    fn notify(&self) {
        if let Some(cb) = self.on_state_change.lock().as_ref() {
            cb();
        }
    }
}

enum Fetch {
    None,
    Release(ReleasePayload),
}

#[derive(Debug, Deserialize)]
struct ReleasePayload {
    version: String,
    url: String,
    #[serde(default)]
    notes: String,
}

fn fetch_release(version: &str) -> Result<Fetch, String> {
    let base = config::api_base_url().trim_end_matches('/');
    let url = format!("{base}/api/v1/releases/latest?platform=windows");
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())?;
    let response = client
        .get(&url)
        .header(reqwest::header::USER_AGENT, user_agent(version))
        .send()
        .map_err(|e| e.to_string())?;
    let status = response.status().as_u16();
    if status == 404 {
        return Ok(Fetch::None);
    }
    if !(200..300).contains(&status) {
        return Err(format!("status {status}"));
    }
    response.json().map(Fetch::Release).map_err(|e| e.to_string())
}

pub fn is_newer_version(latest: &str, current: &str) -> bool {
    match (parse_version(latest), parse_version(current)) {
        (Some(latest), Some(current)) => latest > current,
        _ => false,
    }
}

pub fn is_public_http_url(raw: &str) -> bool {
    let Ok(url) = Url::parse(raw.trim()) else {
        return false;
    };
    matches!(url.scheme(), "http" | "https") && url.host().is_some()
}

fn parse_version(raw: &str) -> Option<(u64, u64, u64)> {
    let raw = raw.trim().trim_start_matches(['v', 'V']);
    let raw = raw.split(['-', '+']).next().unwrap_or(raw);
    let mut parts = raw.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    Some((major, minor, patch))
}

fn sleep_interruptible(flag: &AtomicBool, total: Duration) {
    let step = Duration::from_secs(1);
    let mut left = total;
    while !left.is_zero() {
        if flag.load(Ordering::SeqCst) {
            return;
        }
        let slice = if left < step { left } else { step };
        thread::sleep(slice);
        left = left.saturating_sub(slice);
    }
}

fn download_percent(received: u64, total: Option<u64>) -> Option<u8> {
    let total = total.filter(|value| *value > 0)?;
    Some(((received.min(total) * 100) / total) as u8)
}

fn looks_like_pe(bytes: &[u8]) -> bool {
    bytes.starts_with(b"MZ")
}

fn user_agent(version: &str) -> String {
    let version = version.trim();
    let version = if version.is_empty() { "0" } else { version };
    format!("Tappy/{version} (Windows)")
}

fn download_installer(
    update: &AvailableUpdate,
    user_agent: &str,
    mut on_progress: impl FnMut(u64, Option<u64>),
) -> Result<PathBuf, String> {
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(10 * 60))
        .build()
        .map_err(|e| format!("无法下载更新：{e}"))?;
    let mut response = client
        .get(&update.url)
        .header(reqwest::header::USER_AGENT, user_agent)
        .send()
        .map_err(|e| format!("无法下载更新：{e}"))?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(format!("下载失败 ({status})"));
    }
    let total = response.content_length();
    if total.is_some_and(|len| len > MAX_DOWNLOAD) {
        return Err("安装包过大".into());
    }

    let file_name = format!(
        "Tappy_{}_x64-setup.exe",
        update
            .version
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '.')
            .collect::<String>()
    );
    let path = std::env::temp_dir().join(file_name);
    let mut file = std::fs::File::create(&path).map_err(|e| format!("无法保存安装包：{e}"))?;
    let mut buf = [0u8; 64 * 1024];
    let mut received = 0u64;
    let mut header = Vec::new();
    loop {
        let n = response
            .read(&mut buf)
            .map_err(|e| format!("下载中断：{e}"))?;
        if n == 0 {
            break;
        }
        received += n as u64;
        if received > MAX_DOWNLOAD {
            drop(file);
            let _ = std::fs::remove_file(&path);
            return Err("安装包过大".into());
        }
        if header.len() < 2 {
            header.extend_from_slice(&buf[..n.min(2 - header.len())]);
        }
        file.write_all(&buf[..n])
            .map_err(|e| format!("无法保存安装包：{e}"))?;
        on_progress(received, total);
    }
    file.flush().map_err(|e| format!("无法保存安装包：{e}"))?;
    drop(file);
    if !looks_like_pe(&header) {
        let _ = std::fs::remove_file(&path);
        return Err("下载的不是安装包，请稍后重试".into());
    }
    Ok(path)
}

fn install_paths() -> Result<(PathBuf, PathBuf), String> {
    let relaunch = std::env::current_exe().map_err(|e| format!("找不到当前程序：{e}"))?;
    let install_dir = relaunch
        .parent()
        .ok_or_else(|| "找不到安装目录".to_string())?
        .to_path_buf();
    Ok((install_dir, relaunch))
}

fn launch_silent_install(installer: &Path, install_dir: &Path, relaunch: &Path) -> Result<(), String> {
    let command = powershell_apply_command(installer, install_dir, relaunch);
    #[cfg(windows)]
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    #[cfg(windows)]
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    #[cfg(windows)]
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

    let build = |breakaway: bool| {
        let mut cmd = Command::new("powershell");
        cmd.args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &command])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let mut flags = CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP;
            if breakaway {
                flags |= CREATE_BREAKAWAY_FROM_JOB;
            }
            cmd.creation_flags(flags);
        }
        #[cfg(not(windows))]
        let _ = breakaway;
        cmd
    };

    // 优先脱离当前 Job，这样本进程退出后安装脚本不会被一起带走。
    // 但由计划任务（管理员模式开机自启）拉起时，所在 Job 不允许脱离，
    // 带 BREAKAWAY 会直接报“拒绝访问”，这时去掉该标志再启动即可。
    match build(true).spawn() {
        Ok(_) => Ok(()),
        Err(_) => build(false)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("无法启动安装程序：{e}")),
    }
}

fn powershell_apply_command(installer: &Path, install_dir: &Path, relaunch: &Path) -> String {
    let installer = ps_quote(&installer.to_string_lossy());
    let relaunch = ps_quote(&relaunch.to_string_lossy());
    let dir = install_dir
        .to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .replace('\'', "''");
    let pid = std::process::id();
    // Wait until this process has actually exited so NSIS can replace the locked exe.
    format!(
        "$targetPid = {pid}; $deadline = (Get-Date).AddSeconds(30); while ((Get-Process -Id $targetPid -ErrorAction SilentlyContinue) -and ((Get-Date) -lt $deadline)) {{ Start-Sleep -Milliseconds 100 }}; Start-Sleep -Milliseconds 200; Start-Process -FilePath {installer} -ArgumentList '/S','/D={dir}' -Wait; Start-Process -FilePath {relaunch}"
    )
}

/// Report the first sample, completion, each 1% step, or at least every 250ms.
pub(crate) fn should_report_progress(last: i16, next: Option<u8>, elapsed_ms: u128) -> bool {
    match next {
        Some(percent) => {
            last < 0 || percent == 100 || percent as i16 - last >= 1 || elapsed_ms >= 250
        }
        None => last != -2,
    }
}

fn ps_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_version_compare() {
        assert!(is_newer_version("1.1.0", "1.0.0"));
        assert!(is_newer_version("1.0.10", "1.0.9"));
        assert!(is_newer_version("2.0.0", "1.9.9"));
        assert!(is_newer_version("v1.2.0", "1.1.9"));
        assert!(!is_newer_version("1.0.0", "1.0.0"));
        assert!(!is_newer_version("1.0.0", "1.0.1"));
        assert!(!is_newer_version("latest", "1.0.0"));
        assert!(!is_newer_version("", "1.0.0"));
    }

    #[test]
    fn only_http_urls_can_be_opened() {
        assert!(is_public_http_url("https://example.com/Tappy_setup.exe"));
        assert!(is_public_http_url("http://127.0.0.1:3847/tappy.exe"));
        assert!(!is_public_http_url("file:///C:/tappy.exe"));
        assert!(!is_public_http_url("javascript:alert(1)"));
        assert!(!is_public_http_url("not a url"));
    }

    #[test]
    fn pe_header_and_progress() {
        assert!(looks_like_pe(b"MZ\x90\x00"));
        assert!(!looks_like_pe(b"<html>"));
        assert!(!looks_like_pe(&[]));
        assert_eq!(download_percent(50, Some(200)), Some(25));
        assert_eq!(download_percent(200, Some(200)), Some(100));
        assert_eq!(download_percent(10, None), None);
    }

    #[test]
    fn silent_install_command_keeps_nsis_dir_unquoted() {
        let installer = Path::new(r"C:\Temp\Tappy_1.1.0_x64-setup.exe");
        let dir = Path::new(r"C:\Users\Jane Doe\AppData\Local\Programs\Tappy");
        let relaunch = dir.join("tappy.exe");
        let command = powershell_apply_command(installer, dir, &relaunch);
        assert!(command.contains("/S"));
        assert!(command.contains(r"/D=C:\Users\Jane Doe\AppData\Local\Programs\Tappy"));
        assert!(command.contains(&format!("$targetPid = {}", std::process::id())));
        assert!(command.contains("Get-Process -Id $targetPid"));
        assert!(command.contains("AddSeconds(30)"));
        assert!(command.contains("Start-Sleep -Milliseconds 200"));
        assert!(!command.contains("Start-Sleep -Seconds 2"));
        assert!(command.contains(r"'C:\Temp\Tappy_1.1.0_x64-setup.exe'"));
    }

    #[test]
    fn progress_reports_are_throttled() {
        assert!(should_report_progress(-1, Some(0), 0));
        assert!(!should_report_progress(0, Some(0), 100));
        assert!(should_report_progress(0, Some(0), 250));
        assert!(should_report_progress(10, Some(11), 0));
        assert!(should_report_progress(99, Some(100), 0));
        assert!(should_report_progress(-1, None, 0));
        assert!(!should_report_progress(-2, None, 1_000));
        assert!(should_report_progress(-2, Some(3), 0));
    }
}
