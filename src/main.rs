#![windows_subsystem = "windows"]

mod autostart;
mod desktops;
mod gfx;
mod look;
mod settings;

use std::cell::RefCell;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use desktops::Snapshot;
use gfx::{GdiplusSession, Surface, argb, argb_rgb, mix_rgb};
use look::Palette;
use settings::{Orientation, Settings};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT,
    TrackMouseEvent,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    GetSystemMetrics, GetWindowRect, HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW, IDC_HAND, IDC_IBEAM,
    IsWindow, KillTimer, LoadCursorW, MSG, PM_REMOVE, PeekMessageW, PostQuitMessage, RegisterClassW,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_CYSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_HIDE, SW_SHOW,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetCursor, SetForegroundWindow, SetTimer,
    SetWindowPos, ShowWindow, TranslateMessage, WM_ACTIVATE, WM_CHAR, WM_CLOSE, WM_CREATE,
    WM_DESTROY, WM_DPICHANGED, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE,
    WM_MOUSEMOVE, WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

const TIMER_POLL: usize = 1;
const TIMER_DISMISS: usize = 2;
const WM_MOUSELEAVE: u32 = 0x02A3;
const POLL_MS: u32 = 350;
const DISMISS_MS: u32 = 45;
const RF_CHECK_EVERY: u32 = 8; // ~2.8 s
const LOOK_CHECK_EVERY: u32 = 4; // ~1.4 s
const TOPMOST_CHECK_EVERY: u32 = 4; // ~1.4 s
const MA_NOACTIVATE: isize = 3;
const WA_INACTIVE: usize = 0;
const VK_ESCAPE: usize = 0x1B;
const VK_RETURN: usize = 0x0D;
const VK_BACK: usize = 0x08;
const VK_A: usize = 0x41;
const VK_CONTROL: i32 = 0x11;
const VK_LBUTTON: i32 = 0x01;
const VK_RBUTTON: i32 = 0x02;
const SHADOW_PAD_LOGICAL: f32 = 7.0;

const SCALE_MIN: f32 = 0.75;
const SCALE_MAX: f32 = 1.60;
const OPACITY_MIN: f32 = 20.0;
const OPACITY_MAX: f32 = 100.0;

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
    RenameRow(usize),
    CloseRow(usize),
    NewDesktop,
    TaskView,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OptHit {
    None,
    SizeSlider,
    OpacitySlider,
    ShowBackground,
    AlwaysOnTop,
    DisableAnimations,
    CenterTaskView,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActiveSlider {
    None,
    Size,
    Opacity,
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
    active_slider: ActiveSlider,
    dragging: bool,
    drag_moved: bool,
    drag_start_cursor: POINT,
    drag_start_win: POINT,
    watch_rustyfiles: bool,
    seen_rustyfiles: bool,
    pill_visible: bool,
    tick_count: u32,
    last_popup_open_ms: u64,
    last_popup_close_ms: u64,
    last_options_open_ms: u64,
    last_options_close_ms: u64,
    prev_mouse_down: bool,
}

struct RenameState {
    text: String,
    select_all: bool,
    hover_save: bool,
    hover_cancel: bool,
    palette: Palette,
    dpi: u32,
    pos: (i32, i32),
    opacity: u8,
    done: bool,
    saved: bool,
    badge: String,
}

thread_local! {
    static STATE: RefCell<Option<AppState>> = const { RefCell::new(None) };
    static RENAME_STATE: RefCell<Option<RenameState>> = const { RefCell::new(None) };
}

fn now_ms() -> u64 {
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

fn pt_in_rect(pt: POINT, r: RECT) -> bool {
    pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom
}

fn scale_alpha(base: u8, opacity_pct: u8) -> u8 {
    (((base as f32) * (opacity_pct as f32 / 100.0)).round()).clamp(0.0, 255.0) as u8
}

struct PillLayout {
    win_w: i32,
    win_h: i32,
    pill: RectF,
    prev: RectF,
    center: RectF,
    next: RectF,
    sc: f32,
}

fn compute_pill_layout(s: &Settings, dpi: u32) -> PillLayout {
    let sc = s.effective_scale();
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
    PillLayout { win_w, win_h, pill, prev, center, next, sc }
}

fn hit_pill(l: &PillLayout, orientation: Orientation, show_arrows: bool, x: i32, y: i32) -> Zone {
    let fx = x as f32;
    let fy = y as f32;
    if !l.pill.contains(fx, fy) {
        return Zone::None;
    }
    if !show_arrows {
        return Zone::Center;
    }
    if orientation == Orientation::Horizontal {
        if fx < l.center.x {
            Zone::Prev
        } else if fx >= l.center.x + l.center.w {
            Zone::Next
        } else {
            Zone::Center
        }
    } else if fy < l.center.y {
        Zone::Prev
    } else if fy >= l.center.y + l.center.h {
        Zone::Next
    } else {
        Zone::Center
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
    let sw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) }.max(800);
    let sh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) }.max(600);
    let nx = x.clamp(sx + 4, (sx + sw - w - 4).max(sx + 4));
    let ny = y.clamp(sy + 4, (sy + sh - h - 4).max(sy + 4));
    (nx, ny)
}

/// Clamps the pill window using its *visible* bounds rather than the full layered surface,
/// so the invisible drop-shadow margin may overhang a screen edge (e.g. when centered on the taskbar).
fn clamp_pill_to_screen(x: i32, y: i32, win_w: i32, win_h: i32, dpi: u32) -> (i32, i32) {
    let sx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let sy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let sw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) }.max(800);
    let sh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) }.max(600);
    let pad = px_i(SHADOW_PAD_LOGICAL, dpi, 1.0);
    let nx = x.clamp(sx - pad, (sx + sw - win_w + pad).max(sx - pad));
    let ny = y.clamp(sy - pad, (sy + sh - win_h + pad).max(sy - pad));
    (nx, ny)
}

