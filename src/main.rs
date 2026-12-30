#![windows_subsystem = "windows"]

mod autostart;
mod desktops;
mod look;
mod settings;

use std::cell::RefCell;
use std::path::PathBuf;
use std::time::SystemTime;

use desktops::Snapshot;
use look::Palette;
use settings::{Orientation, PillSize, Settings};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreatePen, CreateRoundRectRgn, CreateSolidBrush, DeleteObject,
    DrawTextW, Ellipse, EndPaint, FW_BOLD, FillRect, GetStockObject, HDC, HOLLOW_BRUSH,
    InvalidateRect, MoveToEx, LineTo, PAINTSTRUCT, PS_SOLID, RoundRect, SelectObject,
    SetBkMode, SetTextColor, SetWindowRgn, TRANSPARENT, DT_CENTER, DT_SINGLELINE, DT_VCENTER,
    DEFAULT_CHARSET, CLEARTYPE_QUALITY, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, DEFAULT_PITCH,
    FF_DONTCARE,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GWLP_USERDATA, GetCursorPos, GetMessageW, GetSystemMetrics, GetWindowLongPtrW,
    GetWindowRect, HMENU, HWND_TOPMOST, IDC_ARROW, LoadCursorW, MF_CHECKED, MF_GRAYED,
    MF_POPUP, MF_SEPARATOR, MF_STRING, MSG, PM_REMOVE, PostQuitMessage, RegisterClassW,
    SM_CXSCREEN, SM_CYSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_HIDE, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SendMessageW, SetForegroundWindow,
    SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TPM_RETURNCMD, TrackPopupMenu, TranslateMessage, WM_CLOSE, WM_CREATE, WM_DESTROY,
    WM_DPICHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_PAINT, WM_RBUTTONUP, WM_TIMER, WM_COMMAND, WNDCLASSW, WS_BORDER, WS_CHILD, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE, ES_AUTOHSCROLL, BS_DEFPUSHBUTTON,
    BS_PUSHBUTTON, PeekMessageW,
};
use windows::core::{PCWSTR, w};

const TIMER_POLL: usize = 1;
const WM_MOUSELEAVE: u32 = 0x02A3;
const POLL_MS: u32 = 350;
const RF_CHECK_EVERY: u32 = 8; // ~2.8 s
const LOOK_CHECK_EVERY: u32 = 4; // ~1.4 s
const MA_NOACTIVATE: isize = 3;

const IDM_DESKTOP_BASE: usize = 100;
const IDM_NEW_DESKTOP: usize = 201;
const IDM_CLOSE_DESKTOP: usize = 202;
const IDM_RENAME_DESKTOP: usize = 203;
const IDM_TASK_VIEW: usize = 204;

const IDM_SIZE_SMALL: usize = 301;
const IDM_SIZE_MEDIUM: usize = 302;
const IDM_SIZE_LARGE: usize = 303;
const IDM_SHOW_NUMBER: usize = 304;
const IDM_SHOW_ARROWS: usize = 305;
const IDM_ORIENT_H: usize = 306;
const IDM_ORIENT_V: usize = 307;
const IDM_LOCK_POS: usize = 308;
const IDM_START_WIN: usize = 309;
const IDM_START_RF: usize = 310;
const IDM_EXIT_RF: usize = 311;
const IDM_RESET_POS: usize = 312;
const IDM_QUIT: usize = 313;

const IDC_RENAME_EDIT: isize = 401;
const IDC_RENAME_OK: isize = 402;
const IDC_RENAME_CANCEL: isize = 403;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Zone {
    None,
    Prev,
    Center,
    Next,
}

struct AppState {
    settings: Settings,
    palette: Palette,
    look_path: Option<PathBuf>,
    look_mtime: Option<SystemTime>,
    theme_override: Option<String>,
    snapshot: Snapshot,
    dpi: u32,
    hover: Zone,
    pressed: Zone,
    dragging: bool,
    drag_moved: bool,
    drag_start_cursor: POINT,
    drag_start_win: POINT,
    watch_rustyfiles: bool,
    seen_rustyfiles: bool,
    pill_visible: bool,
    tick_count: u32,
}

