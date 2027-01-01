//! Paint only UI silhouettes. Like the palette renderer, evaluate coverage in
//! physical pixels and present a top-down DIB 1:1. Unlike the opaque palette,
//! premultiplied edges can reveal the untouched overlay underneath them.

use std::{mem, ptr, slice};

use windows_sys::Win32::{Foundation::RECT, Graphics::Gdi::*};

use super::Rect;

type Pixel = [u8; 4];

pub(super) fn coverage(distance: f32) -> f32 {
    (0.5 - distance).clamp(0.0, 1.0)
}

fn colorref(color: u32) -> [u8; 3] {
    let [r, g, b, _] = color.to_le_bytes();
    [b, g, r]
}

pub(super) fn ink(color: u32, alpha: f32) -> Pixel {
    let [b, g, r] = colorref(color);
    let byte = |v| (v as f32 * alpha).round() as u8;
    [byte(b), byte(g), byte(r), byte(255)]
}

fn over(base: &mut Pixel, source: Pixel) {
    match source[3] {
        0 => {}
        255 => *base = source,
        alpha => {
            let rest = 255 - u16::from(alpha);
            for (dst, src) in base.iter_mut().zip(source) {
                *dst = src + ((u16::from(*dst) * rest + 127) / 255) as u8;
            }
        }
    }
}

// `outer` and `inner` are nested coverages, not two independent alpha layers.
// Combining their areas before blending avoids a dark seam along the keyline.
fn edged(distance: f32, width: f32, fill: u32, border: u32) -> Pixel {
    let outer = coverage(distance);
    if outer == 0.0 || width == 0.0 || fill == border {
        return ink(fill, outer);
    }
    let inner = coverage(distance + width);
    if inner == outer {
        return ink(fill, outer);
    }
    if inner == 0.0 {
        return ink(border, outer);
    }
    let [b, g, r] = colorref(fill);
    let [eb, eg, er] = colorref(border);
    let byte = |fill: u8, edge: u8| {
        (f32::from(fill) * inner + f32::from(edge) * (outer - inner)).round() as u8
    };
    [byte(b, eb), byte(g, eg), byte(r, er), (255.0 * outer).round() as u8]
}

fn rounded_distance(x: f32, y: f32, w: f32, h: f32, radius: f32) -> f32 {
    let dx = (x - w * 0.5).abs() - (w * 0.5 - radius);
    let dy = (y - h * 0.5).abs() - (h * 0.5 - radius);
    if dx > 0.0 && dy > 0.0 {
        (dx * dx + dy * dy).sqrt() - radius
    } else {
        dx.max(dy) - radius
    }
}

pub(in super::super) struct Tile<'a> {
    bounds: Rect,
    stride: usize,
    pixels: &'a mut [Pixel],
}

impl Tile<'_> {
    pub(super) fn visible(&self, rect: Rect) -> bool {
        self.bounds.intersect(rect).is_some()
    }

    pub(super) fn shade(&mut self, rect: Rect, mut sample: impl FnMut(f32, f32) -> Pixel) {
        let Some(area) = self.bounds.intersect(rect) else { return };
        for y in area.y..area.bottom() {
            let i = (y - self.bounds.y) as usize * self.stride + (area.x - self.bounds.x) as usize;
            let row = &mut self.pixels[i..i + area.w as usize];
            let sy = (y - rect.y) as f32 + 0.5;
            for (x, pixel) in (area.x..area.right()).zip(row) {
                over(pixel, sample((x - rect.x) as f32 + 0.5, sy));
            }
        }
    }

    pub(super) fn fill(&mut self, rect: Rect, color: u32) {
        let pixel = ink(color, 1.0);
        self.shade(rect, |_, _| pixel);
    }

    pub(in super::super) fn rounded(&mut self, r: Rect, radius: f32, fill: u32, border: u32) {
        if r.w <= 0 || r.h <= 0 { return; }
        let (w, h) = (r.w as f32, r.h as f32);
        let radius = radius.min(w.min(h) * 0.5);
        self.shade(r, |x, y| edged(rounded_distance(x, y, w, h, radius), 1.0, fill, border));
    }
}

struct Dib {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    pixels: *mut Pixel,
    size: (i32, i32),
}

