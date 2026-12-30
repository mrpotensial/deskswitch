//! Reads Windows' virtual desktops from the registry, renames them, and sends balanced `SendInput` chords.

use std::time::Duration;

use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
    RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW, RegGetValueW, RegSetValueExW,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY,
};
use windows::core::PCWSTR;

const KEY_VD: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\VirtualDesktops";

pub const VK_LWIN: u16 = 0x5B;
pub const VK_LCONTROL: u16 = 0xA2;
pub const VK_TAB: u16 = 0x09;
pub const VK_LEFT: u16 = 0x25;
pub const VK_RIGHT: u16 = 0x27;
pub const VK_D: u16 = 0x44;
pub const VK_F4: u16 = 0x73;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopEntry {
    pub index: usize,
    pub guid: String,
    pub name: Option<String>,
    pub current: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub items: Vec<DesktopEntry>,
    pub current_index: usize,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            items: vec![DesktopEntry {
                index: 0,
                guid: String::new(),
                name: None,
                current: true,
            }],
            current_index: 0,
        }
    }
}

impl DesktopEntry {
    pub fn display_name(&self) -> String {
        match self.name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(n) => n.to_string(),
            None => format!("Desktop {}", self.index + 1),
        }
    }
}

pub fn guid_string(b: &[u8]) -> Option<String> {
    let b: &[u8; 16] = b.try_into().ok()?;
    let d1 = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    let d2 = u16::from_le_bytes([b[4], b[5]]);
    let d3 = u16::from_le_bytes([b[6], b[7]]);
    Some(format!(
        "{{{d1:08x}-{d2:04x}-{d3:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}}}",
        b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    ))
}

pub fn parse_snapshot(
    ids_bytes: Option<&[u8]>,
    current_bytes: Option<&[u8]>,
    read_name: impl Fn(&str) -> Option<String>,
) -> Snapshot {
    let guids: Vec<String> = ids_bytes
        .map(|b| b.chunks_exact(16).filter_map(guid_string).collect())
        .unwrap_or_default();
    if guids.is_empty() {
        return Snapshot::default();
    }
    let current_guid = current_bytes.and_then(guid_string);
    let current_index = current_guid
        .as_deref()
        .and_then(|cur| guids.iter().position(|g| g.eq_ignore_ascii_case(cur)))
        .unwrap_or(0);
    let items = guids
        .into_iter()
        .enumerate()
        .map(|(index, guid)| {
            let name = read_name(&guid).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            DesktopEntry { index, guid, name, current: index == current_index }
        })
        .collect();
    Snapshot { items, current_index }
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn current_session_id() -> u32 {
    let mut sid = 0u32;
    let _ = unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut sid) };
    sid
}

fn read_reg_binary(subkey: &str, value: &str) -> Option<Vec<u8>> {
    let sub_w = to_wide(subkey);
    let val_w = to_wide(value);
    let mut len: u32 = 0;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(sub_w.as_ptr()),
            PCWSTR(val_w.as_ptr()),
            RRF_RT_REG_BINARY,
            None,
            None,
            Some(&mut len),
        )
    };
    if r.is_err() || len == 0 {
        return None;
    }
    let mut buf = vec![0u8; len as usize];
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(sub_w.as_ptr()),
            PCWSTR(val_w.as_ptr()),
            RRF_RT_REG_BINARY,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut len),
        )
    };
    r.is_ok().then(|| {
        buf.truncate(len as usize);
        buf
    })
}

fn read_reg_string(subkey: &str, value: &str) -> Option<String> {
    let sub_w = to_wide(subkey);
    let val_w = to_wide(value);
    let mut len: u32 = 0;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(sub_w.as_ptr()),
            PCWSTR(val_w.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut len),
        )
    };
    if r.is_err() || len < 2 {
        return None;
    }
    let mut buf = vec![0u16; (len as usize) / 2 + 1];
    let mut bytes = len;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(sub_w.as_ptr()),
            PCWSTR(val_w.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut bytes),
        )
    };
    if r.is_err() {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]))
}

pub fn read_snapshot() -> Snapshot {
    let ids = read_reg_binary(KEY_VD, "VirtualDesktopIDs");
    let current = read_reg_binary(KEY_VD, "CurrentVirtualDesktop").or_else(|| {
        let win10_key = format!(
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\SessionInfo\{}\VirtualDesktops",
            current_session_id()
        );
        read_reg_binary(&win10_key, "CurrentVirtualDesktop")
    });
    parse_snapshot(ids.as_deref(), current.as_deref(), |guid| {
        let sub = format!(r"{KEY_VD}\Desktops\{guid}");
        read_reg_string(&sub, "Name")
    })
}

/// Writes the custom name of a virtual desktop to Windows' registry key so Explorer & Task View stay in sync.
pub fn rename_desktop(guid: &str, new_name: &str) -> bool {
    if guid.trim().is_empty() {
        return false;
    }
    let sub = format!(r"{KEY_VD}\Desktops\{guid}");
    let sub_w = to_wide(&sub);
    let val_w = to_wide("Name");
    let trimmed = new_name.trim();
    let data_w = to_wide(trimmed);
    let bytes = unsafe {
        std::slice::from_raw_parts(data_w.as_ptr() as *const u8, data_w.len() * size_of::<u16>())
    };
    let mut hkey = HKEY::default();
    let opened = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub_w.as_ptr()),
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_READ | KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
    };
    if opened.is_err() {
        return false;
    }
    let ok = unsafe { RegSetValueExW(hkey, PCWSTR(val_w.as_ptr()), None, REG_SZ, Some(bytes)) }.is_ok();
    let _ = unsafe { RegCloseKey(hkey) };
    ok
}

