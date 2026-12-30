//! GDI+ rendering of fence windows, the drag ghost and free desktop icons.
//!
//! Fences, free icons and the drag ghost are layered child windows of Explorer's desktop view;
//! the snap guides are top-level layered windows. A 32-bit premultiplied DIB is built in three
//! passes: the soft shadow is written straight into the pixel buffer, the glass panel and all
//! text are drawn with GDI+, and the icons are composited straight into the buffer from
//! pre-scaled premultiplied pixels ([`crate::icons`]). The result is handed to
//! `UpdateLayeredWindow`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::null_mut;

use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, HBITMAP, HDC, HGDIOBJ, ScreenToClient, SelectObject,
};
use windows::Win32::Graphics::GdiPlus::{
    CombineModeReplace, CompositingQualityHighQuality, FillModeWinding, FontStyleBold,
    FontStyleRegular, GdipAddPathArc, GdipAddPathLine, GdipClosePathFigure,
    GdipCreateBitmapFromScan0, GdipCreateFont, GdipCreateFontFamilyFromName,
    GdipCreateLineBrushFromRect, GdipCreatePath, GdipCreatePen1, GdipCreatePen2,
    GdipCreateSolidFill, GdipCreateStringFormat, GdipDeleteBrush, GdipDeleteFontFamily,
    GdipDeleteGraphics, GdipDeletePath, GdipDeletePen, GdipDeleteStringFormat, GdipDisposeImage,
    GdipDrawArc, GdipDrawLine, GdipDrawLines, GdipDrawPath, GdipDrawString, GdipFillPath,
    GdipFillRectangle, GdipGetImageGraphicsContext, GdipMeasureString, GdipResetClip,
    GdipSetClipPath, GdipSetClipRect, GdipSetCompositingQuality, GdipSetInterpolationMode,
    GdipSetPenEndCap, GdipSetPenLineJoin, GdipSetPenStartCap, GdipSetPixelOffsetMode,
    GdipSetSmoothingMode, GdipSetStringFormatAlign, GdipSetStringFormatFlags,
    GdipSetStringFormatLineAlign, GdipSetStringFormatTrimming, GdipSetTextRenderingHint, GpBitmap,
    GpBrush, GpFont, GpFontFamily, GpGraphics, GpImage, GpLineGradient, GpPath, GpPen, GpSolidFill,
    GpStringFormat, InterpolationModeHighQualityBicubic, LineCapRound, LineJoinRound,
    LinearGradientModeVertical, PixelOffsetModeHighQuality, PointF, RectF, SmoothingModeAntiAlias,
    StringAlignment, StringAlignmentCenter, StringAlignmentNear, StringFormatFlagsNoWrap,
    StringTrimmingEllipsisCharacter, StringTrimmingNone, TextRenderingHintAntiAlias, UnitPixel,
    WrapModeTile,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetParent, GetWindowRect, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, ULW_ALPHA,
    UpdateLayeredWindow,
};
use windows::core::PCWSTR;

use crate::icons;
use crate::layout::{self, Hot, Metrics, Rect};
use crate::model::{self, DesktopItem, Fence};
use crate::win;

const PIXEL_FORMAT_32BPP_PARGB: i32 = 0x000E_200B;
const AC_SRC_OVER: u8 = 0;
const AC_SRC_ALPHA: u8 = 1;

/// Everything the fence painter needs, snapshotted from app state.
#[derive(Clone)]
pub struct FencePaint {
    pub fence: Fence,
    pub items: Vec<DesktopItem>,
    pub hover: Hot,
    pub selected: Option<usize>,
    pub drag_source: Option<usize>,
    pub drop_slot: Option<usize>,
    pub scroll: i32,
    pub m: Metrics,
    pub accent: u32,
    /// Panel opacity (0..=255) for the accent color.
    pub alpha: u8,
    /// Draw the glass sheen highlight from the top edge.
    pub sheen: bool,
}

/// Snapshot for painting one free desktop icon window.
#[derive(Clone)]
pub struct FreeIconPaint {
    pub name: String,
    pub m: Metrics,
    pub hover: bool,
    pub selected: bool,
}

/// A dragged icon following the cursor.
#[derive(Clone)]
pub struct GhostPaint {
    pub key: String,
    pub name: String,
    pub m: Metrics,
    pub cursor: (i32, i32),
}

// ---------------------------------------------------------------------------------------------
// Colors

fn argb(a: u32, r: u32, g: u32, b: u32) -> u32 {
    ((a & 0xff) << 24) | ((r & 0xff) << 16) | ((g & 0xff) << 8) | (b & 0xff)
}

pub fn with_alpha(c: u32, a: u32) -> u32 {
    argb(a, (c >> 16) & 0xff, (c >> 8) & 0xff, c & 0xff)
}

