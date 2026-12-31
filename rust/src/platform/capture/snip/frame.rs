//! Only the pristine top-down DIB supplies crop pixels. The dimmed copy and
//! all controls are presentation-only, never sampled from the overlay HWND.

use std::{io, mem::zeroed, ptr, slice};

use image::RgbaImage;
use windows_sys::{
    Win32::{Foundation::RECT, Graphics::Gdi::*},
    core::w,
};

use super::{Action, Overlay, Rect, Shot, buttons};

struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
}

impl Surface {
    fn new(screen: HDC, bitmap: HBITMAP) -> Result<Self, String> {
        if bitmap.is_null() {
            return Err(format!("无法创建截图位图：{}", io::Error::last_os_error()));
        }
        let mut surface = Self {
            dc: unsafe { CreateCompatibleDC(screen) },
            bitmap,
            previous: ptr::null_mut(),
        };
        if !surface.dc.is_null() {
            surface.previous = unsafe { SelectObject(surface.dc, bitmap) };
        }
        if surface.previous.is_null() {
            return Err(format!("无法创建截图画布：{}", io::Error::last_os_error()));
        }
        Ok(surface)
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            if !self.previous.is_null() {
                SelectObject(self.dc, self.previous);
            }
            if !self.dc.is_null() {
                DeleteDC(self.dc);
            }
            DeleteObject(self.bitmap);
        }
    }
}

pub(super) struct Frame {
    pub desktop: Rect,
    original: Surface,
    shaded: Surface,
    bits: *const u8,
    len: usize,
}

impl Frame {
    pub fn freeze(desktop: Rect) -> Result<Self, String> {
        // Mouse messages carry signed 16-bit client coordinates. Fail closed
        // rather than wrapping or returning pixels from the wrong display.
        if !(1..=32768).contains(&desktop.w) || !(1..=32768).contains(&desktop.h) {
            return Err("虚拟桌面尺寸超出截图支持范围".into());
        }
        let screen = unsafe { GetDC(ptr::null_mut()) };
        if screen.is_null() {
            return Err(format!("无法访问桌面：{}", io::Error::last_os_error()));
        }
        let result = Self::read(screen, desktop);
        unsafe { ReleaseDC(ptr::null_mut(), screen) };
        result
    }

    fn read(screen: HDC, desktop: Rect) -> Result<Self, String> {
        let Rect { x, y, w, h } = desktop;
        let len = (w as usize * h as usize).checked_mul(4)
            .filter(|&n| n <= 512 * 1024 * 1024)
            .ok_or("虚拟桌面位图过大")?;
        let mut info: BITMAPINFO = unsafe { zeroed() };
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = w;
        info.bmiHeader.biHeight = -h;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;
        let mut bits = ptr::null_mut();
        let original = Surface::new(screen, unsafe {
            CreateDIBSection(screen, &info, DIB_RGB_COLORS, &mut bits, ptr::null_mut(), 0)
        })?;
        if bits.is_null() || unsafe { BitBlt(original.dc, 0, 0, w, h, screen, x, y, SRCCOPY | CAPTUREBLT) } == 0 {
            return Err(format!("冻结桌面失败：{}", io::Error::last_os_error()));
        }
        // Precompute the shade once, not on every move across a 4K desktop.
        let shaded = Surface::new(screen, unsafe { CreateCompatibleBitmap(screen, w, h) })?;
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 140,
            AlphaFormat: 0,
        };
        unsafe {
            if PatBlt(shaded.dc, 0, 0, w, h, BLACKNESS) == 0
                || AlphaBlend(shaded.dc, 0, 0, w, h, original.dc, 0, 0, w, h, blend) == 0
                || GdiFlush() == 0
            {
                return Err("生成截图遮罩失败".into());
            }
        }
        Ok(Self { desktop, original, shaded, bits: bits.cast(), len })
    }

    pub fn crop(&self, rect: Rect, action: Action) -> Result<Shot, String> {
        // GDI has finished writing; self.original keeps this exact 32-bpp
        // allocation alive until the output rows have been copied.
        if unsafe { GdiFlush() } == 0 {
            return Err("无法同步截图位图".into());
        }
        let data = unsafe { slice::from_raw_parts(self.bits, self.len) };
        crop_bgrx(data, self.desktop, rect, action)
    }
}

fn crop_bgrx(data: &[u8], desktop: Rect, r: Rect, action: Action) -> Result<Shot, String> {
    if r.x < 0 || r.y < 0 || r.w <= 0 || r.h <= 0 || r.right() > desktop.w || r.bottom() > desktop.h {
        return Err("截图选区超出桌面".into());
    }
    let stride = desktop.w as usize * 4;
    let width = r.w as usize * 4;
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(width * r.h as usize).map_err(|_| "截图内存不足")?;
    for y in r.y..r.bottom() {
        let start = y as usize * stride + r.x as usize * 4;
        let row = data.get(start..start + width).ok_or("截图位图不完整")?;
        for p in row.chunks_exact(4) {
            pixels.extend_from_slice(&[p[2], p[1], p[0], 255]);
        }
    }
    let image = RgbaImage::from_raw(r.w as u32, r.h as u32, pixels).ok_or("截图尺寸无效")?;
    Ok(Shot { image, x: desktop.x + r.x, y: desktop.y + r.y, action })
}