impl Dib {
    fn new(target: HDC, w: i32, h: i32) -> Option<Self> {
        unsafe {
            let dc = CreateCompatibleDC(target);
            if dc.is_null() { return None; }
            let mut info: BITMAPINFO = mem::zeroed();
            info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = w;
            info.bmiHeader.biHeight = -h;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            info.bmiHeader.biCompression = BI_RGB;
            let mut bits = ptr::null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, ptr::null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                if !bitmap.is_null() { DeleteObject(bitmap); }
                DeleteDC(dc);
                return None;
            }
            let previous = SelectObject(dc, bitmap);
            if previous.is_null() {
                DeleteObject(bitmap);
                DeleteDC(dc);
                return None;
            }
            Some(Self { dc, bitmap, previous, pixels: bits.cast(), size: (w, h) })
        }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

/// Scratch storage scoped to the current paint and its unchanged GDI clip.
/// Each tile samples the original geometry, even if only a corner is dirty.
pub(in super::super) struct Raster {
    dc: HDC,
    clip: Rect,
    complex: bool,
    scratch: Option<Dib>,
    ok: bool,
}

impl Raster {
    pub(in super::super) fn new(dc: HDC) -> Self {
        let mut r: RECT = unsafe { mem::zeroed() };
        let kind = unsafe { GetClipBox(dc, &mut r) };
        Self {
            dc,
            clip: if kind > NULLREGION {
                Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
            } else {
                Rect::new(0, 0, 0, 0)
            },
            complex: kind == COMPLEXREGION,
            scratch: None,
            ok: kind != 0,
        }
    }

    // Callers restore their GDI state before forwarding this status to
    // Overlay::paint, which aborts capture rather than hiding active UI.
    pub(in super::super) fn finish(self) -> bool {
        let flushed = self.scratch.is_none() || unsafe { GdiFlush() } != 0;
        self.ok && flushed
    }

    pub(super) fn visible(&self, rect: Rect) -> bool {
        self.clip.intersect(rect).is_some()
            && (!self.complex || unsafe { RectVisible(self.dc, &rect.native()) } != 0)
    }

