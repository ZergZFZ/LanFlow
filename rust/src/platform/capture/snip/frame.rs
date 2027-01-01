//! Only the pristine top-down DIB supplies crop pixels. The dimmed copy and
//! all controls are presentation-only, never sampled from the overlay HWND.

use std::{io, mem::zeroed, ptr, slice};

use image::RgbaImage;
use windows_sys::{
    Win32::{Foundation::RECT, Graphics::Gdi::*},
    core::w,
};

use super::{Action, Overlay, Rect, Shot, Marks, Point, Tool, lens, selection};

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
    back: Surface,
    font: HFONT,
    lens_font: HFONT,
    font_dpi: i32,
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
        let back = Surface::new(screen, unsafe { CreateCompatibleBitmap(screen, w, h) })?;
        Ok(Self { desktop, original, shaded, back, bits: bits.cast(), len,
            font: ptr::null_mut(), lens_font: ptr::null_mut(), font_dpi: 0 })
    }

    pub fn color_at(&self, at:Point) -> u32 {
        let (x,y) = Rect::new(0,0,self.desktop.w,self.desktop.h).clamp_point(at);
        let i = (y as usize * self.desktop.w as usize + x as usize)*4;
        let pixels = unsafe { slice::from_raw_parts(self.bits,self.len) };
        u32::from_le_bytes([pixels[i+2],pixels[i+1],pixels[i],0])
    }

    pub fn crop(self, rect: Rect, action: Action, marks: &Marks) -> Result<Shot, String> {
        // The overlay is gone. Bake the final vectors into the pristine DIB once,
        // not into the shaded UI surface. No toolbar, guides or handles can leak.
        if marks.can_undo() {
            let dc = self.original.dc;
            let saved = unsafe { SaveDC(dc) };
            if saved==0 { return Err("无法准备截图标注".into()); }
            unsafe { IntersectClipRect(dc,rect.x,rect.y,rect.right(),rect.bottom()); }
            marks.paint(dc,rect);
            unsafe { RestoreDC(dc,saved); }
        }
        // GDI has finished writing; self.original keeps this exact 32-bpp
        // allocation alive until the output rows have been copied.
        if unsafe { GdiFlush() } == 0 {
            return Err("无法同步截图位图".into());
        }
        let data = unsafe { slice::from_raw_parts(self.bits, self.len) };
        crop_bgrx(data, self.desktop, rect, action)
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        if !self.font.is_null() { unsafe { DeleteObject(self.font); } }
        if !self.lens_font.is_null() { unsafe { DeleteObject(self.lens_font); } }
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
    pub(super) fn native(self) -> RECT {
        RECT { left: self.x, top: self.y, right: self.right(), bottom: self.bottom() }
    }
}

use super::toolbar::{ACCENT, PANEL, raster::Raster};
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
    pub(super) fn preview_dc(&self) -> HDC { self.frame.back.dc }

    pub(super) fn paint(&mut self, target: HDC, dirty: RECT) -> bool {
        if target.is_null() { return false; }
        let dc = self.frame.back.dc;
        let desktop = Rect::new(0,0,self.frame.desktop.w,self.frame.desktop.h);
        if self.frame.font_dpi != self.monitor.dpi {
            unsafe {
                for (font, dip) in [(&mut self.frame.font, 14), (&mut self.frame.lens_font, 12)] {
                    if !font.is_null() { DeleteObject(*font); }
                    *font = CreateFontW(-self.monitor.px(dip),0,0,0,500,0,0,0,DEFAULT_CHARSET as u32,
                        0,0,0,0,w!("Microsoft YaHei UI"));
                }
            }
            self.frame.font_dpi = self.monitor.dpi;
        }
        let mut damage = std::mem::take(&mut self.damage);
        for r in damage.0.drain(..) {
            let Some(r) = self.marks.expand_dirty(r).intersect(desktop) else { continue };
            let saved = unsafe { SaveDC(dc) };
            if saved == 0 { return false; }
            unsafe {
                IntersectClipRect(dc,r.x,r.y,r.right(),r.bottom());
                if !self.frame.font.is_null() { SelectObject(dc,self.frame.font); }
                SetBkMode(dc,TRANSPARENT as i32);
            }
            let ok=self.paint_region(dc,r);
            unsafe { RestoreDC(dc,saved); }
            if !ok { return false; }
        }
        self.damage = damage;
        let (x,y) = (dirty.left,dirty.top);
        let (w,h) = (dirty.right-x,dirty.bottom-y);
        w<=0 || h<=0 || unsafe { BitBlt(target,x,y,w,h,dc,x,y,SRCCOPY)!=0 }
    }

    fn paint_region(&self, dc:HDC, area:Rect) -> bool {
        let dirty = area.native();
        let blit = |source: HDC, left: i32, top: i32, right: i32, bottom: i32| {
            let (x, y) = (left.max(dirty.left), top.max(dirty.top));
            let (w, h) = (right.min(dirty.right) - x, bottom.min(dirty.bottom) - y);
            w <= 0 || h <= 0 || unsafe { BitBlt(dc, x, y, w, h, source, x, y, SRCCOPY) != 0 }
        };
        let shade = self.frame.shaded.dc;
        let Rect { w, h, .. } = self.frame.desktop;
        let ok = if let Some(s) = self.region() {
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
        if let Some(s) = self.region() {
            if self.selection.rect.is_some() && let Some(r) = area.intersect(s) {
                let saved = unsafe { SaveDC(dc) };
                if saved==0 { return false; }
                unsafe { IntersectClipRect(dc,r.x,r.y,r.right(),r.bottom()); }
                self.marks.paint_except(dc,r,if self.typing { self.selected_text } else { None });
                if let Some(editor) = self.editor_rect {
                    super::text::glass(dc,editor,self.style.color,self.monitor.dpi);
                } else if let Some((bounds,_)) = self.focused_text() {
                    super::text::outline(dc,bounds.expanded(self.monitor.px(4)),self.monitor.dpi);
                }
                unsafe { RestoreDC(dc,saved); }
            }
            let badge = self.monitor.badge(s, self.bar.as_ref().map(|b|b.bounds()));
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
            if self.tool == Tool::Select && self.selection.ready().is_some() {
                let n = self.monitor.px(4);
                let side = 2 * n + 1;
                let mut raster = Raster::new(dc);
                for (x, y) in selection::handles(s) {
                    let r = Rect::new(x - n, y - n, side, side);
                    raster.paint(r, |tile| tile.rounded(r, side as f32 * 0.5, WHITE, ACCENT));
                }
                if !raster.finish() { return false; }
            }
            if area.overlaps(badge) { label(dc, badge, &format!("{} × {} px", s.w, s.h), PANEL); }
        } else {
            label(dc, self.monitor.hint(), "拖动框选 · 单击选窗口 · Esc 退出", PANEL);
        }
        if self.loupe_visible() && lens::bounds(self.monitor,self.at).overlaps(area) {
            if !self.frame.lens_font.is_null() { unsafe { SelectObject(dc, self.frame.lens_font); } }
            if !lens::paint(dc,self.frame.original.dc,self.frame.desktop,self.monitor,self.at,self.frame.color_at(self.at)) {
                return false;
            }
        }
        if let Some(bar) = &self.bar && bar.bounds().overlaps(area) {
            let appearance = super::toolbar::Appearance {
                tool: self.tool, preset: self.style, focused_text: self.focused_text().map(|(_, style)| style),
            };
            return bar.paint(dc,appearance,self.hover,self.pressed,&self.marks);
        }
        true
    }
}

#[cfg(test)]
mod synthetic;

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
