//! Anti-aliased GDI+ layered-window rendering (`WS_EX_LAYERED` + `UpdateLayeredWindow`).
//!
//! Replaces raw GDI `RoundRect` / `SetWindowRgn` so the pill, desktop popup, and options menu
//! render with smooth rounded corners, soft drop shadows, crisp vector icons, and clear text.

use crate::look::Rgb;
use windows::Win32::Foundation::{HWND, POINT, SIZE};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC,
    HBITMAP, HDC, HGDIOBJ, ReleaseDC, SelectObject,
};
use windows::Win32::Graphics::GdiPlus::{
    FontStyle, FontStyleBold, FontStyleRegular, GdipAddPathArc, GdipClosePathFigure,
    GdipCreateFont, GdipCreateFontFamilyFromName, GdipCreateFromHDC, GdipCreatePath,
    GdipCreatePen1, GdipCreateSolidFill, GdipCreateStringFormat, GdipDeleteBrush,
    GdipDeleteFont, GdipDeleteFontFamily, GdipDeleteGraphics, GdipDeletePath, GdipDeletePen,
    GdipDeleteStringFormat, GdipDrawEllipse, GdipDrawLine, GdipDrawLines, GdipDrawPath,
    GdipDrawString, GdipFillEllipse, GdipFillPath, GdipGraphicsClear, GdipSetPenEndCap,
    GdipSetPenLineJoin, GdipSetPenStartCap, GdipSetPixelOffsetMode, GdipSetSmoothingMode,
    GdipSetStringFormatAlign, GdipSetStringFormatFlags, GdipSetStringFormatLineAlign,
    GdipSetStringFormatTrimming, GdipSetTextRenderingHint, GdiplusShutdown, GdiplusStartup,
    GdiplusStartupInput, GpBrush, GpFont, GpFontFamily, GpGraphics, GpPath, GpPen,
    PointF, GpSolidFill, GpStringFormat, LineCapRound, LineJoinRound, PixelOffsetModeHalf,
    RectF, SmoothingModeAntiAlias, StringAlignmentCenter, StringAlignmentNear,
    StringFormatFlagsNoWrap, StringTrimmingEllipsisCharacter, TextRenderingHintAntiAliasGridFit,
    UnitPixel,
};
use windows::Win32::UI::WindowsAndMessaging::{ULW_ALPHA, UpdateLayeredWindow};
use windows::core::PCWSTR;

