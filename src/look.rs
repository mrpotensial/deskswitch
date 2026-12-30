//! Reads rustyfiles' `look.json` (theme, accent, palette colors, font) and falls back to Windows dark/light theme.

use std::fs;
use std::path::PathBuf;
use std::time::SystemTime;

use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub fn colorref(self) -> u32 {
        (self.0 as u32) | ((self.1 as u32) << 8) | ((self.2 as u32) << 16)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Palette {
    pub dark: bool,
    pub bg: Rgb,
    pub card: Rgb,
    pub border: Rgb,
    pub text: Rgb,
    pub muted: Rgb,
    pub accent: Rgb,
    pub accent_text: Rgb,
    pub hover: Rgb,
    pub danger: Rgb,
    pub font: String,
}

impl Palette {
    pub fn dark_default() -> Self {
        Self {
            dark: true,
            bg: Rgb(32, 32, 34),
            card: Rgb(44, 44, 46),
            border: Rgb(68, 68, 72),
            text: Rgb(245, 245, 247),
            muted: Rgb(170, 170, 176),
            accent: Rgb(0, 120, 212),
            accent_text: Rgb(255, 255, 255),
            hover: Rgb(60, 60, 64),
            danger: Rgb(240, 100, 110),
            font: "Segoe UI".into(),
        }
    }

    pub fn light_default() -> Self {
        Self {
            dark: false,
            bg: Rgb(248, 248, 250),
            card: Rgb(255, 255, 255),
            border: Rgb(214, 214, 220),
            text: Rgb(26, 26, 28),
            muted: Rgb(106, 106, 114),
            accent: Rgb(0, 103, 192),
            accent_text: Rgb(255, 255, 255),
            hover: Rgb(232, 232, 238),
            danger: Rgb(200, 48, 56),
            font: "Segoe UI".into(),
        }
    }
}

#[derive(Deserialize)]
struct LookFile {
    theme: Option<String>,
    accent: Option<String>,
    font: Option<String>,
    colors: Option<LookColors>,
}

#[derive(Deserialize)]
struct LookColors {
    card: Option<String>,
    border: Option<String>,
    text: Option<String>,
    text_secondary: Option<String>,
    accent: Option<String>,
    accent_text: Option<String>,
    hover: Option<String>,
    danger: Option<String>,
}

pub fn parse_hex_rgb(s: &str) -> Option<Rgb> {
    let hex = s.trim().strip_prefix('#')?;
    if hex.len() < 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some(Rgb(r, g, b))
}

/// Resolves `look.json` from `RUSTYFILES_LOOK` or two folders above the executable (`<addons>\look.json`).
pub fn look_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("RUSTYFILES_LOOK") {
        let path = PathBuf::from(p);
        if path.is_file() {
            return Some(path);
        }
    }
    let exe = std::env::current_exe().ok()?;
    let candidate = exe.parent()?.parent()?.parent()?.join("look.json");
    if candidate.is_file() {
        return Some(candidate);
    }
    let local = std::env::var_os("LOCALAPPDATA")?;
    let fallback = PathBuf::from(local).join("rustyfiles-addons").join("look.json");
    fallback.is_file().then_some(fallback)
}

pub fn look_mtime(path: &Option<PathBuf>) -> Option<SystemTime> {
    path.as_ref().and_then(|p| fs::metadata(p).ok()).and_then(|m| m.modified().ok())
}

pub fn system_is_dark() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RegGetValueW, RRF_RT_REG_DWORD};
    use windows::core::w;
    let mut val: u32 = 0;
    let mut size: u32 = 4;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut val as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    if status.is_ok() { val == 0 } else { true }
}

pub fn parse_look(json: &str, theme_override: Option<&str>, sys_dark: bool) -> Palette {
    let parsed: Option<LookFile> = serde_json::from_str(json).ok();
    let theme_name = parsed
        .as_ref()
        .and_then(|f| f.theme.as_deref())
        .or(theme_override)
        .unwrap_or("system");
    let (dark, is_black) = match theme_name {
        "light" => (false, false),
        "dark" => (true, false),
        "black" => (true, true),
        _ => (sys_dark, false),
    };
    let mut p = if dark { Palette::dark_default() } else { Palette::light_default() };
    if is_black {
        p.bg = Rgb(0, 0, 0);
        p.card = Rgb(16, 16, 18);
        p.border = Rgb(44, 44, 48);
        p.hover = Rgb(36, 36, 40);
    }
    if let Some(f) = parsed {
        if let Some(font) = f.font.filter(|s| !s.trim().is_empty()) {
            p.font = font;
        }
        if let Some(acc) = f.accent.as_deref().and_then(parse_hex_rgb) {
            p.accent = acc;
        }
        if let Some(c) = f.colors {
            if let Some(v) = c.card.as_deref().and_then(parse_hex_rgb) {
                p.card = v;
                p.bg = v;
            }
            if let Some(v) = c.border.as_deref().and_then(parse_hex_rgb) {
                if !is_black && c.border.as_deref().is_some_and(|s| s.len() <= 7) {
                    p.border = v;
                }
            }
            if let Some(v) = c.text.as_deref().and_then(parse_hex_rgb) {
                p.text = v;
            }
            if let Some(v) = c.text_secondary.as_deref().and_then(parse_hex_rgb) {
                p.muted = v;
            }
            if let Some(v) = c.accent.as_deref().and_then(parse_hex_rgb) {
                p.accent = v;
            }
            if let Some(v) = c.accent_text.as_deref().and_then(parse_hex_rgb) {
                p.accent_text = v;
            }
            if let Some(v) = c.hover.as_deref().and_then(parse_hex_rgb) {
                if c.hover.as_deref().is_some_and(|s| s.len() <= 7) {
                    p.hover = v;
                }
            }
            if let Some(v) = c.danger.as_deref().and_then(parse_hex_rgb) {
                p.danger = v;
            }
        }
    }
    p
}

pub fn load(path: &Option<PathBuf>, theme_override: Option<&str>) -> Palette {
    let sys_dark = system_is_dark();
    if let Some(p) = path
        && let Ok(text) = fs::read_to_string(p)
    {
        return parse_look(&text, theme_override, sys_dark);
    }
    let dark = match theme_override {
        Some("light") => false,
        Some("dark") | Some("black") => true,
        _ => sys_dark,
    };
    let mut pal = if dark { Palette::dark_default() } else { Palette::light_default() };
    if theme_override == Some("black") {
        pal.bg = Rgb(0, 0, 0);
        pal.card = Rgb(16, 16, 18);
    }
    pal
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_look_json_colors_accent_and_font() {
        let json = r##"{
            "theme": "light",
            "accent": "#29F7FF",
            "font": "Inter",
            "colors": { "card": "#FEFEFE", "text": "#101010", "accent_text": "#000000E6" }
        }"##;
        let pal = parse_look(json, None, true);
        assert!(!pal.dark);
        assert_eq!(pal.accent, Rgb(0x29, 0xF7, 0xFF));
        assert_eq!(pal.card, Rgb(0xFE, 0xFE, 0xFE));
        assert_eq!(pal.text, Rgb(0x10, 0x10, 0x10));
        assert_eq!(pal.font, "Inter");
    }

    #[test]
    fn parses_rgb_and_rgba_hex_strings() {
        assert_eq!(parse_hex_rgb("#1a2b3c"), Some(Rgb(0x1a, 0x2b, 0x3c)));
        assert_eq!(parse_hex_rgb("#1a2b3c80"), Some(Rgb(0x1a, 0x2b, 0x3c)));
        assert_eq!(parse_hex_rgb("bad"), None);
    }
}
