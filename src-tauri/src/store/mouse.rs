use serde_json::{json, Value};

/// One calendar day's mouse aggregates. Field names match the backend heartbeat `mouse` object.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MouseDayStats {
    pub clicks_left: i64,
    pub clicks_right: i64,
    pub clicks_middle: i64,
    pub clicks_forward: i64,
    pub clicks_back: i64,
    pub clicks_other: i64,
    pub scroll_up: i64,
    pub scroll_down: i64,
    pub distance_px: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Forward,
    Back,
    Other,
}

impl MouseDayStats {
    pub fn clicks_total(&self) -> i64 {
        self.clicks_left
            + self.clicks_right
            + self.clicks_middle
            + self.clicks_forward
            + self.clicks_back
            + self.clicks_other
    }

    pub fn scroll_total(&self) -> i64 {
        self.scroll_up + self.scroll_down
    }

    pub fn has_activity(&self) -> bool {
        self.clicks_total() > 0 || self.scroll_total() > 0 || self.distance_px > 0
    }

    pub fn add_click(&mut self, button: MouseButton) {
        match button {
            MouseButton::Left => self.clicks_left += 1,
            MouseButton::Right => self.clicks_right += 1,
            MouseButton::Middle => self.clicks_middle += 1,
            MouseButton::Forward => self.clicks_forward += 1,
            MouseButton::Back => self.clicks_back += 1,
            MouseButton::Other => self.clicks_other += 1,
        }
    }

    pub fn add_scroll(&mut self, up: bool, count: i64) {
        if count <= 0 {
            return;
        }
        if up {
            self.scroll_up += count;
        } else {
            self.scroll_down += count;
        }
    }

    /// Heartbeat payload omits totals; the backend derives them.
    pub fn to_heartbeat_json(&self) -> Value {
        json!({
            "clicks": {
                "left": self.clicks_left,
                "right": self.clicks_right,
                "middle": self.clicks_middle,
                "forward": self.clicks_forward,
                "back": self.clicks_back,
                "other": self.clicks_other
            },
            "scroll": {
                "up": self.scroll_up,
                "down": self.scroll_down
            },
            "distancePx": self.distance_px
        })
    }

    pub fn to_api_json(&self) -> Value {
        json!({
            "clicks": {
                "left": self.clicks_left,
                "right": self.clicks_right,
                "middle": self.clicks_middle,
                "forward": self.clicks_forward,
                "back": self.clicks_back,
                "other": self.clicks_other,
                "total": self.clicks_total()
            },
            "scroll": {
                "up": self.scroll_up,
                "down": self.scroll_down,
                "total": self.scroll_total()
            },
            "distancePx": self.distance_px
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totals_and_activity() {
        let mut stats = MouseDayStats::default();
        assert!(!stats.has_activity());
        stats.add_click(MouseButton::Back);
        stats.add_scroll(false, 2);
        stats.distance_px = 10;
        assert_eq!(stats.clicks_total(), 1);
        assert_eq!(stats.scroll_total(), 2);
        assert!(stats.has_activity());
        assert_eq!(stats.to_heartbeat_json()["distancePx"], 10);
        assert_eq!(stats.to_api_json()["clicks"]["total"], 1);
    }
}
