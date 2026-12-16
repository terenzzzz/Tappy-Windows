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
    /// Display name from web login. Empty when the key was pasted manually.
    #[serde(default)]
    pub username: String,
}

impl Default for SyncConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            server_url: config::api_base_url().to_string(),
            api_key: String::new(),
            username: String::new(),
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

#[cfg(test)]
mod tests {
    use super::SyncConfig;

    #[test]
    fn legacy_sync_json_without_username_keeps_api_key() {
        let cfg: SyncConfig = serde_json::from_str(
            r#"{"enabled":true,"serverUrl":"http://127.0.0.1:3847","apiKey":"tp_abc"}"#,
        )
        .unwrap();
        assert!(cfg.enabled);
        assert_eq!(cfg.api_key, "tp_abc");
        assert_eq!(cfg.username, "");
    }
}
