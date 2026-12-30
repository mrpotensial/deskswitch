//! Persistent settings for DeskSwitch stored in `%APPDATA%\deskswitch\settings.json`.

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PillSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl PillSize {
    pub fn scale(self) -> f32 {
        match self {
            PillSize::Small => 0.88,
            PillSize::Medium => 1.0,
            PillSize::Large => 1.22,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Orientation {
    #[default]
    Horizontal,
    Vertical,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub size: PillSize,
    /// Continuous pill scale factor (`0.75..=1.60`). When absent in older configs, falls back to `size.scale()`.
    pub scale: Option<f32>,
    /// Pill background opacity percentage (`20..=100`).
    pub opacity: u8,
    /// When `false`, only the arrows and desktop badge icon are drawn with no card background/shadow.
    pub show_background: bool,
    /// Keeps the pill above other topmost windows (such as the Dock).
    pub always_on_top: bool,
    /// Disables Windows' desktop/window switch animations (`SPI_SETCLIENTAREAANIMATION`).
    pub disable_animations: bool,
    /// When `true`, clicking the center desktop badge opens Task View directly instead of the popup.
    pub center_opens_task_view: bool,
    pub orientation: Orientation,
    pub show_number: bool,
    pub show_arrows: bool,
    pub lock_position: bool,
    pub start_with_windows: bool,
    pub start_with_rustyfiles: bool,
    pub exit_with_rustyfiles: bool,
    pub x: Option<i32>,
    pub y: Option<i32>,
}

impl Settings {
    pub fn effective_scale(&self) -> f32 {
        self.scale.unwrap_or_else(|| self.size.scale()).clamp(0.75, 1.60)
    }

    pub fn effective_opacity(&self) -> u8 {
        self.opacity.clamp(20, 100)
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            size: PillSize::Medium,
            scale: Some(1.0),
            opacity: 97,
            show_background: true,
            always_on_top: true,
            disable_animations: false,
            center_opens_task_view: false,
            orientation: Orientation::Horizontal,
            show_number: true,
            show_arrows: true,
            lock_position: false,
            start_with_windows: false,
            start_with_rustyfiles: false,
            exit_with_rustyfiles: false,
            x: None,
            y: None,
        }
    }
}

pub fn settings_path() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(base).join("deskswitch").join("settings.json"))
}

pub fn load() -> Settings {
    let Some(path) = settings_path() else {
        return Settings::default();
    };
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save(s: &Settings) {
    let Some(path) = settings_path() else { return };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(s) {
        let tmp = path.with_extension("json.tmp");
        if fs::write(&tmp, json).is_ok() {
            let _ = fs::rename(tmp, path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_keep_autostart_options_off_and_pill_compact() {
        let s = Settings::default();
        assert!(!s.start_with_windows);
        assert!(!s.start_with_rustyfiles);
        assert!(!s.exit_with_rustyfiles);
        assert!(s.show_number);
        assert!(s.show_arrows);
        assert!(s.show_background);
        assert!(s.always_on_top);
        assert_eq!(s.effective_opacity(), 97);
        assert_eq!(s.effective_scale(), 1.0);
        assert_eq!(s.size, PillSize::Medium);
        assert_eq!(s.orientation, Orientation::Horizontal);
    }

    #[test]
    fn round_trips_json_and_ignores_unknown_fields() {
        let raw = r#"{"size":"large","orientation":"vertical","show_number":false,"future_field":123}"#;
        let s: Settings = serde_json::from_str(raw).unwrap();
        assert_eq!(s.size, PillSize::Large);
        assert_eq!(s.orientation, Orientation::Vertical);
        assert!(!s.show_number);
        assert!(s.show_arrows);
    }
}