    pub(in super::super) fn paint(&mut self, rect: Rect, draw: impl FnOnce(&mut Tile<'_>)) {
        if !self.ok { return; }
        let Some(bounds) = self.clip.intersect(rect) else { return };
        if self.complex && unsafe { RectVisible(self.dc, &bounds.native()) } == 0 { return; }
        let (w, h) = (bounds.w, bounds.h);
        let size = self.scratch.as_ref().map_or((0, 0), |dib| dib.size);
        // Finish the previous read before reusing or replacing its DIB.
        if self.scratch.is_some() && unsafe { GdiFlush() } == 0 {
            self.ok = false;
            return;
        }
        if w > size.0 || h > size.1 {
            self.scratch = Dib::new(self.dc, w.max(size.0), h.max(size.1));
        }
        let Some(dib) = &mut self.scratch else {
            self.ok = false;
            return;
        };
        let stride = dib.size.0 as usize;
        let pixels = unsafe { slice::from_raw_parts_mut(dib.pixels, stride * h as usize) };
        for row in pixels.chunks_exact_mut(stride) { row[..w as usize].fill([0; 4]); }
        draw(&mut Tile { bounds, stride, pixels });
        self.ok = unsafe {
            AlphaBlend(self.dc, bounds.x, bounds.y, w, h, dib.dc, 0, 0, w, h, BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            }) != 0
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::capture::snip::toolbar::{
        Appearance, COLORS, Command, EDGE, Marks, Monitor, PANEL, Style, Tool, Toolbar,
    };

    #[test]
    fn rounded_coverage_is_premultiplied_and_stays_inside_its_tile() {
        let bounds = Rect::new(10, 20, 12, 10);
        let mut pixels = [[0; 4]; 120];
        let mut tile = Tile { bounds, stride: 12, pixels: &mut pixels };
        tile.rounded(Rect::new(11, 21, 10, 8), 4.0, 0x602810, 0x30aaf0);
        for (i, [b, g, r, a]) in pixels.into_iter().enumerate() {
            assert_eq!(a, pixels[i / 12 * 12 + 11 - i % 12][3]);
            assert!(b <= a && g <= a && r <= a);
            if i / 12 == 0 || i / 12 == 9 || i % 12 == 0 || i % 12 == 11 {
                assert_eq!(a, 0);
            }
        }
        assert!(pixels.iter().any(|p| (1..255).contains(&p[3])));
        assert_eq!(pixels[4 * 12 + 5], [0x60, 0x28, 0x10, 255]);
        assert_eq!(edged(-1.0, 1.0, 0x102030, 0), [8, 16, 24, 255]);
    }

    /// Production toolbar painter with the same clip and fresh underlay as
    /// frame repaint, without any HWND, screen read, export, or clipboard I/O.
    #[test]
    fn toolbar_render_matches_partial_repaint() {
        const BACK: u32 = 0x345acc;
        const BAND: u32 = 0xe4c685;
        let work = Rect::new(0, 0, 960, 540);
        let band = Rect::new(380, 0, 190, work.h);
        let tool = Tool::Arrow;
        let style = Style { color: COLORS[3], width: 5 };
        let mut marks = Marks::default();
        marks.begin(Tool::Rectangle, style, (10, 10));
        marks.update((30, 40), false);
        marks.finish(); // Undo enabled; Redo disabled.
        let pixel = |dib: &Dib, x: i32, y: i32| -> [u8; 3] {
            let [b, g, r, _] = unsafe { *dib.pixels.add((y * work.w + x) as usize) };
            [b, g, r]
        };
        let repaint = |a: &Dib, bar: &Toolbar, clip: Rect, hover, pressed| unsafe {
            let saved = SaveDC(a.dc);
            assert_ne!(saved, 0);
            assert!(IntersectClipRect(a.dc, clip.x, clip.y, clip.right(), clip.bottom()) > NULLREGION);
            for (r, color) in [(clip, BACK), (band, BAND)] {
                SetDCBrushColor(a.dc, color);
                assert_ne!(FillRect(a.dc, &r.native(), GetStockObject(DC_BRUSH)), 0);
            }
            let appearance = Appearance { tool, preset: style, focused_text: None };
            assert!(bar.paint(a.dc, appearance, hover, pressed, &marks));
            assert_ne!(RestoreDC(a.dc, saved), 0);
        };

        let full = Dib::new(ptr::null_mut(), work.w, work.h).unwrap();
        let dirty = Dib::new(ptr::null_mut(), work.w, work.h).unwrap();
        for dpi in [96, 120, 168, 192] {
            let bar = Toolbar::new(Monitor { work, dpi }, Rect::new(100, 80, 740, 200), tool);
            let hover = Some(Command::Undo);
            repaint(&full, &bar, work, hover, None);
            repaint(&dirty, &bar, work, Some(Command::Tool(tool)), Some(Command::Tool(tool)));
            let b = bar.bounds();
            // No new invalidation outside the original toolbar bounds. Split
            // through both panels and the tooltip, not just along their edges.
            for y in [b.y, b.y + b.h / 2] {
                let bottom = if y == b.y { b.y + b.h / 2 } else { b.bottom() };
                for x in [b.x, b.x + b.w / 3] {
                    let right = if x == b.x { b.x + b.w / 3 } else { b.right() };
                    repaint(&dirty, &bar, Rect::new(x, y, right - x, bottom - y), hover, None);
                }
            }
            assert_ne!(unsafe { GdiFlush() }, 0);
            for y in 0..work.h {
                for x in 0..work.w {
                    assert_eq!(pixel(&full, x, y), pixel(&dirty, x, y), "{dpi} DPI at {x},{y}");
                }
            }
            let p = bar.panel;
            let base = |x: i32| colorref(if (band.x..band.right()).contains(&x) { BAND } else { BACK });
            assert_eq!(pixel(&full, p.x, p.y), base(p.x));
            assert_eq!(pixel(&full, p.right() - 1, p.y), base(p.right() - 1));
            assert!((p.x..p.x + bar.px(9)).any(|x| {
                let sample = pixel(&full, x, p.y);
                sample != base(x) && sample != colorref(EDGE) && sample != colorref(PANEL)
            }));
        }
    }
}