#[cfg(test)]
#[allow(dead_code)]
pub fn can_open_vd_key() -> bool {
    use windows::Win32::System::Registry::RegOpenKeyExW;
    let sub_w = to_wide(KEY_VD);
    let mut hkey = HKEY::default();
    let ok = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sub_w.as_ptr()), None, KEY_READ, &mut hkey) }.is_ok();
    if ok {
        let _ = unsafe { RegCloseKey(hkey) };
    }
    ok
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyStep {
    pub vk: u16,
    pub up: bool,
}

pub const fn is_extended(vk: u16) -> bool {
    matches!(vk, VK_LWIN | VK_LEFT | VK_RIGHT)
}

pub fn win_ctrl_chord(key: u16) -> [KeyStep; 6] {
    [
        KeyStep { vk: VK_LWIN, up: false },
        KeyStep { vk: VK_LCONTROL, up: false },
        KeyStep { vk: key, up: false },
        KeyStep { vk: key, up: true },
        KeyStep { vk: VK_LCONTROL, up: true },
        KeyStep { vk: VK_LWIN, up: true },
    ]
}

pub fn send(steps: &[KeyStep]) -> bool {
    let inputs: Vec<INPUT> = steps
        .iter()
        .map(|s| {
            let mut flags = if is_extended(s.vk) { KEYEVENTF_EXTENDEDKEY.0 } else { 0 };
            if s.up {
                flags |= KEYEVENTF_KEYUP.0;
            }
            let scan = unsafe {
                windows::Win32::UI::Input::KeyboardAndMouse::MapVirtualKeyW(s.vk as u32, windows::Win32::UI::Input::KeyboardAndMouse::MAPVK_VK_TO_VSC)
            } as u16;
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(s.vk),
                        wScan: scan,
                        dwFlags: KEYBD_EVENT_FLAGS(flags),
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            }
        })
        .collect();
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) as usize == inputs.len() }
}

pub fn previous_desktop() -> bool {
    send(&win_ctrl_chord(VK_LEFT))
}

pub fn next_desktop() -> bool {
    send(&win_ctrl_chord(VK_RIGHT))
}

pub fn new_desktop() -> bool {
    send(&win_ctrl_chord(VK_D))
}

pub fn close_desktop() -> bool {
    send(&win_ctrl_chord(VK_F4))
}

pub fn task_view() -> bool {
    send(&[
        KeyStep { vk: VK_LWIN, up: false },
        KeyStep { vk: VK_TAB, up: false },
        KeyStep { vk: VK_TAB, up: true },
        KeyStep { vk: VK_LWIN, up: true },
    ])
}

/// Toggles Windows' virtual desktop & window animations using both `SPI_SETANIMATION`
/// (`ANIMATIONINFO.iMinAnimate`, which controls the virtual desktop slide transition on
/// Windows 10/11) and `SPI_SETCLIENTAREAANIMATION`. Takes effect immediately without
/// administrator rights or a reboot.
pub fn set_windows_animations(enabled: bool) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        ANIMATIONINFO, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SPI_SETANIMATION,
        SPI_SETCLIENTAREAANIMATION, SystemParametersInfoW,
    };
    let mut anim = ANIMATIONINFO {
        cbSize: size_of::<ANIMATIONINFO>() as u32,
        iMinAnimate: if enabled { 1 } else { 0 },
    };
    let ok_anim = unsafe {
        SystemParametersInfoW(
            SPI_SETANIMATION,
            size_of::<ANIMATIONINFO>() as u32,
            Some(&mut anim as *mut ANIMATIONINFO as *mut core::ffi::c_void),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
        .is_ok()
    };
    let val: usize = if enabled { 1 } else { 0 };
    let ok_client = unsafe {
        SystemParametersInfoW(
            SPI_SETCLIENTAREAANIMATION,
            0,
            Some(val as *mut core::ffi::c_void),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
        .is_ok()
    };
    ok_anim || ok_client
}

/// Switches to `target` from `current` on a background thread with a short settle delay
/// so Windows processes the chord reliably even right after a popup closes.
pub fn jump_to(current: usize, target: usize) {
    let delta = target as i32 - current as i32;
    let count = delta.unsigned_abs().min(32);
    if count == 0 {
        return;
    }
    std::thread::spawn(move || {
        // Let any closing popup finish releasing focus so Explorer doesn't drop a single-step chord.
        std::thread::sleep(Duration::from_millis(35));
        for i in 0..count {
            if i > 0 {
                std::thread::sleep(Duration::from_millis(45));
            }
            if delta < 0 {
                previous_desktop();
            } else {
                next_desktop();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const GUID_A: [u8; 16] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
    const GUID_B: [u8; 16] = [17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32];

    #[test]
    fn parses_desktops_and_falls_back_to_numbered_label() {
        let mut ids = Vec::new();
        ids.extend_from_slice(&GUID_A);
        ids.extend_from_slice(&GUID_B);
        let snap = parse_snapshot(Some(&ids), Some(&GUID_B), |g| {
            if g.starts_with("{14131211-") { Some("Work".into()) } else { None }
        });
        assert_eq!(snap.items.len(), 2);
        assert_eq!(snap.current_index, 1);
        assert_eq!(snap.items[0].display_name(), "Desktop 1");
        assert_eq!(snap.items[1].display_name(), "Work");
    }

    #[test]
    fn chords_mark_arrow_keys_and_win_as_extended() {
        assert!(is_extended(VK_LWIN));
        assert!(is_extended(VK_LEFT));
        assert!(is_extended(VK_RIGHT));
        assert!(!is_extended(VK_D));
        assert_eq!(win_ctrl_chord(VK_LEFT)[5], KeyStep { vk: VK_LWIN, up: true });
    }
}
