use super::config::SyncConfig;
use crate::config;
use crate::device;
use crate::store::KeyCountStore;
use parking_lot::Mutex;
use serde_json::json;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub type StateCallback = Arc<dyn Fn() + Send + Sync>;

pub struct CloudSync {
    store: Arc<KeyCountStore>,
    last_error: Mutex<Option<String>>,
    last_sync_at: Mutex<Option<u64>>,
    last_synced_count: AtomicI64,
    stop_flag: Arc<std::sync::atomic::AtomicBool>,
    on_state_change: Mutex<Option<StateCallback>>,
}

impl CloudSync {
    pub fn new(store: Arc<KeyCountStore>) -> Arc<Self> {
        Arc::new(Self {
            store,
            last_error: Mutex::new(None),
            last_sync_at: Mutex::new(None),
            last_synced_count: AtomicI64::new(0),
            stop_flag: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            on_state_change: Mutex::new(None),
        })
    }

    pub fn set_on_state_change(&self, cb: StateCallback) {
        *self.on_state_change.lock() = Some(cb);
    }

    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().clone()
    }

    pub fn last_sync_at(&self) -> Option<u64> {
        *self.last_sync_at.lock()
    }

    pub fn last_synced_count(&self) -> i64 {
        self.last_synced_count.load(Ordering::Relaxed)
    }

    pub fn start(self: &Arc<Self>) {
        self.stop_flag.store(false, Ordering::SeqCst);
        let sync = Arc::clone(self);
        thread::spawn(move || {
            // First sync after 5s, then every 30s — match macOS.
            thread::sleep(Duration::from_secs(5));
            while !sync.stop_flag.load(Ordering::SeqCst) {
                sync.sync_now();
                for _ in 0..30 {
                    if sync.stop_flag.load(Ordering::SeqCst) {
                        return;
                    }
                    thread::sleep(Duration::from_secs(1));
                }
            }
        });
    }

    pub fn stop(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);
    }

    pub fn sync_now(&self) {
        let config = SyncConfig::load();
        if !config.is_ready() {
            *self.last_error.lock() = None;
            return;
        }

        let day = KeyCountStore::today_string();
        let keys = self.store.counts(&day);
        let combos = self.store.combo_counts(&day);
        let mouse = self.store.mouse_stats(&day);
        if keys.is_empty() && combos.is_empty() && !mouse.has_activity() {
            *self.last_error.lock() = None;
            self.notify();
            return;
        }

        let url = format!("{}/api/v1/heartbeats", config.normalized_base_url());
        let mut payload = json!({
            "day": day,
            "client": config::client_id(),
            "platform": "windows",
            "deviceId": device::device_id(),
            "deviceName": device::device_name(),
            "keys": keys.iter().map(|(code, name, count)| json!({
                "keyCode": code,
                "keyName": name,
                "count": count
            })).collect::<Vec<_>>(),
            "combos": combos.iter().map(|(id, name, count)| json!({
                "comboId": id,
                "comboName": name,
                "count": count
            })).collect::<Vec<_>>(),
        });
        if mouse.has_activity() {
            payload["mouse"] = mouse.to_heartbeat_json();
        }

        let client = match reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
        {
            Ok(c) => c,
            Err(e) => {
                *self.last_error.lock() = Some(e.to_string());
                self.notify();
                return;
            }
        };

        let result = client
            .post(&url)
            .header("Content-Type", "application/json")
            .header("X-Api-Key", config.api_key.trim())
            .header("Authorization", format!("Bearer {}", config.api_key.trim()))
            .json(&payload)
            .send();

        match result {
            Ok(resp) => {
                let status = resp.status().as_u16();
                if status == 401 {
                    *self.last_error.lock() = Some("API Key 无效".into());
                } else if !(200..300).contains(&status) {
                    let body = resp.text().unwrap_or_default();
                    *self.last_error.lock() = Some(format!("同步失败 ({status}) {body}"));
                } else {
                    *self.last_error.lock() = None;
                    *self.last_sync_at.lock() = Some(now_secs());
                    self.last_synced_count
                        .store(keys.len() as i64, Ordering::Relaxed);
                    eprintln!(
                        "Tappy synced {} keys, {} combos, mouse={} for {}",
                        keys.len(),
                        combos.len(),
                        if mouse.has_activity() { "yes" } else { "no" },
                        day
                    );
                }
            }
            Err(e) => {
                *self.last_error.lock() = Some(e.to_string());
                eprintln!("Tappy sync error: {e}");
            }
        }
        self.notify();
    }

    fn notify(&self) {
        if let Some(cb) = self.on_state_change.lock().as_ref() {
            cb();
        }
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