impl Rect {
    fn native(self) -> RECT {
        RECT { left: self.x, top: self.y, right: self.right(), bottom: self.bottom() }
    }
}

// COLORREF uses 0x00BBGGRR.
const PANEL: u32 = 0x30251e;
const ACCENT: u32 = 0xf0c32a;
const WHITE: u32 = 0xffffff;

fn label(dc: HDC, rect: Rect, text: &str, color: u32) {
    let text: Vec<u16> = text.encode_utf16().collect();
    let mut bounds = rect.native();
    unsafe {
        SetDCBrushColor(dc, color);
        FillRect(dc, &bounds, GetStockObject(DC_BRUSH));
        SetTextColor(dc, WHITE);
        DrawTextW(dc, text.as_ptr(), text.len() as i32, &mut bounds, DT_CENTER | DT_SINGLELINE | DT_VCENTER);
    }
}

impl Overlay {
    pub(super) fn paint(&self, dc: HDC, dirty: RECT) -> bool {
        if dc.is_null() {
            return false;
        }
        let blit = |source: HDC, left: i32, top: i32, right: i32, bottom: i32| {
            let (x, y) = (left.max(dirty.left), top.max(dirty.top));
            let (w, h) = (right.min(dirty.right) - x, bottom.min(dirty.bottom) - y);
            w <= 0 || h <= 0 || unsafe { BitBlt(dc, x, y, w, h, source, x, y, SRCCOPY) != 0 }
        };
        let shade = self.frame.shaded.dc;
        let Rect { w, h, .. } = self.frame.desktop;
        let ok = if let Some(s) = self.selection.rect {
            // Disjoint strips keep the preview clear throughout the drag.
            blit(shade, 0, 0, w, s.y)
                && blit(shade, 0, s.bottom(), w, h)
                && blit(shade, 0, s.y, s.x, s.bottom())
                && blit(shade, s.right(), s.y, w, s.bottom())
                && blit(self.frame.original.dc, s.x, s.y, s.right(), s.bottom())
        } else {
            blit(shade, 0, 0, w, h)
        };
        if !ok {
            return false;
        }
        let font = unsafe {
            CreateFontW(-self.monitor.px(14), 0, 0, 0, 500, 0, 0, 0, DEFAULT_CHARSET as u32,
                0, 0, 0, 0, w!("Microsoft YaHei UI"))
        };
        let previous = unsafe { SelectObject(dc, font) };
        unsafe { SetBkMode(dc, TRANSPARENT as i32) };
        if let Some(s) = self.selection.rect {
            let bar = self.toolbar();
            let badge = self.monitor.badge(s, bar);
            for (offset, color) in [(2, PANEL), (1, ACCENT), (0, ACCENT)] {
                let frame = RECT {
                    left: s.x - offset, top: s.y - offset,
                    right: s.right() + offset, bottom: s.bottom() + offset,
                };
                unsafe {
                    SetDCBrushColor(dc, color);
                    FrameRect(dc, &frame, GetStockObject(DC_BRUSH));
                }
            }
            label(dc, badge, &format!("{} × {} px", s.w, s.h), PANEL);
            if let Some(bar) = bar {
                for (r, action, name) in buttons(bar) {
                    let color = if self.hover == Some(action) {
                        0xb56926
                    } else if action == Action::Copy {
                        0x89541a
                    } else {
                        PANEL
                    };
                    label(dc, r, name, color);
                }
            }
        } else {
            label(dc, self.monitor.hint(), "拖动选择区域  ·  右键或 Esc 取消", PANEL);
        }
        unsafe {
            if !previous.is_null() {
                SelectObject(dc, previous);
            }
            if !font.is_null() {
                DeleteObject(font);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crop_is_top_down_opaque_and_reports_signed_screen_origin() {
        let desktop = Rect::new(-2, -3, 3, 2);
        let data = [
            0, 0, 0, 0, 3, 2, 1, 0, 6, 5, 4, 100,
            0, 0, 0, 0, 9, 8, 7, 0, 12, 11, 10, 4,
        ];
        let area = Rect::new(1, 0, 2, 2);
        let shot = crop_bgrx(&data, desktop, area, Action::Pin).unwrap();
        assert_eq!((shot.x, shot.y, shot.action), (-1, -3, Action::Pin));
        assert_eq!(shot.image.dimensions(), (2, 2));
        assert_eq!(shot.image.into_raw(), [1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 10, 11, 12, 255]);
        assert!(crop_bgrx(&data[..23], desktop, area, Action::Copy).is_err());
        assert!(crop_bgrx(&data, desktop, Rect::new(-1, 0, 2, 2), Action::Copy).is_err());
    }
}
