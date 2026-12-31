//! One explicit user request, one frozen frame. No hooks, clipboard or file I/O.
//! Interaction and 1:1 shaded preview inspired by LingCore/WinShun (MIT),
//! 52f9611ef1eba3f502a8642884af3e0b978981a3, CaptureOverlay.qml and
//! CaptureSizeBox.qml. See selection.rs for the geometry adaptations.

mod frame;
mod selection;

use std::{cell::RefCell, io, mem::zeroed, ptr, thread};
use windows_sys::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM},
        Graphics::Gdi::{
            BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST,
            MONITORINFO, MonitorFromPoint, PAINTSTRUCT, UpdateWindow,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::{
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
                SetThreadDpiAwarenessContext,
            },
            Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, VK_ESCAPE, VK_RETURN},
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, w},
};

use super::{Action, Shot};
use frame::Frame;
use selection::{Monitor, Point, Rect, Selection, buttons};

const CLASS: PCWSTR = w!("FlickD.Rust.Snip");

/// Blocking: call from a background task, only on a user's capture command.
/// A fresh thread isolates both the DPI context and the private message pump.
pub fn select() -> Result<Option<Shot>, String> {
    thread::Builder::new()
        .name("flickd-snip".into())
        .spawn(run)
        .map_err(|e| format!("无法启动截图线程：{e}"))?
        .join()
        .map_err(|_| "截图线程异常退出".to_string())?
}

struct Overlay {
    frame: Frame,
    selection: Selection,
    monitor: Monitor,
    hover: Option<Action>,
    confirmed: Option<(Rect, Action)>,
}

// No pointer to Rust state in the HWND. Never hold a mutable borrow across
// window management calls (notably ReleaseCapture sends WM_CAPTURECHANGED).
thread_local! {
    static OVERLAY: RefCell<Option<Overlay>> = const { RefCell::new(None) };
}

fn monitor(desktop: Rect, at: Point) -> Monitor {
    let pt = POINT { x: desktop.x + at.0, y: desktop.y + at.1 };
    let handle = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
    let mut info: MONITORINFO = unsafe { zeroed() };
    info.cbSize = size_of::<MONITORINFO>() as u32;
    let mut work = Rect::new(0, 0, desktop.w, desktop.h);
    if unsafe { GetMonitorInfoW(handle, &mut info) } != 0 {
        let r = info.rcWork;
        if r.right > r.left && r.bottom > r.top {
            work = Rect::new(r.left - desktop.x, r.top - desktop.y, r.right - r.left, r.bottom - r.top);
        }
    }
    let (mut dpi, mut vertical) = (96, 96);
    if unsafe { GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dpi, &mut vertical) } < 0 {
        dpi = 96;
    }
    Monitor { work, dpi: dpi.clamp(96, 768) as i32 }
}

impl Overlay {
    fn toolbar(&self) -> Option<Rect> {
        self.selection.rect.filter(|_| !self.selection.adjusting()).map(|r| self.monitor.toolbar(r))
    }

    fn button(&self, at: Point) -> Option<Action> {
        buttons(self.toolbar()?).find(|(r, _, _)| r.contains(at)).map(|(_, action, _)| action)
    }

    fn pointer(&mut self, msg: u32, at: Point) -> (bool, PCWSTR) {
        let desktop = self.frame.desktop;
        let bounds = Rect::new(0, 0, desktop.w, desktop.h);
        let at = bounds.clamp_point(at);
        let button = self.button(at);
        let before = self.selection.rect;
        let mut redraw = msg != WM_MOUSEMOVE || self.hover != button;
        self.hover = button;
        if msg == WM_LBUTTONDBLCLK && button.is_none() {
            if let Some(rect) = self.selection.ready().filter(|r| r.contains(at)) {
                self.confirmed = Some((rect, Action::Copy));
                return (false, IDC_CROSS);
            }
        }
        if matches!(msg, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK) {
            self.selection.press(at, button);
        }
        if self.selection.adjusting() {
            self.selection.update(bounds, at);
            self.monitor = monitor(desktop, at);
            redraw |= before != self.selection.rect;
        }
        if msg == WM_LBUTTONUP {
            if let Some(action) = self.selection.release(button) {
                self.confirmed = self.selection.ready().map(|rect| (rect, action));
            }
        }
        let cursor = if button.is_some() {
            IDC_HAND
        } else if self.selection.ready().is_some_and(|r| r.contains(at)) {
            IDC_SIZEALL
        } else {
            IDC_CROSS
        };
        (redraw, cursor)
    }
}

// The class lives only for the duration of one snip. Registering before
// capture also prevents overlapping requests from freezing another overlay.
struct Window {
    instance: HINSTANCE,
    hwnd: HWND,
}

impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            if !self.hwnd.is_null() {
                DestroyWindow(self.hwnd);
            }
            UnregisterClassW(CLASS, self.instance);
        }
    }
}

fn run() -> Result<Option<Shot>, String> {
    // The thread exits immediately after this function; GPUI's awareness is unchanged.
    if unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }.is_null() {
        return Err(format!("无法启用物理像素截图：{}", io::Error::last_os_error()));
    }
    let instance = unsafe { GetModuleHandleW(ptr::null()) };
    let class = WNDCLASSW {
        style: CS_DBLCLKS,
        lpfnWndProc: Some(procedure),
        hInstance: instance,
        lpszClassName: CLASS,
        ..unsafe { zeroed() }
    };
    if unsafe { RegisterClassW(&class) } == 0 {
        return Err(format!("无法注册截图窗口：{}", io::Error::last_os_error()));
    }
    let mut window = Window { instance, hwnd: ptr::null_mut() };
    let desktop = unsafe {
        Rect::new(
            GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    let frame = Frame::freeze(desktop)?;
    let mut cursor = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut cursor) };
    let overlay = Overlay {
        frame,
        selection: Selection::default(),
        monitor: monitor(desktop, (cursor.x - desktop.x, cursor.y - desktop.y)),
        hover: None,
        confirmed: None,
    };
    OVERLAY.set(Some(overlay));
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST, CLASS, w!("FlickD 区域截图"), WS_POPUP,
            desktop.x, desktop.y, desktop.w, desktop.h,
            ptr::null_mut(), ptr::null_mut(), instance, ptr::null(),
        )
    };
    if hwnd.is_null() {
        return Err(format!("无法创建截图窗口：{}", io::Error::last_os_error()));
    }
    window.hwnd = hwnd;
    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        UpdateWindow(hwnd);
    }
    let mut msg: MSG = unsafe { zeroed() };
    loop {
        match unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) } {
            -1 => return Err(format!("截图消息处理失败：{}", io::Error::last_os_error())),
            0 if msg.wParam != 0 => return Err("无法显示截图预览".into()),
            0 => break,
            _ => unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            },
        }
    }
    drop(window);
    let Some(overlay) = OVERLAY.take() else { return Ok(None) };
    overlay.confirmed.map(|(rect, action)| overlay.frame.crop(rect, action)).transpose()
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // All pointer events are local to this overlay. Signed client coordinates
    // are relative to the top-left of the virtual desktop, not the primary.
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = zeroed();
                let dc = BeginPaint(hwnd, &mut ps);
                let ok = OVERLAY.with_borrow(|slot| slot.as_ref().is_some_and(|o| o.paint(dc, ps.rcPaint)));
                EndPaint(hwnd, &ps);
                if !ok {
                    PostQuitMessage(1);
                }
            }
            WM_ERASEBKGND => return 1,
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_MOUSEMOVE | WM_LBUTTONUP => {
                let at = (lp as i16 as i32, (lp >> 16) as i16 as i32);
                let result = OVERLAY.with_borrow_mut(|slot| {
                    let overlay = slot.as_mut()?;
                    let (redraw, cursor) = overlay.pointer(msg, at);
                    Some((redraw, cursor, overlay.confirmed.is_some()))
                });
                if let Some((redraw, cursor, done)) = result {
                    if done {
                        PostQuitMessage(0);
                    } else {
                        if matches!(msg, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK) {
                            SetCapture(hwnd);
                        } else if msg == WM_LBUTTONUP {
                            ReleaseCapture();
                        }
                        SetCursor(LoadCursorW(ptr::null_mut(), cursor));
                        if redraw {
                            InvalidateRect(hwnd, ptr::null(), 0);
                        }
                    }
                }
            }
            WM_CAPTURECHANGED => {
                if OVERLAY.with_borrow(|s| s.as_ref().is_some_and(|o| o.selection.pressed())) {
                    PostQuitMessage(0);
                }
            }
            WM_KEYDOWN if wp == VK_RETURN as usize && lp & (1 << 30) == 0 => {
                let done = OVERLAY.with_borrow_mut(|slot| {
                    let Some(o) = slot.as_mut() else { return false };
                    o.confirmed = o.selection.ready().map(|r| (r, Action::Copy));
                    o.confirmed.is_some()
                });
                if done {
                    PostQuitMessage(0);
                }
            }
            WM_KEYDOWN | WM_SYSKEYDOWN if wp == VK_ESCAPE as usize => PostQuitMessage(0),
            WM_RBUTTONDOWN | WM_CLOSE | WM_CANCELMODE | WM_KILLFOCUS | WM_DISPLAYCHANGE
            | WM_DPICHANGED | WM_DESTROY => PostQuitMessage(0),
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
    0
}
