//! A thread-local, native Unicode editor. The overlay's pump handles commit
//! and cancel; do not hold an overlay borrow across open, take or drop.

use std::{cell::Cell, io, ptr};
use windows_sys::{
    Win32::{
        Foundation::HWND,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::{WC_EDITW, EM_SETSEL},
            Input::{
                Ime::{GCS_COMPSTR, ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext},
                KeyboardAndMouse::{GetFocus, SetFocus},
            },
            WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, ES_AUTOHSCROLL, ES_AUTOVSCROLL, ES_MULTILINE,
                ES_WANTRETURN, GetWindowTextLengthW, GetWindowTextW, IsChild, SendMessageW,
                WM_SETFONT, WS_CHILD, WS_EX_NOPARENTNOTIFY, ShowWindow, SW_SHOW, SetWindowTextW,
            },
        },
    },
    core::w,
};

use super::Style;
use super::selection::{Point, Rect};

pub(super) struct Entry {
    parent: HWND,
    hwnd: HWND,
    font: HFONT,
    background: HBRUSH,
    at: Point,
    style: Style,
}

// One native edit per snip thread. The frame is frozen, so a pattern made
// from the composited pixels keeps the text opaque and the background clear.
thread_local! {
    static SKIN: Cell<(HBRUSH,u32)> = const { Cell::new((ptr::null_mut(),0)) };
}

pub(super) fn brush(dc:HDC) -> isize {
    let (brush,color) = SKIN.get();
    unsafe {
        SetTextColor(dc,color);
        SetBkMode(dc,TRANSPARENT as i32);
        SetBrushOrgEx(dc,0,0,ptr::null_mut());
        if brush.is_null() { GetStockObject(NULL_BRUSH) as isize } else { brush as isize }
    }
}

fn padding(dpi:i32) -> i32 { (dpi*8+48)/96 }

pub(super) fn bounds(at:Point, selection:Rect, style:Style, dpi:i32, size:Option<Point>) -> Rect {
    let em = (style.width*3+14).max(16);
    let pad = padding(dpi);
    let (w,h) = size.unwrap_or_default();
    let w = w.max(200*dpi/96).max(6*em).min(540*dpi/96);
    let h = h.max(2*em+4).min(6*em);
    let x = (at.0-pad).min(selection.right()-4*em-2*pad).max(selection.x);
    let y = (at.1-pad).min(selection.bottom()-em*3/2-2*pad).max(selection.y);
    Rect::new(x,y,(w+pad*2).min(selection.right()-x),(h+pad*2).min(selection.bottom()-y))
}

pub(super) fn outline(dc:HDC,r:Rect,dpi:i32) {
    let d = padding(dpi)*2;
    unsafe {
        let save = SaveDC(dc);
        if save==0 { return; }
        SelectObject(dc,GetStockObject(DC_PEN));
        SelectObject(dc,GetStockObject(HOLLOW_BRUSH));
        SetDCPenColor(dc,0xb4b436);
        RoundRect(dc,r.x,r.y,r.right(),r.bottom(),d,d);
        RestoreDC(dc,save);
    }
}

pub(super) fn glass(dc:HDC,r:Rect,color:u32,dpi:i32) {
    let d = padding(dpi)*2;
    let [red,green,blue,_] = color.to_le_bytes();
    let light = 299*red as u32 + 587*green as u32 + 114*blue as u32 > 155000;
    unsafe {
        let clip = CreateRoundRectRgn(r.x,r.y,r.right()+1,r.bottom()+1,d,d);
        let src = CreateCompatibleDC(dc);
        let pixel = CreateCompatibleBitmap(dc,1,1);
        let save = SaveDC(dc);
        if save!=0 && !src.is_null() && !pixel.is_null() && !clip.is_null() {
            let old = SelectObject(src,pixel);
            SetPixelV(src,0,0,if light { 0x302118 } else { 0xfffef8 });
            ExtSelectClipRgn(dc,clip,RGN_AND);
            let blend = BLENDFUNCTION { BlendOp:0,BlendFlags:0,SourceConstantAlpha:if light {98} else {76},AlphaFormat:0 };
            AlphaBlend(dc,r.x,r.y,r.w,r.h,src,0,0,1,1,blend);
            SelectObject(src,old);
        }
        if save!=0 { RestoreDC(dc,save); }
        if !src.is_null() { DeleteDC(src); }
        if !pixel.is_null() { DeleteObject(pixel); }
        if !clip.is_null() { DeleteObject(clip); }
    }
    outline(dc,r,dpi);
}