thread_local! {
    static STATE: RefCell<Option<AppState>> = const { RefCell::new(None) };
    static RENAME_RESULT: RefCell<Option<String>> = const { RefCell::new(None) };
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn px(logical: f32, dpi: u32, scale: f32) -> i32 {
    ((logical * scale * dpi as f32) / 96.0).round().max(1.0) as i32
}

struct Layout {
    w: i32,
    h: i32,
    prev: RECT,
    center: RECT,
    next: RECT,
}

fn compute_layout(s: &Settings, dpi: u32) -> Layout {
    let sc = s.size.scale();
    let pad = px(2.0, dpi, sc);
    let btn_arrow = px(18.0, dpi, sc);
    let btn_center = px(24.0, dpi, sc);
    let thickness = px(28.0, dpi, sc);
    let inner = thickness - pad * 2;

    if s.orientation == Orientation::Horizontal {
        let mut x = pad;
        let prev = if s.show_arrows {
            let r = RECT { left: x, top: pad, right: x + btn_arrow, bottom: pad + inner };
            x += btn_arrow;
            r
        } else {
            RECT::default()
        };
        let center = RECT { left: x, top: pad, right: x + btn_center, bottom: pad + inner };
        x += btn_center;
        let next = if s.show_arrows {
            let r = RECT { left: x, top: pad, right: x + btn_arrow, bottom: pad + inner };
            x += btn_arrow;
            r
        } else {
            RECT::default()
        };
        Layout { w: x + pad, h: thickness, prev, center, next }
    } else {
        let mut y = pad;
        let prev = if s.show_arrows {
            let r = RECT { left: pad, top: y, right: pad + inner, bottom: y + btn_arrow };
            y += btn_arrow;
            r
        } else {
            RECT::default()
        };
        let center = RECT { left: pad, top: y, right: pad + inner, bottom: y + btn_center };
        y += btn_center;
        let next = if s.show_arrows {
            let r = RECT { left: pad, top: y, right: pad + inner, bottom: y + btn_arrow };
            y += btn_arrow;
            r
        } else {
            RECT::default()
        };
        Layout { w: thickness, h: y + pad, prev, center, next }
    }
}

fn pt_in(r: RECT, x: i32, y: i32) -> bool {
    r.right > r.left && r.bottom > r.top && x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

fn hit_zone(l: &Layout, x: i32, y: i32) -> Zone {
    if pt_in(l.prev, x, y) {
        Zone::Prev
    } else if pt_in(l.center, x, y) {
        Zone::Center
    } else if pt_in(l.next, x, y) {
        Zone::Next
    } else {
        Zone::None
    }
}

fn default_position(_w: i32, h: i32, dpi: u32) -> (i32, i32) {
    let sx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let sy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let sw = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(800);
    let sh = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(600);
    let margin_x = (16 * dpi as i32) / 96;
    let margin_y = (84 * dpi as i32) / 96;
    let x = sx + margin_x;
    let y = (sy + sh - h - margin_y).max(sy + 16);
    let _ = sw;
    (x, y)
}

fn apply_pill_geometry(hwnd: HWND, st: &mut AppState, move_to_saved: bool) {
    let l = compute_layout(&st.settings, st.dpi);
    let (x, y) = if move_to_saved {
        match (st.settings.x, st.settings.y) {
            (Some(px_x), Some(px_y)) => (px_x, px_y),
            _ => default_position(l.w, l.h, st.dpi),
        }
    } else {
        let mut wr = RECT::default();
        let _ = unsafe { GetWindowRect(hwnd, &mut wr) };
        (wr.left, wr.top)
    };
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            l.w,
            l.h,
            SWP_NOACTIVATE | if move_to_saved { Default::default() } else { SWP_NOMOVE },
        );
        let radius = l.w.min(l.h);
        let rgn = CreateRoundRectRgn(0, 0, l.w + 1, l.h + 1, radius, radius);
        if !rgn.is_invalid() {
            let _ = SetWindowRgn(hwnd, Some(rgn), true);
        }
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

fn draw_pill(hwnd: HWND, hdc: HDC, st: &AppState) {
    let l = compute_layout(&st.settings, st.dpi);
    let pal = &st.palette;
    let radius = l.w.min(l.h);
    let sc = st.settings.size.scale();

    unsafe {
        // Background pill with thin border
        let bg_brush = CreateSolidBrush(COLORREF(pal.card.colorref()));
        let border_pen = CreatePen(PS_SOLID, 1, COLORREF(pal.border.colorref()));
        let old_brush = SelectObject(hdc, bg_brush.into());
        let old_pen = SelectObject(hdc, border_pen.into());
        let _ = RoundRect(hdc, 0, 0, l.w, l.h, radius, radius);
        SelectObject(hdc, old_brush);
        SelectObject(hdc, old_pen);
        let _ = DeleteObject(bg_brush.into());
        let _ = DeleteObject(border_pen.into());

        // Hover / pressed highlight circle behind active zone
        let draw_zone_bg = |r: RECT, zone: Zone| {
            if r.right <= r.left {
                return;
            }
            if st.hover == zone || st.pressed == zone {
                let hb = CreateSolidBrush(COLORREF(pal.hover.colorref()));
                let hp = CreatePen(PS_SOLID, 1, COLORREF(pal.hover.colorref()));
                let ob = SelectObject(hdc, hb.into());
                let op = SelectObject(hdc, hp.into());
                let _ = Ellipse(hdc, r.left, r.top, r.right, r.bottom);
                SelectObject(hdc, ob);
                SelectObject(hdc, op);
                let _ = DeleteObject(hb.into());
                let _ = DeleteObject(hp.into());
            }
        };

        let total = st.snapshot.items.len().max(1);
        let cur = st.snapshot.current_index.min(total - 1);
        let can_prev = cur > 0;
        let can_next = cur + 1 < total;

        if st.settings.show_arrows {
            draw_zone_bg(l.prev, Zone::Prev);
            draw_zone_bg(l.next, Zone::Next);
        }
        draw_zone_bg(l.center, Zone::Center);

        // Helper for crisp optically centered chevron lines
        let draw_chevron = |r: RECT, dir_prev: bool, enabled: bool| {
            let color = if enabled { pal.text } else { pal.muted };
            let pen_w = ((1.5 * st.dpi as f32 * sc) / 96.0).round().max(1.0) as i32;
            let pen = CreatePen(PS_SOLID, pen_w, COLORREF(color.colorref()));
            let op = SelectObject(hdc, pen.into());
            let cx = (r.left + r.right) / 2;
            let cy = (r.top + r.bottom) / 2;
            let arm = px(3.5, st.dpi, sc);
            if st.settings.orientation == Orientation::Horizontal {
                if dir_prev {
                    let _ = MoveToEx(hdc, cx + arm / 2, cy - arm, None);
                    let _ = LineTo(hdc, cx - arm / 2, cy);
                    let _ = LineTo(hdc, cx + arm / 2, cy + arm);
                } else {
                    let _ = MoveToEx(hdc, cx - arm / 2, cy - arm, None);
                    let _ = LineTo(hdc, cx + arm / 2, cy);
                    let _ = LineTo(hdc, cx - arm / 2, cy + arm);
                }
            } else if dir_prev {
                let _ = MoveToEx(hdc, cx - arm, cy + arm / 2, None);
                let _ = LineTo(hdc, cx, cy - arm / 2);
                let _ = LineTo(hdc, cx + arm, cy + arm / 2);
            } else {
                let _ = MoveToEx(hdc, cx - arm, cy - arm / 2, None);
                let _ = LineTo(hdc, cx, cy + arm / 2);
                let _ = LineTo(hdc, cx + arm, cy - arm / 2);
            }
            SelectObject(hdc, op);
            let _ = DeleteObject(pen.into());
        };

        if st.settings.show_arrows {
            draw_chevron(l.prev, true, can_prev);
            draw_chevron(l.next, false, can_next);
        }

        // Stacked desktop badge icon with active desktop number inside
        let cr = l.center;
        let cx = (cr.left + cr.right) / 2;
        let cy = (cr.top + cr.bottom) / 2;
        let icon_w = px(14.5, st.dpi, sc);
        let icon_h = px(13.0, st.dpi, sc);
        let off_x = px(2.0, st.dpi, sc);
        let off_y = px(2.2, st.dpi, sc);
        let corner = px(4.5, st.dpi, sc);
        let pen_w = ((1.35 * st.dpi as f32 * sc) / 96.0).round().max(1.0) as i32;

        // Back card (stacked desktop hint)
        let fx = cx - icon_w / 2 - off_x / 2;
        let fy = cy - icon_h / 2 + off_y / 2;
        let back_pen = CreatePen(PS_SOLID, pen_w, COLORREF(pal.muted.colorref()));
        let hollow = GetStockObject(HOLLOW_BRUSH);
        let op = SelectObject(hdc, back_pen.into());
        let ob = SelectObject(hdc, hollow);
        let _ = RoundRect(
            hdc,
            fx + off_x,
            fy - off_y,
            fx + off_x + icon_w,
            fy - off_y + icon_h - 1,
            corner,
            corner,
        );
        SelectObject(hdc, op);
        SelectObject(hdc, ob);
        let _ = DeleteObject(back_pen.into());

        // Front card (solid pill background so it masks the back card cleanly)
        let front_brush = CreateSolidBrush(COLORREF(pal.card.colorref()));
        let front_pen = CreatePen(PS_SOLID, pen_w, COLORREF(pal.text.colorref()));
        let ob = SelectObject(hdc, front_brush.into());
        let op = SelectObject(hdc, front_pen.into());
        let mut front_rect = RECT {
            left: fx,
            top: fy,
            right: fx + icon_w,
            bottom: fy + icon_h,
        };
        let _ = RoundRect(
            hdc,
            front_rect.left,
            front_rect.top,
            front_rect.right,
            front_rect.bottom,
            corner,
            corner,
        );
        SelectObject(hdc, ob);
        SelectObject(hdc, op);
        let _ = DeleteObject(front_brush.into());
        let _ = DeleteObject(front_pen.into());

        if st.settings.show_number {
            let font_h = -px(10.0, st.dpi, sc);
            let font_name = to_wide(&pal.font);
            let font = CreateFontW(
                font_h,
                0,
                0,
                0,
                FW_BOLD.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
                PCWSTR(font_name.as_ptr()),
            );
            let of = SelectObject(hdc, font.into());
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, COLORREF(pal.text.colorref()));
            let mut label = to_wide(&(cur + 1).to_string());
            let label_len = label.len() - 1;
            let _ = DrawTextW(
                hdc,
                &mut label[..label_len],
                &mut front_rect,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            SelectObject(hdc, of);
            let _ = DeleteObject(font.into());
        }
    }
    let _ = hwnd;
}

unsafe fn show_rename_dialog(parent: HWND, current_name: &str) -> Option<String> {
    RENAME_RESULT.with(|c| *c.borrow_mut() = None);
    let hinst = unsafe { GetModuleHandleW(None).ok()? };
    let class = w!("DeskSwitchRename");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(rename_wnd_proc),
        hInstance: hinst.into(),
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW).ok().unwrap_or_default() },
        lpszClassName: class,
        ..Default::default()
    };
    unsafe { RegisterClassW(&wc) };

    let mut wr = RECT::default();
    let _ = unsafe { GetWindowRect(parent, &mut wr) };
    let dlg_w = 260;
    let dlg_h = 110;
    let x = wr.left;
    let y = (wr.top - dlg_h - 8).max(16);

    let dlg = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class,
            w!("Rename desktop"),
            WS_POPUP | WS_BORDER | WS_VISIBLE,
            x,
            y,
            dlg_w,
            dlg_h,
            Some(parent),
            None,
            Some(hinst.into()),
            None,
        )
        .ok()?
    };

    let init_w = to_wide(current_name);
    let edit = unsafe {
        CreateWindowExW(
            Default::default(),
            w!("EDIT"),
            PCWSTR(init_w.as_ptr()),
            WS_CHILD | WS_VISIBLE | WS_BORDER | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            14,
            18,
            dlg_w - 28,
            26,
            Some(dlg),
            Some(HMENU(IDC_RENAME_EDIT as *mut _)),
            Some(hinst.into()),
            None,
        )
        .ok()?
    };
    let _ok = unsafe {
        CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("Save"),
            WS_CHILD | WS_VISIBLE | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
            dlg_w - 166,
            58,
            74,
            28,
            Some(dlg),
            Some(HMENU(IDC_RENAME_OK as *mut _)),
            Some(hinst.into()),
            None,
        )
    };
    let _cancel = unsafe {
        CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("Cancel"),
            WS_CHILD | WS_VISIBLE | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_PUSHBUTTON as u32),
            dlg_w - 86,
            58,
            72,
            28,
            Some(dlg),
            Some(HMENU(IDC_RENAME_CANCEL as *mut _)),
            Some(hinst.into()),
            None,
        )
    };
    unsafe {
        let _ = SetForegroundWindow(dlg);
        let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(edit));
        let _ = SendMessageW(edit, 0x00B1, Some(WPARAM(0)), Some(LPARAM(-1))); // EM_SETSEL
    }

    let mut msg = MSG::default();
    while unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(dlg)).as_bool() } {
        if unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() } {
            if msg.message == 0x0100 && msg.wParam.0 == 0x1B {
                let _ = unsafe { DestroyWindow(dlg) };
                break;
            }
            if msg.message == 0x0100 && msg.wParam.0 == 0x0D {
                let _ = unsafe { SendMessageW(dlg, WM_COMMAND, Some(WPARAM(IDC_RENAME_OK as usize)), Some(LPARAM(0))) };
                continue;
            }
            let _ = unsafe { TranslateMessage(&msg) };
            unsafe { DispatchMessageW(&msg) };
        } else {
            std::thread::sleep(std::time::Duration::from_millis(12));
        }
    }
    RENAME_RESULT.with(|c| c.borrow_mut().take())
}

