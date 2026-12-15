use crate::config;
use crate::store::database::Database;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SyncConfig {
    pub enabled: bool,
    pub server_url: String,
    pub api_key: String,
}

impl Default for SyncConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            server_url: config::api_base_url().to_string(),
            api_key: String::new(),
        }
    }
}

impl SyncConfig {
    fn file_path() -> PathBuf {
        Database::support_directory().join("sync.json")
    }

    pub fn load() -> Self {
        let path = Self::file_path();
        match fs::read_to_string(&path) {
            Ok(data) => serde_json::from_str(&data).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let dir = Database::support_directory();
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let data = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(Self::file_path(), data).map_err(|e| e.to_string())
    }

    pub fn normalized_base_url(&self) -> String {
        let raw = self.server_url.trim();
        let value = if raw.is_empty() {
            config::api_base_url()
        } else {
            raw
        };
        value.trim_end_matches('/').to_string()
    }

    pub fn is_ready(&self) -> bool {
        self.enabled
            && !self.normalized_base_url().is_empty()
            && !self.api_key.trim().is_empty()
    }
}
