use super::database::Database;
use crate::key_names;
use chrono::{Duration, Local, NaiveDate};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration as StdDuration;

pub type TotalCallback = Arc<dyn Fn(i64) + Send + Sync>;

pub struct KeyCountStore {
    db: Mutex<Database>,
    buffer: Mutex<HashMap<i32, i64>>,
    combo_buffer: Mutex<HashMap<String, (String, i64)>>,
    buffer_day: Mutex<String>,
    today_total: AtomicI64,
    on_total_change: Mutex<Option<TotalCallback>>,
}

impl KeyCountStore {
    pub fn new() -> Result<Arc<Self>, String> {
        let db = Database::open(&Database::db_path())?;
        let day = Self::today_string();
        let total = db.total_for(&day);
        let store = Arc::new(Self {
            db: Mutex::new(db),
            buffer: Mutex::new(HashMap::new()),
            combo_buffer: Mutex::new(HashMap::new()),
            buffer_day: Mutex::new(day),
            today_total: AtomicI64::new(total),
            on_total_change: Mutex::new(None),
        });

        let flush_store = Arc::clone(&store);
        thread::spawn(move || loop {
            thread::sleep(StdDuration::from_secs(5));
            flush_store.flush();
        });

        Ok(store)
    }

    pub fn set_on_total_change(&self, cb: TotalCallback) {
        *self.on_total_change.lock() = Some(cb);
    }

    pub fn today_total(&self) -> i64 {
        self.today_total.load(Ordering::Relaxed)
    }

    pub fn record(&self, key_code: i32) {
        let day = Self::today_string();
        {
            let mut buffer_day = self.buffer_day.lock();
            if day != *buffer_day {
                self.flush_locked();
                *buffer_day = day.clone();
                let total = self.db.lock().total_for(&day);
                self.today_total.store(total, Ordering::Relaxed);
                self.notify_total(total);
            }
        }
        *self.buffer.lock().entry(key_code).or_insert(0) += 1;
        let total = self.today_total.fetch_add(1, Ordering::Relaxed) + 1;
        self.notify_total(total);
    }

    pub fn record_combo(&self, id: String, name: String) {
        let day = Self::today_string();
        {
            let mut buffer_day = self.buffer_day.lock();
            if day != *buffer_day {
                self.flush_locked();
                *buffer_day = day;
            }
        }
        let mut combo_buffer = self.combo_buffer.lock();
        let entry = combo_buffer.entry(id).or_insert((name.clone(), 0));
        entry.0 = name;
        entry.1 += 1;
    }

    pub fn flush(&self) {
        self.flush_locked();
    }

    pub fn snapshot_today_total(&self) -> i64 {
        self.flush_locked();
        let day = Self::today_string();
        let total = self.db.lock().total_for(&day);
        self.today_total.store(total, Ordering::Relaxed);
        self.notify_total(total);
        total
    }

    pub fn summary(&self, day: &str, top: usize) -> (i64, Vec<(i32, String, i64)>) {
        self.flush_locked();
        let counts = self.db.lock().counts_for(day);
        let total: i64 = counts.iter().map(|c| c.2).sum();
        let top_items = counts.into_iter().take(top).collect();
        (total, top_items)
    }

    pub fn counts(&self, day: &str) -> Vec<(i32, String, i64)> {
        self.flush_locked();
        self.db.lock().counts_for(day)
    }

    pub fn combo_counts(&self, day: &str) -> Vec<(String, String, i64)> {
        self.flush_locked();
        self.db.lock().combo_counts_for(day)
    }

    pub fn history(&self, from: &str, to: &str) -> Vec<(String, i64)> {
        self.flush_locked();
        self.db.lock().daily_totals(from, to)
    }

    pub fn key_history(&self, key_code: i32, from: &str, to: &str) -> Vec<(String, i64)> {
        self.flush_locked();
        self.db.lock().key_history(key_code, from, to)
    }

    fn flush_locked(&self) {
        let day = self.buffer_day.lock().clone();
        let items: Vec<(i32, String, i64)> = {
            let mut buffer = self.buffer.lock();
            if buffer.is_empty() {
                Vec::new()
            } else {
                let items = buffer
                    .drain()
                    .map(|(code, count)| (code, key_names::name(code), count))
                    .collect();
                items
            }
        };
        if !items.is_empty() {
            let _ = self.db.lock().apply_upserts(&day, &items);
        }

        let combos: Vec<(String, String, i64)> = {
            let mut combo_buffer = self.combo_buffer.lock();
            if combo_buffer.is_empty() {
                Vec::new()
            } else {
                combo_buffer
                    .drain()
                    .map(|(id, (name, count))| (id, name, count))
                    .collect()
            }
        };
        if !combos.is_empty() {
            let _ = self.db.lock().apply_combo_upserts(&day, &combos);
        }
    }

    fn notify_total(&self, total: i64) {
        if let Some(cb) = self.on_total_change.lock().as_ref() {
            cb(total);
        }
    }

    pub fn today_string() -> String {
        Local::now().format("%Y-%m-%d").to_string()
    }

    pub fn date_offset(day: &str, days: i64) -> String {
        if let Ok(date) = NaiveDate::parse_from_str(day, "%Y-%m-%d") {
            if let Some(shifted) = date.checked_add_signed(Duration::days(days)) {
                return shifted.format("%Y-%m-%d").to_string();
            }
        }
        day.to_string()
    }
}
