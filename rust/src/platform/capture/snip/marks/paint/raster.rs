//! Blend original-resolution annotation coverage on the caller's clipped DC.

use std::{ptr, slice};

use windows_sys::Win32::Graphics::Gdi::*;

use super::coverage::Ellipse;
use super::{MemoryDc, Rect, Saved, Selected, rect};

const TILE_WIDTH: i32 = 256;
const TILE_HEIGHT: i32 = 32;
type Pixel = [u8; 4];

struct Dib {
    // Drop in declaration order: restore and delete the bitmap before its DC.
    _bitmap: Selected,
    dc: MemoryDc,
    bits: *mut Pixel,
}

impl Dib {
    fn new(target: HDC) -> Option<Self> {
        let dc = MemoryDc::new(target)?;
        let mut info: BITMAPINFO = unsafe { std::mem::zeroed() };
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = TILE_WIDTH;
        info.bmiHeader.biHeight = -TILE_HEIGHT;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;
        let mut bits = ptr::null_mut();
        let bitmap = unsafe {
            CreateDIBSection(dc.0, &info, DIB_RGB_COLORS, &mut bits, ptr::null_mut(), 0)
        };
        let _bitmap = Selected::new(dc.0, bitmap)?;
        if bits.is_null() {
            return None;
        }
        Some(Self { _bitmap, dc, bits: bits.cast() })
    }

    fn draw(
        &mut self, target: HDC, tile: Rect, color: u32,
        mut shade: impl FnMut(i32, i32, &mut [f64]),
    ) -> bool {
        let stride = TILE_WIDTH as usize;
        let pixels = unsafe { slice::from_raw_parts_mut(self.bits, stride * tile.h as usize) };
        let [r, g, b, _] = color.to_le_bytes();
        for (y, row) in (tile.y..tile.bottom()).zip(pixels.chunks_exact_mut(stride)) {
            let mut area = [0.0; TILE_WIDTH as usize];
            let area = &mut area[..tile.w as usize];
            shade(tile.x, y, area);
            for (pixel, coverage) in row.iter_mut().zip(area) {
                let alpha = (coverage.clamp(0.0, 1.0) * 255.0).round() as u8;
                *pixel = premultiply([b, g, r], alpha);
            }
        }
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            AlphaBlend(target, tile.x, tile.y, tile.w, tile.h, self.dc.0, 0, 0, tile.w, tile.h, blend) != 0
        }
    }
}

fn premultiply([b, g, r]: [u8; 3], alpha: u8) -> Pixel {
    let channel = |v| ((u16::from(v) * u16::from(alpha) + 127) / 255) as u8;
    [channel(b), channel(g), channel(r), alpha]
}

pub(super) struct Raster {
    target: HDC,
    scratch: Option<Dib>,
    failed: bool,
    pending: bool,
}

impl Raster {
    pub(super) fn new(target: HDC) -> Self {
        Self { target, scratch: None, failed: false, pending: false }
    }

    pub(super) fn ellipse(
        &mut self,
        bounds: Rect,
        dirty: Rect,
        color: u32,
        width: Option<i32>,
        fallback: impl Fn(),
    ) {
        let Some(shape) = Ellipse::new(bounds, width) else {
            fallback();
            return;
        };
        let Some(visible) = dirty.intersect(shape.bounds()) else { return };
        let tiles = (visible.y..visible.bottom()).step_by(TILE_HEIGHT as usize).flat_map(|y| {
            let bottom = (y + TILE_HEIGHT).min(visible.bottom());
            shape.runs(y, bottom).into_iter().flat_map(move |(left, right)| {
                let right = right.min(visible.right());
                (left.max(visible.x)..right).step_by(TILE_WIDTH as usize).map(move |x| {
                    (Rect::new(x, y, TILE_WIDTH.min(right - x), bottom - y), Some(()))
                })
            })
        });
        self.paint(tiles, color, |_, x, y, area| shape.row(x, y, area), fallback);
    }

    pub(super) fn paint<T>(
        &mut self,
        tiles: impl IntoIterator<Item = (Rect, Option<T>)>,
        color: u32,
        mut shade: impl FnMut(&T, i32, i32, &mut [f64]),
        fallback: impl Fn(),
    ) {
        if self.failed {
            fallback();
            return;
        }
        let mut tiles = tiles.into_iter().peekable();
        if tiles.peek().is_none() { return; }
        if self.scratch.is_none() {
            self.scratch = Dib::new(self.target);
            if self.scratch.is_none() {
                self.failed = true;
                fallback();
                return;
            }
        }
        let target = self.target;
        let native_tile = |tile: Rect| {
            if let Some(_state) = Saved::new(target) {
                if unsafe {
                    IntersectClipRect(target, tile.x, tile.y, tile.right(), tile.bottom())
                } > NULLREGION {
                    fallback();
                }
            }
        };
        let mut submitted = false;
        for (tile, data) in tiles {
            if unsafe { RectVisible(self.target, &rect(tile)) } == 0 {
                continue;
            }
            let Some(data) = data else {
                // Dense stroke cells consistently use their native geometry.
                native_tile(tile);
                submitted = true;
                continue;
            };
            if self.blend(tile, color, |x, y, area| shade(&data, x, y, area)) {
                submitted = true;
            } else if !submitted {
                fallback();
                return;
            } else {
                // Once any tile succeeded, limit fallback to the remaining
                // disjoint tiles so it never overpaints them.
                native_tile(tile);
            }
        }
    }

    pub(super) fn can_raster(&self) -> bool {
        !self.failed
    }

    fn blend(&mut self, tile: Rect, color: u32, shade: impl FnMut(i32, i32, &mut [f64])) -> bool {
        if self.failed {
            return false;
        }
        // GDI may still be reading from our reusable DIB. A late flush error
        // is not permission to retry that already-submitted destination tile.
        if self.pending && unsafe { GdiFlush() } == 0 {
            self.failed = true;
            self.pending = false;
            return false;
        }
        self.pending = self.scratch.as_mut().unwrap().draw(self.target, tile, color, shade);
        self.failed = !self.pending;
        self.pending
    }
}

impl Drop for Raster {
    fn drop(&mut self) {
        if self.pending {
            unsafe { GdiFlush() };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bgra_coverage_preserves_transparency_and_exact_solid_color() {
        assert_eq!(premultiply([23, 91, 255], 0), [0; 4]);
        assert_eq!(premultiply([23, 91, 255], 255), [23, 91, 255, 255]);
        assert_eq!(premultiply([23, 91, 255], 128), [12, 46, 128, 128]);
    }
}