fn apply_zorder(hwnd: HWND, always_on_top: bool) {
    let z = if always_on_top { HWND_TOPMOST } else { HWND_NOTOPMOST };
    unsafe {
        let _ = SetWindowPos(hwnd, Some(z), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

fn set_hand_cursor(hand: bool) {
    unsafe {
        let id = if hand { IDC_HAND } else { IDC_ARROW };
        if let Ok(cur) = LoadCursorW(None, id) {
            SetCursor(Some(cur));
        }
    }
}

fn set_ibeam_cursor() {
    unsafe {
        if let Ok(cur) = LoadCursorW(None, IDC_IBEAM) {
            SetCursor(Some(cur));
        }
    }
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
    let opacity = st.settings.effective_opacity();
    let radius = l.pill.w.min(l.pill.h) * 0.5;

    if st.settings.show_background {
        // Soft shadow scaled nicely with opacity
        if opacity >= 45 {
            surf.draw_shadow(l.pill.x, l.pill.y, l.pill.w, l.pill.h, radius, pal.dark);
        }
        let bg_a = scale_alpha(248, opacity);
        let br_a = scale_alpha(235, opacity);
        surf.fill_round_rect(l.pill.x, l.pill.y, l.pill.w, l.pill.h, radius, argb_rgb(bg_a, pal.card));
        let border_col = if pal.dark {
            mix_rgb(pal.border, pal.text, 0.08)
        } else {
            pal.border
        };
        surf.stroke_round_rect(
            l.pill.x,
            l.pill.y,
            l.pill.w,
            l.pill.h,
            radius,
            px(1.0, st.dpi, 1.0).max(1.0),
            argb_rgb(br_a, border_col),
        );
    } else {
        // Keep a 1/255 alpha hit-test surface so empty space around the chevrons and badge
        // remains hoverable and clickable even when the visible background is turned off.
        surf.fill_round_rect(l.pill.x, l.pill.y, l.pill.w, l.pill.h, radius, argb(1, 0, 0, 0));
    }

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
            let a = if st.settings.show_background { 235 } else { 155 };
            surf.fill_round_rect(r.x, r.y, r.w, r.h, r.w.min(r.h) * 0.5, argb_rgb(a, pressed_col));
        } else if st.hover == zone || (zone == Zone::Center && st.popup_open) {
            let a = if st.settings.show_background { 220 } else { 130 };
            surf.fill_round_rect(r.x, r.y, r.w, r.h, r.w.min(r.h) * 0.5, argb_rgb(a, pal.hover));
        }
    };

    if st.settings.show_arrows {
        draw_zone_bg(l.prev, Zone::Prev);
        draw_zone_bg(l.next, Zone::Next);
    }
    draw_zone_bg(l.center, Zone::Center);

    // Crisp anti-aliased chevrons
    let chev_size = px(4.0, st.dpi, l.sc);
    let chev_stroke = px(1.5, st.dpi, l.sc).max(1.2);
    let fg_a = if st.settings.show_background { 248 } else { 255 };
    if st.settings.show_arrows {
        let prev_col = if can_prev { argb_rgb(fg_a, pal.text) } else { argb_rgb(100, pal.muted) };
        let next_col = if can_next { argb_rgb(fg_a, pal.text) } else { argb_rgb(100, pal.muted) };
        let (dir_p, dir_n) = if st.settings.orientation == Orientation::Horizontal { (0, 1) } else { (2, 3) };
        surf.draw_chevron(l.prev.cx(), l.prev.cy(), chev_size, chev_stroke, dir_p, prev_col);
        surf.draw_chevron(l.next.cx(), l.next.cy(), chev_size, chev_stroke, dir_n, next_col);
    }

    // Stacked desktop badge icon with crisp active desktop number
    let icon_sz = px(20.5, st.dpi, l.sc);
    let badge_bg = if !st.settings.show_background {
        argb_rgb(if st.hover == Zone::Center || st.popup_open { 145 } else { 110 }, pal.card)
    } else if st.pressed == Zone::Center {
        argb_rgb(255, mix_rgb(pal.hover, pal.text, if pal.dark { 0.14 } else { 0.08 }))
    } else if st.hover == Zone::Center || st.popup_open {
        argb_rgb(255, pal.hover)
    } else {
        argb_rgb(scale_alpha(255, opacity.max(45)), pal.card)
    };
    let back_stroke = argb_rgb(if pal.dark { 130 } else { 145 }, pal.muted);
    let front_stroke = if st.popup_open {
        argb_rgb(255, pal.accent)
    } else {
        argb_rgb(fg_a, pal.text)
    };
    surf.draw_desktop_badge(
        l.center.cx(),
        l.center.cy(),
        icon_sz,
        badge_bg,
        front_stroke,
        back_stroke,
        argb_rgb(255, pal.text),
        &pal.font,
        st.settings.show_number.then_some(cur + 1),
    );

    surf.present(st.pill_hwnd, wx, wy);
}

struct PopupLayout {
    win_w: i32,
    win_h: i32,
    card: RectF,
    prev: RectF,
    title: RectF,
    next: RectF,
    rows: Vec<(usize, RectF, RectF, RectF)>, // (index, row_rect, rename_rect, close_rect)
    divider_y: f32,
    new_btn: RectF,
    tv_btn: RectF,
}

fn compute_popup_layout(snap: &Snapshot, dpi: u32) -> PopupLayout {
    let sh = px(SHADOW_PAD_LOGICAL, dpi, 1.0).round();
    let card_w = px(262.0, dpi, 1.0).round();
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
    let icon_btn = px(22.0, dpi, 1.0);
    let mut rows = Vec::with_capacity(total);
    for d in &snap.items {
        let row_rect = RectF { x, y, w: inner_w, h: row_h };
        let close_rect = if d.current && total > 1 {
            RectF {
                x: x + inner_w - icon_btn - px(4.0, dpi, 1.0),
                y: y + (row_h - icon_btn) * 0.5,
                w: icon_btn,
                h: icon_btn,
            }
        } else {
            RectF::EMPTY
        };
        let rename_rect = if d.current {
            let right_edge = if close_rect.w > 0.0 {
                close_rect.x - px(2.0, dpi, 1.0)
            } else {
                x + inner_w - px(4.0, dpi, 1.0)
            };
            RectF {
                x: right_edge - icon_btn,
                y: y + (row_h - icon_btn) * 0.5,
                w: icon_btn,
                h: icon_btn,
            }
        } else {
            RectF::EMPTY
        };
        rows.push((d.index, row_rect, rename_rect, close_rect));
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
    for &(idx, row, rename, close) in &l.rows {
        if close.contains(fx, fy) {
            return PopupHit::CloseRow(idx);
        }
        if rename.contains(fx, fy) {
            return PopupHit::RenameRow(idx);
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
    let card_a = scale_alpha(250, st.settings.effective_opacity().max(55));
    let r_card = px(12.0, st.dpi, 1.0);
    let r_btn = px(8.0, st.dpi, 1.0);
    let s1 = px(1.0, st.dpi, 1.0).max(1.0);

    surf.draw_shadow(l.card.x, l.card.y, l.card.w, l.card.h, r_card, pal.dark);
    surf.fill_round_rect(l.card.x, l.card.y, l.card.w, l.card.h, r_card, argb_rgb(card_a, pal.card));
    let border_col = if pal.dark { mix_rgb(pal.border, pal.text, 0.08) } else { pal.border };
    surf.stroke_round_rect(l.card.x, l.card.y, l.card.w, l.card.h, r_card, s1, argb_rgb(235, border_col));

    let total = st.snapshot.items.len().max(1);
    let cur = st.snapshot.current_index.min(total - 1);
    let can_prev = cur > 0;
    let can_next = cur + 1 < total;
    let btn_bg = mix_rgb(pal.card, pal.text, if pal.dark { 0.045 } else { 0.03 });
    let btn_hover = mix_rgb(pal.hover, pal.text, if pal.dark { 0.05 } else { 0.02 });
    let sub_border = argb_rgb(if pal.dark { 95 } else { 145 }, pal.border);

    // Header prev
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

    // Header next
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
    for (idx, row, rename, close) in &l.rows {
        let Some(d) = st.snapshot.items.get(*idx) else { continue };
        let hovered = matches!(st.popup_hover, PopupHit::Row(i) | PopupHit::RenameRow(i) | PopupHit::CloseRow(i) if i == *idx);
        if d.current {
            let row_bg = if hovered { btn_hover } else { pal.hover };
            surf.fill_round_rect(row.x, row.y, row.w, row.h, r_btn, argb_rgb(235, row_bg));
        } else if hovered {
            surf.fill_round_rect(row.x, row.y, row.w, row.h, r_btn, argb_rgb(210, btn_bg));
        }

        let dot_sz = px(7.0, st.dpi, 1.0);
        let dot_x = row.x + px(10.0, st.dpi, 1.0);
        let dot_y = row.cy() - dot_sz * 0.5;
        let dot_col = if d.current { argb_rgb(255, pal.accent) } else { argb_rgb(160, pal.border) };
        surf.fill_ellipse(dot_x, dot_y, dot_sz, dot_sz, dot_col);

        let right_edge = if rename.w > 0.0 {
            rename.x - px(4.0, st.dpi, 1.0)
        } else if close.w > 0.0 {
            close.x - px(4.0, st.dpi, 1.0)
        } else {
            row.x + row.w - px(8.0, st.dpi, 1.0)
        };
        let text_x = dot_x + dot_sz + px(9.0, st.dpi, 1.0);
        let text_w = (right_edge - text_x).max(20.0);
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

        // Pencil rename button next to close button on active row
        if rename.w > 0.0 {
            let ren_hov = st.popup_hover == PopupHit::RenameRow(*idx);
            if ren_hov {
                surf.fill_round_rect(rename.x, rename.y, rename.w, rename.h, px(5.0, st.dpi, 1.0), argb_rgb(220, pal.card));
            }
            let p_col = if ren_hov { argb_rgb(255, pal.accent) } else { argb_rgb(200, pal.muted) };
            surf.draw_pencil(rename.cx(), rename.cy(), px(10.2, st.dpi, 1.0), px(1.3, st.dpi, 1.0).max(1.0), p_col);
        }

        if close.w > 0.0 {
            let close_hov = st.popup_hover == PopupHit::CloseRow(*idx);
            if close_hov {
                surf.fill_round_rect(close.x, close.y, close.w, close.h, px(5.0, st.dpi, 1.0), argb_rgb(220, pal.card));
            }
            let x_col = if close_hov { argb_rgb(255, pal.danger) } else { argb_rgb(200, pal.muted) };
            surf.draw_close_x(close.cx(), close.cy(), px(3.8, st.dpi, 1.0), px(1.4, st.dpi, 1.0).max(1.1), x_col);
        }
    }

    // Divider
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
        l.tv_btn.x + px(25.0, st.dpi, 1.0),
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
        l.tv_btn.x + px(36.0, st.dpi, 1.0),
        l.tv_btn.y,
        l.tv_btn.w - px(40.0, st.dpi, 1.0),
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
    size_label_y: f32,
    size_slider: RectF,
    opacity_label_y: f32,
    opacity_slider: RectF,
    div1: f32,
    show_bg: RectF,
    always_on_top: RectF,
    disable_anim: RectF,
    center_task_view: RectF,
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
    let card_w = px(236.0, dpi, 1.0).round();
    let pad = px(7.0, dpi, 1.0);
    let inner_w = card_w - pad * 2.0;
    let x = sh + pad;
    let mut y = sh + pad;

    let header_y = y;
    y += px(26.0, dpi, 1.0);

    // Size slider block
    let size_label_y = y;
    y += px(18.0, dpi, 1.0);
    let slider_h = px(20.0, dpi, 1.0);
    let slider_pad = px(8.0, dpi, 1.0);
    let size_slider = RectF { x: x + slider_pad, y, w: inner_w - slider_pad * 2.0, h: slider_h };
    y += slider_h + px(6.0, dpi, 1.0);

    // Opacity slider block
    let opacity_label_y = y;
    y += px(18.0, dpi, 1.0);
    let opacity_slider = RectF { x: x + slider_pad, y, w: inner_w - slider_pad * 2.0, h: slider_h };
    y += slider_h + px(6.0, dpi, 1.0);

    let div1 = y;
    y += px(5.0, dpi, 1.0);

    let row_h = px(27.0, dpi, 1.0);
    let row_gap = px(1.5, dpi, 1.0);
    let next_row = |yy: &mut f32| -> RectF {
        let r = RectF { x, y: *yy, w: inner_w, h: row_h };
        *yy += row_h + row_gap;
        r
    };

    let show_bg = next_row(&mut y);
    let always_on_top = next_row(&mut y);
    let disable_anim = next_row(&mut y);
    let center_task_view = next_row(&mut y);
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
        size_label_y,
        size_slider,
        opacity_label_y,
        opacity_slider,
        div1,
        show_bg,
        always_on_top,
        disable_anim,
        center_task_view,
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
    if l.size_slider.contains(fx, fy) {
        OptHit::SizeSlider
    } else if l.opacity_slider.contains(fx, fy) {
        OptHit::OpacitySlider
    } else if l.show_bg.contains(fx, fy) {
        OptHit::ShowBackground
    } else if l.always_on_top.contains(fx, fy) {
        OptHit::AlwaysOnTop
    } else if l.disable_anim.contains(fx, fy) {
        OptHit::DisableAnimations
    } else if l.center_task_view.contains(fx, fy) {
        OptHit::CenterTaskView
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

fn slider_ratio(r: RectF, x: i32) -> f32 {
    if r.w <= 1.0 {
        return 0.0;
    }
    ((x as f32 - r.x) / r.w).clamp(0.0, 1.0)
}

fn render_options(st: &AppState) {
    if !st.options_open {
        return;
    }
    let l = compute_options_layout(st.dpi);
    let Some(surf) = Surface::new(l.win_w, l.win_h) else { return };
    let pal = &st.palette;
    let card_a = scale_alpha(250, st.settings.effective_opacity().max(55));
    let r_card = px(12.0, st.dpi, 1.0);
    let r_row = px(7.0, st.dpi, 1.0);
    let s1 = px(1.0, st.dpi, 1.0).max(1.0);

    surf.draw_shadow(l.card.x, l.card.y, l.card.w, l.card.h, r_card, pal.dark);
    surf.fill_round_rect(l.card.x, l.card.y, l.card.w, l.card.h, r_card, argb_rgb(card_a, pal.card));
    let border_col = if pal.dark { mix_rgb(pal.border, pal.text, 0.08) } else { pal.border };
    surf.stroke_round_rect(l.card.x, l.card.y, l.card.w, l.card.h, r_card, s1, argb_rgb(235, border_col));

    // Title header
    surf.draw_text_left(
        "DeskSwitch",
        &pal.font,
        px(11.6, st.dpi, 1.0),
        true,
        l.card.x + px(15.0, st.dpi, 1.0),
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
        l.card.x + l.card.w - px(48.0, st.dpi, 1.0),
        l.header_y,
        px(36.0, st.dpi, 1.0),
        px(20.0, st.dpi, 1.0),
        argb_rgb(210, pal.muted),
    );

    // Helper for crisp anti-aliased sliders
    let draw_slider = |label: &str, value_text: &str, label_y: f32, r: RectF, t: f32, active: bool| {
        let t = t.clamp(0.0, 1.0);
        surf.draw_text_left(
            label,
            &pal.font,
            px(11.2, st.dpi, 1.0),
            false,
            l.card.x + px(15.0, st.dpi, 1.0),
            label_y,
            px(110.0, st.dpi, 1.0),
            px(16.0, st.dpi, 1.0),
            argb_rgb(235, pal.muted),
        );
        surf.draw_text_center(
            value_text,
            &pal.font,
            px(10.6, st.dpi, 1.0),
            true,
            l.card.x + l.card.w - px(58.0, st.dpi, 1.0),
            label_y,
            px(46.0, st.dpi, 1.0),
            px(16.0, st.dpi, 1.0),
            argb_rgb(245, pal.text),
        );
        let track_h = px(4.5, st.dpi, 1.0);
        let track_y = r.cy() - track_h * 0.5;
        let track_col = argb_rgb(if pal.dark { 135 } else { 180 }, pal.border);
        surf.fill_round_rect(r.x, track_y, r.w, track_h, track_h * 0.5, track_col);
        let fill_w = (r.w * t).max(track_h);
        surf.fill_round_rect(r.x, track_y, fill_w, track_h, track_h * 0.5, argb_rgb(255, pal.accent));

        let knob_d = px(if active { 14.0 } else { 12.5 }, st.dpi, 1.0);
        let knob_x = r.x + r.w * t - knob_d * 0.5;
        let knob_y = r.cy() - knob_d * 0.5;
        surf.fill_ellipse(knob_x, knob_y, knob_d, knob_d, argb_rgb(255, pal.accent));
        let inner_d = knob_d - px(4.5, st.dpi, 1.0);
        surf.fill_ellipse(
            knob_x + (knob_d - inner_d) * 0.5,
            knob_y + (knob_d - inner_d) * 0.5,
            inner_d,
            inner_d,
            argb_rgb(255, pal.accent_text),
        );
    };

    let sc = st.settings.effective_scale();
    let sc_t = (sc - SCALE_MIN) / (SCALE_MAX - SCALE_MIN);
    draw_slider(
        "Size",
        &format!("{}%", (sc * 100.0).round() as i32),
        l.size_label_y,
        l.size_slider,
        sc_t,
        st.active_slider == ActiveSlider::Size || st.options_hover == OptHit::SizeSlider,
    );

    let op = st.settings.effective_opacity();
    let op_t = (op as f32 - OPACITY_MIN) / (OPACITY_MAX - OPACITY_MIN);
    draw_slider(
        "Opacity",
        &format!("{op}%"),
        l.opacity_label_y,
        l.opacity_slider,
        op_t,
        st.active_slider == ActiveSlider::Opacity || st.options_hover == OptHit::OpacitySlider,
    );

    // Toggle row helper
    let draw_toggle = |r: RectF, label: &str, on: bool, hit: OptHit| {
        if st.options_hover == hit {
            surf.fill_round_rect(r.x, r.y, r.w, r.h, r_row, argb_rgb(230, pal.hover));
        }
        let tc = if on || st.options_hover == hit { argb_rgb(255, pal.text) } else { argb_rgb(228, pal.muted) };
        surf.draw_text_left(
            label,
            &pal.font,
            px(11.4, st.dpi, 1.0),
            false,
            r.x + px(8.0, st.dpi, 1.0),
            r.y,
            r.w - px(48.0, st.dpi, 1.0),
            r.h,
            tc,
        );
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
    draw_toggle(l.show_bg, "Show background", st.settings.show_background, OptHit::ShowBackground);
    draw_toggle(l.always_on_top, "Always on top", st.settings.always_on_top, OptHit::AlwaysOnTop);
    draw_toggle(l.disable_anim, "Disable animations", st.settings.disable_animations, OptHit::DisableAnimations);
    draw_toggle(l.center_task_view, "Center opens Task View", st.settings.center_opens_task_view, OptHit::CenterTaskView);
    draw_toggle(l.show_number, "Show desktop number", st.settings.show_number, OptHit::ShowNumber);
    draw_toggle(l.show_arrows, "Show prev/next arrows", st.settings.show_arrows, OptHit::ShowArrows);
    draw_toggle(l.vertical, "Vertical layout", st.settings.orientation == Orientation::Vertical, OptHit::ToggleVertical);
    draw_toggle(l.lock_pos, "Lock position", st.settings.lock_position, OptHit::LockPos);

    draw_div(l.div2);
    draw_toggle(l.start_win, "Start with Windows", st.settings.start_with_windows, OptHit::StartWin);
    draw_toggle(l.start_rf, "Start with rustyfiles", st.settings.start_with_rustyfiles, OptHit::StartRf);
    draw_toggle(l.exit_rf, "Exit with rustyfiles", st.settings.exit_with_rustyfiles, OptHit::ExitRf);

    draw_div(l.div3);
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
        px(11.4, st.dpi, 1.0),
        false,
        l.reset_pos.x + px(30.0, st.dpi, 1.0),
        l.reset_pos.y,
        l.reset_pos.w - px(38.0, st.dpi, 1.0),
        l.reset_pos.h,
        argb_rgb(250, pal.text),
    );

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
        px(11.4, st.dpi, 1.0),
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

fn set_dismiss_timer(pill_hwnd: HWND, active: bool) {
    unsafe {
        if active {
            let _ = SetTimer(Some(pill_hwnd), TIMER_DISMISS, DISMISS_MS, None);
        } else {
            let _ = KillTimer(Some(pill_hwnd), TIMER_DISMISS);
        }
    }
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
        st.active_slider = ActiveSlider::None;
        st.last_options_close_ms = now_ms();
        Some(st.options_hwnd)
    } else {
        None
    }
}

fn do_hide(hwnd: Option<HWND>, pill_hwnd: HWND, any_still_open: bool) {
    if let Some(h) = hwnd {
        unsafe {
            let _ = ShowWindow(h, SW_HIDE);
        }
    }
    if !any_still_open {
        set_dismiss_timer(pill_hwnd, false);
    }
}

fn toggle_popup() {
    let mut should_show = false;
    let mut popup_hwnd = HWND::default();
    let mut pill_hwnd = HWND::default();
    let mut to_hide_popup = None;
    let mut to_hide_options = None;
    let mut any_open = false;

    STATE.with(|s| {
        let Ok(mut b) = s.try_borrow_mut() else { return };
        let Some(st) = b.as_mut() else { return };
        pill_hwnd = st.pill_hwnd;
        if st.popup_open {
            to_hide_popup = take_hide_popup(st);
            any_open = st.popup_open || st.options_open;
            return;
        }
        if now_ms().saturating_sub(st.last_popup_close_ms) < 200 {
            return;
        }
        to_hide_options = take_hide_options(st);
        st.snapshot = desktops::read_snapshot();
        let l = compute_popup_layout(&st.snapshot, st.dpi);
        st.popup_pos = anchor_above_pill(st.pill_hwnd, l.win_w, l.win_h, st.dpi, st.settings.orientation);
        st.popup_open = true;
        st.popup_hover = PopupHit::None;
        st.last_popup_open_ms = now_ms();
        st.prev_mouse_down = true;
        render_pill(st, None);
        render_popup(st);
        popup_hwnd = st.popup_hwnd;
        should_show = true;
        any_open = true;
    });

    do_hide(to_hide_popup, pill_hwnd, any_open);
    do_hide(to_hide_options, pill_hwnd, any_open);
    if should_show {
        set_dismiss_timer(pill_hwnd, true);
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
    let mut pill_hwnd = HWND::default();
    let mut to_hide_popup = None;
    let mut to_hide_options = None;
    let mut any_open = false;

    STATE.with(|s| {
        let Ok(mut b) = s.try_borrow_mut() else { return };
        let Some(st) = b.as_mut() else { return };
        pill_hwnd = st.pill_hwnd;
        if st.options_open {
            to_hide_options = take_hide_options(st);
            any_open = st.popup_open || st.options_open;
            return;
        }
        if now_ms().saturating_sub(st.last_options_close_ms) < 200 {
            return;
        }
        to_hide_popup = take_hide_popup(st);
        st.snapshot = desktops::read_snapshot();
        let l = compute_options_layout(st.dpi);
        st.options_pos = anchor_above_pill(st.pill_hwnd, l.win_w, l.win_h, st.dpi, st.settings.orientation);
        st.options_open = true;
        st.options_hover = OptHit::None;
        st.active_slider = ActiveSlider::None;
        st.last_options_open_ms = now_ms();
        st.prev_mouse_down = true;
        render_options(st);
        options_hwnd = st.options_hwnd;
        should_show = true;
        any_open = true;
    });

    do_hide(to_hide_popup, pill_hwnd, any_open);
    do_hide(to_hide_options, pill_hwnd, any_open);
    if should_show {
        set_dismiss_timer(pill_hwnd, true);
        unsafe {
            let _ = SetWindowPos(options_hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
            let _ = ShowWindow(options_hwnd, SW_SHOW);
            let _ = SetForegroundWindow(options_hwnd);
            let _ = SetFocus(Some(options_hwnd));
        }
    }
}

fn on_dismiss_timer() {
    let down = unsafe {
        ((GetAsyncKeyState(VK_LBUTTON) as u16) & 0x8000) != 0
            || ((GetAsyncKeyState(VK_RBUTTON) as u16) & 0x8000) != 0
    };
    let mut pt = POINT::default();
    let _ = unsafe { GetCursorPos(&mut pt) };

    let mut pill_hwnd = HWND::default();
    let mut hide_pop = None;
    let mut hide_opt = None;
    let mut any_open = false;

    STATE.with(|s| {
        let Ok(mut b) = s.try_borrow_mut() else { return };
        let Some(st) = b.as_mut() else { return };
        pill_hwnd = st.pill_hwnd;
        let just_pressed = down && !st.prev_mouse_down;
        st.prev_mouse_down = down;

        if !st.popup_open && !st.options_open {
            return;
        }
        if !just_pressed {
            any_open = true;
            return;
        }
        // Ignore clicks during the brief opening grace window.
        if st.popup_open && now_ms().saturating_sub(st.last_popup_open_ms) < 160 {
            any_open = true;
            return;
        }
        if st.options_open && now_ms().saturating_sub(st.last_options_open_ms) < 160 {
            any_open = true;
            return;
        }

        let mut pill_rect = RECT::default();
        let _ = unsafe { GetWindowRect(st.pill_hwnd, &mut pill_rect) };
        let in_pill = pt_in_rect(pt, pill_rect);

        if st.popup_open {
            let mut pop_rect = RECT::default();
            let _ = unsafe { GetWindowRect(st.popup_hwnd, &mut pop_rect) };
            if !pt_in_rect(pt, pop_rect) && !in_pill {
                hide_pop = take_hide_popup(st);
            }
        }
        if st.options_open {
            let mut opt_rect = RECT::default();
            let _ = unsafe { GetWindowRect(st.options_hwnd, &mut opt_rect) };
            if !pt_in_rect(pt, opt_rect) && !in_pill {
                hide_opt = take_hide_options(st);
            }
        }
        any_open = st.popup_open || st.options_open;
    });

    do_hide(hide_pop, pill_hwnd, any_open);
    do_hide(hide_opt, pill_hwnd, any_open);
}

struct RenameLayout {
    win_w: i32,
    win_h: i32,
    card: RectF,
    title: RectF,
    input: RectF,
    cancel_btn: RectF,
    save_btn: RectF,
}

fn compute_rename_layout(dpi: u32) -> RenameLayout {
    let sh = px(SHADOW_PAD_LOGICAL, dpi, 1.0).round();
    let card_w = px(274.0, dpi, 1.0).round();
    let pad = px(12.0, dpi, 1.0);
    let inner_w = card_w - pad * 2.0;
    let x = sh + pad;
    let mut y = sh + px(11.0, dpi, 1.0);

    let title = RectF { x, y, w: inner_w, h: px(20.0, dpi, 1.0) };
    y += px(26.0, dpi, 1.0);

    let input = RectF { x, y, w: inner_w, h: px(32.0, dpi, 1.0) };
    y += px(42.0, dpi, 1.0);

    let btn_w = px(72.0, dpi, 1.0);
    let btn_h = px(28.0, dpi, 1.0);
    let gap = px(7.0, dpi, 1.0);
    let save_btn = RectF { x: x + inner_w - btn_w, y, w: btn_w, h: btn_h };
    let cancel_btn = RectF { x: save_btn.x - gap - btn_w, y, w: btn_w, h: btn_h };
    y += btn_h + pad;

    let card_h = y - sh;
    let card = RectF { x: sh, y: sh, w: card_w, h: card_h };
    let win_w = (card_w + sh * 2.0).round() as i32;
    let win_h = (card_h + sh * 2.0).round() as i32;
    RenameLayout { win_w, win_h, card, title, input, cancel_btn, save_btn }
}

fn render_rename(hwnd: HWND, rs: &RenameState) {
    let l = compute_rename_layout(rs.dpi);
    let Some(surf) = Surface::new(l.win_w, l.win_h) else { return };
    let pal = &rs.palette;
    let r_card = px(12.0, rs.dpi, 1.0);
    let r_ctrl = px(8.0, rs.dpi, 1.0);
    let s1 = px(1.0, rs.dpi, 1.0).max(1.0);

    surf.draw_shadow(l.card.x, l.card.y, l.card.w, l.card.h, r_card, pal.dark);
    let card_a = scale_alpha(252, rs.opacity.max(70));
    surf.fill_round_rect(l.card.x, l.card.y, l.card.w, l.card.h, r_card, argb_rgb(card_a, pal.card));
    let border_col = if pal.dark { mix_rgb(pal.border, pal.text, 0.08) } else { pal.border };
    surf.stroke_round_rect(l.card.x, l.card.y, l.card.w, l.card.h, r_card, s1, argb_rgb(235, border_col));

    // Title + subtle current desktop badge
    surf.draw_text_left(
        "Rename desktop",
        &pal.font,
        px(12.2, rs.dpi, 1.0),
        true,
        l.title.x + px(1.0, rs.dpi, 1.0),
        l.title.y,
        l.title.w - px(62.0, rs.dpi, 1.0),
        l.title.h,
        argb_rgb(255, pal.text),
    );
    surf.draw_text_center(
        &rs.badge,
        &pal.font,
        px(10.5, rs.dpi, 1.0),
        false,
        l.title.x + l.title.w - px(62.0, rs.dpi, 1.0),
        l.title.y,
        px(62.0, rs.dpi, 1.0),
        l.title.h,
        argb_rgb(205, pal.muted),
    );

    // Custom rounded input field with accent focus border
    let input_bg = mix_rgb(pal.card, pal.text, if pal.dark { 0.06 } else { 0.03 });
    surf.fill_round_rect(l.input.x, l.input.y, l.input.w, l.input.h, r_ctrl, argb_rgb(250, input_bg));
    surf.stroke_round_rect(
        l.input.x,
        l.input.y,
        l.input.w,
        l.input.h,
        r_ctrl,
        px(1.3, rs.dpi, 1.0).max(1.2),
        argb_rgb(225, pal.accent),
    );

    let text_x = l.input.x + px(10.0, rs.dpi, 1.0);
    let text_w = l.input.w - px(20.0, rs.dpi, 1.0);
    let display = if rs.text.is_empty() { "Desktop name…" } else { &rs.text };
    let text_col = if rs.text.is_empty() {
        argb_rgb(155, pal.muted)
    } else {
        argb_rgb(255, pal.text)
    };

    if rs.select_all && !rs.text.is_empty() {
        // Highlight bar when text is selected-all so typing immediately replaces it
        let approx_w = ((rs.text.chars().count() as f32) * px(6.4, rs.dpi, 1.0)).min(text_w);
        surf.fill_round_rect(
            text_x - px(2.0, rs.dpi, 1.0),
            l.input.y + px(5.5, rs.dpi, 1.0),
            approx_w + px(4.0, rs.dpi, 1.0),
            l.input.h - px(11.0, rs.dpi, 1.0),
            px(4.0, rs.dpi, 1.0),
            argb_rgb(if pal.dark { 95 } else { 65 }, pal.accent),
        );
    }

    surf.draw_text_left(
        display,
        &pal.font,
        px(12.2, rs.dpi, 1.0),
        false,
        text_x,
        l.input.y,
        text_w,
        l.input.h,
        text_col,
    );

    // Subtle Cancel button
    let cancel_bg = if rs.hover_cancel {
        mix_rgb(pal.hover, pal.text, if pal.dark { 0.05 } else { 0.02 })
    } else {
        mix_rgb(pal.card, pal.text, if pal.dark { 0.045 } else { 0.03 })
    };
    surf.fill_round_rect(l.cancel_btn.x, l.cancel_btn.y, l.cancel_btn.w, l.cancel_btn.h, r_ctrl, argb_rgb(245, cancel_bg));
    surf.stroke_round_rect(l.cancel_btn.x, l.cancel_btn.y, l.cancel_btn.w, l.cancel_btn.h, r_ctrl, s1, argb_rgb(if pal.dark { 95 } else { 145 }, pal.border));
    surf.draw_text_center(
        "Cancel",
        &pal.font,
        px(11.5, rs.dpi, 1.0),
        false,
        l.cancel_btn.x,
        l.cancel_btn.y,
        l.cancel_btn.w,
        l.cancel_btn.h,
        argb_rgb(245, pal.text),
    );

    // Accent Save button
    let save_col = if rs.hover_save {
        mix_rgb(pal.accent, pal.text, if pal.dark { 0.14 } else { 0.08 })
    } else {
        pal.accent
    };
    surf.fill_round_rect(l.save_btn.x, l.save_btn.y, l.save_btn.w, l.save_btn.h, r_ctrl, argb_rgb(255, save_col));
    surf.draw_text_center(
        "Save",
        &pal.font,
        px(11.5, rs.dpi, 1.0),
        true,
        l.save_btn.x,
        l.save_btn.y,
        l.save_btn.w,
        l.save_btn.h,
        argb_rgb(255, pal.accent_text),
    );

    surf.present(hwnd, rs.pos.0, rs.pos.1);
}

unsafe fn show_rename_dialog(parent: HWND, current_name: &str, badge: &str) -> Option<String> {
    let (palette, dpi, opacity) = STATE.with(|s| {
        s.try_borrow()
            .ok()
            .and_then(|b| {
                b.as_ref().map(|a| (a.palette.clone(), a.dpi, a.settings.effective_opacity()))
            })
            .unwrap_or_else(|| (Palette::dark_default(), 96, 97))
    });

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

    let l = compute_rename_layout(dpi);
    let mut wr = RECT::default();
    let _ = unsafe { GetWindowRect(parent, &mut wr) };
    let pos = clamp_to_screen(wr.left, wr.top - l.win_h + px_i(SHADOW_PAD_LOGICAL, dpi, 1.0) - 2, l.win_w, l.win_h);

    let dlg = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class,
            w!("Rename desktop"),
            WS_POPUP,
            pos.0,
            pos.1,
            l.win_w,
            l.win_h,
            Some(parent),
            None,
            Some(hinst.into()),
            None,
        )
        .ok()?
    };

    let rs = RenameState {
        text: current_name.to_string(),
        select_all: true,
        hover_save: false,
        hover_cancel: false,
        palette,
        dpi,
        pos,
        opacity,
        done: false,
        saved: false,
        badge: badge.to_string(),
    };
    render_rename(dlg, &rs);
    RENAME_STATE.with(|c| *c.borrow_mut() = Some(rs));

    unsafe {
        let _ = ShowWindow(dlg, SW_SHOW);
        let _ = SetForegroundWindow(dlg);
        let _ = SetFocus(Some(dlg));
    }

    let mut msg = MSG::default();
    while unsafe { IsWindow(Some(dlg)).as_bool() } {
        let finished = RENAME_STATE.with(|c| c.borrow().as_ref().is_some_and(|r| r.done));
        if finished {
            let _ = unsafe { DestroyWindow(dlg) };
            break;
        }
        if unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() } {
            let _ = unsafe { TranslateMessage(&msg) };
            unsafe { DispatchMessageW(&msg) };
        } else {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    RENAME_STATE.with(|c| {
        c.borrow_mut()
            .take()
            .and_then(|r| if r.saved { Some(r.text) } else { None })
    })
}

unsafe extern "system" fn rename_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) == WA_INACTIVE {
                RENAME_STATE.with(|c| {
                    if let Some(rs) = c.borrow_mut().as_mut() {
                        rs.done = true;
                    }
                });
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let ctrl = unsafe { ((GetAsyncKeyState(VK_CONTROL) as u16) & 0x8000) != 0 };
            RENAME_STATE.with(|c| {
                let mut b = c.borrow_mut();
                let Some(rs) = b.as_mut() else { return };
                match wp.0 {
                    VK_ESCAPE => rs.done = true,
                    VK_RETURN => {
                        rs.saved = true;
                        rs.done = true;
                    }
                    VK_A if ctrl => {
                        rs.select_all = true;
                        render_rename(hwnd, rs);
                    }
                    VK_BACK => {
                        if rs.select_all {
                            rs.text.clear();
                            rs.select_all = false;
                        } else {
                            rs.text.pop();
                        }
                        render_rename(hwnd, rs);
                    }
                    _ => {}
                }
            });
            LRESULT(0)
        }
        WM_CHAR => {
            let code = wp.0 as u32;
            if code >= 0x20 && code != 0x7F
                && let Some(ch) = char::from_u32(code)
            {
                RENAME_STATE.with(|c| {
                    let mut b = c.borrow_mut();
                    let Some(rs) = b.as_mut() else { return };
                    if rs.select_all {
                        rs.text.clear();
                        rs.select_all = false;
                    }
                    if rs.text.chars().count() < 48 {
                        rs.text.push(ch);
                        render_rename(hwnd, rs);
                    }
                });
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lp.0 & 0xFFFF) as i16 as f32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as f32;
            RENAME_STATE.with(|c| {
                let mut b = c.borrow_mut();
                let Some(rs) = b.as_mut() else { return };
                let l = compute_rename_layout(rs.dpi);
                let hs = l.save_btn.contains(x, y);
                let hc = l.cancel_btn.contains(x, y);
                if hs || hc {
                    set_hand_cursor(true);
                } else if l.input.contains(x, y) {
                    set_ibeam_cursor();
                } else {
                    set_hand_cursor(false);
                }
                if hs != rs.hover_save || hc != rs.hover_cancel {
                    rs.hover_save = hs;
                    rs.hover_cancel = hc;
                    render_rename(hwnd, rs);
                }
            });
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let mut pt = POINT::default();
            let _ = unsafe { GetCursorPos(&mut pt) };
            let mut wr = RECT::default();
            let _ = unsafe { GetWindowRect(hwnd, &mut wr) };
            let fx = (pt.x - wr.left) as f32;
            let fy = (pt.y - wr.top) as f32;
            let handled = RENAME_STATE.with(|c| {
                let Ok(b) = c.try_borrow() else { return false };
                let Some(rs) = b.as_ref() else { return false };
                let l = compute_rename_layout(rs.dpi);
                if l.save_btn.contains(fx, fy) || l.cancel_btn.contains(fx, fy) {
                    set_hand_cursor(true);
                    true
                } else if l.input.contains(fx, fy) {
                    set_ibeam_cursor();
                    true
                } else {
                    set_hand_cursor(false);
                    true
                }
            });
            if handled { LRESULT(1) } else { unsafe { DefWindowProcW(hwnd, msg, wp, lp) } }
        }
        WM_LBUTTONUP => {
            let x = (lp.0 & 0xFFFF) as i16 as f32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as f32;
            RENAME_STATE.with(|c| {
                let mut b = c.borrow_mut();
                let Some(rs) = b.as_mut() else { return };
                let l = compute_rename_layout(rs.dpi);
                if l.save_btn.contains(x, y) {
                    rs.saved = true;
                    rs.done = true;
                } else if l.cancel_btn.contains(x, y) {
                    rs.done = true;
                } else if l.input.contains(x, y) && rs.select_all {
                    rs.select_all = false;
                    render_rename(hwnd, rs);
                }
            });
            LRESULT(0)
        }
        WM_CLOSE => {
            RENAME_STATE.with(|c| {
                if let Some(rs) = c.borrow_mut().as_mut() {
                    rs.done = true;
                }
            });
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
    let mut any_open = false;
    let mut reassert_topmost = false;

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

        if st.settings.always_on_top
            && st.pill_visible
            && !st.popup_open
            && !st.options_open
            && st.tick_count % TOPMOST_CHECK_EVERY == 0
        {
            reassert_topmost = true;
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
        any_open = st.popup_open || st.options_open;
    });

    do_hide(to_hide_popup, pill_hwnd, any_open);
    do_hide(to_hide_options, pill_hwnd, any_open);
    if should_quit {
        unsafe { PostQuitMessage(0) };
        return;
    }
    if let Some(vis) = show_change {
        let _ = unsafe { ShowWindow(pill_hwnd, if vis { SW_SHOWNOACTIVATE } else { SW_HIDE }) };
    } else if reassert_topmost {
        apply_zorder(pill_hwnd, true);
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
                let Ok(mut b) = s.try_borrow_mut() else { return };
                if let Some(st) = b.as_mut() {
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
                let Ok(mut b) = s.try_borrow_mut() else { return };
                if let Some(st) = b.as_mut() {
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
                            let z = if st.settings.always_on_top { HWND_TOPMOST } else { HWND_NOTOPMOST };
                            let _ = unsafe {
                                SetWindowPos(hwnd, Some(z), nx, ny, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE)
                            };
                        }
                        return;
                    }
                    let l = compute_pill_layout(&st.settings, st.dpi);
                    let z = hit_pill(&l, st.settings.orientation, st.settings.show_arrows, x, y);
                    set_hand_cursor(z != Zone::None);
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
        WM_SETCURSOR => {
            let hand = STATE.with(|s| {
                s.try_borrow()
                    .ok()
                    .and_then(|b| b.as_ref().map(|st| st.hover != Zone::None))
                    .unwrap_or(false)
            });
            set_hand_cursor(hand);
            LRESULT(1)
        }
        WM_MOUSELEAVE => {
            STATE.with(|s| {
                let Ok(mut b) = s.try_borrow_mut() else { return };
                if let Some(st) = b.as_mut()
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
                let Ok(mut b) = s.try_borrow_mut() else { return };
                if let Some(st) = b.as_mut() {
                    let l = compute_pill_layout(&st.settings, st.dpi);
                    st.pressed = hit_pill(&l, st.settings.orientation, st.settings.show_arrows, x, y);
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
            let mut center_tv = false;
            STATE.with(|s| {
                let Ok(mut b) = s.try_borrow_mut() else { return };
                if let Some(st) = b.as_mut() {
                    if st.drag_moved {
                        let mut wr = RECT::default();
                        let _ = unsafe { GetWindowRect(hwnd, &mut wr) };
                        st.settings.x = Some(wr.left);
                        st.settings.y = Some(wr.top);
                        settings::save(&st.settings);
                    } else {
                        action = st.pressed;
                        center_tv = st.settings.center_opens_task_view;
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
                Zone::Center => {
                    if center_tv {
                        desktops::task_view();
                    } else {
                        toggle_popup();
                    }
                }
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
            } else if wp.0 == TIMER_DISMISS {
                on_dismiss_timer();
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
                let mut pill_hwnd = HWND::default();
                let mut any_open = false;
                let to_hide = STATE.with(|s| {
                    let Ok(mut b) = s.try_borrow_mut() else { return None };
                    let st = b.as_mut()?;
                    pill_hwnd = st.pill_hwnd;
                    let h = take_hide_popup(st);
                    any_open = st.popup_open || st.options_open;
                    h
                });
                do_hide(to_hide, pill_hwnd, any_open);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wp.0 == VK_ESCAPE {
                let mut pill_hwnd = HWND::default();
                let mut any_open = false;
                let to_hide = STATE.with(|s| {
                    let Ok(mut b) = s.try_borrow_mut() else { return None };
                    let st = b.as_mut()?;
                    pill_hwnd = st.pill_hwnd;
                    let h = take_hide_popup(st);
                    any_open = st.popup_open || st.options_open;
                    h
                });
                do_hide(to_hide, pill_hwnd, any_open);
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
                    set_hand_cursor(h != PopupHit::None);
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
        WM_SETCURSOR => {
            let hand = STATE.with(|s| {
                s.try_borrow()
                    .ok()
                    .and_then(|b| b.as_ref().map(|st| st.popup_hover != PopupHit::None))
                    .unwrap_or(false)
            });
            set_hand_cursor(hand);
            LRESULT(1)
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
            let mut pill_hwnd = HWND::default();
            let mut any_open = false;
            let mut rename_target: Option<(String, String)> = None;

            let hit = STATE.with(|s| {
                let Ok(mut b) = s.try_borrow_mut() else { return PopupHit::None };
                let Some(st) = b.as_mut() else { return PopupHit::None };
                pill_hwnd = st.pill_hwnd;
                cur_idx = st.snapshot.current_index;
                total = st.snapshot.items.len().max(1);
                let l = compute_popup_layout(&st.snapshot, st.dpi);
                let h = hit_popup(&l, x, y);
                match h {
                    PopupHit::TaskView | PopupHit::Row(_) | PopupHit::Prev | PopupHit::Next => {
                        to_hide = take_hide_popup(st);
                    }
                    PopupHit::RenameRow(idx) => {
                        if let Some(entry) = st.snapshot.items.get(idx) {
                            rename_target = Some((entry.guid.clone(), entry.display_name()));
                        }
                        to_hide = take_hide_popup(st);
                    }
                    _ => {}
                }
                any_open = st.popup_open || st.options_open;
                h
            });

            do_hide(to_hide, pill_hwnd, any_open);

            match hit {
                PopupHit::Prev if cur_idx > 0 => {
                    desktops::jump_to(cur_idx, cur_idx - 1);
                }
                PopupHit::Next if cur_idx + 1 < total => {
                    desktops::jump_to(cur_idx, cur_idx + 1);
                }
                PopupHit::Row(idx) => {
                    desktops::jump_to(cur_idx, idx);
                }
                PopupHit::RenameRow(idx) => {
                    let badge = format!("Desktop {}", idx + 1);
                    if let Some((guid, current_name)) = rename_target
                        && let Some(new_name) = unsafe { show_rename_dialog(pill_hwnd, &current_name, &badge) }
                    {
                        desktops::rename_desktop(&guid, &new_name);
                        STATE.with(|s| {
                            let Ok(mut b) = s.try_borrow_mut() else { return };
                            if let Some(st) = b.as_mut() {
                                st.snapshot = desktops::read_snapshot();
                                render_pill(st, None);
                            }
                        });
                    }
                }
                PopupHit::CloseRow(_) if total > 1 => {
                    std::thread::spawn(|| {
                        std::thread::sleep(Duration::from_millis(25));
                        desktops::close_desktop();
                    });
                }
                PopupHit::NewDesktop => {
                    std::thread::spawn(|| {
                        std::thread::sleep(Duration::from_millis(25));
                        desktops::new_desktop();
                    });
                }
                PopupHit::TaskView => {
                    std::thread::spawn(|| {
                        std::thread::sleep(Duration::from_millis(35));
                        desktops::task_view();
                    });
                }
                _ => {}
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn apply_slider_value(st: &mut AppState, slider: ActiveSlider, x: i32) {
    let l = compute_options_layout(st.dpi);
    match slider {
        ActiveSlider::Size => {
            let t = slider_ratio(l.size_slider, x);
            let sc = ((SCALE_MIN + t * (SCALE_MAX - SCALE_MIN)) * 100.0).round() / 100.0;
            st.settings.scale = Some(sc.clamp(SCALE_MIN, SCALE_MAX));
            render_pill(st, None);
            render_options(st);
        }
        ActiveSlider::Opacity => {
            let t = slider_ratio(l.opacity_slider, x);
            let op = (OPACITY_MIN + t * (OPACITY_MAX - OPACITY_MIN)).round() as u8;
            st.settings.opacity = op.clamp(OPACITY_MIN as u8, OPACITY_MAX as u8);
            render_pill(st, None);
            render_options(st);
        }
        ActiveSlider::None => {}
    }
}

unsafe extern "system" fn options_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) == WA_INACTIVE {
                let mut pill_hwnd = HWND::default();
                let mut any_open = false;
                let to_hide = STATE.with(|s| {
                    let Ok(mut b) = s.try_borrow_mut() else { return None };
                    let st = b.as_mut()?;
                    pill_hwnd = st.pill_hwnd;
                    let h = take_hide_options(st);
                    any_open = st.popup_open || st.options_open;
                    h
                });
                do_hide(to_hide, pill_hwnd, any_open);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wp.0 == VK_ESCAPE {
                let mut pill_hwnd = HWND::default();
                let mut any_open = false;
                let to_hide = STATE.with(|s| {
                    let Ok(mut b) = s.try_borrow_mut() else { return None };
                    let st = b.as_mut()?;
                    pill_hwnd = st.pill_hwnd;
                    let h = take_hide_options(st);
                    any_open = st.popup_open || st.options_open;
                    h
                });
                do_hide(to_hide, pill_hwnd, any_open);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lp.0 & 0xFFFF) as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut captured = false;
            STATE.with(|s| {
                let Ok(mut b) = s.try_borrow_mut() else { return };
                let Some(st) = b.as_mut() else { return };
                let l = compute_options_layout(st.dpi);
                match hit_options(&l, x, y) {
                    OptHit::SizeSlider => {
                        st.active_slider = ActiveSlider::Size;
                        apply_slider_value(st, ActiveSlider::Size, x);
                        captured = true;
                    }
                    OptHit::OpacitySlider => {
                        st.active_slider = ActiveSlider::Opacity;
                        apply_slider_value(st, ActiveSlider::Opacity, x);
                        captured = true;
                    }
                    _ => {}
                }
            });
            if captured {
                unsafe { SetCapture(hwnd) };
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
                    if st.active_slider != ActiveSlider::None {
                        let sl = st.active_slider;
                        apply_slider_value(st, sl, x);
                        return;
                    }
                    let l = compute_options_layout(st.dpi);
                    let h = hit_options(&l, x, y);
                    set_hand_cursor(h != OptHit::None);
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
        WM_SETCURSOR => {
            let hand = STATE.with(|s| {
                s.try_borrow()
                    .ok()
                    .and_then(|b| {
                        b.as_ref()
                            .map(|st| st.options_hover != OptHit::None || st.active_slider != ActiveSlider::None)
                    })
                    .unwrap_or(false)
            });
            set_hand_cursor(hand);
            LRESULT(1)
        }
        WM_MOUSELEAVE => {
            STATE.with(|s| {
                let Ok(mut b) = s.try_borrow_mut() else { return };
                if let Some(st) = b.as_mut()
                    && st.options_open
                    && st.active_slider == ActiveSlider::None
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
            let mut do_quit = false;
            let mut pill_hwnd = HWND::default();
            let mut to_hide = None;
            let mut any_open = false;
            let mut finished_slider = false;
            let mut changed_topmost: Option<bool> = None;

            STATE.with(|s| {
                let Ok(mut b) = s.try_borrow_mut() else { return };
                let Some(st) = b.as_mut() else { return };
                pill_hwnd = st.pill_hwnd;

                if st.active_slider != ActiveSlider::None {
                    st.active_slider = ActiveSlider::None;
                    finished_slider = true;
                    settings::save(&st.settings);
                    render_options(st);
                    any_open = true;
                    return;
                }

                let l = compute_options_layout(st.dpi);
                let h = hit_options(&l, x, y);
                let mut move_to: Option<(i32, i32)> = None;
                match h {
                    OptHit::SizeSlider | OptHit::OpacitySlider => return,
                    OptHit::ShowBackground => st.settings.show_background = !st.settings.show_background,
                    OptHit::AlwaysOnTop => {
                        st.settings.always_on_top = !st.settings.always_on_top;
                        changed_topmost = Some(st.settings.always_on_top);
                    }
                    OptHit::DisableAnimations => {
                        st.settings.disable_animations = !st.settings.disable_animations;
                        desktops::set_windows_animations(!st.settings.disable_animations);
                    }
                    OptHit::CenterTaskView => {
                        st.settings.center_opens_task_view = !st.settings.center_opens_task_view;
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
                any_open = st.popup_open || st.options_open;
            });

            if finished_slider {
                let _ = unsafe { ReleaseCapture() };
            }
            if let Some(top) = changed_topmost {
                apply_zorder(pill_hwnd, top);
            }
            do_hide(to_hide, pill_hwnd, any_open);
            if do_quit {
                unsafe { PostQuitMessage(0) };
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
    let init_topmost = cfg.always_on_top;
    if cfg.disable_animations {
        desktops::set_windows_animations(false);
    }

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

    let pill_ex = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE
        | if init_topmost { WS_EX_TOPMOST } else { Default::default() };
    let pill_hwnd = unsafe {
        CreateWindowExW(
            pill_ex,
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
        (Some(x), Some(y)) => clamp_pill_to_screen(x, y, init_layout.win_w, init_layout.win_h, dpi),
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
        active_slider: ActiveSlider::None,
        dragging: false,
        drag_moved: false,
        drag_start_cursor: POINT::default(),
        drag_start_win: POINT::default(),
        watch_rustyfiles,
        seen_rustyfiles: rf_up,
        pill_visible,
        tick_count: 0,
        last_popup_open_ms: 0,
        last_popup_close_ms: 0,
        last_options_open_ms: 0,
        last_options_close_ms: 0,
        prev_mouse_down: false,
    };

    render_pill(&state, Some(init_pos));
    STATE.with(|s| *s.borrow_mut() = Some(state));

    if pill_visible {
        let _ = unsafe { ShowWindow(pill_hwnd, SW_SHOWNOACTIVATE) };
        apply_zorder(pill_hwnd, init_topmost);
    }

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