pub fn mix(c1: u32, c2: u32, t: f32) -> u32 {
    let mixc = |a: u32, b: u32| -> u32 {
        (a as f32 + (b as f32 - a as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u32
    };
    let r = mixc((c1 >> 16) & 0xff, (c2 >> 16) & 0xff);
    let g = mixc((c1 >> 8) & 0xff, (c2 >> 8) & 0xff);
    let b = mixc(c1 & 0xff, c2 & 0xff);
    (r << 16) | (g << 8) | b
}

/// Text and control colors for a panel: dark ink on the bright "light" glass, white ink on
/// every dark glass color.
struct Palette {
    /// Primary text (title, labels).
    text: u32,
    /// Shadow drawn under white text on dark glass (transparent on light glass).
    text_shadow: u32,
    /// A white (dark glass) or black (light glass) ink at the given alpha.
    light_panel: bool,
}

impl Palette {
    fn for_color(key: &str) -> Palette {
        if model::is_light_color(key) {
            Palette {
                text: argb(238, 22, 27, 38),
                text_shadow: 0,
                light_panel: true,
            }
        } else {
            Palette {
                text: argb(247, 255, 255, 255),
                text_shadow: argb(112, 0, 0, 0),
                light_panel: false,
            }
        }
    }

    /// Translucent ink for hover, selection and control glyphs.
    fn ink(&self, alpha: u32) -> u32 {
        if self.light_panel {
            argb(alpha, 12, 16, 24)
        } else {
            argb(alpha, 255, 255, 255)
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Layered-window surface

struct Surface {
    dc: HDC,
    dib: HBITMAP,
    old: HGDIOBJ,
    bits: *mut c_void,
    w: i32,
    h: i32,
}

impl Surface {
    unsafe fn new(w: i32, h: i32) -> Option<Surface> {
        if w <= 0 || h <= 0 || w > 8192 || h > 8192 {
            return None;
        }
        let dc = CreateCompatibleDC(None);
        if dc.0.is_null() {
            return None;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = null_mut();
        let dib = match CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(d) => d,
            Err(_) => {
                let _ = DeleteDC(dc);
                return None;
            }
        };
        if dib.0.is_null() || bits.is_null() {
            let _ = DeleteObject(dib.into());
            let _ = DeleteDC(dc);
            return None;
        }
        let old = SelectObject(dc, dib.into());
        let mut surface = Surface {
            dc,
            dib,
            old,
            bits,
            w,
            h,
        };
        // Start every surface as fully transparent premultiplied pixels.
        surface.bytes_mut().fill(0);
        Some(surface)
    }

    fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: `bits` points to the DIB section memory, `w * h * 4` bytes, owned by `self`.
        unsafe {
            std::slice::from_raw_parts_mut(self.bits as *mut u8, (self.w * self.h * 4) as usize)
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: all handles in `Surface` were created by `Surface::new` and are released once here.
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.dib.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// Wrap the DIB pixels in a premultiplied GDI+ bitmap and a graphics context for drawing.
unsafe fn create_graphics(surface: &Surface) -> Option<(*mut GpBitmap, *mut GpGraphics)> {
    let mut bmp: *mut GpBitmap = null_mut();
    if GdipCreateBitmapFromScan0(
        surface.w,
        surface.h,
        surface.w * 4,
        PIXEL_FORMAT_32BPP_PARGB,
        Some(surface.bits as *const u8),
        &mut bmp,
    )
    .0 != 0
    {
        return None;
    }
    let mut g: *mut GpGraphics = null_mut();
    if GdipGetImageGraphicsContext(bmp as *mut GpImage, &mut g).0 != 0 {
        GdipDisposeImage(bmp as *mut GpImage);
        return None;
    }
    GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
    GdipSetPixelOffsetMode(g, PixelOffsetModeHighQuality);
    GdipSetInterpolationMode(g, InterpolationModeHighQualityBicubic);
    GdipSetTextRenderingHint(g, TextRenderingHintAntiAlias);
    GdipSetCompositingQuality(g, CompositingQualityHighQuality);
    Some((bmp, g))
}

/// Blit `surface` to the layered window `hwnd`; `x`/`y` are screen coordinates. A child
/// window is placed in its parent's client area, a top-level window on the screen.
unsafe fn push_surface(hwnd: HWND, surface: &Surface, x: i32, y: i32) {
    let parent = GetParent(hwnd).unwrap_or_default();
    let mut at = POINT { x, y };
    if !parent.0.is_null() {
        let _ = ScreenToClient(parent, &mut at);
    }
    let size = SIZE {
        cx: surface.w,
        cy: surface.h,
    };
    let src = POINT { x: 0, y: 0 };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA,
    };
    let _ = UpdateLayeredWindow(
        hwnd,
        Some(HDC::default()),
        Some(&at),
        Some(&size),
        Some(surface.dc),
        Some(&src),
        COLORREF(0),
        Some(&blend),
        ULW_ALPHA,
    );
    // Not every Windows version moves a layered child window along with the update: make
    // sure the window sits at the requested screen rectangle.
    let mut rc = RECT::default();
    if GetWindowRect(hwnd, &mut rc).is_ok()
        && (rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top) != (x, y, surface.w, surface.h)
    {
        let _ = SetWindowPos(
            hwnd,
            None,
            at.x,
            at.y,
            surface.w,
            surface.h,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

// ---------------------------------------------------------------------------------------------
// GDI+ primitives

#[derive(Clone, Copy, PartialEq, Eq)]
enum Weight {
    Regular,
    Semibold,
}

/// A GDI+ font family and font pair; the family must stay alive while the font exists.
type FontHandle = (*mut GpFontFamily, *mut GpFont);

// Cached fonts, keyed by weight and size in 1/16 px. Painting runs on the one UI thread,
// and the handful of fonts lives for the whole process, so they are never deleted (safe
// after GDI+ has shut down).
thread_local! {
    static FONT_CACHE: RefCell<HashMap<(u8, u32), FontHandle>> = RefCell::new(HashMap::new());
}

/// Get a cached GDI+ font for `size_px` and `weight` (null when no font could be created).
fn cached_font(size_px: f32, weight: Weight) -> *mut GpFont {
    let key = (weight as u8, (size_px * 16.0).round().max(1.0) as u32);
    FONT_CACHE.with(|cache| {
        if let Some(&(_, font)) = cache.borrow().get(&key) {
            return font;
        }
        // SAFETY: creates a font family and a font that stay alive for the process lifetime.
        let created = unsafe { create_font(size_px, weight) };
        cache.borrow_mut().insert(key, created);
        created.1
    })
}

unsafe fn create_font(size_px: f32, weight: Weight) -> FontHandle {
    // Segoe UI Semibold is a family of its own on Windows 10/11; fall back to bold.
    let tries: &[(&str, i32)] = match weight {
        Weight::Regular => &[("Segoe UI", FontStyleRegular.0)],
        Weight::Semibold => &[
            ("Segoe UI Semibold", FontStyleRegular.0),
            ("Segoe UI", FontStyleBold.0),
        ],
    };
    for (family_name, style) in tries {
        let name = win::wide(family_name);
        let mut family: *mut GpFontFamily = null_mut();
        if GdipCreateFontFamilyFromName(PCWSTR(name.as_ptr()), null_mut(), &mut family).0 != 0
            || family.is_null()
        {
            continue;
        }
        let mut font: *mut GpFont = null_mut();
        if GdipCreateFont(family, size_px, *style, UnitPixel, &mut font).0 == 0 && !font.is_null() {
            return (family, font);
        }
        GdipDeleteFontFamily(family);
    }
    (null_mut(), null_mut())
}

struct TextFormat {
    fmt: *mut GpStringFormat,
}

impl Drop for TextFormat {
    fn drop(&mut self) {
        // SAFETY: handle was created by `make_fmt` and is unique to this value.
        unsafe {
            if !self.fmt.is_null() {
                GdipDeleteStringFormat(self.fmt);
            }
        }
    }
}

unsafe fn make_fmt(
    align: StringAlignment,
    line_align: StringAlignment,
    no_wrap: bool,
    ellipsis: bool,
) -> TextFormat {
    let mut fmt: *mut GpStringFormat = null_mut();
    GdipCreateStringFormat(0, 0, &mut fmt);
    if !fmt.is_null() {
        if no_wrap {
            GdipSetStringFormatFlags(fmt, StringFormatFlagsNoWrap.0);
        }
        GdipSetStringFormatTrimming(
            fmt,
            if ellipsis {
                StringTrimmingEllipsisCharacter
            } else {
                StringTrimmingNone
            },
        );
        GdipSetStringFormatAlign(fmt, align);
        GdipSetStringFormatLineAlign(fmt, line_align);
    }
    TextFormat { fmt }
}

unsafe fn round_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> *mut GpPath {
    let mut path: *mut GpPath = null_mut();
    GdipCreatePath(FillModeWinding, &mut path);
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    if r < 0.05 {
        GdipAddPathLine(path, x, y, x + w, y);
        GdipAddPathLine(path, x + w, y, x + w, y + h);
        GdipAddPathLine(path, x + w, y + h, x, y + h);
        GdipAddPathLine(path, x, y + h, x, y);
    } else {
        let d = r * 2.0;
        GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
        GdipAddPathLine(path, x + r, y, x + w - r, y);
        GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
        GdipAddPathLine(path, x + w, y + r, x + w, y + h - r);
        GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
        GdipAddPathLine(path, x + w - r, y + h, x + r, y + h);
        GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
    }
    GdipClosePathFigure(path);
    path
}

unsafe fn fill_path(g: *mut GpGraphics, path: *mut GpPath, color: u32) {
    let mut brush: *mut GpSolidFill = null_mut();
    if GdipCreateSolidFill(color, &mut brush).0 == 0 {
        GdipFillPath(g, brush as *mut GpBrush, path);
        GdipDeleteBrush(brush as *mut GpBrush);
    }
}

unsafe fn make_pen(color: u32, width: f32, round_caps: bool) -> *mut GpPen {
    let mut pen: *mut GpPen = null_mut();
    if GdipCreatePen1(color, width, UnitPixel, &mut pen).0 != 0 {
        return null_mut();
    }
    if round_caps {
        GdipSetPenStartCap(pen, LineCapRound);
        GdipSetPenEndCap(pen, LineCapRound);
        GdipSetPenLineJoin(pen, LineJoinRound);
    }
    pen
}

unsafe fn stroke_path(g: *mut GpGraphics, path: *mut GpPath, color: u32, width: f32) {
    let pen = make_pen(color, width, false);
    if !pen.is_null() {
        GdipDrawPath(g, pen, path);
        GdipDeletePen(pen);
    }
}

unsafe fn fill_round(g: *mut GpGraphics, x: f32, y: f32, w: f32, h: f32, r: f32, color: u32) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let path = round_rect_path(x, y, w, h, r);
    fill_path(g, path, color);
    GdipDeletePath(path);
}

#[allow(clippy::too_many_arguments)]
unsafe fn stroke_round(
    g: *mut GpGraphics,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    color: u32,
    width: f32,
) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let path = round_rect_path(x, y, w, h, r);
    stroke_path(g, path, color, width);
    GdipDeletePath(path);
}

/// Fill a rounded rectangle with a vertical gradient from `top` to `bottom`.
#[allow(clippy::too_many_arguments)]
unsafe fn fill_round_gradient(
    g: *mut GpGraphics,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    top: u32,
    bottom: u32,
) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let path = round_rect_path(x, y, w, h, r);
    let rect = RectF {
        X: x,
        Y: y,
        Width: w,
        Height: h,
    };
    let mut grad: *mut GpLineGradient = null_mut();
    if GdipCreateLineBrushFromRect(
        &rect,
        top,
        bottom,
        LinearGradientModeVertical,
        WrapModeTile,
        &mut grad,
    )
    .0 == 0
    {
        GdipFillPath(g, grad as *mut GpBrush, path);
        GdipDeleteBrush(grad as *mut GpBrush);
    } else {
        fill_path(g, path, bottom);
    }
    GdipDeletePath(path);
}

/// Stroke a rounded rectangle with a vertical gradient pen (a bright top edge fading down).
#[allow(clippy::too_many_arguments)]
unsafe fn stroke_round_gradient(
    g: *mut GpGraphics,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    top: u32,
    bottom: u32,
    width: f32,
) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let path = round_rect_path(x, y, w, h, r);
    let rect = RectF {
        X: x,
        Y: y,
        Width: w,
        Height: h,
    };
    let mut brush: *mut GpLineGradient = null_mut();
    if GdipCreateLineBrushFromRect(
        &rect,
        top,
        bottom,
        LinearGradientModeVertical,
        WrapModeTile,
        &mut brush,
    )
    .0 == 0
    {
        let mut pen: *mut GpPen = null_mut();
        if GdipCreatePen2(brush as *mut GpBrush, width, UnitPixel, &mut pen).0 == 0 {
            GdipDrawPath(g, pen, path);
            GdipDeletePen(pen);
        }
        GdipDeleteBrush(brush as *mut GpBrush);
    }
    GdipDeletePath(path);
}

#[allow(clippy::too_many_arguments)]
unsafe fn line(
    g: *mut GpGraphics,
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    color: u32,
    width: f32,
    round_caps: bool,
) {
    let pen = make_pen(color, width, round_caps);
    if !pen.is_null() {
        GdipDrawLine(g, pen, x1, y1, x2, y2);
        GdipDeletePen(pen);
    }
}

unsafe fn polyline(
    g: *mut GpGraphics,
    pts: &[(f32, f32)],
    color: u32,
    width: f32,
    round_caps: bool,
) {
    if pts.len() < 2 {
        return;
    }
    let pen = make_pen(color, width, round_caps);
    if pen.is_null() {
        return;
    }
    let pf: Vec<PointF> = pts
        .iter()
        .map(|&(px, py)| PointF { X: px, Y: py })
        .collect();
    GdipDrawLines(g, pen, pf.as_ptr(), pf.len() as i32);
    GdipDeletePen(pen);
}

#[allow(clippy::too_many_arguments)]
unsafe fn arc(
    g: *mut GpGraphics,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    start: f32,
    sweep: f32,
    color: u32,
    width: f32,
) {
    let pen = make_pen(color, width, true);
    if !pen.is_null() {
        GdipDrawArc(g, pen, x, y, w, h, start, sweep);
        GdipDeletePen(pen);
    }
}

unsafe fn measure_text(
    g: *mut GpGraphics,
    text: &str,
    font: *mut GpFont,
    fmt: *mut GpStringFormat,
) -> (f32, f32) {
    if font.is_null() || fmt.is_null() {
        return (0.0, 0.0);
    }
    let text_w = win::wide_raw(text);
    let layout = RectF {
        X: 0.0,
        Y: 0.0,
        Width: 10000.0,
        Height: 1000.0,
    };
    let mut bounds = RectF {
        X: 0.0,
        Y: 0.0,
        Width: 0.0,
        Height: 0.0,
    };
    GdipMeasureString(
        g,
        PCWSTR(text_w.as_ptr()),
        text_w.len() as i32,
        font,
        &layout,
        fmt,
        &mut bounds,
        null_mut(),
        null_mut(),
    );
    (bounds.Width, bounds.Height)
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_text(
    g: *mut GpGraphics,
    text: &str,
    font: *mut GpFont,
    fmt: *mut GpStringFormat,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    color: u32,
) {
    if font.is_null() || fmt.is_null() || text.is_empty() || (color >> 24) == 0 {
        return;
    }
    let text_w = win::wide_raw(text);
    let rect = RectF {
        X: x,
        Y: y,
        Width: w.max(1.0),
        Height: h.max(1.0),
    };
    let mut brush: *mut GpSolidFill = null_mut();
    if GdipCreateSolidFill(color, &mut brush).0 == 0 {
        GdipDrawString(
            g,
            PCWSTR(text_w.as_ptr()),
            text_w.len() as i32,
            font,
            &rect,
            fmt,
            brush as *const GpBrush,
        );
        GdipDeleteBrush(brush as *mut GpBrush);
    }
}

unsafe fn split_long_word(
    g: *mut GpGraphics,
    word: &str,
    font: *mut GpFont,
    no_wrap: *mut GpStringFormat,
    max_w: f32,
) -> (String, String) {
    let chars: Vec<char> = word.chars().collect();
    let mut fit = 0usize;
    for i in 1..=chars.len() {
        let candidate: String = chars[..i].iter().collect();
        if measure_text(g, &candidate, font, no_wrap).0 <= max_w {
            fit = i;
        } else {
            break;
        }
    }
    let fit = fit.max(1).min(chars.len());
    (chars[..fit].iter().collect(), chars[fit..].iter().collect())
}

/// Split a label into at most two lines; the second line ends in an ellipsis when cut.
unsafe fn wrap_two_lines(
    g: *mut GpGraphics,
    text: &str,
    font: *mut GpFont,
    max_w: f32,
) -> (String, Option<String>) {
    if font.is_null() {
        return (text.to_string(), None);
    }
    let no_wrap = make_fmt(StringAlignmentNear, StringAlignmentNear, true, false);
    let width_of = |s: &str| measure_text(g, s, font, no_wrap.fmt).0;
    if width_of(text) <= max_w {
        return (text.to_string(), None);
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    let (line1, rest): (String, String) = if words.len() > 1 {
        let mut l1 = String::new();
        let mut next_word = 0usize;
        for (i, word) in words.iter().enumerate() {
            let candidate = if l1.is_empty() {
                (*word).to_string()
            } else {
                format!("{l1} {word}")
            };
            if width_of(&candidate) <= max_w {
                l1 = candidate;
                next_word = i + 1;
            } else {
                break;
            }
        }
        if l1.is_empty() {
            let (head, tail) = split_long_word(g, words[0], font, no_wrap.fmt, max_w);
            let mut rest: Vec<&str> = vec![tail.as_str()];
            rest.extend_from_slice(&words[1..]);
            (head, rest.join(" "))
        } else {
            (l1, words[next_word..].join(" "))
        }
    } else {
        split_long_word(g, text, font, no_wrap.fmt, max_w)
    };
    let rest = rest.trim().to_string();
    if rest.is_empty() {
        return (line1, None);
    }
    if width_of(&rest) <= max_w {
        return (line1, Some(rest));
    }
    let chars: Vec<char> = rest.chars().collect();
    let mut end = chars.len();
    while end > 1 {
        let head: String = chars[..end].iter().collect();
        let candidate = format!("{}…", head.trim_end());
        if width_of(&candidate) <= max_w {
            return (line1, Some(candidate));
        }
        end -= 1;
    }
    (line1, Some(format!("{}…", chars[0])))
}

// ---------------------------------------------------------------------------------------------
// Soft panel shadow

/// Shadow strength at the panel edge (fades to zero `blur` pixels outside the rounded rect).
const SHADOW_STRENGTH: f32 = 0.52;

/// Smooth falloff of a rounded-rectangle drop shadow at the point `(px, py)`.
///
/// `(x, y, w, h, r)` is the rounded rectangle and `blur` the distance over which the shadow
/// fades out. Returns 1 inside the shape, falling smoothly (smoothstep) to 0 at `blur`.
#[allow(clippy::too_many_arguments)]
pub fn shadow_alpha(px: f32, py: f32, x: f32, y: f32, w: f32, h: f32, r: f32, blur: f32) -> f32 {
    if blur <= 0.0 {
        return 0.0;
    }
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    let qx = (px - (x + w / 2.0)).abs() - (w / 2.0 - r);
    let qy = (py - (y + h / 2.0)).abs() - (h / 2.0 - r);
    let d = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r;
    if d <= 0.0 {
        1.0
    } else if d >= blur {
        0.0
    } else {
        let t = 1.0 - d / blur;
        t * t * (3.0 - 2.0 * t)
    }
}

/// Write the panel's soft shadow (premultiplied black) into the zeroed surface. The panel
/// itself is drawn over it by GDI+, so only the fringe around the panel stays visible.
unsafe fn draw_panel_shadow(surface: &mut Surface, f: &Fence, m: &Metrics) {
    if m.shadow <= 0 {
        return;
    }
    let s = m.scale;
    let sh = m.shadow as f32;
    let x = sh;
    let y = sh;
    let w = m.panel_width(f) as f32;
    let ph = m.panel_height(f) as f32;
    let blur = m.shadow as f32;
    let off_y = 3.0 * s;
    let radius = m.radius as f32;
    let sw = surface.w as usize;
    let sh_px = surface.h as usize;
    let bits = surface.bytes_mut();
    let x0 = (x - blur).floor().max(0.0) as i32;
    let y0 = (y - blur).floor().max(0.0) as i32;
    let x1 = (x + w + blur).ceil().min(sw as f32) as i32;
    let y1 = (y + ph + blur + off_y).ceil().min(sh_px as f32) as i32;
    for py in y0..y1 {
        let fy = py as f32 + 0.5;
        for px in x0..x1 {
            let a = shadow_alpha(px as f32 + 0.5, fy, x, y + off_y, w, ph, radius, blur);
            if a <= 0.0 {
                continue;
            }
            let sa = (a * SHADOW_STRENGTH * 255.0).round().clamp(0.0, 255.0) as u8;
            let o = (py as usize * sw + px as usize) * 4;
            bits[o + 3] = sa;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Fence painting

/// Paint one fence surface: soft shadow, GDI+ glass panel with labels, then the icons.
unsafe fn paint_fence(surface: &mut Surface, p: &FencePaint) {
    draw_panel_shadow(surface, &p.fence, &p.m);
    let Some((bmp, g)) = create_graphics(surface) else {
        return;
    };
    draw_fence_base(g, p);
    GdipDeleteGraphics(g);
    GdipDisposeImage(bmp as *mut GpImage);
    blit_fence_icons(surface, p);
}

/// Draw a fence into its layered window and place the window at its configured position.
pub fn redraw_fence(hwnd: HWND, p: &FencePaint) {
    let outer = p.m.outer_rect(&p.fence);
    // SAFETY: all GDI/GDI+ handles created below are released before returning.
    unsafe {
        let Some(mut surface) = Surface::new(outer.w, outer.h) else {
            return;
        };
        paint_fence(&mut surface, p);
        push_surface(hwnd, &surface, outer.x, outer.y);
    }
}

/// Paint one snap guide as a thin accent line with a soft glow into its layered window.
/// `(pos, from, to)` is the screen-space line; `scale` is the monitor DPI scale.
pub fn redraw_guide(hwnd: HWND, g: &crate::layout::Guide, scale: f32) {
    let s = scale.max(1.0);
    let core = (2.0 * s).round().max(2.0) as i32;
    let glow = (3.0 * s).round().max(2.0) as i32;
    let thick = core + 2 * glow;
    let len = (g.to - g.from).max(1);
    let (w, h) = if g.vertical {
        (thick, len)
    } else {
        (len, thick)
    };
    // SAFETY: the DIB is filled completely below and released with the surface.
    unsafe {
        let Some(mut surface) = Surface::new(w, h) else {
            return;
        };
        {
            let bits = surface.bytes_mut();
            // Accent: bright sky blue (RGB 76, 154, 255) in premultiplied BGRA.
            let (ar, ag, ab) = (76.0f32, 154.0, 255.0);
            let half = core as f32 / 2.0;
            for across in 0..thick {
                let d = ((across - thick / 2) as f32).abs() + 0.5 - 0.5;
                let a = if d <= half {
                    0.92
                } else {
                    let t = (1.0 - (d - half) / glow as f32).clamp(0.0, 1.0);
                    t * t * 0.45
                };
                let alpha = (a * 255.0).round() as u8;
                let px = [
                    (ab * a).round() as u8,
                    (ag * a).round() as u8,
                    (ar * a).round() as u8,
                    alpha,
                ];
                if g.vertical {
                    for along in 0..h {
                        let o = ((along * w + across) * 4) as usize;
                        bits[o..o + 4].copy_from_slice(&px);
                    }
                } else {
                    let o = (across * w * 4) as usize;
                    for along in 0..w {
                        let p = o + (along * 4) as usize;
                        bits[p..p + 4].copy_from_slice(&px);
                    }
                }
            }
        }
        let (x, y) = if g.vertical {
            (g.pos - thick / 2, g.from)
        } else {
            (g.from, g.pos - thick / 2)
        };
        push_surface(hwnd, &surface, x, y);
    }
}

/// GDI+ pass for a fence: glass panel, sheen, border, title bar, cell highlights, labels,
/// scrollbar and resize grip. Icons are composited afterwards by [`blit_fence_icons`].
unsafe fn draw_fence_base(g: *mut GpGraphics, p: &FencePaint) {
    let f = &p.fence;
    let m = &p.m;
    let s = m.scale;
    let sh = m.shadow as f32;
    let x0 = sh;
    let y0 = sh;
    let w = m.panel_width(f) as f32;
    let ph = m.panel_height(f) as f32;
    let radius = m.radius as f32;
    let accent = p.accent;
    let alpha = p.alpha as u32;
    let pal = Palette::for_color(&f.color);
    let light = pal.light_panel;

    // Glass panel: one translucent accent color with a slight vertical tint, so the desktop
    // wallpaper shows through.
    let top = with_alpha(
        mix(accent, 0xFFFFFF, if light { 0.30 } else { 0.09 }),
        (alpha + 6).min(255),
    );
    let bottom = with_alpha(
        mix(accent, 0x000000, if light { 0.04 } else { 0.16 }),
        alpha,
    );
    let panel = round_rect_path(x0, y0, w, ph, radius);
    let rect = RectF {
        X: x0,
        Y: y0,
        Width: w,
        Height: ph,
    };
    let mut grad: *mut GpLineGradient = null_mut();
    if GdipCreateLineBrushFromRect(
        &rect,
        top,
        bottom,
        LinearGradientModeVertical,
        WrapModeTile,
        &mut grad,
    )
    .0 == 0
    {
        GdipFillPath(g, grad as *mut GpBrush, panel);
        GdipDeleteBrush(grad as *mut GpBrush);
    } else {
        fill_path(g, panel, bottom);
    }

    // Glass sheen: a soft white glow from the top edge, clipped to the rounded panel.
    if p.sheen {
        let sheen_h = (ph * 0.55).max(1.0);
        GdipSetClipPath(g, panel, CombineModeReplace);
        let sheen_rect = RectF {
            X: x0,
            Y: y0,
            Width: w,
            // Slightly taller than the filled area so the last row lands at near-zero alpha
            // instead of wrapping around to the bright start colour.
            Height: sheen_h + 4.0,
        };
        let mut sheen: *mut GpLineGradient = null_mut();
        let sheen_alpha = if light { 70 } else { 24 };
        if GdipCreateLineBrushFromRect(
            &sheen_rect,
            argb(sheen_alpha, 255, 255, 255),
            argb(0, 255, 255, 255),
            LinearGradientModeVertical,
            WrapModeTile,
            &mut sheen,
        )
        .0 == 0
        {
            GdipFillRectangle(g, sheen as *mut GpBrush, x0, y0, w, sheen_h);
            GdipDeleteBrush(sheen as *mut GpBrush);
        }
        let _ = GdipResetClip(g);
    }

    // Hairline glass border: bright at the top, fading toward the bottom.
    let (border_top, border_bottom) = if light {
        (argb(150, 255, 255, 255), argb(40, 255, 255, 255))
    } else {
        (argb(60, 255, 255, 255), argb(14, 255, 255, 255))
    };
    stroke_round_gradient(
        g,
        x0 + 0.5,
        y0 + 0.5,
        w - 1.0,
        ph - 1.0,
        (radius - 0.5).max(0.0),
        border_top,
        border_bottom,
        1.0,
    );

    let title_h = m.title_h as f32;
    let cy = y0 + title_h / 2.0;

    // Header controls, laid out from the right.
    let btn = layout::collapse_btn_rect(f, m);
    let btn_x = x0 + btn.x as f32;
    let btn_y = y0 + btn.y as f32;
    let btn_w = btn.w as f32;
    let btn_h = btn.h as f32;

    // Semibold title: centered or left-aligned, always leaving room for the padlock glyph
    // and the collapse chevron.
    let lock_room = if f.locked { 26.0 * s } else { 0.0 };
    let (title_x, title_w, title_align) = if m.center_title {
        (
            x0 + 28.0 * s,
            (w - 56.0 * s - lock_room).max(12.0),
            StringAlignmentCenter,
        )
    } else {
        (
            x0 + 16.0 * s,
            (w - 60.0 * s - lock_room).max(12.0),
            StringAlignmentNear,
        )
    };
    let title_font = cached_font(m.title_font(), Weight::Semibold);
    let title_fmt = make_fmt(title_align, StringAlignmentCenter, true, true);
    draw_text(
        g,
        &f.title,
        title_font,
        title_fmt.fmt,
        title_x,
        y0 + 1.1 * s,
        title_w,
        title_h,
        pal.text_shadow,
    );
    draw_text(
        g,
        &f.title,
        title_font,
        title_fmt.fmt,
        title_x,
        y0,
        title_w,
        title_h,
        pal.text,
    );

    if f.locked {
        // Small padlock glyph left of the chevron.
        let lx = (btn_x - 20.0 * s).max(x0 + 8.0 * s);
        let ly = cy;
        let lock_color = pal.ink(205);
        fill_round(g, lx, ly - 1.0 * s, 9.0 * s, 7.5 * s, 1.9 * s, lock_color);
        arc(
            g,
            lx + 1.7 * s,
            ly - 6.0 * s,
            5.6 * s,
            7.0 * s,
            180.0,
            180.0,
            lock_color,
            1.5 * s,
        );
    }

    if p.hover == Hot::Collapse {
        fill_round(g, btn_x, btn_y, btn_w, btn_h, 7.0 * s, pal.ink(30));
    }
    let bx = btn_x + btn_w / 2.0;
    let by = btn_y + btn_h / 2.0;
    let chev_color = if p.hover == Hot::Collapse {
        pal.ink(235)
    } else {
        pal.ink(120)
    };
    let chev_w = 1.7 * s;
    if f.collapsed {
        polyline(
            g,
            &[
                (bx - 4.0 * s, by + 1.8 * s),
                (bx, by - 2.2 * s),
                (bx + 4.0 * s, by + 1.8 * s),
            ],
            chev_color,
            chev_w,
            true,
        );
    } else {
        polyline(
            g,
            &[
                (bx - 4.0 * s, by - 1.8 * s),
                (bx, by + 2.2 * s),
                (bx + 4.0 * s, by - 1.8 * s),
            ],
            chev_color,
            chev_w,
            true,
        );
    }

    if f.collapsed {
        GdipDeletePath(panel);
        return;
    }

    let body_top = y0 + title_h;
    let body_bottom = y0 + ph;

    let cols = layout::cols(f, m);
    let n = p.items.len();

    // Clip icon drawing to the viewport so scrolled rows do not bleed into the header or border.
    let _ = GdipSetClipRect(
        g,
        x0,
        body_top,
        w,
        body_bottom - body_top,
        CombineModeReplace,
    );

    if n == 0 {
        let empty_font = cached_font(m.empty_font(), Weight::Semibold);
        let hint_font = cached_font(m.hint_font(), Weight::Regular);
        let fmt = make_fmt(StringAlignmentCenter, StringAlignmentCenter, true, false);
        let mid = body_top + (body_bottom - body_top) / 2.0;
        draw_text(
            g,
            "Empty",
            empty_font,
            fmt.fmt,
            x0,
            mid - 26.0 * s,
            w,
            24.0 * s,
            pal.ink(165),
        );
        draw_text(
            g,
            "Drag items here",
            hint_font,
            fmt.fmt,
            x0,
            mid + 2.0 * s,
            w,
            20.0 * s,
            pal.ink(100),
        );
    }

    let cell_w = m.cell_w as f32;
    let cell_h = m.cell_h as f32;
    let inset = 2.0 * s;
    let icon_px = m.icon as f32;
    for (i, item) in p.items.iter().enumerate() {
        let cell = layout::cell_rect(i, p.scroll, cols, m);
        let cx = x0 + cell.x as f32;
        let cy = y0 + cell.y as f32;
        if cy + cell_h <= body_top || cy >= body_bottom {
            continue;
        }
        if p.drag_source == Some(i) {
            fill_round(
                g,
                cx + inset,
                cy + inset,
                cell_w - 2.0 * inset,
                cell_h - 2.0 * inset,
                9.0 * s,
                pal.ink(16),
            );
            continue;
        }
        if p.selected == Some(i) {
            // Selection uses a translucent light box.
            fill_round(
                g,
                cx + inset,
                cy + inset,
                cell_w - 2.0 * inset,
                cell_h - 2.0 * inset,
                9.0 * s,
                pal.ink(46),
            );
            stroke_round(
                g,
                cx + inset,
                cy + inset,
                cell_w - 2.0 * inset,
                cell_h - 2.0 * inset,
                9.0 * s,
                pal.ink(160),
                1.2 * s,
            );
        } else if p.hover == Hot::Icon(i) {
            fill_round(
                g,
                cx + inset,
                cy + inset,
                cell_w - 2.0 * inset,
                cell_h - 2.0 * inset,
                9.0 * s,
                pal.ink(24),
            );
        }
        // Neutral placeholder while the shell has no icon (or when it failed to load).
        if icons::icon(&item.key, m.icon).is_none() {
            let ix = cx + (cell_w - icon_px) / 2.0;
            let iy = cy + 4.0 * s;
            fill_round(
                g,
                ix + 5.0 * s,
                iy + 5.0 * s,
                icon_px - 10.0 * s,
                icon_px - 10.0 * s,
                9.0 * s,
                pal.ink(40),
            );
        }
        draw_label(
            g,
            &item.name,
            m,
            cx,
            cy,
            cell_w,
            pal.text,
            pal.text_shadow,
            false,
        );
    }

    // Drop indicator
    if let Some(slot) = p.drop_slot {
        let cell = layout::cell_rect(slot.min(n), p.scroll, cols, m);
        let r = Rect::new(x0 as i32 + cell.x, y0 as i32 + cell.y, cell.w, cell.h);
        let clip = Rect::new(
            x0 as i32,
            body_top as i32,
            w as i32,
            (body_bottom - body_top) as i32,
        );
        if let Some(inter) = r.intersection(&clip) {
            let (ix, iy, iw, ih) = (
                inter.x as f32 + 2.0 * s,
                inter.y as f32 + 2.0 * s,
                inter.w as f32 - 4.0 * s,
                inter.h as f32 - 4.0 * s,
            );
            fill_round(g, ix, iy, iw, ih, 9.0 * s, pal.ink(42));
            stroke_round(g, ix, iy, iw, ih, 9.0 * s, pal.ink(215), 2.0 * s);
        }
    }
    let _ = GdipResetClip(g);

    // Scrollbar
    let max_scroll = layout::max_scroll(f, n, m);
    if max_scroll > 0 && body_bottom - body_top > 24.0 * s {
        let track_x = x0 + w - 8.0 * s;
        let track_y = body_top + 8.0 * s;
        let track_w = 3.5 * s;
        let track_h = (body_bottom - body_top) - 16.0 * s;
        fill_round(g, track_x, track_y, track_w, track_h, 1.75 * s, pal.ink(34));
        let content = layout::content_height(n, cols, m) as f32;
        let visible = body_bottom - body_top;
        let thumb_h = (track_h * (visible / content)).clamp(24.0 * s, track_h);
        let ratio = (p.scroll.clamp(0, max_scroll) as f32) / (max_scroll as f32);
        let thumb_y = track_y + (track_h - thumb_h) * ratio;
        fill_round(
            g,
            track_x,
            thumb_y,
            track_w,
            thumb_h,
            1.75 * s,
            pal.ink(125),
        );
    }

    // Resize grip: three short diagonal lines in the bottom-right corner.
    if !f.locked {
        let right = x0 + w;
        let bottom = y0 + ph;
        for i in 0..3 {
            let off = (5.5 + i as f32 * 4.5) * s;
            line(
                g,
                right - off - 5.0 * s,
                bottom - 6.0 * s,
                right - 6.0 * s,
                bottom - off - 5.0 * s,
                pal.ink(60 + i as u32 * 22),
                1.4 * s,
                true,
            );
        }
    }

    GdipDeletePath(panel);
}

/// Composite every visible fence icon over the finished panel.
fn blit_fence_icons(surface: &Surface, p: &FencePaint) {
    let f = &p.fence;
    if f.collapsed {
        return;
    }
    let m = &p.m;
    let s = m.scale;
    let x0 = m.shadow as f32;
    let y0 = m.shadow as f32;
    let w = m.panel_width(f) as f32;
    let cols = layout::cols(f, m);
    let body_top = y0 + m.title_h as f32;
    let body_bottom = y0 + m.panel_height(f) as f32;
    let clip = [
        x0.round() as i32,
        body_top.round() as i32,
        (x0 + w).round() as i32,
        body_bottom.round() as i32,
    ];
    let cell_w = m.cell_w as f32;
    let cell_h = m.cell_h as f32;
    let icon_px = m.icon as f32;
    for (i, item) in p.items.iter().enumerate() {
        if p.drag_source == Some(i) {
            continue;
        }
        let cell = layout::cell_rect(i, p.scroll, cols, m);
        let cx = x0 + cell.x as f32;
        let cy = y0 + cell.y as f32;
        if cy + cell_h <= body_top || cy >= body_bottom {
            continue;
        }
        let Some(img) = icons::icon(&item.key, m.icon) else {
            continue;
        };
        let ix = (cx + (cell_w - icon_px) / 2.0).round() as i32;
        let iy = (cy + 4.0 * s).round() as i32;
        // SAFETY: the surface buffer is valid for the duration of the call and clipped.
        // Flat blit: the icon's drop shadow would darken the label under it.
        unsafe {
            icons::blit_flat_clipped(
                surface.bits as *mut u8,
                surface.w,
                surface.h,
                &img,
                ix,
                iy,
                clip,
            );
        }
    }
}

/// Draw one icon's two-line label centered in a cell. Used by fences and free icons.
#[allow(clippy::too_many_arguments)]
unsafe fn draw_label(
    g: *mut GpGraphics,
    name: &str,
    m: &Metrics,
    cx: f32,
    cy: f32,
    cell_w: f32,
    color: u32,
    shadow: u32,
    always: bool,
) {
    if !always && !m.show_labels {
        return;
    }
    let s = m.scale;
    let font = cached_font(m.label_font(), Weight::Regular);
    let fmt = make_fmt(StringAlignmentCenter, StringAlignmentNear, true, false);
    let line_h = m.label_line_h();
    let (l1, l2) = wrap_two_lines(g, name, font, cell_w - 8.0 * s);
    // The label starts right under the icon, whatever its size.
    let text_y = cy + (m.icon + (6.0 * s).round() as i32) as f32;
    let tx = cx + 2.0 * s;
    let tw = cell_w - 4.0 * s;
    for (li, line_text) in [Some(&l1), l2.as_ref()].into_iter().enumerate() {
        let Some(t) = line_text else { continue };
        let y = text_y + li as f32 * line_h;
        draw_text(
            g,
            t,
            font,
            fmt.fmt,
            tx,
            y + 1.1 * s,
            tw,
            line_h + 3.0 * s,
            shadow,
        );
        draw_text(g, t, font, fmt.fmt, tx, y, tw, line_h + 3.0 * s, color);
    }
}

// ---------------------------------------------------------------------------------------------
// Drag ghost

/// Draw the dragged icon card following the cursor and move the ghost window with it.
pub fn redraw_ghost(hwnd: HWND, gh: &GhostPaint) {
    let m = &gh.m;
    let s = m.scale;
    let w = m.cell_w + 8;
    let h = m.ghost_height();
    let x = gh.cursor.0 - (m.cell_w / 2 + 4);
    let y = gh.cursor.1 - (m.icon / 2 + (4.0 * s) as i32 + 2);
    // SAFETY: all GDI/GDI+ handles created below are released before returning.
    unsafe {
        let Some(surface) = Surface::new(w, h) else {
            return;
        };
        let Some((bmp, g)) = create_graphics(&surface) else {
            return;
        };
        let wf = w as f32;
        let hf = h as f32;
        fill_round_gradient(
            g,
            1.0,
            1.0,
            wf - 2.0,
            hf - 2.0,
            10.0 * s,
            argb(212, 36, 42, 56),
            argb(212, 18, 22, 32),
        );
        stroke_round(
            g,
            1.0,
            1.0,
            wf - 2.0,
            hf - 2.0,
            10.0 * s,
            argb(72, 255, 255, 255),
            1.0 * s,
        );
        let icon_px = m.icon as f32;
        let cell_w = m.cell_w as f32;
        if icons::icon(&gh.key, m.icon).is_none() {
            let ix = 4.0 + (cell_w - icon_px) / 2.0;
            let iy = 4.0 * s;
            fill_round(
                g,
                ix + 5.0 * s,
                iy + 5.0 * s,
                icon_px - 10.0 * s,
                icon_px - 10.0 * s,
                9.0 * s,
                argb(60, 255, 255, 255),
            );
        }
        draw_label(
            g,
            &gh.name,
            m,
            4.0,
            0.0,
            cell_w,
            argb(248, 255, 255, 255),
            argb(120, 0, 0, 0),
            true,
        );
        GdipDeleteGraphics(g);
        GdipDisposeImage(bmp as *mut GpImage);
        if let Some(img) = icons::icon(&gh.key, m.icon) {
            let ix = (4.0 + (cell_w - icon_px) / 2.0).round() as i32;
            let iy = (4.0 * s).round() as i32;
            icons::blit(surface.bits as *mut u8, surface.w, surface.h, &img, ix, iy);
        }
        push_surface(hwnd, &surface, x, y);
    }
}

// ---------------------------------------------------------------------------------------------
// Free desktop icons

/// Draw one free desktop icon (hover/selection box, label, placeholder) into `g`.
unsafe fn draw_free_icon_base(g: *mut GpGraphics, p: &FreeIconPaint, key: &str) {
    let m = &p.m;
    let s = m.scale;
    let w = m.free_cell_w;
    let h = m.free_icon_height();
    let wf = w as f32;
    let hf = h as f32;
    if p.selected {
        fill_round(
            g,
            3.0 * s,
            2.0 * s,
            wf - 6.0 * s,
            hf - 4.0 * s,
            8.0 * s,
            argb(64, 120, 170, 255),
        );
        stroke_round(
            g,
            3.0 * s,
            2.0 * s,
            wf - 6.0 * s,
            hf - 4.0 * s,
            8.0 * s,
            argb(200, 200, 222, 255),
            1.2 * s,
        );
    } else if p.hover {
        fill_round(
            g,
            3.0 * s,
            2.0 * s,
            wf - 6.0 * s,
            hf - 4.0 * s,
            8.0 * s,
            argb(36, 255, 255, 255),
        );
    }
    let icon_px = m.icon as f32;
    if icons::icon(key, m.icon).is_none() {
        let ix = (wf - icon_px) / 2.0;
        let iy = 4.0 * s;
        fill_round(
            g,
            ix + 5.0 * s,
            iy + 5.0 * s,
            icon_px - 10.0 * s,
            icon_px - 10.0 * s,
            9.0 * s,
            argb(60, 255, 255, 255),
        );
    }
    draw_label(
        g,
        &p.name,
        m,
        0.0,
        0.0,
        wf,
        argb(248, 255, 255, 255),
        argb(190, 0, 0, 0),
        false,
    );
}

/// Paint one free desktop icon surface: hover/selection box and label, then the icon.
unsafe fn paint_free_icon(surface: &mut Surface, p: &FreeIconPaint, key: &str) {
    let Some((bmp, g)) = create_graphics(surface) else {
        return;
    };
    draw_free_icon_base(g, p, key);
    GdipDeleteGraphics(g);
    GdipDisposeImage(bmp as *mut GpImage);
    if let Some(img) = icons::icon(key, p.m.icon) {
        let ix = ((surface.w - p.m.icon) as f32 / 2.0).round() as i32;
        let iy = (4.0 * p.m.scale).round() as i32;
        icons::blit(surface.bits as *mut u8, surface.w, surface.h, &img, ix, iy);
    }
}

/// Draw a free desktop icon into its layered window and place the window at `(x, y)`.
pub fn redraw_free_icon(hwnd: HWND, p: &FreeIconPaint, key: &str, x: i32, y: i32) {
    let w = p.m.free_cell_w;
    let h = p.m.free_icon_height();
    // SAFETY: all GDI/GDI+ handles created below are released before returning.
    unsafe {
        let Some(mut surface) = Surface::new(w, h) else {
            return;
        };
        paint_free_icon(&mut surface, p, key);
        push_surface(hwnd, &surface, x, y);
    }
}

// ---------------------------------------------------------------------------------------------
// Off-screen previews (diagnostics)

/// Composite a premultiplied BGRA surface over an opaque `bg` (0xRRGGBB) into top-down BGRA.
unsafe fn composite_over(surface: &Surface, bg: u32) -> (i32, i32, Vec<u8>) {
    let w = surface.w;
    let h = surface.h;
    let len = (w * h * 4) as usize;
    let src = std::slice::from_raw_parts(surface.bits as *const u8, len);
    let br = (bg >> 16) & 0xff;
    let bgc = (bg >> 8) & 0xff;
    let bb = bg & 0xff;
    let mut out = vec![0u8; len];
    for i in 0..(w * h) as usize {
        let b = src[i * 4] as u32;
        let gc = src[i * 4 + 1] as u32;
        let r = src[i * 4 + 2] as u32;
        let a = src[i * 4 + 3] as u32;
        let inv = 255 - a;
        out[i * 4] = (b + (bb * inv + 127) / 255).min(255) as u8;
        out[i * 4 + 1] = (gc + (bgc * inv + 127) / 255).min(255) as u8;
        out[i * 4 + 2] = (r + (br * inv + 127) / 255).min(255) as u8;
        out[i * 4 + 3] = 255;
    }
    (w, h, out)
}

/// Render a fence into an opaque BGRA buffer composited over `bg` (0xRRGGBB), top-down.
/// Used by the `--preview` diagnostic to inspect rendering without a visible window.
pub fn render_fence_preview(p: &FencePaint, bg: u32) -> Option<(i32, i32, Vec<u8>)> {
    let outer = p.m.outer_rect(&p.fence);
    // SAFETY: GDI+ handles are released before returning; the pixel buffer is copied out.
    unsafe {
        let mut surface = Surface::new(outer.w, outer.h)?;
        paint_fence(&mut surface, p);
        Some(composite_over(&surface, bg))
    }
}

/// Render a free desktop icon into an opaque BGRA buffer composited over `bg` (0xRRGGBB).
pub fn render_free_icon_preview(
    p: &FreeIconPaint,
    key: &str,
    bg: u32,
) -> Option<(i32, i32, Vec<u8>)> {
    let w = p.m.free_cell_w;
    let h = p.m.free_icon_height();
    // SAFETY: GDI+ handles are released before returning; the pixel buffer is copied out.
    unsafe {
        let mut surface = Surface::new(w, h)?;
        paint_free_icon(&mut surface, p, key);
        Some(composite_over(&surface, bg))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_helpers() {
        assert_eq!(argb(255, 1, 2, 3), 0xFF010203);
        assert_eq!(with_alpha(0x123456, 0x80), 0x80123456);
        assert_eq!(mix(0x000000, 0xFFFFFF, 0.5), 0x808080);
        assert_eq!(mix(0x102030, 0x102030, 0.9), 0x102030);
    }

    #[test]
    fn shadow_is_full_inside_and_fades_outside() {
        // 200x100 panel at (20, 20), radius 10, blur 16.
        let at = |px: f32, py: f32| shadow_alpha(px, py, 20.0, 20.0, 200.0, 100.0, 10.0, 16.0);
        // Inside the panel the shadow value is 1 (the panel covers it anyway).
        assert_eq!(at(120.0, 70.0), 1.0);
        assert_eq!(at(40.0, 40.0), 1.0);
        // Exactly at the edge: one step outside the shape the value starts to fall.
        let edge = at(220.5, 70.0);
        assert!(edge > 0.9 && edge < 1.0, "edge {edge}");
        // Halfway through the blur the value is between 0 and 1.
        let mid = at(228.0, 70.0);
        assert!(mid > 0.0 && mid < 0.6, "mid {mid}");
        // Beyond the blur radius there is no shadow.
        assert_eq!(at(236.5, 70.0), 0.0);
        assert_eq!(at(120.0, 137.0), 0.0);
        // Round corners: the corner point is further away than the side point.
        assert!(at(219.0, 21.0) < at(219.0, 70.0));
    }

    #[test]
    fn palette_text_contrast() {
        let dark = Palette::for_color("blue");
        assert!(!dark.light_panel);
        assert_eq!((dark.text >> 24) & 0xff, 247);
        let light = Palette::for_color("light");
        assert!(light.light_panel);
        // Dark ink, low luminance, on the light glass.
        let r = (light.text >> 16) & 0xff;
        assert!(r < 60);
        // The light panel uses black ink for hover boxes, the dark panel white ink.
        assert_eq!(dark.ink(40) & 0x00FF_FFFF, 0x00FF_FFFF);
        assert_eq!(light.ink(40) & 0x00FF_FFFF, 0x000C1018);
    }
}
