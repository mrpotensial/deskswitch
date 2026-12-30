#![windows_subsystem = "windows"]

mod autostart;
mod desktops;
mod gfx;
mod look;
mod settings;

use std::cell::RefCell;
use std::path::PathBuf;
use std::time::SystemTime;

use desktops::Snapshot;
use gfx::{GdiplusSession, Surface, argb, argb_rgb, mix_rgb};
use look::Palette;
use settings::{Orientation, PillSize, Settings};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET, DEFAULT_PITCH, DeleteObject,
    DrawTextW, DT_LEFT, DT_SINGLELINE, DT_VCENTER, EndPaint, FF_DONTCARE, FW_SEMIBOLD, FillRect,
    HDC, OUT_DEFAULT_PRECIS, PAINTSTRUCT, SelectObject, SetBkColor, SetBkMode, SetTextColor,
    TRANSPARENT, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, ES_AUTOHSCROLL, GetCursorPos, GetDlgItem, GetMessageW, GetSystemMetrics,
    GetWindowRect, GetWindowTextW, HMENU, HWND_TOPMOST, IDC_ARROW, IsWindow, LoadCursorW, MSG,
    PM_REMOVE, PeekMessageW, PostQuitMessage, RegisterClassW, SM_CXSCREEN, SM_CYSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SendMessageW, SetForegroundWindow, SetTimer, SetWindowPos,
    ShowWindow, TranslateMessage, WINDOW_STYLE, WM_ACTIVATE, WM_CLOSE, WM_COMMAND,
    WM_CREATE, WM_CTLCOLOREDIT, WM_DESTROY, WM_DPICHANGED, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WM_TIMER, WNDCLASSW,
    WS_BORDER, WS_CHILD, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP, WS_VISIBLE,
};
use windows::core::{PCWSTR, w};