unsafe extern "system" fn rename_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let bg = STATE.with(|s| s.borrow().as_ref().map(|a| a.palette.card.colorref()).unwrap_or(0x222020));
            let brush = unsafe { CreateSolidBrush(COLORREF(bg)) };
            let _ = unsafe { FillRect(hdc, &ps.rcPaint, brush) };
            let _ = unsafe { DeleteObject(brush.into()) };
            let _ = unsafe { EndPaint(hwnd, &ps) };
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = (wp.0 & 0xFFFF) as isize;
            if id == IDC_RENAME_OK {
                if let Ok(edit) = unsafe { windows::Win32::UI::WindowsAndMessaging::GetDlgItem(Some(hwnd), IDC_RENAME_EDIT as i32) } {
                    let mut buf = [0u16; 128];
                    let n = unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowTextW(edit, &mut buf) };
                    let text = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
                    RENAME_RESULT.with(|c| *c.borrow_mut() = Some(text));
                }
                let _ = unsafe { DestroyWindow(hwnd) };
                return LRESULT(0);
            }
            if id == IDC_RENAME_CANCEL {
                let _ = unsafe { DestroyWindow(hwnd) };
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        WM_CLOSE => {
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn append_item(menu: HMENU, flags: u32, id: usize, text: &str) {
    let w = to_wide(text);
    let _ = unsafe {
        AppendMenuW(
            menu,
            windows::Win32::UI::WindowsAndMessaging::MENU_ITEM_FLAGS(flags),
            id,
            PCWSTR(w.as_ptr()),
        )
    };
}

fn open_desktops_menu(hwnd: HWND) {
    let snap = desktops::read_snapshot();
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            st.snapshot = snap.clone();
        }
    });
    let Ok(menu) = (unsafe { CreatePopupMenu() }) else { return };
    let total = snap.items.len().max(1);
    for d in &snap.items {
        let mut flags = MF_STRING.0;
        if d.current {
            flags |= MF_CHECKED.0;
        }
        let label = format!("{}  ({}/{})", d.display_name(), d.index + 1, total);
        append_item(menu, flags, IDM_DESKTOP_BASE + d.index, &label);
    }
    append_item(menu, MF_SEPARATOR.0, 0, "");
    append_item(menu, MF_STRING.0, IDM_NEW_DESKTOP, "New desktop");
    append_item(menu, MF_STRING.0, IDM_RENAME_DESKTOP, "Rename desktop…");
    let close_flags = MF_STRING.0 | if total <= 1 { MF_GRAYED.0 } else { 0 };
    append_item(menu, close_flags, IDM_CLOSE_DESKTOP, "Close current desktop");
    append_item(menu, MF_SEPARATOR.0, 0, "");
    append_item(menu, MF_STRING.0, IDM_TASK_VIEW, "Task View");

    let mut wr = RECT::default();
    let _ = unsafe { GetWindowRect(hwnd, &mut wr) };
    let _ = unsafe { SetForegroundWindow(hwnd) };
    let cmd = unsafe {
        TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_BOTTOMALIGN | TPM_LEFTALIGN,
            wr.left,
            wr.top - 4,
            None,
            hwnd,
            None,
        )
        .0 as usize
    };
    let _ = unsafe { DestroyMenu(menu) };

    if cmd >= IDM_DESKTOP_BASE && cmd < IDM_DESKTOP_BASE + snap.items.len() {
        let target = cmd - IDM_DESKTOP_BASE;
        desktops::jump_to(snap.current_index, target);
    } else if cmd == IDM_NEW_DESKTOP {
        desktops::new_desktop();
    } else if cmd == IDM_CLOSE_DESKTOP && total > 1 {
        desktops::close_desktop();
    } else if cmd == IDM_TASK_VIEW {
        desktops::task_view();
    } else if cmd == IDM_RENAME_DESKTOP {
        if let Some(cur) = snap.items.get(snap.current_index) {
            let new_name = unsafe { show_rename_dialog(hwnd, &cur.display_name()) };
            if let Some(name) = new_name {
                desktops::rename_desktop(&cur.guid, &name);
                STATE.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        st.snapshot = desktops::read_snapshot();
                    }
                });
                let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            }
        }
    }
}

