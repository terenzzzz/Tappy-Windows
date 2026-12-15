use crate::store::database::Database;
use once_cell::sync::OnceCell;
use serde::{Deserialize, Serialize};
use std::fs;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceFile {
    device_id: String,
}

static DEVICE_ID: OnceCell<String> = OnceCell::new();

/// Load or create a persistent device UUID under `%APPDATA%\Tappy\device.json`.
pub fn device_id() -> &'static str {
    DEVICE_ID.get_or_init(load_or_create)
}

pub fn device_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "Windows".into())
}

fn file_path() -> std::path::PathBuf {
    Database::support_directory().join("device.json")
}

fn load_or_create() -> String {
    let path = file_path();
    if let Ok(data) = fs::read_to_string(&path) {
        if let Ok(parsed) = serde_json::from_str::<DeviceFile>(&data) {
            let id = parsed.device_id.trim().to_string();
            if is_valid_device_id(&id) {
                return id;
            }
        }
    }

    let id = Uuid::new_v4().to_string();
    let _ = save(&id);
    id
}

fn save(device_id: &str) -> Result<(), String> {
    let dir = Database::support_directory();
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let data = serde_json::to_string_pretty(&DeviceFile {
        device_id: device_id.to_string(),
    })
    .map_err(|e| e.to_string())?;
    fs::write(file_path(), data).map_err(|e| e.to_string())
}

fn is_valid_device_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '-'))
}
