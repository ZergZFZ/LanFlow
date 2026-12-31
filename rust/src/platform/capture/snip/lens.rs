//! Pixel loupe. Placement and interaction adapted from LingCore/WinShun (MIT),
//! 52f9611ef1eba3f502a8642884af3e0b978981a3: Geometry.cpp::placeMagnifier,
//! CaptureSession.cpp and CaptureOverlay.qml. See WINSHUN-NOTICE.txt.

use windows_sys::Win32::{Foundation::RECT, Graphics::Gdi::*};

use super::selection::{Monitor, Point, Rect};

// COLORREF: 0x00BBGGRR.
const PANEL: u32 = 0x28211b;
const EDGE: u32 = 0x645548;
const ACCENT: u32 = 0xf6da56;

pub(super) fn hex(color: u32) -> String {
    let [r, g, b, _] = color.to_le_bytes();
    format!("#{r:02X}{g:02X}{b:02X}")
}

pub(super) fn bounds(m: Monitor, at: Point) -> Rect {
    let work = m.work;
    let gap = m.px(20);
    let place = |cursor: i32, size: i32, start: i32, end: i32| {
        let after = cursor + 1 + gap;
        let before = cursor - gap - size;
        (if after + size <= end { after } else { before }).clamp(start, end - size)
    };
    // Scale one pixel first, not the entire preview: every cell stays integral.
    let cell = m.px(10);
    let w = (17 * cell + 2 * m.px(6)).min(work.w);
    let h = (11 * cell + m.px(6) + m.px(54)).min(work.h);
    Rect::new(
        place(at.0, w, work.x, work.right()),
        place(at.1, h, work.y, work.bottom()),
        w,
        h,
    )
}

// Keep the requested pixel at the same location even at the desktop edges.
// Clip in source pixels and leave missing cells blank rather than stretching
// the remaining ones. The DIB starts at (0, 0), not (desktop.x, desktop.y).
fn sample(desktop: Rect, at: Point, target: Rect, view: Rect) -> (Rect, Rect) {
    let cell = target.w;
    let rx = (target.x - view.x) / cell;
    let ry = (target.y - view.y) / cell;
    let x = (at.0 - rx).max(0);
    let y = (at.1 - ry).max(0);
    let w = (at.0 + rx + 1).min(desktop.w) - x;
    let h = (at.1 + ry + 1).min(desktop.h) - y;
    let source = Rect::new(x, y, w, h);
    let dest = Rect::new(
        target.x - (at.0 - x) * cell,
        target.y - (at.1 - y) * cell,
        w * cell,
        h * cell,
    );
    (source, dest)
}

fn rounded(dc: HDC, r: Rect, color: u32, diameter: i32) {
    unsafe {
        SetDCPenColor(dc, EDGE);
        SetDCBrushColor(dc, color);
        RoundRect(dc, r.x, r.y, r.right(), r.bottom(), diameter, diameter);
    }
}

fn label(dc: HDC, r: Rect, text: &str, color: u32, align: u32) {
    if r.w <= 0 {
        return;
    }
    let mut area = RECT { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() };
    // All three labels fit even with two signed i32 coordinates.
    let mut wide = [0u16; 32];
    let mut len = 0;
    for (slot, ch) in wide.iter_mut().zip(text.encode_utf16()) {
        *slot = ch;
        len += 1;
    }
    unsafe {
        SetTextColor(dc, color);
        DrawTextW(
            dc, wide.as_ptr(), len, &mut area,
            DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | align,
        );
    }
}

fn aim(dc: HDC, view: Rect, target: Rect, color: u32, line: i32) {
    let (x, y, cell) = (target.x, target.y, target.w);
    // Dark keyline for light backgrounds; repaint the unmodified pixel last.
    unsafe {
        for (extra, ink) in [(line, 0x120d09), (0, ACCENT)] {
            let width = line + 2 * extra;
            let offset = (cell - width) / 2;
            SetDCBrushColor(dc, ink);
            PatBlt(dc, view.x, y + offset, view.w, width, PATCOPY);
            PatBlt(dc, x + offset, view.y, width, view.h, PATCOPY);
            let pad = line + extra;
            let side = cell + 2 * pad;
            PatBlt(dc, x - pad, y - pad, side, side, PATCOPY);
        }
        SetDCBrushColor(dc, color);
        PatBlt(dc, x, y, cell, cell, PATCOPY);
    }
}