fn open_options_menu(hwnd: HWND) {
    let settings = STATE.with(|s| s.borrow().as_ref().map(|st| st.settings.clone()));
    let Some(cur_set) = settings else { return };
    let Ok(menu) = (unsafe { CreatePopupMenu() }) else { return };
    let Ok(size_menu) = (unsafe { CreatePopupMenu() }) else {
        let _ = unsafe { DestroyMenu(menu) };
        return;
    };

    append_item(menu, MF_STRING.0, IDM_RENAME_DESKTOP, "Rename desktop…");
    append_item(menu, MF_SEPARATOR.0, 0, "");

    append_item(size_menu, MF_STRING.0 | if cur_set.size == PillSize::Small { MF_CHECKED.0 } else { 0 }, IDM_SIZE_SMALL, "Small");
    append_item(size_menu, MF_STRING.0 | if cur_set.size == PillSize::Medium { MF_CHECKED.0 } else { 0 }, IDM_SIZE_MEDIUM, "Medium");
    append_item(size_menu, MF_STRING.0 | if cur_set.size == PillSize::Large { MF_CHECKED.0 } else { 0 }, IDM_SIZE_LARGE, "Large");
    let size_label = to_wide("Size");
    let _ = unsafe {
        AppendMenuW(menu, MF_POPUP, size_menu.0 as usize, PCWSTR(size_label.as_ptr()))
    };

    append_item(menu, MF_STRING.0 | if cur_set.show_number { MF_CHECKED.0 } else { 0 }, IDM_SHOW_NUMBER, "Show desktop number");
    append_item(menu, MF_STRING.0 | if cur_set.show_arrows { MF_CHECKED.0 } else { 0 }, IDM_SHOW_ARROWS, "Show prev/next arrows");
    append_item(menu, MF_SEPARATOR.0, 0, "");
    append_item(menu, MF_STRING.0 | if cur_set.orientation == Orientation::Horizontal { MF_CHECKED.0 } else { 0 }, IDM_ORIENT_H, "Horizontal");
    append_item(menu, MF_STRING.0 | if cur_set.orientation == Orientation::Vertical { MF_CHECKED.0 } else { 0 }, IDM_ORIENT_V, "Vertical");
    append_item(menu, MF_STRING.0 | if cur_set.lock_position { MF_CHECKED.0 } else { 0 }, IDM_LOCK_POS, "Lock position");
    append_item(menu, MF_SEPARATOR.0, 0, "");
    append_item(menu, MF_STRING.0 | if cur_set.start_with_windows { MF_CHECKED.0 } else { 0 }, IDM_START_WIN, "Start with Windows");
    append_item(menu, MF_STRING.0 | if cur_set.start_with_rustyfiles { MF_CHECKED.0 } else { 0 }, IDM_START_RF, "Start with rustyfiles");
    append_item(menu, MF_STRING.0 | if cur_set.exit_with_rustyfiles { MF_CHECKED.0 } else { 0 }, IDM_EXIT_RF, "Exit with rustyfiles");
    append_item(menu, MF_SEPARATOR.0, 0, "");
    append_item(menu, MF_STRING.0, IDM_RESET_POS, "Reset position");
    append_item(menu, MF_STRING.0, IDM_QUIT, "Quit");

    let mut pt = POINT::default();
    let _ = unsafe { GetCursorPos(&mut pt) };
    let _ = unsafe { SetForegroundWindow(hwnd) };
    let cmd = unsafe {
        TrackPopupMenu(menu, TPM_RETURNCMD | TPM_BOTTOMALIGN | TPM_LEFTALIGN, pt.x, pt.y, None, hwnd, None).0
            as usize
    };
    let _ = unsafe { DestroyMenu(menu) };

    if cmd == IDM_QUIT {
        unsafe { PostQuitMessage(0) };
        return;
    }
    if cmd == IDM_RENAME_DESKTOP {
        let snap = desktops::read_snapshot();
        if let Some(cur) = snap.items.get(snap.current_index) {
            if let Some(name) = unsafe { show_rename_dialog(hwnd, &cur.display_name()) } {
                desktops::rename_desktop(&cur.guid, &name);
            }
        }
        return;
    }

    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            let mut move_saved = false;
            match cmd {
                IDM_SIZE_SMALL => st.settings.size = PillSize::Small,
                IDM_SIZE_MEDIUM => st.settings.size = PillSize::Medium,
                IDM_SIZE_LARGE => st.settings.size = PillSize::Large,
                IDM_SHOW_NUMBER => st.settings.show_number = !st.settings.show_number,
                IDM_SHOW_ARROWS => st.settings.show_arrows = !st.settings.show_arrows,
                IDM_ORIENT_H => st.settings.orientation = Orientation::Horizontal,
                IDM_ORIENT_V => st.settings.orientation = Orientation::Vertical,
                IDM_LOCK_POS => st.settings.lock_position = !st.settings.lock_position,
                IDM_START_WIN => {
                    st.settings.start_with_windows = !st.settings.start_with_windows;
                    autostart::sync_run_entry(st.settings.start_with_windows, st.settings.start_with_rustyfiles);
                }
                IDM_START_RF => {
                    st.settings.start_with_rustyfiles = !st.settings.start_with_rustyfiles;
                    st.watch_rustyfiles = st.settings.start_with_rustyfiles;
                    autostart::sync_run_entry(st.settings.start_with_windows, st.settings.start_with_rustyfiles);
                }
                IDM_EXIT_RF => st.settings.exit_with_rustyfiles = !st.settings.exit_with_rustyfiles,
                IDM_RESET_POS => {
                    st.settings.x = None;
                    st.settings.y = None;
                    move_saved = true;
                }
                _ => return,
            }
            settings::save(&st.settings);
            apply_pill_geometry(hwnd, st, move_saved);
        }
    });
}

