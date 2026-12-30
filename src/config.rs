use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Single source for slider ranges and `normalize()` clamps.
pub const POLL_INTERVAL_RANGE: std::ops::RangeInclusive<f64> = 0.1..=5.0;
pub const MINI_OPACITY_RANGE: std::ops::RangeInclusive<f32> = 0.0..=1.0;
pub const WARN_THRESHOLD_RANGE: std::ops::RangeInclusive<f32> = 10.0..=95.0;
pub const CRIT_THRESHOLD_RANGE: std::ops::RangeInclusive<f32> = 50.0..=100.0;
pub const PIXEL_SHIFT_INTERVAL_RANGE: std::ops::RangeInclusive<u32> = 1..=86400;

fn default_poll_interval() -> f64 {
    1.0
}
fn default_mini_opacity() -> f32 {
    0.85
}
fn default_warn() -> f32 {
    70.0
}
fn default_crit() -> f32 {
    90.0
}
fn default_selected() -> Vec<String> {
    vec!["cpu".into(), "ram".into(), "gpu0".into(), "cpu_temp".into(), "gpu0_temp".into()]
}
fn default_gauge_order() -> Vec<String> {
    default_selected()
}
fn default_expanded() -> bool {
    true
}
fn default_user_zoom() -> f32 {
    1.0
}
fn default_autostart() -> bool {
    false
}
fn default_true() -> bool {
    true
}
fn default_alternate_hotkey() -> String {
    "CTRL+SHIFT+F12".to_string()
}
fn default_pixel_shift_interval() -> u32 {
    60
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default = "default_poll_interval")]
    pub poll_interval_secs: f64,
    #[serde(default = "default_mini_opacity")]
    pub mini_opacity: f32,
    #[serde(default = "default_warn")]
    pub warn_threshold: f32,
    #[serde(default = "default_crit")]
    pub crit_threshold: f32,
    #[serde(default = "default_selected")]
    pub selected: Vec<String>,
    #[serde(default)]
    pub hidden_sparklines: Vec<String>,
    #[serde(default = "default_gauge_order")]
    pub gauge_order: Vec<String>,
    #[serde(default)]
    pub sparkline_order: Vec<String>,
    #[serde(default = "default_expanded")]
    pub expanded: bool,
    #[serde(default)]
    pub window_pos: Option<[f32; 2]>,
    #[serde(default = "default_user_zoom")]
    pub user_zoom: f32,
    #[serde(default = "default_autostart")]
    pub autostart: bool,
    #[serde(default = "default_true")]
    pub show_uptime: bool,
    #[serde(default = "default_true")]
    pub show_processes: bool,
    #[serde(default = "default_true")]
    pub show_battery: bool,
    #[serde(default)]
    pub hidden_gauges: Vec<String>,
    #[serde(default)]
    pub tray_icon: bool,
    #[serde(default = "default_true")]
    pub alternate_mode: bool,
    #[serde(default = "default_alternate_hotkey")]
    pub alternate_hotkey: String,
    #[serde(default)]
    pub pixel_shifting: bool,
    #[serde(default = "default_pixel_shift_interval")]
    pub pixel_shift_interval_secs: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            poll_interval_secs: default_poll_interval(),
            mini_opacity: default_mini_opacity(),
            warn_threshold: default_warn(),
            crit_threshold: default_crit(),
            selected: default_selected(),
            hidden_sparklines: Vec::new(),
            gauge_order: default_gauge_order(),
            sparkline_order: Vec::new(),
            expanded: default_expanded(),
            window_pos: None,
            user_zoom: default_user_zoom(),
            autostart: default_autostart(),
            show_uptime: default_true(),
            show_processes: default_true(),
            show_battery: default_true(),
            hidden_gauges: Vec::new(),
            tray_icon: false,
            alternate_mode: default_true(),
            alternate_hotkey: default_alternate_hotkey(),
            pixel_shifting: false,
            pixel_shift_interval_secs: default_pixel_shift_interval(),
        }
    }
}

fn config_path() -> Option<PathBuf> {
    let appdata = std::env::var("APPDATA").ok()?;
    Some(PathBuf::from(appdata).join("Gauges").join("config.json"))
}

/// Order `ids` by the saved order in `source`, appending any ids not
/// already present (deduplicated, in `ids` order).
fn reorder_from(source: &[String], ids: &[String]) -> Vec<String> {
    let id_set: std::collections::HashSet<&String> = ids.iter().collect();
    let mut seen: std::collections::HashSet<&String> = std::collections::HashSet::new();
    let mut out: Vec<String> = Vec::with_capacity(ids.len());
    for oid in source {
        if id_set.contains(oid) && seen.insert(oid) {
            out.push(oid.clone());
        }
    }
    for id in ids {
        if seen.insert(id) {
            out.push(id.clone());
        }
    }
    out
}

fn toggle_in(list: &mut Vec<String>, id: &str, on: bool) {
    if on {
        if !list.iter().any(|s| s == id) { list.push(id.to_string()); }
    } else {
        list.retain(|s| s != id);
    }
}

