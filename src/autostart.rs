//! Windows startup Run entry management (`--uninstall` cleans it up) and rustyfiles process detection.

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegDeleteValueW, RegSetValueExW,
};
use windows::core::PCWSTR;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "DeskSwitch";

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Syncs the `HKCU\...\Run\DeskSwitch` entry with `start_with_windows` and `start_with_rustyfiles`.
/// When neither is enabled, the entry is removed cleanly.
pub fn sync_run_entry(start_with_windows: bool, start_with_rustyfiles: bool) {
    let want = start_with_windows || start_with_rustyfiles;
    if !want {
        remove_run_entry();
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let cmd = if start_with_rustyfiles && !start_with_windows {
        format!("\"{}\" --watch-rustyfiles", exe.display())
    } else {
        format!("\"{}\" --background", exe.display())
    };
    let key_w = to_wide(RUN_KEY);
    let val_w = to_wide(RUN_VALUE);
    let data_w = to_wide(&cmd);
    let bytes = unsafe {
        std::slice::from_raw_parts(data_w.as_ptr() as *const u8, data_w.len() * size_of::<u16>())
    };
    let mut hkey = HKEY::default();
    let opened = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(key_w.as_ptr()),
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
    };
    if opened.is_ok() {
        let _ = unsafe { RegSetValueExW(hkey, PCWSTR(val_w.as_ptr()), None, REG_SZ, Some(bytes)) };
        let _ = unsafe { RegCloseKey(hkey) };
    }
}

pub fn remove_run_entry() {
    let key_w = to_wide(RUN_KEY);
    let val_w = to_wide(RUN_VALUE);
    let mut hkey = HKEY::default();
    let opened = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(key_w.as_ptr()),
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
    };
    if opened.is_ok() {
        let _ = unsafe { RegDeleteValueW(hkey, PCWSTR(val_w.as_ptr())) };
        let _ = unsafe { RegCloseKey(hkey) };
    }
}

/// Returns `true` if any `rustyfiles.exe` process is currently running.
pub fn is_rustyfiles_running() -> bool {
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return false;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = false;
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let end = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
                if name.eq_ignore_ascii_case("rustyfiles.exe") {
                    found = true;
                    break;
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        found
    }
}