const TIMER_POLL: usize = 1;
const WM_MOUSELEAVE: u32 = 0x02A3;
const POLL_MS: u32 = 350;
const RF_CHECK_EVERY: u32 = 8; // ~2.8 s
const LOOK_CHECK_EVERY: u32 = 4; // ~1.4 s
const MA_NOACTIVATE: isize = 3;
const WA_INACTIVE: usize = 0;
const VK_ESCAPE: usize = 0x1B;
const VK_RETURN: usize = 0x0D;
const SHADOW_PAD_LOGICAL: f32 = 7.0;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PopupHit {
    None,
    Prev,
    Next,
    Row(usize),
    CloseRow(usize),
    NewDesktop,
    TaskView,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OptHit {
    None,
    SizeSmall,
    SizeMedium,
    SizeLarge,
    Rename,
    ShowNumber,
    ShowArrows,
    ToggleVertical,
    LockPos,
    StartWin,
    StartRf,
    ExitRf,
    ResetPos,
    Quit,
}

struct AppState {
    settings: Settings,
    palette: Palette,
    look_path: Option<PathBuf>,
    look_mtime: Option<SystemTime>,
    theme_override: Option<String>,
    snapshot: Snapshot,
    dpi: u32,
    pill_hwnd: HWND,
    popup_hwnd: HWND,
    options_hwnd: HWND,
    hover: Zone,
    pressed: Zone,
    popup_open: bool,
    popup_hover: PopupHit,
    popup_pos: (i32, i32),
    options_open: bool,
    options_hover: OptHit,
    options_pos: (i32, i32),
    dragging: bool,
    drag_moved: bool,
    drag_start_cursor: POINT,
    drag_start_win: POINT,
    watch_rustyfiles: bool,
    seen_rustyfiles: bool,
    pill_visible: bool,
    tick_count: u32,
    last_popup_close_ms: u64,
    last_options_close_ms: u64,
}

thread_local! {
    static STATE: RefCell<Option<AppState>> = const { RefCell::new(None) };
    static RENAME_RESULT: RefCell<Option<String>> = const { RefCell::new(None) };
}

fn now_ms() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn px(logical: f32, dpi: u32, scale: f32) -> f32 {
    (logical * scale * dpi as f32) / 96.0
}

fn px_i(logical: f32, dpi: u32, scale: f32) -> i32 {
    px(logical, dpi, scale).round().max(1.0) as i32
}

#[derive(Clone, Copy)]
struct RectF {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl RectF {
    const EMPTY: Self = Self { x: 0.0, y: 0.0, w: 0.0, h: 0.0 };

    fn contains(&self, px: f32, py: f32) -> bool {
        self.w > 0.0 && self.h > 0.0 && px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }

    fn cx(&self) -> f32 {
        self.x + self.w * 0.5
    }

    fn cy(&self) -> f32 {
        self.y + self.h * 0.5
    }
}

struct PillLayout {
    win_w: i32,
    win_h: i32,
    pad_shadow: f32,
    pill: RectF,
    prev: RectF,
    center: RectF,
    next: RectF,
    sc: f32,
}

fn compute_pill_layout(s: &Settings, dpi: u32) -> PillLayout {
    let sc = s.size.scale();
    let pad_shadow = px(SHADOW_PAD_LOGICAL, dpi, 1.0).round();
    let pad = px(2.0, dpi, sc);
    let btn_arrow = px(18.0, dpi, sc);
    let btn_center = px(24.0, dpi, sc);
    let thickness = px(28.0, dpi, sc);
    let inner = thickness - pad * 2.0;

    let (pill_w, pill_h, prev, center, next) = if s.orientation == Orientation::Horizontal {
        let mut x = pad_shadow + pad;
        let y = pad_shadow + pad;
        let prev = if s.show_arrows {
            let r = RectF { x, y, w: btn_arrow, h: inner };
            x += btn_arrow;
            r
        } else {
            RectF::EMPTY
        };
        let center = RectF { x, y, w: btn_center, h: inner };
        x += btn_center;
        let next = if s.show_arrows {
            let r = RectF { x, y, w: btn_arrow, h: inner };
            x += btn_arrow;
            r
        } else {
            RectF::EMPTY
        };
        ((x + pad - pad_shadow).round(), thickness.round(), prev, center, next)
    } else {
        let x = pad_shadow + pad;
        let mut y = pad_shadow + pad;
        let prev = if s.show_arrows {
            let r = RectF { x, y, w: inner, h: btn_arrow };
            y += btn_arrow;
            r
        } else {
            RectF::EMPTY
        };
        let center = RectF { x, y, w: inner, h: btn_center };
        y += btn_center;
        let next = if s.show_arrows {
            let r = RectF { x, y, w: inner, h: btn_arrow };
            y += btn_arrow;
            r
        } else {
            RectF::EMPTY
        };
        (thickness.round(), (y + pad - pad_shadow).round(), prev, center, next)
    };

    let pill = RectF { x: pad_shadow, y: pad_shadow, w: pill_w, h: pill_h };
    let win_w = (pill_w + pad_shadow * 2.0).round() as i32;
    let win_h = (pill_h + pad_shadow * 2.0).round() as i32;
    PillLayout { win_w, win_h, pad_shadow, pill, prev, center, next, sc }
}

fn hit_pill(l: &PillLayout, x: i32, y: i32) -> Zone {
    let fx = x as f32;
    let fy = y as f32;
    if l.prev.contains(fx, fy) {
        Zone::Prev
    } else if l.center.contains(fx, fy) {
        Zone::Center
    } else if l.next.contains(fx, fy) {
        Zone::Next
    } else {
        Zone::None
    }
}

fn default_pill_position(_w: i32, h: i32, dpi: u32) -> (i32, i32) {
    let sx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let sy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let sh = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(600);
    let margin_x = px_i(12.0, dpi, 1.0);
    let margin_y = px_i(78.0, dpi, 1.0);
    let x = sx + margin_x;
    let y = (sy + sh - h - margin_y).max(sy + 12);
    (x, y)
}

fn clamp_to_screen(x: i32, y: i32, w: i32, h: i32) -> (i32, i32) {
    let sx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let sy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let sw = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(800);
    let sh = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(600);
    let nx = x.clamp(sx + 4, (sx + sw - w - 4).max(sx + 4));
    let ny = y.clamp(sy + 4, (sy + sh - h - 4).max(sy + 4));
    (nx, ny)
}

fn render_pill(st: &AppState, move_to: Option<(i32, i32)>) {
    let l = compute_pill_layout(&st.settings, st.dpi);
    let (wx, wy) = if let Some(pos) = move_to {
        pos
    } else {
        let mut wr = RECT::default();
        let _ = unsafe { GetWindowRect(st.pill_hwnd, &mut wr) };
        (wr.left, wr.top)
    };

    let Some(surf) = Surface::new(l.win_w, l.win_h) else { return };
    let pal = &st.palette;
    let radius = l.pill.w.min(l.pill.h) * 0.5;

    // Soft outer drop shadow
    surf.draw_shadow(l.pill.x, l.pill.y, l.pill.w, l.pill.h, radius, pal.dark);

    // Solid pill background + crisp subtle anti-aliased border
    surf.fill_round_rect(l.pill.x, l.pill.y, l.pill.w, l.pill.h, radius, argb_rgb(248, pal.card));
    let border_col = if pal.dark {
        mix_rgb(pal.border, pal.text, 0.08)
    } else {
        pal.border
    };
    surf.stroke_round_rect(l.pill.x, l.pill.y, l.pill.w, l.pill.h, radius, px(1.0, st.dpi, 1.0).max(1.0), argb_rgb(235, border_col));

    let total = st.snapshot.items.len().max(1);
    let cur = st.snapshot.current_index.min(total - 1);
    let can_prev = cur > 0;
    let can_next = cur + 1 < total;

    // Hover / pressed highlight pills
    let draw_zone_bg = |r: RectF, zone: Zone| {
        if r.w <= 0.0 {
            return;
        }
        if st.pressed == zone {
            let pressed_col = mix_rgb(pal.hover, pal.text, if pal.dark { 0.14 } else { 0.08 });
            surf.fill_round_rect(r.x, r.y, r.w, r.h, r.w.min(r.h) * 0.5, argb_rgb(235, pressed_col));
        } else if st.hover == zone || (zone == Zone::Center && st.popup_open) {
            surf.fill_round_rect(r.x, r.y, r.w, r.h, r.w.min(r.h) * 0.5, argb_rgb(220, pal.hover));
        }
    };

    if st.settings.show_arrows {
        draw_zone_bg(l.prev, Zone::Prev);
        draw_zone_bg(l.next, Zone::Next);
    }
    draw_zone_bg(l.center, Zone::Center);

    // Crisp anti-aliased chevrons matching the SVG preview
    let chev_size = px(4.0, st.dpi, l.sc);
    let chev_stroke = px(1.5, st.dpi, l.sc).max(1.2);
    if st.settings.show_arrows {
        let prev_col = if can_prev { argb_rgb(245, pal.text) } else { argb_rgb(95, pal.muted) };
        let next_col = if can_next { argb_rgb(245, pal.text) } else { argb_rgb(95, pal.muted) };
        let (dir_p, dir_n) = if st.settings.orientation == Orientation::Horizontal { (0, 1) } else { (2, 3) };
        surf.draw_chevron(l.prev.cx(), l.prev.cy(), chev_size, chev_stroke, dir_p, prev_col);
        surf.draw_chevron(l.next.cx(), l.next.cy(), chev_size, chev_stroke, dir_n, next_col);
    }

    // Stacked desktop badge icon with crisp active desktop number
    let icon_sz = px(20.5, st.dpi, l.sc);
    let badge_bg = if st.pressed == Zone::Center {
        mix_rgb(pal.hover, pal.text, if pal.dark { 0.14 } else { 0.08 })
    } else if st.hover == Zone::Center || st.popup_open {
        pal.hover
    } else {
        pal.card
    };
    let back_stroke = argb_rgb(if pal.dark { 120 } else { 135 }, pal.muted);
    let front_stroke = if st.popup_open {
        argb_rgb(255, pal.accent)
    } else {
        argb_rgb(245, pal.text)
    };
    surf.draw_desktop_badge(
        l.center.cx(),
        l.center.cy(),
        icon_sz,
        argb_rgb(255, badge_bg),
        front_stroke,
        back_stroke,
        argb_rgb(255, pal.text),
        &pal.font,
        st.settings.show_number.then_some(cur + 1),
    );

    let _ = l.pad_shadow;
    surf.present(st.pill_hwnd, wx, wy);
}

struct PopupLayout {
    win_w: i32,
    win_h: i32,
    card: RectF,
    prev: RectF,
    title: RectF,
    next: RectF,
    rows: Vec<(usize, RectF, RectF)>, // (index, row_rect, close_rect)
    divider_y: f32,
    new_btn: RectF,
    tv_btn: RectF,
}

fn compute_popup_layout(snap: &Snapshot, dpi: u32) -> PopupLayout {
    let sh = px(SHADOW_PAD_LOGICAL, dpi, 1.0).round();
    let card_w = px(252.0, dpi, 1.0).round();
    let pad = px(8.0, dpi, 1.0);
    let hdr_h = px(30.0, dpi, 1.0);
    let hdr_btn = px(30.0, dpi, 1.0);
    let gap = px(6.0, dpi, 1.0);
    let row_h = px(30.0, dpi, 1.0);
    let row_gap = px(3.0, dpi, 1.0);
    let btn_h = px(30.0, dpi, 1.0);

    let x = sh + pad;
    let mut y = sh + pad;
    let inner_w = card_w - pad * 2.0;

    let prev = RectF { x, y, w: hdr_btn, h: hdr_h };
    let next = RectF { x: x + inner_w - hdr_btn, y, w: hdr_btn, h: hdr_h };
    let title = RectF { x: x + hdr_btn + gap, y, w: inner_w - (hdr_btn + gap) * 2.0, h: hdr_h };
    y += hdr_h + px(7.0, dpi, 1.0);

    let total = snap.items.len();
    let close_sz = px(20.0, dpi, 1.0);
    let mut rows = Vec::with_capacity(total);
    for d in &snap.items {
        let row_rect = RectF { x, y, w: inner_w, h: row_h };
        let close_rect = if d.current && total > 1 {
            RectF {
                x: x + inner_w - close_sz - px(5.0, dpi, 1.0),
                y: y + (row_h - close_sz) * 0.5,
                w: close_sz,
                h: close_sz,
            }
        } else {
            RectF::EMPTY
        };
        rows.push((d.index, row_rect, close_rect));
        y += row_h + row_gap;
    }

    y += px(4.0, dpi, 1.0);
    let divider_y = y;
    y += px(8.0, dpi, 1.0);

    let half_w = (inner_w - gap) * 0.5;
    let new_btn = RectF { x, y, w: half_w, h: btn_h };
    let tv_btn = RectF { x: x + half_w + gap, y, w: half_w, h: btn_h };
    y += btn_h + pad;

    let card_h = y - sh;
    let card = RectF { x: sh, y: sh, w: card_w, h: card_h };
    let win_w = (card_w + sh * 2.0).round() as i32;
    let win_h = (card_h + sh * 2.0).round() as i32;
    PopupLayout { win_w, win_h, card, prev, title, next, rows, divider_y, new_btn, tv_btn }
}

fn hit_popup(l: &PopupLayout, x: i32, y: i32) -> PopupHit {
    let fx = x as f32;
    let fy = y as f32;
    if l.prev.contains(fx, fy) {
        return PopupHit::Prev;
    }
    if l.next.contains(fx, fy) {
        return PopupHit::Next;
    }
    for &(idx, row, close) in &l.rows {
        if close.contains(fx, fy) {
            return PopupHit::CloseRow(idx);
        }
        if row.contains(fx, fy) {
            return PopupHit::Row(idx);
        }
    }
    if l.new_btn.contains(fx, fy) {
        return PopupHit::NewDesktop;
    }
    if l.tv_btn.contains(fx, fy) {
        return PopupHit::TaskView;
    }
    PopupHit::None
}

fn render_popup(st: &AppState) {
    if !st.popup_open {
        return;
    }
    let l = compute_popup_layout(&st.snapshot, st.dpi);
    let Some(surf) = Surface::new(l.win_w, l.win_h) else { return };
    let pal = &st.palette;
    let r_card = px(12.0, st.dpi, 1.0);
    let r_btn = px(8.0, st.dpi, 1.0);
    let s1 = px(1.0, st.dpi, 1.0).max(1.0);

    // Shadow + card surface
    surf.draw_shadow(l.card.x, l.card.y, l.card.w, l.card.h, r_card, pal.dark);
    surf.fill_round_rect(l.card.x, l.card.y, l.card.w, l.card.h, r_card, argb_rgb(250, pal.card));
    let border_col = if pal.dark { mix_rgb(pal.border, pal.text, 0.08) } else { pal.border };
    surf.stroke_round_rect(l.card.x, l.card.y, l.card.w, l.card.h, r_card, s1, argb_rgb(235, border_col));

    let total = st.snapshot.items.len().max(1);
    let cur = st.snapshot.current_index.min(total - 1);
    let can_prev = cur > 0;
    let can_next = cur + 1 < total;
    let btn_bg = mix_rgb(pal.card, pal.text, if pal.dark { 0.045 } else { 0.03 });
    let btn_hover = mix_rgb(pal.hover, pal.text, if pal.dark { 0.05 } else { 0.02 });
    let sub_border = argb_rgb(if pal.dark { 95 } else { 145 }, pal.border);

    // Header prev button
    let prev_bg = if st.popup_hover == PopupHit::Prev && can_prev { btn_hover } else { btn_bg };
    surf.fill_round_rect(l.prev.x, l.prev.y, l.prev.w, l.prev.h, r_btn, argb_rgb(245, prev_bg));
    surf.stroke_round_rect(l.prev.x, l.prev.y, l.prev.w, l.prev.h, r_btn, s1, sub_border);
    surf.draw_chevron(
        l.prev.cx(),
        l.prev.cy(),
        px(4.5, st.dpi, 1.0),
        px(1.5, st.dpi, 1.0).max(1.2),
        0,
        if can_prev { argb_rgb(245, pal.text) } else { argb_rgb(90, pal.muted) },
    );

    // Header title
    let cur_name = st.snapshot.items.get(cur).map(|d| d.display_name()).unwrap_or_else(|| "Desktop 1".into());
    let title = format!("{cur_name} ({}/{total})", cur + 1);
    surf.draw_text_center(
        &title,
        &pal.font,
        px(12.2, st.dpi, 1.0),
        true,
        l.title.x,
        l.title.y,
        l.title.w,
        l.title.h,
        argb_rgb(255, pal.text),
    );

    // Header next button
    let next_bg = if st.popup_hover == PopupHit::Next && can_next { btn_hover } else { btn_bg };
    surf.fill_round_rect(l.next.x, l.next.y, l.next.w, l.next.h, r_btn, argb_rgb(245, next_bg));
    surf.stroke_round_rect(l.next.x, l.next.y, l.next.w, l.next.h, r_btn, s1, sub_border);
    surf.draw_chevron(
        l.next.cx(),
        l.next.cy(),
        px(4.5, st.dpi, 1.0),
        px(1.5, st.dpi, 1.0).max(1.2),
        1,
        if can_next { argb_rgb(245, pal.text) } else { argb_rgb(90, pal.muted) },
    );

    // Desktop list rows
    for (idx, row, close) in &l.rows {
        let Some(d) = st.snapshot.items.get(*idx) else { continue };
        let hovered = st.popup_hover == PopupHit::Row(*idx) || st.popup_hover == PopupHit::CloseRow(*idx);
        if d.current {
            let row_bg = if hovered { btn_hover } else { pal.hover };
            surf.fill_round_rect(row.x, row.y, row.w, row.h, r_btn, argb_rgb(235, row_bg));
        } else if hovered {
            surf.fill_round_rect(row.x, row.y, row.w, row.h, r_btn, argb_rgb(210, btn_bg));
        }

        // Indicator dot
        let dot_sz = px(7.0, st.dpi, 1.0);
        let dot_x = row.x + px(10.0, st.dpi, 1.0);
        let dot_y = row.cy() - dot_sz * 0.5;
        let dot_col = if d.current { argb_rgb(255, pal.accent) } else { argb_rgb(160, pal.border) };
        surf.fill_ellipse(dot_x, dot_y, dot_sz, dot_sz, dot_col);

        let right_pad = if close.w > 0.0 { close.w + px(8.0, st.dpi, 1.0) } else { px(10.0, st.dpi, 1.0) };
        let text_x = dot_x + dot_sz + px(9.0, st.dpi, 1.0);
        let text_w = (row.x + row.w - right_pad - text_x).max(20.0);
        let label = format!("Desktop {} — {}", d.index + 1, d.display_name());
        let text_col = if d.current || hovered { argb_rgb(255, pal.text) } else { argb_rgb(225, pal.muted) };
        surf.draw_text_left(
            &label,
            &pal.font,
            px(11.8, st.dpi, 1.0),
            d.current,
            text_x,
            row.y,
            text_w,
            row.h,
            text_col,
        );

        if close.w > 0.0 {
            let close_hov = st.popup_hover == PopupHit::CloseRow(*idx);
            if close_hov {
                surf.fill_round_rect(close.x, close.y, close.w, close.h, px(5.0, st.dpi, 1.0), argb_rgb(220, pal.card));
            }
            let x_col = if close_hov { argb_rgb(255, pal.danger) } else { argb_rgb(190, pal.muted) };
            surf.draw_close_x(close.cx(), close.cy(), px(3.8, st.dpi, 1.0), px(1.4, st.dpi, 1.0).max(1.1), x_col);
        }
    }

    // Subtle divider
    surf.draw_line_round(
        l.card.x + px(10.0, st.dpi, 1.0),
        l.divider_y,
        l.card.x + l.card.w - px(10.0, st.dpi, 1.0),
        l.divider_y,
        s1,
        argb_rgb(if pal.dark { 85 } else { 130 }, pal.border),
    );

    // Footer buttons
    let new_bg = if st.popup_hover == PopupHit::NewDesktop { btn_hover } else { btn_bg };
    surf.fill_round_rect(l.new_btn.x, l.new_btn.y, l.new_btn.w, l.new_btn.h, r_btn, argb_rgb(245, new_bg));
    surf.stroke_round_rect(l.new_btn.x, l.new_btn.y, l.new_btn.w, l.new_btn.h, r_btn, s1, sub_border);
    surf.draw_plus(
        l.new_btn.x + px(18.0, st.dpi, 1.0),
        l.new_btn.cy(),
        px(4.2, st.dpi, 1.0),
        px(1.5, st.dpi, 1.0).max(1.2),
        argb_rgb(245, pal.text),
    );
    surf.draw_text_left(
        "New desktop",
        &pal.font,
        px(11.3, st.dpi, 1.0),
        false,
        l.new_btn.x + px(28.0, st.dpi, 1.0),
        l.new_btn.y,
        l.new_btn.w - px(32.0, st.dpi, 1.0),
        l.new_btn.h,
        argb_rgb(250, pal.text),
    );

    let tv_bg = if st.popup_hover == PopupHit::TaskView { btn_hover } else { btn_bg };
    surf.fill_round_rect(l.tv_btn.x, l.tv_btn.y, l.tv_btn.w, l.tv_btn.h, r_btn, argb_rgb(245, tv_bg));
    surf.stroke_round_rect(l.tv_btn.x, l.tv_btn.y, l.tv_btn.w, l.tv_btn.h, r_btn, s1, sub_border);
    surf.draw_task_view(
        l.tv_btn.x + px(24.0, st.dpi, 1.0),
        l.tv_btn.cy(),
        px(10.0, st.dpi, 1.0),
        px(1.25, st.dpi, 1.0).max(1.0),
        argb_rgb(245, pal.text),
    );
    surf.draw_text_left(
        "Task View",
        &pal.font,
        px(11.3, st.dpi, 1.0),
        false,
        l.tv_btn.x + px(35.0, st.dpi, 1.0),
        l.tv_btn.y,
        l.tv_btn.w - px(39.0, st.dpi, 1.0),
        l.tv_btn.h,
        argb_rgb(250, pal.text),
    );

    surf.present(st.popup_hwnd, st.popup_pos.0, st.popup_pos.1);
}

struct OptionsLayout {
    win_w: i32,
    win_h: i32,
    card: RectF,
    header_y: f32,
    seg_s: RectF,
    seg_m: RectF,
    seg_l: RectF,
    rename: RectF,
    div1: f32,
    show_number: RectF,
    show_arrows: RectF,
    vertical: RectF,
    lock_pos: RectF,
    div2: f32,
    start_win: RectF,
    start_rf: RectF,
    exit_rf: RectF,
    div3: f32,
    reset_pos: RectF,
    quit: RectF,
}

fn compute_options_layout(dpi: u32) -> OptionsLayout {
    let sh = px(SHADOW_PAD_LOGICAL, dpi, 1.0).round();
    let card_w = px(228.0, dpi, 1.0).round();
    let pad = px(7.0, dpi, 1.0);
    let inner_w = card_w - pad * 2.0;
    let x = sh + pad;
    let mut y = sh + pad;

    let header_y = y;
    y += px(26.0, dpi, 1.0);

    // Inline Size segmented control row
    let seg_h = px(26.0, dpi, 1.0);
    let seg_total_w = px(92.0, dpi, 1.0);
    let seg_x = x + inner_w - seg_total_w - px(4.0, dpi, 1.0);
    let seg_w = seg_total_w / 3.0;
    let seg_s = RectF { x: seg_x, y, w: seg_w, h: seg_h };
    let seg_m = RectF { x: seg_x + seg_w, y, w: seg_w, h: seg_h };
    let seg_l = RectF { x: seg_x + seg_w * 2.0, y, w: seg_w, h: seg_h };
    y += seg_h + px(6.0, dpi, 1.0);

    let row_h = px(28.0, dpi, 1.0);
    let row_gap = px(1.5, dpi, 1.0);
    let next_row = |yy: &mut f32| -> RectF {
        let r = RectF { x, y: *yy, w: inner_w, h: row_h };
        *yy += row_h + row_gap;
        r
    };

    let rename = next_row(&mut y);
    y += px(3.0, dpi, 1.0);
    let div1 = y;
    y += px(5.0, dpi, 1.0);

    let show_number = next_row(&mut y);
    let show_arrows = next_row(&mut y);
    let vertical = next_row(&mut y);
    let lock_pos = next_row(&mut y);
    y += px(3.0, dpi, 1.0);
    let div2 = y;
    y += px(5.0, dpi, 1.0);

    let start_win = next_row(&mut y);
    let start_rf = next_row(&mut y);
    let exit_rf = next_row(&mut y);
    y += px(3.0, dpi, 1.0);
    let div3 = y;
    y += px(5.0, dpi, 1.0);

    let reset_pos = next_row(&mut y);
    let quit = next_row(&mut y);
    y += pad;

    let card_h = y - sh;
    let card = RectF { x: sh, y: sh, w: card_w, h: card_h };
    let win_w = (card_w + sh * 2.0).round() as i32;
    let win_h = (card_h + sh * 2.0).round() as i32;
    OptionsLayout {
        win_w,
        win_h,
        card,
        header_y,
        seg_s,
        seg_m,
        seg_l,
        rename,
        div1,
        show_number,
        show_arrows,
        vertical,
        lock_pos,
        div2,
        start_win,
        start_rf,
        exit_rf,
        div3,
        reset_pos,
        quit,
    }
}

fn hit_options(l: &OptionsLayout, x: i32, y: i32) -> OptHit {
    let fx = x as f32;
    let fy = y as f32;
    if l.seg_s.contains(fx, fy) {
        OptHit::SizeSmall
    } else if l.seg_m.contains(fx, fy) {
        OptHit::SizeMedium
    } else if l.seg_l.contains(fx, fy) {
        OptHit::SizeLarge
    } else if l.rename.contains(fx, fy) {
        OptHit::Rename
    } else if l.show_number.contains(fx, fy) {
        OptHit::ShowNumber
    } else if l.show_arrows.contains(fx, fy) {
        OptHit::ShowArrows
    } else if l.vertical.contains(fx, fy) {
        OptHit::ToggleVertical
    } else if l.lock_pos.contains(fx, fy) {
        OptHit::LockPos
    } else if l.start_win.contains(fx, fy) {
        OptHit::StartWin
    } else if l.start_rf.contains(fx, fy) {
        OptHit::StartRf
    } else if l.exit_rf.contains(fx, fy) {
        OptHit::ExitRf
    } else if l.reset_pos.contains(fx, fy) {
        OptHit::ResetPos
    } else if l.quit.contains(fx, fy) {
        OptHit::Quit
    } else {
        OptHit::None
    }
}

fn render_options(st: &AppState) {
    if !st.options_open {
        return;
    }
    let l = compute_options_layout(st.dpi);
    let Some(surf) = Surface::new(l.win_w, l.win_h) else { return };
    let pal = &st.palette;
    let r_card = px(12.0, st.dpi, 1.0);
    let r_row = px(7.0, st.dpi, 1.0);
    let s1 = px(1.0, st.dpi, 1.0).max(1.0);

    // Shadow + card
    surf.draw_shadow(l.card.x, l.card.y, l.card.w, l.card.h, r_card, pal.dark);
    surf.fill_round_rect(l.card.x, l.card.y, l.card.w, l.card.h, r_card, argb_rgb(250, pal.card));
    let border_col = if pal.dark { mix_rgb(pal.border, pal.text, 0.08) } else { pal.border };
    surf.stroke_round_rect(l.card.x, l.card.y, l.card.w, l.card.h, r_card, s1, argb_rgb(235, border_col));

    // Title header
    surf.draw_text_left(
        "DeskSwitch",
        &pal.font,
        px(11.6, st.dpi, 1.0),
        true,
        l.card.x + px(13.0, st.dpi, 1.0),
        l.header_y,
        px(120.0, st.dpi, 1.0),
        px(20.0, st.dpi, 1.0),
        argb_rgb(255, pal.text),
    );
    let count_lbl = format!(
        "{}/{}",
        st.snapshot.current_index + 1,
        st.snapshot.items.len().max(1)
    );
    surf.draw_text_center(
        &count_lbl,
        &pal.font,
        px(10.5, st.dpi, 1.0),
        false,
        l.card.x + l.card.w - px(46.0, st.dpi, 1.0),
        l.header_y,
        px(36.0, st.dpi, 1.0),
        px(20.0, st.dpi, 1.0),
        argb_rgb(210, pal.muted),
    );

    // Segmented Size control row
    surf.draw_text_left(
        "Size",
        &pal.font,
        px(11.6, st.dpi, 1.0),
        false,
        l.card.x + px(13.0, st.dpi, 1.0),
        l.seg_s.y,
        px(70.0, st.dpi, 1.0),
        l.seg_s.h,
        argb_rgb(240, pal.muted),
    );
    let seg_track_bg = mix_rgb(pal.card, pal.text, if pal.dark { 0.06 } else { 0.05 });
    let track_r = px(7.0, st.dpi, 1.0);
    surf.fill_round_rect(
        l.seg_s.x - px(2.0, st.dpi, 1.0),
        l.seg_s.y,
        l.seg_s.w * 3.0 + px(4.0, st.dpi, 1.0),
        l.seg_s.h,
        track_r,
        argb_rgb(245, seg_track_bg),
    );
    let segs = [
        (l.seg_s, "S", PillSize::Small, OptHit::SizeSmall),
        (l.seg_m, "M", PillSize::Medium, OptHit::SizeMedium),
        (l.seg_l, "L", PillSize::Large, OptHit::SizeLarge),
    ];
    for (r, label, size, hit) in segs {
        let active = st.settings.size == size;
        let hov = st.options_hover == hit;
        if active {
            surf.fill_round_rect(
                r.x + px(1.0, st.dpi, 1.0),
                r.y + px(2.0, st.dpi, 1.0),
                r.w - px(2.0, st.dpi, 1.0),
                r.h - px(4.0, st.dpi, 1.0),
                px(5.5, st.dpi, 1.0),
                argb_rgb(255, pal.accent),
            );
        } else if hov {
            surf.fill_round_rect(
                r.x + px(1.0, st.dpi, 1.0),
                r.y + px(2.0, st.dpi, 1.0),
                r.w - px(2.0, st.dpi, 1.0),
                r.h - px(4.0, st.dpi, 1.0),
                px(5.5, st.dpi, 1.0),
                argb_rgb(220, pal.hover),
            );
        }
        let tc = if active { argb_rgb(255, pal.accent_text) } else { argb_rgb(235, pal.text) };
        surf.draw_text_center(label, &pal.font, px(10.8, st.dpi, 1.0), active, r.x, r.y, r.w, r.h, tc);
    }

    // Rename row with pencil icon
    if st.options_hover == OptHit::Rename {
        surf.fill_round_rect(l.rename.x, l.rename.y, l.rename.w, l.rename.h, r_row, argb_rgb(230, pal.hover));
    }
    surf.draw_pencil(
        l.rename.x + px(15.0, st.dpi, 1.0),
        l.rename.cy(),
        px(11.0, st.dpi, 1.0),
        px(1.3, st.dpi, 1.0).max(1.0),
        argb_rgb(235, pal.text),
    );
    surf.draw_text_left(
        "Rename desktop…",
        &pal.font,
        px(11.6, st.dpi, 1.0),
        false,
        l.rename.x + px(30.0, st.dpi, 1.0),
        l.rename.y,
        l.rename.w - px(38.0, st.dpi, 1.0),
        l.rename.h,
        argb_rgb(255, pal.text),
    );

    // Helper for toggle rows with smooth pill switch on the right
    let draw_toggle = |r: RectF, label: &str, on: bool, hit: OptHit| {
        if st.options_hover == hit {
            surf.fill_round_rect(r.x, r.y, r.w, r.h, r_row, argb_rgb(230, pal.hover));
        }
        let tc = if on || st.options_hover == hit { argb_rgb(255, pal.text) } else { argb_rgb(228, pal.muted) };
        surf.draw_text_left(
            label,
            &pal.font,
            px(11.5, st.dpi, 1.0),
            false,
            r.x + px(8.0, st.dpi, 1.0),
            r.y,
            r.w - px(48.0, st.dpi, 1.0),
            r.h,
            tc,
        );
        // Mini pill switch
        let sw_w = px(28.0, st.dpi, 1.0);
        let sw_h = px(15.0, st.dpi, 1.0);
        let sw_x = r.x + r.w - sw_w - px(7.0, st.dpi, 1.0);
        let sw_y = r.cy() - sw_h * 0.5;
        let track_col = if on {
            argb_rgb(255, pal.accent)
        } else {
            argb_rgb(if pal.dark { 150 } else { 190 }, pal.border)
        };
        surf.fill_round_rect(sw_x, sw_y, sw_w, sw_h, sw_h * 0.5, track_col);
        let knob_d = sw_h - px(4.0, st.dpi, 1.0);
        let knob_x = if on {
            sw_x + sw_w - knob_d - px(2.0, st.dpi, 1.0)
        } else {
            sw_x + px(2.0, st.dpi, 1.0)
        };
        let knob_y = sw_y + px(2.0, st.dpi, 1.0);
        let knob_col = if on { argb_rgb(255, pal.accent_text) } else { argb(245, 255, 255, 255) };
        surf.fill_ellipse(knob_x, knob_y, knob_d, knob_d, knob_col);
    };

    let div_col = argb_rgb(if pal.dark { 85 } else { 130 }, pal.border);
    let draw_div = |dy: f32| {
        surf.draw_line_round(
            l.card.x + px(10.0, st.dpi, 1.0),
            dy,
            l.card.x + l.card.w - px(10.0, st.dpi, 1.0),
            dy,
            s1,
            div_col,
        );
    };

    draw_div(l.div1);
    draw_toggle(l.show_number, "Show desktop number", st.settings.show_number, OptHit::ShowNumber);
    draw_toggle(l.show_arrows, "Show prev/next arrows", st.settings.show_arrows, OptHit::ShowArrows);
    draw_toggle(l.vertical, "Vertical layout", st.settings.orientation == Orientation::Vertical, OptHit::ToggleVertical);
    draw_toggle(l.lock_pos, "Lock position", st.settings.lock_position, OptHit::LockPos);

    draw_div(l.div2);
    draw_toggle(l.start_win, "Start with Windows", st.settings.start_with_windows, OptHit::StartWin);
    draw_toggle(l.start_rf, "Start with rustyfiles", st.settings.start_with_rustyfiles, OptHit::StartRf);
    draw_toggle(l.exit_rf, "Exit with rustyfiles", st.settings.exit_with_rustyfiles, OptHit::ExitRf);

    draw_div(l.div3);
    // Reset position
    if st.options_hover == OptHit::ResetPos {
        surf.fill_round_rect(l.reset_pos.x, l.reset_pos.y, l.reset_pos.w, l.reset_pos.h, r_row, argb_rgb(230, pal.hover));
    }
    surf.draw_reset(
        l.reset_pos.x + px(15.0, st.dpi, 1.0),
        l.reset_pos.cy(),
        px(11.0, st.dpi, 1.0),
        px(1.3, st.dpi, 1.0).max(1.0),
        argb_rgb(230, pal.muted),
    );
    surf.draw_text_left(
        "Reset position",
        &pal.font,
        px(11.5, st.dpi, 1.0),
        false,
        l.reset_pos.x + px(30.0, st.dpi, 1.0),
        l.reset_pos.y,
        l.reset_pos.w - px(38.0, st.dpi, 1.0),
        l.reset_pos.h,
        argb_rgb(250, pal.text),
    );

    // Quit
    let quit_hov = st.options_hover == OptHit::Quit;
    if quit_hov {
        surf.fill_round_rect(
            l.quit.x,
            l.quit.y,
            l.quit.w,
            l.quit.h,
            r_row,
            argb_rgb(if pal.dark { 58 } else { 36 }, pal.danger),
        );
    }
    let quit_col = if quit_hov { argb_rgb(255, pal.danger) } else { argb_rgb(235, pal.muted) };
    surf.draw_quit_icon(
        l.quit.x + px(15.0, st.dpi, 1.0),
        l.quit.cy(),
        px(10.5, st.dpi, 1.0),
        px(1.4, st.dpi, 1.0).max(1.1),
        quit_col,
    );
    surf.draw_text_left(
        "Quit",
        &pal.font,
        px(11.5, st.dpi, 1.0),
        false,
        l.quit.x + px(30.0, st.dpi, 1.0),
        l.quit.y,
        l.quit.w - px(38.0, st.dpi, 1.0),
        l.quit.h,
        if quit_hov { argb_rgb(255, pal.danger) } else { argb_rgb(250, pal.text) },
    );

    surf.present(st.options_hwnd, st.options_pos.0, st.options_pos.1);
}

fn anchor_above_pill(pill_hwnd: HWND, win_w: i32, win_h: i32, dpi: u32, orientation: Orientation) -> (i32, i32) {
    let mut wr = RECT::default();
    let _ = unsafe { GetWindowRect(pill_hwnd, &mut wr) };
    let sh = px_i(SHADOW_PAD_LOGICAL, dpi, 1.0);
    let gap = px_i(2.0, dpi, 1.0);
    let (raw_x, raw_y) = if orientation == Orientation::Horizontal {
        (wr.left, wr.top - win_h + sh - gap)
    } else {
        (wr.right - sh + gap, wr.bottom - win_h)
    };
    clamp_to_screen(raw_x, raw_y, win_w, win_h)
}

fn take_hide_popup(st: &mut AppState) -> Option<HWND> {
    if st.popup_open {
        st.popup_open = false;
        st.popup_hover = PopupHit::None;
        st.last_popup_close_ms = now_ms();
        render_pill(st, None);
        Some(st.popup_hwnd)
    } else {
        None
    }
}

fn take_hide_options(st: &mut AppState) -> Option<HWND> {
    if st.options_open {
        st.options_open = false;
        st.options_hover = OptHit::None;
        st.last_options_close_ms = now_ms();
        Some(st.options_hwnd)
    } else {
        None
    }
}

fn do_hide(hwnd: Option<HWND>) {
    if let Some(h) = hwnd {
        unsafe {
            let _ = ShowWindow(h, SW_HIDE);
        }
    }
}

fn toggle_popup() {
    let mut should_show = false;
    let mut popup_hwnd = HWND::default();
    let mut to_hide_popup = None;
    let mut to_hide_options = None;
    STATE.with(|s| {
        let Ok(mut b) = s.try_borrow_mut() else { return };
        let Some(st) = b.as_mut() else { return };
        if st.popup_open {
            to_hide_popup = take_hide_popup(st);
            return;
        }
        // Avoid immediately re-opening if clicking the center pill just dismissed the popup
        if now_ms().saturating_sub(st.last_popup_close_ms) < 180 {
            return;
        }
        to_hide_options = take_hide_options(st);
        st.snapshot = desktops::read_snapshot();
        let l = compute_popup_layout(&st.snapshot, st.dpi);
        st.popup_pos = anchor_above_pill(st.pill_hwnd, l.win_w, l.win_h, st.dpi, st.settings.orientation);
        st.popup_open = true;
        st.popup_hover = PopupHit::None;
        render_pill(st, None);
        render_popup(st);
        popup_hwnd = st.popup_hwnd;
        should_show = true;
    });
    do_hide(to_hide_popup);
    do_hide(to_hide_options);
    if should_show {
        unsafe {
            let _ = SetWindowPos(popup_hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
            let _ = ShowWindow(popup_hwnd, SW_SHOW);
            let _ = SetForegroundWindow(popup_hwnd);
            let _ = SetFocus(Some(popup_hwnd));
        }
    }
}

fn toggle_options() {
    let mut should_show = false;
    let mut options_hwnd = HWND::default();
    let mut to_hide_popup = None;
    let mut to_hide_options = None;
    STATE.with(|s| {
        let Ok(mut b) = s.try_borrow_mut() else { return };
        let Some(st) = b.as_mut() else { return };
        if st.options_open {
            to_hide_options = take_hide_options(st);
            return;
        }
        if now_ms().saturating_sub(st.last_options_close_ms) < 180 {
            return;
        }
        to_hide_popup = take_hide_popup(st);
        st.snapshot = desktops::read_snapshot();
        let l = compute_options_layout(st.dpi);
        st.options_pos = anchor_above_pill(st.pill_hwnd, l.win_w, l.win_h, st.dpi, st.settings.orientation);
        st.options_open = true;
        st.options_hover = OptHit::None;
        render_options(st);
        options_hwnd = st.options_hwnd;
        should_show = true;
    });
    do_hide(to_hide_popup);
    do_hide(to_hide_options);
    if should_show {
        unsafe {
            let _ = SetWindowPos(options_hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
            let _ = ShowWindow(options_hwnd, SW_SHOW);
            let _ = SetForegroundWindow(options_hwnd);
            let _ = SetFocus(Some(options_hwnd));
        }
    }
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
    let dlg_w = 276;
    let dlg_h = 112;
    let (x, y) = clamp_to_screen(wr.left, wr.top - dlg_h - 6, dlg_w, dlg_h);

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
            WS_CHILD | WS_VISIBLE | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            14,
            34,
            dlg_w - 28,
            26,
            Some(dlg),
            Some(HMENU(IDC_RENAME_EDIT as *mut _)),
            Some(hinst.into()),
            None,
        )
        .ok()?
    };
    let font_name = to_wide("Segoe UI");
    let font = unsafe {
        CreateFontW(
            -13,
            0,
            0,
            0,
            FW_SEMIBOLD.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            PCWSTR(font_name.as_ptr()),
        )
    };
    unsafe {
        let _ = SendMessageW(edit, 0x0030, Some(WPARAM(font.0 as usize)), Some(LPARAM(1))); // WM_SETFONT
    }

    let ok_btn = unsafe {
        CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("Save"),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
            dlg_w - 166,
            70,
            72,
            28,
            Some(dlg),
            Some(HMENU(IDC_RENAME_OK as *mut _)),
            Some(hinst.into()),
            None,
        )
        .ok()
    };
    let cancel_btn = unsafe {
        CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("Cancel"),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(BS_PUSHBUTTON as u32),
            dlg_w - 86,
            70,
            72,
            28,
            Some(dlg),
            Some(HMENU(IDC_RENAME_CANCEL as *mut _)),
            Some(hinst.into()),
            None,
        )
        .ok()
    };
    if let Some(b) = ok_btn {
        unsafe { let _ = SendMessageW(b, 0x0030, Some(WPARAM(font.0 as usize)), Some(LPARAM(1))); }
    }
    if let Some(b) = cancel_btn {
        unsafe { let _ = SendMessageW(b, 0x0030, Some(WPARAM(font.0 as usize)), Some(LPARAM(1))); }
    }

    unsafe {
        let _ = SetForegroundWindow(dlg);
        let _ = SetFocus(Some(edit));
        let _ = SendMessageW(edit, 0x00B1, Some(WPARAM(0)), Some(LPARAM(-1))); // EM_SETSEL
    }

    let mut msg = MSG::default();
    while unsafe { IsWindow(Some(dlg)).as_bool() } {
        if unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() } {
            if msg.message == WM_KEYDOWN && msg.wParam.0 == VK_ESCAPE {
                let _ = unsafe { DestroyWindow(dlg) };
                break;
            }
            if msg.message == WM_KEYDOWN && msg.wParam.0 == VK_RETURN {
                let _ = unsafe { SendMessageW(dlg, WM_COMMAND, Some(WPARAM(IDC_RENAME_OK as usize)), Some(LPARAM(0))) };
                continue;
            }
            let _ = unsafe { TranslateMessage(&msg) };
            unsafe { DispatchMessageW(&msg) };
        } else {
            std::thread::sleep(std::time::Duration::from_millis(12));
        }
    }
    unsafe { let _ = DeleteObject(font.into()); }
    RENAME_RESULT.with(|c| c.borrow_mut().take())
}