pub fn argb(a: u8, r: u8, g: u8, b: u8) -> u32 {
    ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

pub fn argb_rgb(a: u8, c: Rgb) -> u32 {
    argb(a, c.0, c.1, c.2)
}

pub fn mix_rgb(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    let ch = |x: u8, y: u8| -> u8 { ((x as f32) * (1.0 - t) + (y as f32) * t).round() as u8 };
    Rgb(ch(a.0, b.0), ch(a.1, b.1), ch(a.2, b.2))
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Manages the process lifetime of GDI+.
pub struct GdiplusSession {
    token: usize,
}

impl GdiplusSession {
    pub fn start() -> Self {
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            ..Default::default()
        };
        let mut token = 0usize;
        unsafe {
            let _ = GdiplusStartup(&mut token, &input, std::ptr::null_mut());
        }
        Self { token }
    }
}

impl Drop for GdiplusSession {
    fn drop(&mut self) {
        if self.token != 0 {
            unsafe { GdiplusShutdown(self.token) };
        }
    }
}

/// 32-bit premultiplied ARGB drawing surface backed by a DIB section and a GDI+ graphics handle.
pub struct Surface {
    pub width: i32,
    pub height: i32,
    mem_dc: HDC,
    bitmap: HBITMAP,
    old_obj: HGDIOBJ,
    gfx: *mut GpGraphics,
}

impl Surface {
    pub fn new(width: i32, height: i32) -> Option<Self> {
        let w = width.max(1);
        let h = height.max(1);
        unsafe {
            let screen_dc = GetDC(None);
            let mem_dc = CreateCompatibleDC(Some(screen_dc));
            ReleaseDC(None, screen_dc);
            if mem_dc.is_invalid() {
                return None;
            }

            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // top-down DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let Ok(bitmap) = CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
                let _ = DeleteDC(mem_dc);
                return None;
            };
            if bitmap.is_invalid() {
                let _ = DeleteDC(mem_dc);
                return None;
            }
            let old_obj = SelectObject(mem_dc, bitmap.into());

            let mut gfx: *mut GpGraphics = std::ptr::null_mut();
            let _ = GdipCreateFromHDC(mem_dc, &mut gfx);
            if gfx.is_null() {
                SelectObject(mem_dc, old_obj);
                let _ = DeleteObject(bitmap.into());
                let _ = DeleteDC(mem_dc);
                return None;
            }
            let _ = GdipSetSmoothingMode(gfx, SmoothingModeAntiAlias);
            let _ = GdipSetPixelOffsetMode(gfx, PixelOffsetModeHalf);
            let _ = GdipSetTextRenderingHint(gfx, TextRenderingHintAntiAliasGridFit);
            let _ = GdipGraphicsClear(gfx, 0x0000_0000);

            Some(Self { width: w, height: h, mem_dc, bitmap, old_obj, gfx })
        }
    }

    /// Uploads the premultiplied ARGB surface to a layered window at screen position `(x, y)`.
    pub fn present(&self, hwnd: HWND, x: i32, y: i32) {
        let dst_pos = POINT { x, y };
        let size = SIZE { cx: self.width, cy: self.height };
        let src_pos = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            let _ = UpdateLayeredWindow(
                hwnd,
                None,
                Some(&dst_pos),
                Some(&size),
                Some(self.mem_dc),
                Some(&src_pos),
                windows::Win32::Foundation::COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
    }

    fn make_round_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> *mut GpPath {
        let mut path: *mut GpPath = std::ptr::null_mut();
        let rad = r.max(0.0).min(w * 0.5).min(h * 0.5);
        unsafe {
            let _ = GdipCreatePath(windows::Win32::Graphics::GdiPlus::FillModeAlternate, &mut path);
            if path.is_null() {
                return path;
            }
            if rad <= 0.1 {
                let pts = [
                    PointF { X: x, Y: y },
                    PointF { X: x + w, Y: y },
                    PointF { X: x + w, Y: y + h },
                    PointF { X: x, Y: y + h },
                ];
                let _ = windows::Win32::Graphics::GdiPlus::GdipAddPathPolygon(path, pts.as_ptr(), 4);
                let _ = GdipClosePathFigure(path);
                return path;
            }
            let d = rad * 2.0;
            let _ = GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
            let _ = GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
            let _ = GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
            let _ = GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
            let _ = GdipClosePathFigure(path);
        }
        path
    }

    /// Soft multi-layered drop shadow behind a rounded card or pill.
    pub fn draw_shadow(&self, x: f32, y: f32, w: f32, h: f32, r: f32, dark: bool) {
        let layers: &[(f32, f32, u8)] = if dark {
            &[
                (5.0, 3.0, 14),
                (3.5, 2.0, 22),
                (2.0, 1.2, 30),
                (0.8, 0.6, 36),
            ]
        } else {
            &[
                (5.0, 3.0, 8),
                (3.5, 2.0, 12),
                (2.0, 1.2, 16),
                (0.8, 0.6, 20),
            ]
        };
        for &(spread, dy, alpha) in layers {
            self.fill_round_rect(
                x - spread,
                y - spread * 0.65 + dy,
                w + spread * 2.0,
                h + spread * 1.65,
                r + spread * 0.85,
                argb(alpha, 0, 0, 0),
            );
        }
    }

    pub fn fill_round_rect(&self, x: f32, y: f32, w: f32, h: f32, r: f32, color: u32) {
        let path = Self::make_round_path(x, y, w, h, r);
        if path.is_null() {
            return;
        }
        unsafe {
            let mut brush: *mut GpSolidFill = std::ptr::null_mut();
            let _ = GdipCreateSolidFill(color, &mut brush);
            if !brush.is_null() {
                let _ = GdipFillPath(self.gfx, brush as *mut GpBrush, path);
                let _ = GdipDeleteBrush(brush as *mut GpBrush);
            }
            let _ = GdipDeletePath(path);
        }
    }

    pub fn stroke_round_rect(&self, x: f32, y: f32, w: f32, h: f32, r: f32, stroke_w: f32, color: u32) {
        let path = Self::make_round_path(x, y, w, h, r);
        if path.is_null() {
            return;
        }
        unsafe {
            let mut pen: *mut GpPen = std::ptr::null_mut();
            let _ = GdipCreatePen1(color, stroke_w, UnitPixel, &mut pen);
            if !pen.is_null() {
                let _ = GdipDrawPath(self.gfx, pen, path);
                let _ = GdipDeletePen(pen);
            }
            let _ = GdipDeletePath(path);
        }
    }

    pub fn fill_ellipse(&self, x: f32, y: f32, w: f32, h: f32, color: u32) {
        unsafe {
            let mut brush: *mut GpSolidFill = std::ptr::null_mut();
            let _ = GdipCreateSolidFill(color, &mut brush);
            if !brush.is_null() {
                let _ = GdipFillEllipse(self.gfx, brush as *mut GpBrush, x, y, w, h);
                let _ = GdipDeleteBrush(brush as *mut GpBrush);
            }
        }
    }

    #[allow(dead_code)]
    pub fn stroke_ellipse(&self, x: f32, y: f32, w: f32, h: f32, stroke_w: f32, color: u32) {
        unsafe {
            let mut pen: *mut GpPen = std::ptr::null_mut();
            let _ = GdipCreatePen1(color, stroke_w, UnitPixel, &mut pen);
            if !pen.is_null() {
                let _ = GdipDrawEllipse(self.gfx, pen, x, y, w, h);
                let _ = GdipDeletePen(pen);
            }
        }
    }

    pub fn draw_line_round(&self, x1: f32, y1: f32, x2: f32, y2: f32, stroke_w: f32, color: u32) {
        unsafe {
            let mut pen: *mut GpPen = std::ptr::null_mut();
            let _ = GdipCreatePen1(color, stroke_w, UnitPixel, &mut pen);
            if !pen.is_null() {
                let _ = GdipSetPenStartCap(pen, LineCapRound);
                let _ = GdipSetPenEndCap(pen, LineCapRound);
                let _ = GdipDrawLine(self.gfx, pen, x1, y1, x2, y2);
                let _ = GdipDeletePen(pen);
            }
        }
    }

    pub fn draw_polyline_round(&self, pts: &[(f32, f32)], stroke_w: f32, color: u32) {
        if pts.len() < 2 {
            return;
        }
        let gpts: Vec<PointF> = pts.iter().map(|&(x, y)| PointF { X: x, Y: y }).collect();
        unsafe {
            let mut pen: *mut GpPen = std::ptr::null_mut();
            let _ = GdipCreatePen1(color, stroke_w, UnitPixel, &mut pen);
            if !pen.is_null() {
                let _ = GdipSetPenStartCap(pen, LineCapRound);
                let _ = GdipSetPenEndCap(pen, LineCapRound);
                let _ = GdipSetPenLineJoin(pen, LineJoinRound);
                let _ = GdipDrawLines(self.gfx, pen, gpts.as_ptr(), gpts.len() as i32);
                let _ = GdipDeletePen(pen);
            }
        }
    }

    fn create_font_family(name: &str) -> *mut GpFontFamily {
        let mut family: *mut GpFontFamily = std::ptr::null_mut();
        let wname = to_wide(name);
        unsafe {
            let _ = GdipCreateFontFamilyFromName(PCWSTR(wname.as_ptr()), std::ptr::null_mut(), &mut family);
            if family.is_null() && !name.eq_ignore_ascii_case("Segoe UI") {
                let fallback = to_wide("Segoe UI");
                let _ = GdipCreateFontFamilyFromName(PCWSTR(fallback.as_ptr()), std::ptr::null_mut(), &mut family);
            }
        }
        family
    }

    fn draw_text_inner(
        &self,
        text: &str,
        font_name: &str,
        size_px: f32,
        bold: bool,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: u32,
        center_h: bool,
    ) {
        let family = Self::create_font_family(font_name);
        if family.is_null() {
            return;
        }
        let style: FontStyle = if bold { FontStyleBold } else { FontStyleRegular };
        let wtext = to_wide(text);
        let len = (wtext.len().saturating_sub(1)) as i32;
        if len <= 0 {
            unsafe { let _ = GdipDeleteFontFamily(family); }
            return;
        }
        unsafe {
            let mut font: *mut GpFont = std::ptr::null_mut();
            let _ = GdipCreateFont(family, size_px, style.0, UnitPixel, &mut font);
            let mut fmt: *mut GpStringFormat = std::ptr::null_mut();
            let _ = GdipCreateStringFormat(0, 0, &mut fmt);
            let mut brush: *mut GpSolidFill = std::ptr::null_mut();
            let _ = GdipCreateSolidFill(color, &mut brush);
            if !font.is_null() && !fmt.is_null() && !brush.is_null() {
                let _ = GdipSetStringFormatAlign(
                    fmt,
                    if center_h { StringAlignmentCenter } else { StringAlignmentNear },
                );
                let _ = GdipSetStringFormatLineAlign(fmt, StringAlignmentCenter);
                let _ = GdipSetStringFormatFlags(fmt, StringFormatFlagsNoWrap.0);
                let _ = GdipSetStringFormatTrimming(fmt, StringTrimmingEllipsisCharacter);
                let rect = RectF { X: x, Y: y, Width: w, Height: h };
                let _ = GdipDrawString(
                    self.gfx,
                    PCWSTR(wtext.as_ptr()),
                    len,
                    font,
                    &rect,
                    fmt,
                    brush as *mut GpBrush,
                );
            }
            if !brush.is_null() {
                let _ = GdipDeleteBrush(brush as *mut GpBrush);
            }
            if !fmt.is_null() {
                let _ = GdipDeleteStringFormat(fmt);
            }
            if !font.is_null() {
                let _ = GdipDeleteFont(font);
            }
            let _ = GdipDeleteFontFamily(family);
        }
    }

    pub fn draw_text_center(
        &self,
        text: &str,
        font_name: &str,
        size_px: f32,
        bold: bool,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: u32,
    ) {
        self.draw_text_inner(text, font_name, size_px, bold, x, y, w, h, color, true);
    }

    pub fn draw_text_left(
        &self,
        text: &str,
        font_name: &str,
        size_px: f32,
        bold: bool,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: u32,
    ) {
        self.draw_text_inner(text, font_name, size_px, bold, x, y, w, h, color, false);
    }

    /// Draws an optically centered chevron icon (`dir`: 0=left, 1=right, 2=up, 3=down).
    pub fn draw_chevron(&self, cx: f32, cy: f32, size: f32, stroke_w: f32, dir: u8, color: u32) {
        let a = size * 0.5;
        let b = size * 0.92;
        let pts = match dir {
            0 => [(cx + a, cy - b), (cx - a, cy), (cx + a, cy + b)],
            1 => [(cx - a, cy - b), (cx + a, cy), (cx - a, cy + b)],
            2 => [(cx - b, cy + a), (cx, cy - a), (cx + b, cy + a)],
            _ => [(cx - b, cy - a), (cx, cy + a), (cx + b, cy - a)],
        };
        self.draw_polyline_round(&pts, stroke_w, color);
    }

    /// Draws the approved stacked virtual desktop badge icon with the active desktop number inside.
    pub fn draw_desktop_badge(
        &self,
        cx: f32,
        cy: f32,
        icon_size: f32,
        card_fill: u32,
        front_stroke: u32,
        back_stroke: u32,
        text_color: u32,
        font_name: &str,
        number: Option<usize>,
    ) {
        // Matches SVG viewBox 20x20:
        // Back rect: x=4, y=2, w=13.5, h=11, rx=2.5
        // Front rect: x=2.25, y=4.5, w=13.75, h=12.75, rx=2.75
        let u = icon_size / 20.0;
        let ox = cx - icon_size * 0.5;
        let oy = cy - icon_size * 0.5;

        self.stroke_round_rect(
            ox + 4.0 * u,
            oy + 2.0 * u,
            13.5 * u,
            11.0 * u,
            2.5 * u,
            (1.35 * u).max(1.0),
            back_stroke,
        );

        let fx = ox + 2.25 * u;
        let fy = oy + 4.5 * u;
        let fw = 13.75 * u;
        let fh = 12.75 * u;
        let fr = 2.75 * u;
        self.fill_round_rect(fx, fy, fw, fh, fr, card_fill);
        self.stroke_round_rect(fx, fy, fw, fh, fr, (1.45 * u).max(1.1), front_stroke);

        if let Some(n) = number {
            let label = n.to_string();
            let font_sz = if n >= 10 { 8.4 * u } else { 9.8 * u };
            self.draw_text_center(&label, font_name, font_sz, true, fx, fy + 0.2 * u, fw, fh, text_color);
        }
    }

    pub fn draw_plus(&self, cx: f32, cy: f32, arm: f32, stroke_w: f32, color: u32) {
        self.draw_line_round(cx - arm, cy, cx + arm, cy, stroke_w, color);
        self.draw_line_round(cx, cy - arm, cx, cy + arm, stroke_w, color);
    }

    pub fn draw_close_x(&self, cx: f32, cy: f32, arm: f32, stroke_w: f32, color: u32) {
        self.draw_line_round(cx - arm, cy - arm, cx + arm, cy + arm, stroke_w, color);
        self.draw_line_round(cx + arm, cy - arm, cx - arm, cy + arm, stroke_w, color);
    }

    pub fn draw_checkmark(&self, cx: f32, cy: f32, size: f32, stroke_w: f32, color: u32) {
        let pts = [
            (cx - size * 0.55, cy + size * 0.02),
            (cx - size * 0.12, cy + size * 0.45),
            (cx + size * 0.60, cy - size * 0.42),
        ];
        self.draw_polyline_round(&pts, stroke_w, color);
    }

    pub fn draw_task_view(&self, cx: f32, cy: f32, size: f32, stroke_w: f32, color: u32) {
        let g = size * 0.14;
        let c = (size - g) * 0.5;
        let ox = cx - size * 0.5;
        let oy = cy - size * 0.5;
        let r = size * 0.14;
        self.stroke_round_rect(ox, oy, c, c, r, stroke_w, color);
        self.stroke_round_rect(ox + c + g, oy, c, c, r, stroke_w, color);
        self.stroke_round_rect(ox, oy + c + g, c, c, r, stroke_w, color);
        self.stroke_round_rect(ox + c + g, oy + c + g, c, c, r, stroke_w, color);
    }

    pub fn draw_pencil(&self, cx: f32, cy: f32, size: f32, stroke_w: f32, color: u32) {
        let s = size * 0.46;
        self.draw_line_round(cx - s * 0.85, cy + s * 0.85, cx + s * 0.65, cy - s * 0.65, stroke_w, color);
        self.draw_line_round(cx - s * 0.85, cy + s * 0.85, cx - s * 0.35, cy + s * 0.85, stroke_w * 0.85, color);
        self.draw_line_round(cx + s * 0.35, cy - s * 0.90, cx + s * 0.90, cy - s * 0.35, stroke_w, color);
    }

    pub fn draw_reset(&self, cx: f32, cy: f32, size: f32, stroke_w: f32, color: u32) {
        let r = size * 0.42;
        self.draw_line_round(cx - r, cy - r * 0.4, cx - r * 0.45, cy - r * 0.95, stroke_w, color);
        self.draw_line_round(cx - r, cy - r * 0.4, cx - r * 0.4, cy + r * 0.05, stroke_w, color);
        let pts = [
            (cx - r * 0.85, cy - r * 0.4),
            (cx + r * 0.35, cy - r * 0.4),
            (cx + r * 0.9, cy + r * 0.15),
            (cx + r * 0.35, cy + r * 0.8),
            (cx - r * 0.55, cy + r * 0.8),
        ];
        self.draw_polyline_round(&pts, stroke_w, color);
    }

    pub fn draw_quit_icon(&self, cx: f32, cy: f32, size: f32, stroke_w: f32, color: u32) {
        let r = size * 0.38;
        self.draw_close_x(cx, cy, r, stroke_w, color);
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            if !self.gfx.is_null() {
                let _ = GdipDeleteGraphics(self.gfx);
            }
            SelectObject(self.mem_dc, self.old_obj);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.mem_dc);
        }
    }
}
