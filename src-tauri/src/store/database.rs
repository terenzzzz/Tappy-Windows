use super::mouse::MouseDayStats;
use rusqlite::{params, Connection};
use std::path::{Path, PathBuf};

pub struct Database {
    conn: Connection,
}

impl Database {
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let conn = Connection::open(path).map_err(|e| e.to_string())?;
        let db = Self { conn };
        db.migrate()?;
        Ok(db)
    }

    pub fn support_directory() -> PathBuf {
        dirs::data_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Tappy")
    }

    pub fn db_path() -> PathBuf {
        Self::support_directory().join("tappy.sqlite")
    }

    fn migrate(&self) -> Result<(), String> {
        self.conn
            .execute_batch(
                r#"
                CREATE TABLE IF NOT EXISTS daily_key_counts (
                  day TEXT NOT NULL,
                  key_code INTEGER NOT NULL,
                  key_name TEXT NOT NULL,
                  count INTEGER NOT NULL DEFAULT 0,
                  PRIMARY KEY (day, key_code)
                );
                CREATE TABLE IF NOT EXISTS daily_combo_counts (
                  day TEXT NOT NULL,
                  combo_id TEXT NOT NULL,
                  combo_name TEXT NOT NULL,
                  count INTEGER NOT NULL DEFAULT 0,
                  PRIMARY KEY (day, combo_id)
                );
                CREATE TABLE IF NOT EXISTS meta (
                  key TEXT PRIMARY KEY,
                  value TEXT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS daily_mouse_stats (
                  day TEXT PRIMARY KEY,
                  clicks_left INTEGER NOT NULL DEFAULT 0,
                  clicks_right INTEGER NOT NULL DEFAULT 0,
                  clicks_middle INTEGER NOT NULL DEFAULT 0,
                  clicks_forward INTEGER NOT NULL DEFAULT 0,
                  clicks_back INTEGER NOT NULL DEFAULT 0,
                  clicks_other INTEGER NOT NULL DEFAULT 0,
                  scroll_up INTEGER NOT NULL DEFAULT 0,
                  scroll_down INTEGER NOT NULL DEFAULT 0,
                  distance_px INTEGER NOT NULL DEFAULT 0
                );
                "#,
            )
            .map_err(|e| e.to_string())?;
        // Older builds may predate forward/back, or only have a combined clicks_side column.
        for sql in [
            "ALTER TABLE daily_mouse_stats ADD COLUMN clicks_forward INTEGER NOT NULL DEFAULT 0;",
            "ALTER TABLE daily_mouse_stats ADD COLUMN clicks_back INTEGER NOT NULL DEFAULT 0;",
            "ALTER TABLE daily_mouse_stats ADD COLUMN clicks_side INTEGER NOT NULL DEFAULT 0;",
        ] {
            let _ = self.conn.execute(sql, []);
        }
        let _ = self.conn.execute(
            r#"
            UPDATE daily_mouse_stats
            SET clicks_back = clicks_back + clicks_side,
                clicks_side = 0
            WHERE clicks_side > 0;
            "#,
            [],
        );
        Ok(())
    }

    pub fn apply_upserts(
        &self,
        day: &str,
        counts: &[(i32, String, i64)],
    ) -> Result<(), String> {
        if counts.is_empty() {
            return Ok(());
        }
        let tx = self.conn.unchecked_transaction().map_err(|e| e.to_string())?;
        {
            let mut stmt = tx
                .prepare(
                    r#"
                    INSERT INTO daily_key_counts (day, key_code, key_name, count)
                    VALUES (?1, ?2, ?3, ?4)
                    ON CONFLICT(day, key_code) DO UPDATE SET
                      count = count + excluded.count,
                      key_name = excluded.key_name;
                    "#,
                )
                .map_err(|e| e.to_string())?;
            for (key_code, key_name, count) in counts {
                stmt.execute(params![day, key_code, key_name, count])
                    .map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn apply_combo_upserts(
        &self,
        day: &str,
        counts: &[(String, String, i64)],
    ) -> Result<(), String> {
        if counts.is_empty() {
            return Ok(());
        }
        let tx = self.conn.unchecked_transaction().map_err(|e| e.to_string())?;
        {
            let mut stmt = tx
                .prepare(
                    r#"
                    INSERT INTO daily_combo_counts (day, combo_id, combo_name, count)
                    VALUES (?1, ?2, ?3, ?4)
                    ON CONFLICT(day, combo_id) DO UPDATE SET
                      count = count + excluded.count,
                      combo_name = excluded.combo_name;
                    "#,
                )
                .map_err(|e| e.to_string())?;
            for (combo_id, combo_name, count) in counts {
                stmt.execute(params![day, combo_id, combo_name, count])
                    .map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn total_for(&self, day: &str) -> i64 {
        self.conn
            .query_row(
                "SELECT COALESCE(SUM(count), 0) FROM daily_key_counts WHERE day = ?1;",
                params![day],
                |row| row.get(0),
            )
            .unwrap_or(0)
    }

    pub fn counts_for(&self, day: &str) -> Vec<(i32, String, i64)> {
        let mut stmt = match self.conn.prepare(
            "SELECT key_code, key_name, count FROM daily_key_counts WHERE day = ?1 ORDER BY count DESC;",
        ) {
            Ok(s) => s,
            Err(_) => return vec![],
        };
        let rows = stmt
            .query_map(params![day], |row| {
                Ok((row.get::<_, i32>(0)?, row.get::<_, String>(1)?, row.get::<_, i64>(2)?))
            })
            .ok();
        match rows {
            Some(iter) => iter.filter_map(|r| r.ok()).collect(),
            None => vec![],
        }
    }

    pub fn combo_counts_for(&self, day: &str) -> Vec<(String, String, i64)> {
        let mut stmt = match self.conn.prepare(
            "SELECT combo_id, combo_name, count FROM daily_combo_counts WHERE day = ?1 ORDER BY count DESC;",
        ) {
            Ok(s) => s,
            Err(_) => return vec![],
        };
        let rows = stmt
            .query_map(params![day], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })
            .ok();
        match rows {
            Some(iter) => iter.filter_map(|r| r.ok()).collect(),
            None => vec![],
        }
    }

    pub fn daily_totals(&self, from: &str, to: &str) -> Vec<(String, i64)> {
        let mut stmt = match self.conn.prepare(
            r#"
            SELECT day, SUM(count) AS total
            FROM daily_key_counts
            WHERE day >= ?1 AND day <= ?2
            GROUP BY day
            ORDER BY day ASC;
            "#,
        ) {
            Ok(s) => s,
            Err(_) => return vec![],
        };
        let rows = stmt
            .query_map(params![from, to], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .ok();
        match rows {
            Some(iter) => iter.filter_map(|r| r.ok()).collect(),
            None => vec![],
        }
    }

    pub fn apply_mouse_upsert(&self, day: &str, delta: &MouseDayStats) -> Result<(), String> {
        if !delta.has_activity() {
            return Ok(());
        }
        self.conn
            .execute(
                r#"
                INSERT INTO daily_mouse_stats (
                  day, clicks_left, clicks_right, clicks_middle, clicks_forward, clicks_back, clicks_other,
                  scroll_up, scroll_down, distance_px
                )
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                ON CONFLICT(day) DO UPDATE SET
                  clicks_left = clicks_left + excluded.clicks_left,
                  clicks_right = clicks_right + excluded.clicks_right,
                  clicks_middle = clicks_middle + excluded.clicks_middle,
                  clicks_forward = clicks_forward + excluded.clicks_forward,
                  clicks_back = clicks_back + excluded.clicks_back,
                  clicks_other = clicks_other + excluded.clicks_other,
                  scroll_up = scroll_up + excluded.scroll_up,
                  scroll_down = scroll_down + excluded.scroll_down,
                  distance_px = distance_px + excluded.distance_px;
                "#,
                params![
                    day,
                    delta.clicks_left,
                    delta.clicks_right,
                    delta.clicks_middle,
                    delta.clicks_forward,
                    delta.clicks_back,
                    delta.clicks_other,
                    delta.scroll_up,
                    delta.scroll_down,
                    delta.distance_px
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn mouse_stats(&self, day: &str) -> MouseDayStats {
        self.conn
            .query_row(
                r#"
                SELECT clicks_left, clicks_right, clicks_middle, clicks_forward, clicks_back, clicks_other,
                       scroll_up, scroll_down, distance_px
                FROM daily_mouse_stats
                WHERE day = ?1;
                "#,
                params![day],
                map_mouse_row,
            )
            .unwrap_or_default()
    }

    pub fn mouse_history(&self, from: &str, to: &str) -> Vec<(String, MouseDayStats)> {
        let mut stmt = match self.conn.prepare(
            r#"
            SELECT day, clicks_left, clicks_right, clicks_middle, clicks_forward, clicks_back, clicks_other,
                   scroll_up, scroll_down, distance_px
            FROM daily_mouse_stats
            WHERE day >= ?1 AND day <= ?2
            ORDER BY day ASC;
            "#,
        ) {
            Ok(s) => s,
            Err(_) => return vec![],
        };
        let rows = stmt
            .query_map(params![from, to], |row| {
                Ok((row.get::<_, String>(0)?, map_mouse_row_at(row, 1)?))
            })
            .ok();
        match rows {
            Some(iter) => iter.filter_map(|r| r.ok()).collect(),
            None => vec![],
        }
    }

    pub fn key_history(&self, key_code: i32, from: &str, to: &str) -> Vec<(String, i64)> {
        let mut stmt = match self.conn.prepare(
            r#"
            SELECT day, count
            FROM daily_key_counts
            WHERE key_code = ?1 AND day >= ?2 AND day <= ?3
            ORDER BY day ASC;
            "#,
        ) {
            Ok(s) => s,
            Err(_) => return vec![],
        };
        let rows = stmt
            .query_map(params![key_code, from, to], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .ok();
        match rows {
            Some(iter) => iter.filter_map(|r| r.ok()).collect(),
            None => vec![],
        }
    }
}

fn map_mouse_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MouseDayStats> {
    map_mouse_row_at(row, 0)
}

fn map_mouse_row_at(row: &rusqlite::Row<'_>, start: usize) -> rusqlite::Result<MouseDayStats> {
    Ok(MouseDayStats {
        clicks_left: row.get(start)?,
        clicks_right: row.get(start + 1)?,
        clicks_middle: row.get(start + 2)?,
        clicks_forward: row.get(start + 3)?,
        clicks_back: row.get(start + 4)?,
        clicks_other: row.get(start + 5)?,
        scroll_up: row.get(start + 6)?,
        scroll_down: row.get(start + 7)?,
        distance_px: row.get(start + 8)?,
    })
}
