use super::database::Database;
use super::mouse::{MouseButton, MouseDayStats};
use crate::key_names;
use chrono::{Duration, Local, NaiveDate};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration as StdDuration;

pub type TotalCallback = Arc<dyn Fn(i64) + Send + Sync>;
pub type MouseCallback = Arc<dyn Fn(i64, i64) + Send + Sync>;

pub struct KeyCountStore {
    db: Mutex<Database>,
    buffer: Mutex<HashMap<i32, i64>>,
    combo_buffer: Mutex<HashMap<String, (String, i64)>>,
    mouse_buffer: Mutex<MouseDayStats>,
    buffer_day: Mutex<String>,
    today_total: AtomicI64,
    today_mouse_clicks: AtomicI64,
    today_mouse_scroll: AtomicI64,
    today_mouse_distance: AtomicI64,
    on_total_change: Mutex<Option<TotalCallback>>,
    on_mouse_change: Mutex<Option<MouseCallback>>,
}

impl KeyCountStore {
    pub fn new() -> Result<Arc<Self>, String> {
        let db = Database::open(&Database::db_path())?;
        let day = Self::today_string();
        let total = db.total_for(&day);
        let mouse = db.mouse_stats(&day);
        let store = Arc::new(Self {
            db: Mutex::new(db),
            buffer: Mutex::new(HashMap::new()),
            combo_buffer: Mutex::new(HashMap::new()),
            mouse_buffer: Mutex::new(MouseDayStats::default()),
            buffer_day: Mutex::new(day),
            today_total: AtomicI64::new(total),
            today_mouse_clicks: AtomicI64::new(mouse.clicks_total()),
            today_mouse_scroll: AtomicI64::new(mouse.scroll_total()),
            today_mouse_distance: AtomicI64::new(mouse.distance_px),
            on_total_change: Mutex::new(None),
            on_mouse_change: Mutex::new(None),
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

    pub fn set_on_mouse_change(&self, cb: MouseCallback) {
        *self.on_mouse_change.lock() = Some(cb);
    }

    pub fn today_total(&self) -> i64 {
        self.today_total.load(Ordering::Relaxed)
    }

    pub fn today_mouse_clicks(&self) -> i64 {
        self.today_mouse_clicks.load(Ordering::Relaxed)
    }

    pub fn today_mouse_scroll(&self) -> i64 {
        self.today_mouse_scroll.load(Ordering::Relaxed)
    }

    pub fn today_mouse_distance_px(&self) -> i64 {
        self.today_mouse_distance.load(Ordering::Relaxed)
    }

    pub fn record(&self, key_code: i32) {
        self.roll_day_if_needed();
        *self.buffer.lock().entry(key_code).or_insert(0) += 1;
        let total = self.today_total.fetch_add(1, Ordering::Relaxed) + 1;
        self.notify_total(total);
    }

    pub fn record_combo(&self, id: String, name: String) {
        self.roll_day_if_needed();
        let mut combo_buffer = self.combo_buffer.lock();
        let entry = combo_buffer.entry(id).or_insert((name.clone(), 0));
        entry.0 = name;
        entry.1 += 1;
    }

    pub fn record_mouse_click(&self, button: MouseButton) {
        self.roll_day_if_needed();
        self.mouse_buffer.lock().add_click(button);
        let clicks = self.today_mouse_clicks.fetch_add(1, Ordering::Relaxed) + 1;
        self.notify_mouse(clicks, self.today_mouse_scroll());
    }

    pub fn record_mouse_scroll(&self, up: bool, count: i64) {
        if count <= 0 {
            return;
        }
        self.roll_day_if_needed();
        self.mouse_buffer.lock().add_scroll(up, count);
        let scroll = self.today_mouse_scroll.fetch_add(count, Ordering::Relaxed) + count;
        self.notify_mouse(self.today_mouse_clicks(), scroll);
    }

    pub fn record_mouse_distance(&self, pixels: i64) {
        if pixels <= 0 {
            return;
        }
        self.roll_day_if_needed();
        self.mouse_buffer.lock().distance_px += pixels;
        self.today_mouse_distance
            .fetch_add(pixels, Ordering::Relaxed);
    }

    pub fn flush(&self) {
        self.flush_locked();
    }

    pub fn snapshot_today_total(&self) -> i64 {
        self.flush_locked();
        let day = Self::today_string();
        let (total, mouse) = {
            let db = self.db.lock();
            (db.total_for(&day), db.mouse_stats(&day))
        };
        self.today_total.store(total, Ordering::Relaxed);
        self.today_mouse_clicks
            .store(mouse.clicks_total(), Ordering::Relaxed);
        self.today_mouse_scroll
            .store(mouse.scroll_total(), Ordering::Relaxed);
        self.today_mouse_distance
            .store(mouse.distance_px, Ordering::Relaxed);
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

    pub fn mouse_stats(&self, day: &str) -> MouseDayStats {
        self.flush_locked();
        self.db.lock().mouse_stats(day)
    }

    pub fn history(&self, from: &str, to: &str) -> Vec<(String, i64)> {
        self.flush_locked();
        self.db.lock().daily_totals(from, to)
    }

    pub fn mouse_history(&self, from: &str, to: &str) -> Vec<(String, MouseDayStats)> {
        self.flush_locked();
        self.db.lock().mouse_history(from, to)
    }

    pub fn key_history(&self, key_code: i32, from: &str, to: &str) -> Vec<(String, i64)> {
        self.flush_locked();
        self.db.lock().key_history(key_code, from, to)
    }

    fn roll_day_if_needed(&self) {
        let day = Self::today_string();
        let rolled = {
            let mut buffer_day = self.buffer_day.lock();
            if day == *buffer_day {
                return;
            }
            self.flush_locked();
            *buffer_day = day.clone();
            true
        };
        if rolled {
            self.reload_today_counters(&day);
        }
    }

    fn reload_today_counters(&self, day: &str) {
        let (total, mouse) = {
            let db = self.db.lock();
            (db.total_for(day), db.mouse_stats(day))
        };
        self.today_total.store(total, Ordering::Relaxed);
        self.today_mouse_clicks
            .store(mouse.clicks_total(), Ordering::Relaxed);
        self.today_mouse_scroll
            .store(mouse.scroll_total(), Ordering::Relaxed);
        self.today_mouse_distance
            .store(mouse.distance_px, Ordering::Relaxed);
        self.notify_total(total);
        self.notify_mouse(mouse.clicks_total(), mouse.scroll_total());
    }

    fn flush_locked(&self) {
        let day = self.buffer_day.lock().clone();
        let items: Vec<(i32, String, i64)> = {
            let mut buffer = self.buffer.lock();
            if buffer.is_empty() {
                Vec::new()
            } else {
                buffer
                    .drain()
                    .map(|(code, count)| (code, key_names::name(code), count))
                    .collect()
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

        let mouse = {
            let mut mouse_buffer = self.mouse_buffer.lock();
            if mouse_buffer.has_activity() {
                let delta = mouse_buffer.clone();
                *mouse_buffer = MouseDayStats::default();
                Some(delta)
            } else {
                None
            }
        };
        if let Some(delta) = mouse {
            let _ = self.db.lock().apply_mouse_upsert(&day, &delta);
        }
    }

    fn notify_total(&self, total: i64) {
        if let Some(cb) = self.on_total_change.lock().as_ref() {
            cb(total);
        }
    }

    fn notify_mouse(&self, clicks: i64, scroll: i64) {
        if let Some(cb) = self.on_mouse_change.lock().as_ref() {
            cb(clicks, scroll);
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
