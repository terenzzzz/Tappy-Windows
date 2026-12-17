use once_cell::sync::OnceCell;
use std::env;
use std::path::PathBuf;

/// Runtime config loaded from `.env` (with built-in defaults).
#[derive(Debug, Clone)]
pub struct AppConfig {
    pub dashboard_url: String,
    pub api_base_url: String,
    pub client_id: String,
    pub local_api_port: u16,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            dashboard_url: "http://127.0.0.1:5173".into(),
            api_base_url: "http://127.0.0.1:3847".into(),
            client_id: "windows/1.1.3".into(),
            local_api_port: 19283,
        }
    }
}

static CONFIG: OnceCell<AppConfig> = OnceCell::new();

/// Load `.env` then cache config. Safe to call multiple times.
pub fn load() -> &'static AppConfig {
    CONFIG.get_or_init(|| {
        load_dotenv_files();
        AppConfig {
            dashboard_url: env_string("DASHBOARD_URL", "http://127.0.0.1:5173"),
            api_base_url: env_string("API_BASE_URL", "http://127.0.0.1:3847"),
            client_id: env_string("CLIENT_ID", "windows/1.1.3"),
            local_api_port: env_u16("LOCAL_API_PORT", 19283),
        }
    })
}

pub fn get() -> &'static AppConfig {
    load()
}

pub fn dashboard_url() -> &'static str {
    get().dashboard_url.as_str()
}

pub fn api_base_url() -> &'static str {
    get().api_base_url.as_str()
}

pub fn client_id() -> &'static str {
    get().client_id.as_str()
}

pub fn local_api_port() -> u16 {
    get().local_api_port
}

fn env_string(key: &str, default: &str) -> String {
    env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.to_string())
}

fn env_u16(key: &str, default: u16) -> u16 {
    env::var(key)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

fn load_dotenv_files() {
    // Prefer first existing file; do not override already-set process env.
    for path in dotenv_candidates() {
        if path.is_file() {
            match dotenvy::from_path(&path) {
                Ok(_) => {
                    eprintln!("Tappy: loaded env from {}", path.display());
                    return;
                }
                Err(e) => {
                    eprintln!("Tappy: failed to read {}: {e}", path.display());
                }
            }
        }
    }
    // Fallback: default dotenv search (cwd)
    let _ = dotenvy::dotenv();
}

fn dotenv_candidates() -> Vec<PathBuf> {
    let mut paths = Vec::new();

    // Next to the executable (release / portable)
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            paths.push(dir.join(".env"));
        }
    }

    // Current working directory
    if let Ok(cwd) = env::current_dir() {
        paths.push(cwd.join(".env"));
        paths.push(cwd.join("src-tauri").join(".env"));
        // When running from src-tauri/
        if let Some(parent) = cwd.parent() {
            paths.push(parent.join(".env"));
        }
    }

    // Project-relative: %APPDATA%\Tappy\.env (user override)
    if let Some(data) = dirs::data_dir() {
        paths.push(data.join("Tappy").join(".env"));
    }

    paths
}