fn on_timer(hwnd: HWND) {
    let mut should_quit = false;
    let mut repaint = false;
    let mut show_change: Option<bool> = None;

    STATE.with(|s| {
        let mut borrow = s.borrow_mut();
        let Some(st) = borrow.as_mut() else { return };
        st.tick_count = st.tick_count.wrapping_add(1);

        let snap = desktops::read_snapshot();
        if snap != st.snapshot {
            st.snapshot = snap;
            repaint = true;
        }

        if st.tick_count % LOOK_CHECK_EVERY == 0 {
            let path = look::look_path();
            let mtime = look::look_mtime(&path);
            if path != st.look_path || mtime != st.look_mtime {
                st.look_path = path;
                st.look_mtime = mtime;
                let pal = look::load(&st.look_path, st.theme_override.as_deref());
                if pal != st.palette {
                    st.palette = pal;
                    repaint = true;
                }
            }
        }

        if (st.watch_rustyfiles || st.settings.exit_with_rustyfiles)
            && st.tick_count % RF_CHECK_EVERY == 0
        {
            let rf_up = autostart::is_rustyfiles_running();
            if rf_up {
                st.seen_rustyfiles = true;
                if !st.pill_visible {
                    st.pill_visible = true;
                    show_change = Some(true);
                }
            } else if st.settings.exit_with_rustyfiles && st.seen_rustyfiles && !st.watch_rustyfiles {
                should_quit = true;
            } else if st.watch_rustyfiles && st.pill_visible {
                st.pill_visible = false;
                show_change = Some(false);
            }
        }
    });

    if should_quit {
        unsafe { PostQuitMessage(0) };
        return;
    }
    if let Some(vis) = show_change {
        let _ = unsafe { ShowWindow(hwnd, if vis { SW_SHOWNOACTIVATE } else { SW_HIDE }) };
    }
    if repaint {
        let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            unsafe {
                let _ = SetTimer(Some(hwnd), TIMER_POLL, POLL_MS, None);
            }
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE),
        WM_DPICHANGED => {
            let new_dpi = (wp.0 & 0xFFFF) as u32;
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    st.dpi = new_dpi.max(96);
                    apply_pill_geometry(hwnd, st, false);
                }
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lp.0 & 0xFFFF) as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut repaint = false;
            let mut move_to: Option<(i32, i32)> = None;
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    if st.dragging && !st.settings.lock_position {
                        let mut cur = POINT::default();
                        let _ = unsafe { GetCursorPos(&mut cur) };
                        let dx = cur.x - st.drag_start_cursor.x;
                        let dy = cur.y - st.drag_start_cursor.y;
                        if dx.abs() > 4 || dy.abs() > 4 {
                            st.drag_moved = true;
                        }
                        if st.drag_moved {
                            move_to = Some((st.drag_start_win.x + dx, st.drag_start_win.y + dy));
                        }
                        return;
                    }
                    let l = compute_layout(&st.settings, st.dpi);
                    let z = hit_zone(&l, x, y);
                    if z != st.hover {
                        st.hover = z;
                        repaint = true;
                    }
                }
            });
            if let Some((nx, ny)) = move_to {
                let _ = unsafe { SetWindowPos(hwnd, Some(HWND_TOPMOST), nx, ny, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE) };
            } else {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = unsafe { TrackMouseEvent(&mut tme) };
                if repaint {
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut()
                    && st.hover != Zone::None
                {
                    st.hover = Zone::None;
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lp.0 & 0xFFFF) as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            unsafe { SetCapture(hwnd) };
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    let l = compute_layout(&st.settings, st.dpi);
                    st.pressed = hit_zone(&l, x, y);
                    st.dragging = !st.settings.lock_position;
                    st.drag_moved = false;
                    let _ = unsafe { GetCursorPos(&mut st.drag_start_cursor) };
                    let mut wr = RECT::default();
                    let _ = unsafe { GetWindowRect(hwnd, &mut wr) };
                    st.drag_start_win = POINT { x: wr.left, y: wr.top };
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let _ = unsafe { ReleaseCapture() };
            let mut action = Zone::None;
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    if st.drag_moved {
                        let mut wr = RECT::default();
                        let _ = unsafe { GetWindowRect(hwnd, &mut wr) };
                        st.settings.x = Some(wr.left);
                        st.settings.y = Some(wr.top);
                        settings::save(&st.settings);
                    } else {
                        action = st.pressed;
                    }
                    st.dragging = false;
                    st.drag_moved = false;
                    st.pressed = Zone::None;
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
            });
            match action {
                Zone::Prev => {
                    desktops::previous_desktop();
                }
                Zone::Next => {
                    desktops::next_desktop();
                }
                Zone::Center => open_desktops_menu(hwnd),
                Zone::None => {}
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            open_options_menu(hwnd);
            LRESULT(0)
        }
        WM_TIMER => {
            if wp.0 == TIMER_POLL {
                on_timer(hwnd);
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            STATE.with(|s| {
                if let Some(st) = s.borrow().as_ref() {
                    draw_pill(hwnd, hdc, st);
                }
            });
            let _ = unsafe { EndPaint(hwnd, &ps) };
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--uninstall") {
        autostart::remove_run_entry();
        return;
    }

    let mut theme_override: Option<String> = None;
    let mut watch_arg = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--theme" => {
                if let Some(val) = args.get(i + 1) {
                    theme_override = Some(val.clone());
                    i += 1;
                }
            }
            "--watch-rustyfiles" => watch_arg = true,
            _ => {}
        }
        i += 1;
    }

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let mut cfg = settings::load();
    let look_path = look::look_path();
    let look_mtime = look::look_mtime(&look_path);
    let palette = look::load(&look_path, theme_override.as_deref());
    let watch_rustyfiles = watch_arg || cfg.start_with_rustyfiles;
    let rf_up = autostart::is_rustyfiles_running();
    let pill_visible = !watch_rustyfiles || rf_up;

    // Ensure registry Run entry stays synced if user toggled settings before
    if cfg.start_with_windows || cfg.start_with_rustyfiles {
        autostart::sync_run_entry(cfg.start_with_windows, cfg.start_with_rustyfiles);
    }

    let hinst = unsafe { GetModuleHandleW(None).expect("GetModuleHandleW") };
    let class = w!("DeskSwitchPill");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinst.into(),
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW).ok().unwrap_or_default() },
        lpszClassName: class,
        ..Default::default()
    };
    unsafe { RegisterClassW(&wc) };

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            class,
            w!("DeskSwitch"),
            WS_POPUP,
            100,
            100,
            64,
            28,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW")
    };

    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    let mut state = AppState {
        settings: std::mem::take(&mut cfg),
        palette,
        look_path,
        look_mtime,
        theme_override,
        snapshot: desktops::read_snapshot(),
        dpi,
        hover: Zone::None,
        pressed: Zone::None,
        dragging: false,
        drag_moved: false,
        drag_start_cursor: POINT::default(),
        drag_start_win: POINT::default(),
        watch_rustyfiles,
        seen_rustyfiles: rf_up,
        pill_visible,
        tick_count: 0,
    };
    apply_pill_geometry(hwnd, &mut state, true);
    STATE.with(|s| *s.borrow_mut() = Some(state));

    if pill_visible {
        let _ = unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
    }

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    let _ = (GWLP_USERDATA, GetWindowLongPtrW, SetWindowLongPtrW, SWP_NOZORDER, SIZE::default());
}
