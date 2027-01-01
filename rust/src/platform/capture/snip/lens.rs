//! Pixel loupe. Placement and interaction adapted from LingCore/WinShun (MIT),
//! 52f9611ef1eba3f502a8642884af3e0b978981a3: Geometry.cpp::placeMagnifier,
//! CaptureSession.cpp and CaptureOverlay.qml. See WINSHUN-NOTICE.txt.

use windows_sys::Win32::{Foundation::RECT, Graphics::Gdi::*};

use super::selection::{Monitor, Point, Rect};

use super::toolbar::{ACCENT, EDGE, PANEL, raster::Raster};

// 122 × 114 at 96 DPI. Round the cell, not the bitmap, so that the
// crosshair always covers exactly one original pixel even at fractional DPI.
const CELL: i32 = 6;
const PAD: i32 = 4;
const FOOTER: i32 = 44;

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
    let cell = m.px(CELL);
    let w = (19 * cell + 2 * m.px(PAD)).min(work.w);
    let h = (11 * cell + m.px(PAD) + m.px(FOOTER)).min(work.h);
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

pub(super) fn paint(dc: HDC, source: HDC, desktop: Rect, m: Monitor, at: Point, color: u32) -> bool {
    let panel = bounds(m, at);
    let pad = m.px(PAD);
    let cell = m.px(CELL);
    let view = Rect::new(panel.x + pad, panel.y + pad, panel.w - 2 * pad, panel.h - pad - m.px(FOOTER));
    if view.w < cell || view.h < cell || !Rect::new(0, 0, desktop.w, desktop.h).contains(at) {
        return true;
    }
    let target = Rect::new(view.x + (view.w - cell) / 2, view.y + (view.h - cell) / 2, cell, cell);
    let (src, dst) = sample(desktop, at, target, view);
    let saved = unsafe { SaveDC(dc) };
    if saved == 0 {
        return false;
    }
    unsafe {
        // Preserve the caller's dirty region; even a narrow work area must
        // not allow labels outside the rectangle used for invalidation.
        let clip = IntersectClipRect(dc, panel.x, panel.y, panel.right(), panel.bottom());
        if clip <= NULLREGION {
            RestoreDC(dc, saved);
            return clip == NULLREGION;
        }
        SelectObject(dc, GetStockObject(DC_BRUSH));
        SetBkMode(dc, TRANSPARENT as i32);
    }
    let mut raster = Raster::new(dc);
    let scale = m.dpi as f32 / 96.0;
    raster.paint(panel, |tile| tile.rounded(panel, 6.0 * scale, PANEL, EDGE));
    unsafe {
        SetStretchBltMode(dc, COLORONCOLOR);
        StretchBlt(dc, dst.x, dst.y, dst.w, dst.h, source, src.x, src.y, src.w, src.h, SRCCOPY);
    }
    aim(dc, view, target, color, m.px(1));

    let x = view.x;
    let y = view.bottom() + pad;
    let row = m.px(18);
    let right = view.right();
    let side = m.px(10);
    let swatch = Rect::new(x, y + (row - side) / 2, side, side);
    raster.paint(swatch, |tile| tile.rounded(swatch, 2.0 * scale, color, EDGE));
    let value = swatch.right() + m.px(2);
    // #DDDDDD is substantially wider than #FFFFFF in YaHei. On unusual
    // fractional scales shorten the hint before clipping a color digit.
    let hint = right.min((right - m.px(36)).max(value + m.px(66)));
    label(dc, Rect::new(value, y, hint - value, row), &hex(color), 0xffffff, DT_LEFT);
    let copy = if right - hint >= m.px(36) { "C 复制" } else { "C" };
    label(dc, Rect::new(hint, y, right - hint, row), copy, ACCENT, DT_RIGHT);
    let position = format!("{}, {}", desktop.x + at.0, desktop.y + at.1);
    label(dc, Rect::new(x, y + row, right - x, row), &position, 0xd5c3b6, DT_LEFT);
    let painted = raster.finish();
    unsafe { RestoreDC(dc, saved) };
    painted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_lens_keeps_the_center_pixel_at_every_scale() {
        let work = Rect::new(0, 0, 1920, 1080);
        for dpi in [96, 120, 144, 168, 192, 240, 288, 384] {
            let m = Monitor { work, dpi };
            let b = bounds(m, (300, 100));
            if dpi == 96 { assert_eq!((b.w, b.h), (122, 114)); }
            let cell = m.px(CELL);
            assert_eq!(b.w - 2 * m.px(PAD), 19 * cell);
            assert_eq!(b.h - m.px(PAD) - m.px(FOOTER), 11 * cell);
            assert!(b.w >= m.px(118) && b.w <= m.px(130));
            assert!(b.h >= m.px(110) && b.h <= m.px(119));
        }
    }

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
        let view = Rect::new(40, 30, 19 * CELL, 11 * CELL);
        let target = Rect::new(40 + 9 * CELL, 30 + 5 * CELL, CELL, CELL);
        for at in [(0, 0), (3839, 0), (0, 1799), (3839, 1799), (3, 1200), (1900, 900)] {
            let (s, d) = sample(desktop, at, target, view);
            assert!(s.contains(at) && s.x >= 0 && s.y >= 0);
            assert!(s.right() <= desktop.w && s.bottom() <= desktop.h);
            assert_eq!((d.w, d.h), (s.w * CELL, s.h * CELL));
            assert_eq!(d.x + (at.0 - s.x) * CELL, target.x);
            assert_eq!(d.y + (at.1 - s.y) * CELL, target.y);
        }
        assert_eq!(sample(desktop, (1900, 900), target, view).1, view);
    }

    #[test]
    fn colorref_to_css() {
        assert_eq!(hex(0xc5a401), "#01A4C5");
    }
}