unsafe extern "system" fn rename_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let pal = STATE.with(|s| {
                s.borrow()
                    .as_ref()
                    .map(|a| a.palette.clone())
                    .unwrap_or_else(Palette::dark_default)
            });
            let brush = unsafe { CreateSolidBrush(COLORREF(pal.card.colorref())) };
            let _ = unsafe { FillRect(hdc, &ps.rcPaint, brush) };
            let _ = unsafe { DeleteObject(brush.into()) };

            let font_w = to_wide(&pal.font);
            let font = unsafe {
                CreateFontW(
                    -13,
                    0,
                    0,
                    0,
                    FW_SEMIBOLD.0 as i32,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    CLEARTYPE_QUALITY,
                    (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
                    PCWSTR(font_w.as_ptr()),
                )
            };
            unsafe {
                let old = SelectObject(hdc, font.into());
                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, COLORREF(pal.text.colorref()));
                let mut title = to_wide("Rename current desktop");
                let len = title.len() - 1;
                let mut r = RECT { left: 14, top: 8, right: 260, bottom: 28 };
                let _ = DrawTextW(hdc, &mut title[..len], &mut r, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
                SelectObject(hdc, old);
                let _ = DeleteObject(font.into());
            }

            let _ = unsafe { EndPaint(hwnd, &ps) };
            LRESULT(0)
        }
        WM_CTLCOLOREDIT => {
            let hdc = HDC(wp.0 as *mut _);
            let pal = STATE.with(|s| {
                s.borrow()
                    .as_ref()
                    .map(|a| a.palette.clone())
                    .unwrap_or_else(Palette::dark_default)
            });
            let edit_bg = mix_rgb(pal.card, pal.text, if pal.dark { 0.06 } else { 0.04 });
            unsafe {
                SetTextColor(hdc, COLORREF(pal.text.colorref()));
                SetBkColor(hdc, COLORREF(edit_bg.colorref()));
                let brush = CreateSolidBrush(COLORREF(edit_bg.colorref()));
                LRESULT(brush.0 as isize)
            }
        }
        WM_COMMAND => {
            let id = (wp.0 & 0xFFFF) as isize;
            if id == IDC_RENAME_OK {
                if let Ok(edit) = unsafe { GetDlgItem(Some(hwnd), IDC_RENAME_EDIT as i32) } {
                    let mut buf = [0u16; 128];
                    let n = unsafe { GetWindowTextW(edit, &mut buf) };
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

fn on_timer() {
    let mut should_quit = false;
    let mut pill_hwnd = HWND::default();
    let mut show_change: Option<bool> = None;
    let mut to_hide_popup = None;
    let mut to_hide_options = None;

    STATE.with(|s| {
        let Ok(mut borrow) = s.try_borrow_mut() else { return };
        let Some(st) = borrow.as_mut() else { return };
        pill_hwnd = st.pill_hwnd;
        st.tick_count = st.tick_count.wrapping_add(1);

        let mut redraw = false;
        let snap = desktops::read_snapshot();
        if snap != st.snapshot {
            st.snapshot = snap;
            redraw = true;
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
                    redraw = true;
                }
            }
        }

        if redraw {
            render_pill(st, None);
            if st.popup_open {
                let l = compute_popup_layout(&st.snapshot, st.dpi);
                st.popup_pos = anchor_above_pill(st.pill_hwnd, l.win_w, l.win_h, st.dpi, st.settings.orientation);
                render_popup(st);
            }
            if st.options_open {
                render_options(st);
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
                to_hide_popup = take_hide_popup(st);
                to_hide_options = take_hide_options(st);
                show_change = Some(false);
            }
        }
    });

    do_hide(to_hide_popup);
    do_hide(to_hide_options);
    if should_quit {
        unsafe { PostQuitMessage(0) };
        return;
    }
    if let Some(vis) = show_change {
        let _ = unsafe { ShowWindow(pill_hwnd, if vis { SW_SHOWNOACTIVATE } else { SW_HIDE }) };
    }
}

unsafe extern "system" fn pill_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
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
                    render_pill(st, None);
                    if st.popup_open {
                        let l = compute_popup_layout(&st.snapshot, st.dpi);
                        st.popup_pos = anchor_above_pill(st.pill_hwnd, l.win_w, l.win_h, st.dpi, st.settings.orientation);
                        render_popup(st);
                    }
                    if st.options_open {
                        let l = compute_options_layout(st.dpi);
                        st.options_pos = anchor_above_pill(st.pill_hwnd, l.win_w, l.win_h, st.dpi, st.settings.orientation);
                        render_options(st);
                    }
                }
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lp.0 & 0xFFFF) as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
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
                            let nx = st.drag_start_win.x + dx;
                            let ny = st.drag_start_win.y + dy;
                            let _ = unsafe {
                                SetWindowPos(hwnd, Some(HWND_TOPMOST), nx, ny, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE)
                            };
                        }
                        return;
                    }
                    let l = compute_pill_layout(&st.settings, st.dpi);
                    let z = hit_pill(&l, x, y);
                    if z != st.hover {
                        st.hover = z;
                        render_pill(st, None);
                    }
                }
            });
            let mut tme = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            let _ = unsafe { TrackMouseEvent(&mut tme) };
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut()
                    && st.hover != Zone::None
                {
                    st.hover = Zone::None;
                    render_pill(st, None);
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
                    let l = compute_pill_layout(&st.settings, st.dpi);
                    st.pressed = hit_pill(&l, x, y);
                    st.dragging = !st.settings.lock_position;
                    st.drag_moved = false;
                    let _ = unsafe { GetCursorPos(&mut st.drag_start_cursor) };
                    let mut wr = RECT::default();
                    let _ = unsafe { GetWindowRect(hwnd, &mut wr) };
                    st.drag_start_win = POINT { x: wr.left, y: wr.top };
                    render_pill(st, None);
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
                    render_pill(st, None);
                }
            });
            match action {
                Zone::Prev => {
                    desktops::previous_desktop();
                }
                Zone::Next => {
                    desktops::next_desktop();
                }
                Zone::Center => toggle_popup(),
                Zone::None => {}
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            toggle_options();
            LRESULT(0)
        }
        WM_TIMER => {
            if wp.0 == TIMER_POLL {
                on_timer();
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

unsafe extern "system" fn popup_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) == WA_INACTIVE {
                let to_hide = STATE.with(|s| {
                    let Ok(mut b) = s.try_borrow_mut() else { return None };
                    b.as_mut().and_then(take_hide_popup)
                });
                do_hide(to_hide);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wp.0 == VK_ESCAPE {
                let to_hide = STATE.with(|s| {
                    let Ok(mut b) = s.try_borrow_mut() else { return None };
                    b.as_mut().and_then(take_hide_popup)
                });
                do_hide(to_hide);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lp.0 & 0xFFFF) as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            STATE.with(|s| {
                let Ok(mut b) = s.try_borrow_mut() else { return };
                if let Some(st) = b.as_mut()
                    && st.popup_open
                {
                    let l = compute_popup_layout(&st.snapshot, st.dpi);
                    let h = hit_popup(&l, x, y);
                    if h != st.popup_hover {
                        st.popup_hover = h;
                        render_popup(st);
                    }
                }
            });
            let mut tme = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            let _ = unsafe { TrackMouseEvent(&mut tme) };
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            STATE.with(|s| {
                let Ok(mut b) = s.try_borrow_mut() else { return };
                if let Some(st) = b.as_mut()
                    && st.popup_open
                    && st.popup_hover != PopupHit::None
                {
                    st.popup_hover = PopupHit::None;
                    render_popup(st);
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lp.0 & 0xFFFF) as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut cur_idx = 0;
            let mut total = 1;
            let mut to_hide = None;
            let hit = STATE.with(|s| {
                let Ok(mut b) = s.try_borrow_mut() else { return PopupHit::None };
                let Some(st) = b.as_mut() else { return PopupHit::None };
                cur_idx = st.snapshot.current_index;
                total = st.snapshot.items.len().max(1);
                let l = compute_popup_layout(&st.snapshot, st.dpi);
                let h = hit_popup(&l, x, y);
                if matches!(h, PopupHit::TaskView | PopupHit::Row(_)) {
                    to_hide = take_hide_popup(st);
                }
                h
            });
            do_hide(to_hide);
            match hit {
                PopupHit::Prev if cur_idx > 0 => {
                    desktops::previous_desktop();
                }
                PopupHit::Next if cur_idx + 1 < total => {
                    desktops::next_desktop();
                }
                PopupHit::Row(idx) => {
                    desktops::jump_to(cur_idx, idx);
                }
                PopupHit::CloseRow(_) if total > 1 => {
                    desktops::close_desktop();
                }
                PopupHit::NewDesktop => {
                    desktops::new_desktop();
                }
                PopupHit::TaskView => {
                    desktops::task_view();
                }
                _ => {}
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

unsafe extern "system" fn options_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) == WA_INACTIVE {
                let to_hide = STATE.with(|s| {
                    let Ok(mut b) = s.try_borrow_mut() else { return None };
                    b.as_mut().and_then(take_hide_options)
                });
                do_hide(to_hide);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wp.0 == VK_ESCAPE {
                let to_hide = STATE.with(|s| {
                    let Ok(mut b) = s.try_borrow_mut() else { return None };
                    b.as_mut().and_then(take_hide_options)
                });
                do_hide(to_hide);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lp.0 & 0xFFFF) as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            STATE.with(|s| {
                let Ok(mut b) = s.try_borrow_mut() else { return };
                if let Some(st) = b.as_mut()
                    && st.options_open
                {
                    let l = compute_options_layout(st.dpi);
                    let h = hit_options(&l, x, y);
                    if h != st.options_hover {
                        st.options_hover = h;
                        render_options(st);
                    }
                }
            });
            let mut tme = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            let _ = unsafe { TrackMouseEvent(&mut tme) };
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            STATE.with(|s| {
                let Ok(mut b) = s.try_borrow_mut() else { return };
                if let Some(st) = b.as_mut()
                    && st.options_open
                    && st.options_hover != OptHit::None
                {
                    st.options_hover = OptHit::None;
                    render_options(st);
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lp.0 & 0xFFFF) as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut do_rename = false;
            let mut do_quit = false;
            let mut pill_hwnd = HWND::default();
            let mut to_hide = None;

            STATE.with(|s| {
                let Ok(mut b) = s.try_borrow_mut() else { return };
                let Some(st) = b.as_mut() else { return };
                pill_hwnd = st.pill_hwnd;
                let l = compute_options_layout(st.dpi);
                let h = hit_options(&l, x, y);
                let mut move_to: Option<(i32, i32)> = None;
                match h {
                    OptHit::SizeSmall => st.settings.size = PillSize::Small,
                    OptHit::SizeMedium => st.settings.size = PillSize::Medium,
                    OptHit::SizeLarge => st.settings.size = PillSize::Large,
                    OptHit::Rename => {
                        to_hide = take_hide_options(st);
                        do_rename = true;
                        return;
                    }
                    OptHit::ShowNumber => st.settings.show_number = !st.settings.show_number,
                    OptHit::ShowArrows => st.settings.show_arrows = !st.settings.show_arrows,
                    OptHit::ToggleVertical => {
                        st.settings.orientation = match st.settings.orientation {
                            Orientation::Horizontal => Orientation::Vertical,
                            Orientation::Vertical => Orientation::Horizontal,
                        };
                    }
                    OptHit::LockPos => st.settings.lock_position = !st.settings.lock_position,
                    OptHit::StartWin => {
                        st.settings.start_with_windows = !st.settings.start_with_windows;
                        autostart::sync_run_entry(st.settings.start_with_windows, st.settings.start_with_rustyfiles);
                    }
                    OptHit::StartRf => {
                        st.settings.start_with_rustyfiles = !st.settings.start_with_rustyfiles;
                        st.watch_rustyfiles = st.settings.start_with_rustyfiles;
                        autostart::sync_run_entry(st.settings.start_with_windows, st.settings.start_with_rustyfiles);
                    }
                    OptHit::ExitRf => st.settings.exit_with_rustyfiles = !st.settings.exit_with_rustyfiles,
                    OptHit::ResetPos => {
                        st.settings.x = None;
                        st.settings.y = None;
                        let pl = compute_pill_layout(&st.settings, st.dpi);
                        move_to = Some(default_pill_position(pl.win_w, pl.win_h, st.dpi));
                        to_hide = take_hide_options(st);
                    }
                    OptHit::Quit => {
                        to_hide = take_hide_options(st);
                        do_quit = true;
                        return;
                    }
                    OptHit::None => return,
                }
                settings::save(&st.settings);
                render_pill(st, move_to);
                if st.options_open {
                    render_options(st);
                }
            });

            do_hide(to_hide);
            if do_quit {
                unsafe { PostQuitMessage(0) };
            } else if do_rename {
                let snap = desktops::read_snapshot();
                if let Some(cur) = snap.items.get(snap.current_index)
                    && let Some(name) = unsafe { show_rename_dialog(pill_hwnd, &cur.display_name()) }
                {
                    desktops::rename_desktop(&cur.guid, &name);
                    STATE.with(|s| {
                        let Ok(mut b) = s.try_borrow_mut() else { return };
                        if let Some(st) = b.as_mut() {
                            st.snapshot = desktops::read_snapshot();
                            render_pill(st, None);
                        }
                    });
                }
            }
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
    let _gdip = GdiplusSession::start();

    let cfg = settings::load();
    let look_path = look::look_path();
    let look_mtime = look::look_mtime(&look_path);
    let palette = look::load(&look_path, theme_override.as_deref());
    let watch_rustyfiles = watch_arg || cfg.start_with_rustyfiles;
    let rf_up = autostart::is_rustyfiles_running();
    let pill_visible = !watch_rustyfiles || rf_up;

    if cfg.start_with_windows || cfg.start_with_rustyfiles {
        autostart::sync_run_entry(cfg.start_with_windows, cfg.start_with_rustyfiles);
    }

    let hinst = unsafe { GetModuleHandleW(None).expect("GetModuleHandleW") };
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW).ok().unwrap_or_default() };

    let pill_class = w!("DeskSwitchPill");
    let popup_class = w!("DeskSwitchPopup");
    let opt_class = w!("DeskSwitchOptions");
    unsafe {
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(pill_wnd_proc),
            hInstance: hinst.into(),
            hCursor: cursor,
            lpszClassName: pill_class,
            ..Default::default()
        });
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(popup_wnd_proc),
            hInstance: hinst.into(),
            hCursor: cursor,
            lpszClassName: popup_class,
            ..Default::default()
        });
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(options_wnd_proc),
            hInstance: hinst.into(),
            hCursor: cursor,
            lpszClassName: opt_class,
            ..Default::default()
        });
    }

    let pill_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            pill_class,
            w!("DeskSwitch"),
            WS_POPUP,
            100,
            100,
            80,
            42,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW pill")
    };
    let popup_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            popup_class,
            w!("DeskSwitch Popup"),
            WS_POPUP,
            0,
            0,
            10,
            10,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW popup")
    };
    let options_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            opt_class,
            w!("DeskSwitch Options"),
            WS_POPUP,
            0,
            0,
            10,
            10,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW options")
    };

    let dpi = unsafe { GetDpiForWindow(pill_hwnd) }.max(96);
    let init_layout = compute_pill_layout(&cfg, dpi);
    let init_pos = match (cfg.x, cfg.y) {
        (Some(x), Some(y)) => clamp_to_screen(x, y, init_layout.win_w, init_layout.win_h),
        _ => default_pill_position(init_layout.win_w, init_layout.win_h, dpi),
    };

    let state = AppState {
        settings: cfg,
        palette,
        look_path,
        look_mtime,
        theme_override,
        snapshot: desktops::read_snapshot(),
        dpi,
        pill_hwnd,
        popup_hwnd,
        options_hwnd,
        hover: Zone::None,
        pressed: Zone::None,
        popup_open: false,
        popup_hover: PopupHit::None,
        popup_pos: (0, 0),
        options_open: false,
        options_hover: OptHit::None,
        options_pos: (0, 0),
        dragging: false,
        drag_moved: false,
        drag_start_cursor: POINT::default(),
        drag_start_win: POINT::default(),
        watch_rustyfiles,
        seen_rustyfiles: rf_up,
        pill_visible,
        tick_count: 0,
        last_popup_close_ms: 0,
        last_options_close_ms: 0,
    };

    render_pill(&state, Some(init_pos));
    STATE.with(|s| *s.borrow_mut() = Some(state));

    if pill_visible {
        let _ = unsafe { ShowWindow(pill_hwnd, SW_SHOWNOACTIVATE) };
    }

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