pub(super) fn paint(dc: HDC, source: HDC, desktop: Rect, m: Monitor, at: Point, color: u32) {
    let panel = bounds(m, at);
    let pad = m.px(6);
    let cell = m.px(10);
    let view = Rect::new(panel.x + pad, panel.y + pad, panel.w - 2 * pad, panel.h - pad - m.px(54));
    if view.w < cell || view.h < cell || !Rect::new(0, 0, desktop.w, desktop.h).contains(at) {
        return;
    }
    let target = Rect::new(view.x + (view.w - cell) / 2, view.y + (view.h - cell) / 2, cell, cell);
    let (src, dst) = sample(desktop, at, target, view);
    let saved = unsafe { SaveDC(dc) };
    if saved == 0 {
        return;
    }
    unsafe {
        // Preserve the caller's dirty region; even a narrow work area must
        // not allow labels outside the rectangle used for invalidation.
        if IntersectClipRect(dc, panel.x, panel.y, panel.right(), panel.bottom()) <= NULLREGION {
            RestoreDC(dc, saved);
            return;
        }
        SelectObject(dc, GetStockObject(DC_PEN));
        SelectObject(dc, GetStockObject(DC_BRUSH));
        SetBkMode(dc, TRANSPARENT as i32);
        rounded(dc, panel, PANEL, m.px(18));
        SetStretchBltMode(dc, COLORONCOLOR);
        StretchBlt(dc, dst.x, dst.y, dst.w, dst.h, source, src.x, src.y, src.w, src.h, SRCCOPY);
    }
    aim(dc, view, target, color, m.px(1));

    let x = panel.x + m.px(10);
    let y = view.bottom() + m.px(5);
    let row = m.px(22);
    let right = panel.right() - m.px(10);
    let side = m.px(14);
    let swatch = Rect::new(x, y + (row - side) / 2, side, side);
    rounded(dc, swatch, color, m.px(6));
    let value = swatch.right() + m.px(6);
    let hint = (right - m.px(64)).max(value + m.px(68));
    label(dc, Rect::new(value, y, hint - value, row), &hex(color), 0xffffff, DT_LEFT);
    label(dc, Rect::new(hint, y, right - hint, row), "按 C 复制", ACCENT, DT_RIGHT);
    let position = format!("位置  {}, {}", desktop.x + at.0, desktop.y + at.1);
    label(dc, Rect::new(x, y + row, right - x, row), &position, 0xd5c3b6, DT_LEFT);
    unsafe { RestoreDC(dc, saved) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flips_each_axis_on_the_active_monitor() {
        let work = Rect::new(1920, 48, 1280, 976);
        for dpi in [96, 120, 144, 192] {
            let m = Monitor { work, dpi };
            for x in [work.x, work.right() - 1] {
                for y in [work.y, work.bottom() - 1] {
                    let b = bounds(m, (x, y));
                    assert!(work.contains((b.x, b.y)));
                    assert!(b.right() <= work.right() && b.bottom() <= work.bottom());
                    assert!(b.x == x + 1 + m.px(20) || b.right() == x - m.px(20));
                    assert!(b.y == y + 1 + m.px(20) || b.bottom() == y - m.px(20));
                }
            }
        }
    }

    #[test]
    fn small_work_area_and_cursor_over_taskbar() {
        let work = Rect::new(1200, 60, 160, 144);
        assert_eq!(bounds(Monitor { work, dpi: 144 }, (1270, 20)), work);
    }

    #[test]
    fn cropping_never_shifts_the_sample_or_uses_the_signed_screen_origin() {
        let desktop = Rect::new(-1920, -720, 3840, 1800);
        let view = Rect::new(40, 30, 170, 110);
        let target = Rect::new(120, 80, 10, 10);
        for at in [(0, 0), (3839, 0), (0, 1799), (3839, 1799), (3, 1200), (1900, 900)] {
            let (s, d) = sample(desktop, at, target, view);
            assert!(s.contains(at) && s.x >= 0 && s.y >= 0);
            assert!(s.right() <= desktop.w && s.bottom() <= desktop.h);
            assert_eq!((d.w, d.h), (s.w * 10, s.h * 10));
            assert_eq!(d.x + (at.0 - s.x) * 10, target.x);
            assert_eq!(d.y + (at.1 - s.y) * 10, target.y);
        }
        assert_eq!(sample(desktop, (1900, 900), target, view).1, view);
    }

    #[test]
    fn colorref_to_css() {
        assert_eq!(hex(0xc5a401), "#01A4C5");
    }
}
