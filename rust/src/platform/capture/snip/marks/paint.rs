use std::ptr;

use windows_sys::{
    Win32::{Foundation::RECT, Graphics::Gdi::*},
    core::w,
};

use super::geometry::{Ink, cap, disc, native, span};
use super::{Kind, Mark, Point, Rect, Style, cell_size};

// Stock objects are never owned. Restore each created object before deleting
// it, including on failed blits, clipping operations and partial allocations.
struct Selected(HDC, HGDIOBJ, HGDIOBJ);

impl Selected {
    fn new(dc: HDC, object: HGDIOBJ) -> Option<Self> {
        if object.is_null() {
            return None;
        }
        let previous = unsafe { SelectObject(dc, object) };
        if previous.is_null() {
            unsafe { DeleteObject(object) };
            return None;
        }
        Some(Self(dc, previous, object))
    }
}

impl Drop for Selected {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.0, self.1);
            DeleteObject(self.2);
        }
    }
}

struct MemoryDc(HDC);

impl MemoryDc {
    fn new(dc: HDC) -> Option<Self> {
        let h = unsafe { CreateCompatibleDC(dc) };
        (!h.is_null()).then(|| Self(h))
    }
}

impl Drop for MemoryDc {
    fn drop(&mut self) {
        unsafe { DeleteDC(self.0) };
    }
}

struct Saved(HDC, i32);

impl Saved {
    fn new(dc: HDC) -> Option<Self> {
        let level = unsafe { SaveDC(dc) };
        (level != 0).then(|| Self(dc, level))
    }
}

impl Drop for Saved {
    fn drop(&mut self) {
        unsafe { RestoreDC(self.0, self.1) };
    }
}

fn rect(r: Rect) -> RECT {
    RECT { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() }
}

fn clipped(r: Rect, clip: &RECT) -> Option<Rect> {
    let (x, y) = (r.x.max(clip.left), r.y.max(clip.top));
    let (w, h) = (r.right().min(clip.right) - x, r.bottom().min(clip.bottom) - y);
    (w > 0 && h > 0).then_some(Rect::new(x, y, w, h))
}

pub(super) fn replay<'a>(dc: HDC, dirty: Rect, layers: impl Iterator<Item = &'a Mark>) {
    let mut layers = layers.peekable();
    if layers.peek().is_none() {
        return;
    }
    let mut clip = rect(dirty);
    let state = Saved::new(dc);
    if state.is_none() || unsafe {
        IntersectClipRect(dc, dirty.x, dirty.y, dirty.right(), dirty.bottom()) <= NULLREGION
            || GetClipBox(dc, &mut clip) <= NULLREGION
    } {
        // Even under GDI resource pressure, do not skip a requested mask.
        for mark in layers.filter(|m| matches!(m.kind, Kind::Mosaic)) {
            if let Some(r) = clipped(mark.bounds, &rect(dirty)) {
                mask(dc, r);
            }
        }
        return;
    }
    unsafe {
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextAlign(dc, TA_LEFT | TA_TOP | TA_NOUPDATECP);
        SetPolyFillMode(dc, WINDING);
        SelectObject(dc, GetStockObject(NULL_PEN));
        SelectObject(dc, GetStockObject(DC_BRUSH));
    }
    for mark in layers {
        if let Some(visible) = clipped(mark.bounds, &clip) {
            draw(dc, mark, visible);
        }
    }
}

fn pen(dc: HDC, style: Style) -> Option<Selected> {
    let brush = LOGBRUSH { lbStyle: BS_SOLID, lbColor: style.color, lbHatch: 0 };
    let flags = (PS_GEOMETRIC | PS_SOLID | PS_ENDCAP_ROUND | PS_JOIN_ROUND) as u32;
    Selected::new(dc, unsafe { ExtCreatePen(flags, style.width as u32, &brush, 0, ptr::null()) })
}

fn draw(dc: HDC, m: &Mark, visible: Rect) {
    let (a, b, style) = (m.start, m.end, m.style);
    unsafe { SetDCBrushColor(dc, style.color) };
    match &m.kind {
        Kind::Rectangle | Kind::Ellipse => {
            let Some(_pen) = pen(dc, style) else { return };
            let r = span(a, b);
            unsafe {
                SelectObject(dc, GetStockObject(HOLLOW_BRUSH));
                if matches!(m.kind, Kind::Rectangle) {
                    Rectangle(dc, r.x, r.y, r.right(), r.bottom());
                } else {
                    Ellipse(dc, r.x, r.y, r.right(), r.bottom());
                }
                SelectObject(dc, GetStockObject(DC_BRUSH));
            }
        }
        Kind::Line => line(dc, a, b, style),
        Kind::Arrow => arrow(dc, a, b, style),
        Kind::Ink { path, highlight: false } => {
            ink(dc, path, style);
        }
        Kind::Ink { path, highlight: true } => {
            let _ = highlight(dc, path, style, visible);
        }
        Kind::Mosaic => {
            if mosaic(dc, visible, cell_size(style.width)).is_none() {
                // Never silently fall through to the unmasked image on a failed blit.
                mask(dc, visible);
            }
        }
        Kind::Number { digits, .. } => {
            let r = disc(a, style.width, digits.len());
            if !r.contains(b) {
                arrow(dc, a, b, style);
            }
            unsafe { Ellipse(dc, r.x, r.y, r.right(), r.bottom()) };
            let Some(_font) = font(dc, r.h / 2, FW_BOLD) else { return };
            let c = style.color;
            let brightness = 299 * (c & 255) + 587 * ((c >> 8) & 255) + 114 * ((c >> 16) & 255);
            unsafe {
                SetTextColor(dc, if brightness >= 150_000 { 0x151515 } else { 0xffffff });
                DrawTextW(dc, digits.as_ptr(), digits.len() as i32, &mut rect(r),
                    DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX);
            }
        }
        Kind::Text(text) => {
            let Some(_font) = font(dc, text_size(style), FW_NORMAL) else { return };
            unsafe {
                SetTextColor(dc, style.color);
                DrawTextW(dc, text.as_ptr(), text.len() as i32, &mut rect(m.bounds), TEXT_FLAGS);
            }
        }
    }
}

