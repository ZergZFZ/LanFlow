//! Opaque 1:1 DIBs. Evaluate coverage at physical pixel centers against the
//! panel color, never against a previous frame or the edge of the dirty clip.
use super::{ACCENT, COLORS, Command, DARK, INK, MUTED, PANEL, Rect, STEPS};
use windows_sys::Win32::Graphics::Gdi::*;

// Smooth the one-pixel fringe of a signed distance field. Colors stay in
// COLORREF order until the final store into the top-down BGRX bitmap.
fn cover(base: u32, ink: u32, distance: f32) -> u32 {
    if distance <= -0.5 { return ink; }
    if distance >= 0.5 { return base; }
    let a = ((0.5 - distance) * 256.0).round() as u32;
    let blend = |mask: u32| (((base & mask) * (256 - a) + (ink & mask) * a) >> 8) & mask;
    blend(0xff00ff) | blend(0xff00)
}

fn raster(dc: HDC, r: Rect, sample: impl Fn(f32, f32) -> u32) {
    if unsafe { RectVisible(dc, &r.native()) } == 0 { return; }
    let mut pixels = Vec::with_capacity((r.w * r.h) as usize);
    for y in 0..r.h {
        for x in 0..r.w {
            let color = sample(x as f32 + 0.5, (y as f32 + 0.5) - r.h as f32 * 0.5);
            pixels.push(color.swap_bytes() >> 8);
        }
    }
    unsafe {
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = r.w;
        info.bmiHeader.biHeight = -r.h;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;
        StretchDIBits(dc, r.x, r.y, r.w, r.h, 0, 0, r.w, r.h,
            pixels.as_ptr().cast(), &info, DIB_RGB_COLORS, SRCCOPY);
    }
}

// Distance to a round-ended line at 45 degrees, starting at the check's elbow.
fn arm(x: f32, y: f32, length: f32) -> f32 {
    let t = ((x - y) * 0.5).clamp(0.0, length);
    ((x - t).powi(2) + (y + t).powi(2)).sqrt()
}

pub(super) fn swatch(dc: HDC, r: Rect, color: u32, active: bool, hot: bool, down: bool) {
    let s = r.h as f32 / 32.0;
    let radius = 9.0 * s;
    let check = if color == COLORS[5] { INK } else { DARK };
    raster(dc, r, |x, y| {
        let x = x - r.w as f32 * 0.5;
        let d = (x * x + y * y).sqrt();
        let mut bg = PANEL;
        if active || hot {
            let edge = if down { ACCENT } else if active { INK } else { MUTED };
            let thickness = (if down { 2.5 } else if active { 2.0 } else { 1.0 }) * s;
            bg = cover(bg, edge, (d - 12.0 * s).abs() - thickness * 0.5);
        }
        // Black needs a keyline to stay visible against the graphite toolbar.
        if color == COLORS[5] { bg = cover(bg, MUTED, d - radius - s); }
        let fill = cover(bg, color, d - radius);
        if !active { return fill; }
        let (x, y) = (x + 1.35 * s, y - 2.7 * s);
        let tick = arm(-x, y, 2.9 * s).min(arm(x, y, 5.8 * s));
        cover(fill, check, tick - 1.05 * s)
    });
}

pub(super) fn slider(dc: HDC, first: Rect, width: i32, hover: Option<Command>, dragging: bool) {
    let s = first.h as f32 / 32.0;
    let step = first.w as f32;
    let center = |n: i32| (n as f32 - 0.5) * step;
    let (left, right, thumb) = (center(1), center(STEPS), center(width));
    let hot = match hover { Some(Command::Width(n)) => Some(n), _ => None };
    let radius = (8.0 * s).min(step * 0.5);
    raster(dc, Rect::new(first.x, first.y, STEPS * first.w, first.h), |x, y| {
        // One tapered stroke with round ends, aligned to the actual hit cells.
        let nearest = x.clamp(left, right);
        let t = (nearest - left) / (right - left);
        let half = (1.0 + t * 3.25) * s;
        let distance = ((x - nearest).powi(2) + y * y).sqrt();
        let track = if x < thumb { ACCENT } else { MUTED };
        let mut ink = cover(PANEL, track, distance - half);
        if !dragging && let Some(n) = hot && n != width {
            let d = ((x - center(n)).powi(2) + y * y).sqrt();
            ink = cover(ink, INK, d - 4.5 * s);
        }
        let d = ((x - thumb).powi(2) + y * y).sqrt();
        ink = cover(ink, PANEL, d - radius - s);
        ink = cover(ink, INK, d - radius);
        let center = if dragging { DARK } else { ACCENT };
        cover(ink, center, d - radius * if dragging { 0.5 } else { 0.64 })
    });
}

#[test]
fn coverage_preserves_each_colorref_channel_at_the_edge() {
    for color in COLORS {
        assert_eq!(cover(PANEL, color, -0.5), color);
        assert_eq!(cover(PANEL, color, 0.5), PANEL);
        let expected: [u8; 4] = std::array::from_fn(|i| {
            let a = PANEL.to_le_bytes()[i] as u16;
            let b = color.to_le_bytes()[i] as u16;
            ((a + b) / 2) as u8
        });
        assert_eq!(cover(PANEL, color, 0.0).to_le_bytes(), expected);
    }
}