impl Settings {
    pub fn normalize(&mut self) {
        self.poll_interval_secs = self
            .poll_interval_secs
            .clamp(*POLL_INTERVAL_RANGE.start(), *POLL_INTERVAL_RANGE.end());
        self.mini_opacity = self
            .mini_opacity
            .clamp(*MINI_OPACITY_RANGE.start(), *MINI_OPACITY_RANGE.end());
        self.warn_threshold = self
            .warn_threshold
            .clamp(*WARN_THRESHOLD_RANGE.start(), *WARN_THRESHOLD_RANGE.end());
        self.crit_threshold = self
            .crit_threshold
            .clamp(*CRIT_THRESHOLD_RANGE.start(), *CRIT_THRESHOLD_RANGE.end());
        if self.crit_threshold <= self.warn_threshold {
            self.crit_threshold = (self.warn_threshold + 1.0).min(100.0);
        }
        self.user_zoom = self.user_zoom.clamp(crate::layout::ZOOM_MIN, crate::layout::ZOOM_MAX);
        self.pixel_shift_interval_secs = self
            .pixel_shift_interval_secs
            .clamp(*PIXEL_SHIFT_INTERVAL_RANGE.start(), *PIXEL_SHIFT_INTERVAL_RANGE.end());
        for list in [
            &mut self.selected,
            &mut self.gauge_order,
            &mut self.sparkline_order,
            &mut self.hidden_sparklines,
            &mut self.hidden_gauges,
        ] {
            let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
            list.retain(|s| seen.insert(s.clone()));
        }
    }

    pub fn load() -> Self {
        let Some(path) = config_path() else {
            return Settings::default();
        };
        let data = match std::fs::read_to_string(&path) {
            Ok(d) => d,
            // First run: no config file yet is expected, not an error.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Settings::default();
            }
            Err(e) => {
                eprintln!("failed to read config {path:?}: {e}");
                return Settings::default();
            }
        };
        match serde_json::from_str::<Settings>(&data) {
            Ok(mut s) => {
                s.normalize();
                s
            }
            Err(e) => {
                eprintln!("failed to parse config {path:?}: {e}");
                Settings::default()
            }
        }
    }

    pub fn save(&self) -> bool {
        let Some(path) = config_path() else {
            return false;
        };
        let Some(dir) = path.parent() else {
            return false;
        };
        if std::fs::create_dir_all(dir).is_err() {
            return false;
        }
        let tmp = dir.join("config.json.tmp");
        let json = match serde_json::to_string_pretty(self) {
            Ok(j) => j,
            Err(_) => return false,
        };
        if std::fs::write(&tmp, json).is_err() {
            return false;
        }
        std::fs::rename(&tmp, &path).is_ok()
    }

    pub fn is_sparkline_hidden(&self, id: &str) -> bool {
        self.hidden_sparklines.iter().any(|s| s == id)
    }

    pub fn reorder_ids(&self, ids: &[String]) -> Vec<String> {
        reorder_from(&self.gauge_order, ids)
    }

    pub fn set_gauge_order(&mut self, order: Vec<String>) {
        self.gauge_order = order;
    }

    /// Rebuild a raw order from a reordered filtered list, preserving
    /// non-filtered (stale) ids in their existing relative positions.
    /// Filtered slots in `raw` are replaced, in order, by `filtered_new`;
    /// stale ids keep their slot; filtered ids in `filtered_new` but not
    /// in `raw` are appended; duplicate raw entries are dropped.
    pub fn rebuild_order(raw: &[String], filtered_new: &[String]) -> Vec<String> {
        let filtered_set: std::collections::HashSet<&str> =
            filtered_new.iter().map(String::as_str).collect();
        let mut out: Vec<String> = Vec::with_capacity(raw.len() + filtered_new.len());
        let mut next_filtered = 0usize;
        let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
        for id in raw {
            if !seen.insert(id.as_str()) {
                continue;
            }
            if filtered_set.contains(id.as_str()) {
                if next_filtered < filtered_new.len() {
                    out.push(filtered_new[next_filtered].clone());
                    next_filtered += 1;
                }
            } else {
                out.push(id.clone());
            }
        }
        while next_filtered < filtered_new.len() {
            out.push(filtered_new[next_filtered].clone());
            next_filtered += 1;
        }
        out
    }

    pub fn reorder_sparkline_ids(&self, ids: &[String]) -> Vec<String> {
        reorder_from(&self.sparkline_order, ids)
    }

    pub fn set_sparkline_hidden(&mut self, id: &str, hidden: bool) {
        toggle_in(&mut self.hidden_sparklines, id, hidden);
    }

    pub fn is_gauge_hidden(&self, id: &str) -> bool {
        self.hidden_gauges.iter().any(|s| s == id)
    }

    pub fn set_gauge_hidden(&mut self, id: &str, hidden: bool) {
        toggle_in(&mut self.hidden_gauges, id, hidden);
    }
}
