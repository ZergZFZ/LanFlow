//! A thread-local, native Unicode editor. The overlay's pump handles commit
//! and cancel; do not hold an overlay borrow across open, take or drop.

use std::{io, ptr};
use windows_sys::{
    Win32::{
        Foundation::HWND,
        Graphics::Gdi::{
            ANTIALIASED_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, DEFAULT_CHARSET, DEFAULT_PITCH,
            DeleteObject, FW_NORMAL, HFONT, OUT_DEFAULT_PRECIS,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::WC_EDITW,
            Input::{
                Ime::{GCS_COMPSTR, ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext},
                KeyboardAndMouse::{GetFocus, SetFocus},
            },
            WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, ES_AUTOHSCROLL, ES_AUTOVSCROLL, ES_MULTILINE,
                ES_WANTRETURN, GetWindowTextLengthW, GetWindowTextW, IsChild, SendMessageW,
                WM_SETFONT, WS_BORDER, WS_CHILD, WS_EX_NOPARENTNOTIFY, WS_VISIBLE,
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
    at: Point,
    style: Style,
}

// Shrink before shifting the editor inward. Keep the actual mark anchored
// at the click, even when there isn't space for one line below it.
fn bounds(at: Point, selection: Rect, em: i32, dpi: i32) -> Rect {
    let x = at.0.min(selection.right() - (4 * em).min(selection.w));
    let y = at.1.min(selection.bottom() - (em * 3 / 2 + 4).min(selection.h));
    let width = (280 * dpi.clamp(96, 768) / 96).max(8 * em);
    Rect::new(x, y, width.min(selection.right() - x), (4 * em + 6).min(selection.bottom() - y))
}

impl Entry {
    pub fn open(parent: HWND, at: Point, selection: Rect, style: Style, dpi: i32) -> Result<Entry, String> {
        if !selection.contains(at) {
            return Err("文字位置不在选区内".into());
        }
        // Same physical character height as the final GDI annotation. Only
        // explicit line breaks should change the layout, not the box width.
        let em = (style.width * 3 + 14).max(16);
        let r = bounds(at, selection, em, dpi);
        let flags = ES_MULTILINE | ES_WANTRETURN | ES_AUTOHSCROLL | ES_AUTOVSCROLL;
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOPARENTNOTIFY, WC_EDITW, ptr::null(),
                WS_CHILD | WS_VISIBLE | WS_BORDER | flags as u32,
                r.x, r.y, r.w, r.h, parent, ptr::null_mut(), GetModuleHandleW(ptr::null()), ptr::null(),
            )
        };
        if hwnd.is_null() {
            return Err(format!("无法创建文字输入框：{}", io::Error::last_os_error()));
        }
        let font = unsafe {
            CreateFontW(
                -em, 0, 0, 0, FW_NORMAL as i32, 0, 0, 0, DEFAULT_CHARSET as u32,
                OUT_DEFAULT_PRECIS as u32, CLIP_DEFAULT_PRECIS as u32, ANTIALIASED_QUALITY as u32,
                DEFAULT_PITCH as u32, w!("Microsoft YaHei UI"),
            )
        };
        let entry = Entry { parent, hwnd, font, at, style };
        if font.is_null() {
            return Err("无法创建文字标注字体".into());
        }
        unsafe {
            SendMessageW(hwnd, WM_SETFONT, font as usize, 1);
            SetFocus(hwnd);
            if GetFocus() != hwnd {
                return Err("文字输入框未能获得焦点".into());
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
        assert_eq!(bounds((600, 220), area, 20, 144), Rect::new(600, 220, 420, 86));
        assert_eq!(bounds((950, 450), area, 20, 144), Rect::new(950, 450, 150, 50));
        assert_eq!(bounds((1099, 499), area, 20, 144), Rect::new(1020, 466, 80, 34));
        let tiny = Rect::new(42, 30, 7, 5);
        assert_eq!(bounds((44, 32), tiny, 20, 192), tiny);
    }
}