fn line(dc: HDC, a: Point, b: Point, style: Style) {
    let Some(_pen) = pen(dc, style) else { return };
    unsafe { Polyline(dc, [native(a), native(b)].as_ptr(), 2) };
}

fn arrow(dc: HDC, a: Point, b: Point, style: Style) {
    let head = cap(a, b, style.width);
    line(dc, a, head[2], style);
    unsafe { Polygon(dc, head.map(native).as_ptr(), 4) };
}

fn ink(dc: HDC, path: &Ink, style: Style) -> bool {
    let pts = path.points();
    let p = pts[0];
    if path.dot() {
        let d = style.width;
        let (x, y) = (p.x - d / 2, p.y - d / 2);
        return unsafe {
            if d == 1 {
                Rectangle(dc, x, y, x + 1, y + 1) != 0
            } else {
                Ellipse(dc, x, y, x + d, y + d) != 0
            }
        };
    }
    let Some(_pen) = pen(dc, style) else { return false };
    unsafe { Polyline(dc, pts.as_ptr(), pts.len() as i32) != 0 }
}

// Clip a single constant-alpha blit to the whole stroke, so loops and joins
// don't accumulate opacity. Only one source pixel, even for screen-wide ink.
fn highlight(dc: HDC, path: &Ink, style: Style, r: Rect) -> Option<()> {
    let _state = Saved::new(dc)?;
    let src = MemoryDc::new(dc)?;
    let _pixel = Selected::new(src.0, unsafe { CreateCompatibleBitmap(dc, 1, 1) })?;
    let pts = path.points();
    let dot = path.dot();
    let stroke = if dot { None } else { Some(pen(dc, style)?) };
    unsafe {
        if SetPixelV(src.0, 0, 0, style.color) == 0 || BeginPath(dc) == 0 {
            return None;
        }
        let traced = if stroke.is_some() {
            Polyline(dc, pts.as_ptr(), pts.len() as i32) != 0
        } else {
            ink(dc, path, style)
        };
        if !traced || EndPath(dc) == 0 || (!dot && WidenPath(dc) == 0)
            || SelectClipPath(dc, RGN_AND) == 0
        {
            AbortPath(dc);
            return None;
        }
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 100, AlphaFormat: 0,
        };
        AlphaBlend(dc, r.x, r.y, r.w, r.h, src.0, 0, 0, 1, 1, blend);
    }
    Some(())
}

fn mask(dc: HDC, r: Rect) {
    unsafe { FillRect(dc, &rect(r), GetStockObject(GRAY_BRUSH)) };
}

// Downsample the already-composited selection, not the HWND or desktop. A
// separate thumbnail avoids overlapping source/destination StretchBlt. Never
// sample beyond the caller's clip (the crop DC may have a shifted viewport).
fn mosaic(dc: HDC, r: Rect, cell: i32) -> Option<()> {
    let (w, h) = ((r.w / cell).max(1), (r.h / cell).max(1));
    let thumb = MemoryDc::new(dc)?;
    let _bitmap = Selected::new(thumb.0, unsafe { CreateCompatibleBitmap(dc, w, h) })?;
    unsafe {
        SetStretchBltMode(thumb.0, HALFTONE);
        SetBrushOrgEx(thumb.0, 0, 0, ptr::null_mut());
        if StretchBlt(thumb.0, 0, 0, w, h, dc, r.x, r.y, r.w, r.h, SRCCOPY) == 0 {
            return None;
        }
        SetStretchBltMode(dc, COLORONCOLOR);
        (StretchBlt(dc, r.x, r.y, r.w, r.h, thumb.0, 0, 0, w, h, SRCCOPY) != 0).then_some(())
    }
}

const TEXT_FLAGS: u32 = DT_NOPREFIX | DT_EXPANDTABS;

fn text_size(style: Style) -> i32 {
    (style.width * 3 + 14).max(16)
}

fn font(dc: HDC, size: i32, weight: u32) -> Option<Selected> {
    Selected::new(dc, unsafe {
        CreateFontW(-size, 0, 0, 0, weight as i32, 0, 0, 0, DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32, CLIP_DEFAULT_PRECIS as u32, ANTIALIASED_QUALITY as u32,
            DEFAULT_PITCH as u32, w!("Microsoft YaHei UI"))
    })
}

// Resolve explicit multiline layout only on insertion, text or size changes.
pub(super) fn measure((x, y): Point, style: Style, text: &[u16]) -> Rect {
    let fallback = Rect::new(x, y, 32768, 32768);
    let Some(dc) = MemoryDc::new(ptr::null_mut()) else { return fallback };
    let Some(_font) = font(dc.0, text_size(style), FW_NORMAL) else { return fallback };
    let mut r = rect(fallback);
    let h = unsafe {
        DrawTextW(dc.0, text.as_ptr(), text.len() as i32, &mut r, TEXT_FLAGS | DT_CALCRECT)
    };
    if h == 0 {
        fallback
    } else {
        Rect::new(x, y, (r.right - x).max(1) + 2, h + 2)
    }
}