fn pattern(source:HDC,r:Rect) -> Result<HBRUSH,String> {
    unsafe {
        let dc = CreateCompatibleDC(source);
        if dc.is_null() { return Err("无法创建文字画布".into()); }
        let bitmap = CreateCompatibleBitmap(source,r.w,r.h);
        if bitmap.is_null() { DeleteDC(dc); return Err("无法创建文字背景".into()); }
        let old = SelectObject(dc,bitmap);
        let copied = !old.is_null() && BitBlt(dc,0,0,r.w,r.h,source,r.x,r.y,SRCCOPY)!=0;
        if !old.is_null() { SelectObject(dc,old); }
        let brush = if copied { CreatePatternBrush(bitmap) } else { ptr::null_mut() };
        DeleteDC(dc);
        DeleteObject(bitmap);
        if brush.is_null() { Err("无法准备半透明文字背景".into()) } else { Ok(brush) }
    }
}

impl Entry {
    pub fn open(parent: HWND, at: Point, outer: Rect, style: Style, dpi: i32, source:HDC, value:&str) -> Result<Entry, String> {
        // Same physical character height as the final GDI annotation. Only
        // explicit line breaks should change the layout, not the box width.
        let em = (style.width * 3 + 14).max(16);
        let pad = padding(dpi).min((outer.w-1)/2).min((outer.h-1)/2);
        let r = outer.expanded(-pad);
        let background = pattern(source,r)?;
        SKIN.set((background,style.color));
        let flags = ES_MULTILINE | ES_WANTRETURN | ES_AUTOHSCROLL | ES_AUTOVSCROLL;
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOPARENTNOTIFY, WC_EDITW, ptr::null(),
                WS_CHILD | flags as u32,
                r.x, r.y, r.w, r.h, parent, ptr::null_mut(), GetModuleHandleW(ptr::null()), ptr::null(),
            )
        };
        if hwnd.is_null() {
            let error = io::Error::last_os_error();
            SKIN.set((ptr::null_mut(),0));
            unsafe { DeleteObject(background); }
            return Err(format!("无法创建文字输入框：{error}"));
        }
        let font = unsafe {
            CreateFontW(
                -em, 0, 0, 0, FW_NORMAL as i32, 0, 0, 0, DEFAULT_CHARSET as u32,
                OUT_DEFAULT_PRECIS as u32, CLIP_DEFAULT_PRECIS as u32, ANTIALIASED_QUALITY as u32,
                DEFAULT_PITCH as u32, w!("Microsoft YaHei UI"),
            )
        };
        let entry = Entry { parent, hwnd, font, at, style, background };
        if font.is_null() {
            return Err("无法创建文字标注字体".into());
        }
        unsafe {
            SendMessageW(hwnd, WM_SETFONT, font as usize, 1);
            if !value.is_empty() {
                let initial:Vec<u16> = value.replace('\n',"\r\n").encode_utf16().chain([0]).collect();
                if SetWindowTextW(hwnd,initial.as_ptr())==0 { return Err("无法读取原标注文字".into()); }
                SendMessageW(hwnd,EM_SETSEL,initial.len()-1,(initial.len()-1) as isize);
            }
            ShowWindow(hwnd,SW_SHOW);
            if windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(parent) != 0 {
                SetFocus(hwnd);
                if GetFocus() != hwnd {
                    return Err("文字输入框未能获得焦点".into());
                }
            }
        }
        Ok(entry)
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// A nonempty preedit, not just an enabled IME, owns Enter and Escape.
    pub fn composing(&self) -> bool {
        unsafe {
            let context = ImmGetContext(self.hwnd);
            if context.is_null() {
                return false;
            }
            let bytes = ImmGetCompositionStringW(context, GCS_COMPSTR, ptr::null_mut(), 0);
            ImmReleaseContext(self.hwnd, context);
            bytes > 0
        }
    }

    pub fn take(self) -> (Point, Style, String) {
        let capacity = unsafe { GetWindowTextLengthW(self.hwnd) }.saturating_add(1);
        let mut text = vec![0u16; capacity as usize];
        let len = unsafe { GetWindowTextW(self.hwnd, text.as_mut_ptr(), capacity) };
        let value = String::from_utf16_lossy(&text[..len as usize]).replace("\r\n", "\n");
        (self.at, self.style, value)
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        unsafe {
            // The overlay may already have destroyed all of its children.
            if IsChild(self.parent, self.hwnd) != 0 {
                if GetFocus() == self.hwnd {
                    SetFocus(self.parent);
                }
                DestroyWindow(self.hwnd);
            }
            SKIN.set((ptr::null_mut(),0));
            DeleteObject(self.background);
            if !self.font.is_null() {
                DeleteObject(self.font);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_shrinks_before_moving_and_preserves_the_selection_bounds() {
        let area = Rect::new(500, 200, 600, 300);
        let style = Style { color:0,width:2 };
        assert_eq!(bounds((600, 220), area, style, 144,None), Rect::new(588, 208, 324, 68));
        assert_eq!(bounds((950, 450), area, style, 144,None), Rect::new(938, 438, 162, 62));
        assert_eq!(bounds((1099, 499), area, style, 144,None), Rect::new(996, 446, 104, 54));
        let tiny = Rect::new(42, 30, 7, 5);
        assert_eq!(bounds((44, 32), tiny, style, 192,None), tiny);
    }
}
