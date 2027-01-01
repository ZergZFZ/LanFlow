//! One explicit user request, one frozen frame. No hooks or capture history.
//! Interaction and 1:1 shaded preview inspired by LingCore/WinShun (MIT),
//! 52f9611ef1eba3f502a8642884af3e0b978981a3, CaptureOverlay.qml and
//! CaptureSizeBox.qml. See selection.rs for the geometry adaptations.

mod frame;
mod selection;
mod lens;
mod marks;
mod toolbar;
mod targets;
mod text;
mod interaction;
mod repaint;
mod editing;
mod right_click;

use std::{cell::RefCell, io, mem::zeroed, ptr, thread};
use windows_sys::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM},
        Graphics::Gdi::{
            BeginPaint, EndPaint, GetMonitorInfoW, HMONITOR, InvalidateRect, MONITOR_DEFAULTTONEAREST,
            MONITORINFO, MonitorFromPoint, PAINTSTRUCT, UpdateWindow,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::{
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
                SetThreadDpiAwarenessContext,
            },
            Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, GetCapture, GetKeyState, VK_SHIFT, VK_LSHIFT, VK_RSHIFT, VK_CONTROL, VK_ESCAPE, VK_RETURN},
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, w},
};

use super::{Action, Shot};
use frame::Frame;
use selection::{Monitor, Point, Rect, Selection};
use toolbar::Toolbar;
use marks::Marks;
use right_click::RightClick;
use targets::Targets;
use text::Entry;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Tool { Select, Rectangle, Ellipse, Arrow, Line, Pen, Highlight, Mosaic, Number, Text, Eraser }

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct Style { color: u32, width: i32 }

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Command { Tool(Tool), Color(u32), Width(i32), Undo, Redo, Clear, Output(Action), Cancel }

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
    tool: Tool,
    style: Style,
    hover: Option<Command>,
    bar: Option<Toolbar>,
    hide_tools: bool,
    pressed: Option<Command>,
    right_click: RightClick,
    width_start: Option<(Style, Option<Style>)>,
    targets: Targets,
    level: u8,
    at: Point,
    snap: Option<Rect>,
    pending_click: Option<Point>,
    marks: Marks,
    text_at: Option<Point>,
    selected_text: Option<usize>,
    editor_rect: Option<Rect>,
    typing: bool,
    wheel: i32,
    damage: repaint::Damage,
    quit: bool,
    color: Option<String>,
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
    monitor_info(desktop, handle).unwrap_or(Monitor { work: Rect::new(0, 0, desktop.w, desktop.h), dpi: 96 })
}

fn monitor_info(desktop: Rect, handle: HMONITOR) -> Option<Monitor> {
    let mut info: MONITORINFO = unsafe { zeroed() };
    info.cbSize = size_of::<MONITORINFO>() as u32;
    if handle.is_null() || unsafe { GetMonitorInfoW(handle, &mut info) } == 0 {
        return None;
    }
    let r = info.rcWork;
    if r.right <= r.left || r.bottom <= r.top { return None; }
    let work = Rect::new(r.left - desktop.x, r.top - desktop.y, r.right - r.left, r.bottom - r.top);
    let (mut dpi, mut vertical) = (96, 96);
    if unsafe { GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dpi, &mut vertical) } < 0 {
        dpi = 96;
    }
    Some(Monitor { work, dpi: dpi.clamp(96, 768) as i32 })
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
    let at = (cursor.x - desktop.x, cursor.y - desktop.y);
    let overlay = Overlay::new(frame, monitor(desktop,at), at, Targets::collect(desktop));
    OVERLAY.set(Some(overlay));
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST, CLASS, w!("FlickD 区域截图"), WS_POPUP | WS_CLIPCHILDREN,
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
    let mut edit: Option<Entry> = None;
    loop {
        match unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) } {
            -1 => return Err(format!("截图消息处理失败：{}", io::Error::last_os_error())),
            0 if msg.wParam != 0 => return Err("无法显示截图预览".into()),
            0 => break,
            _ => unsafe {
                if let Some(entry) = &edit {
                    let submit = msg.hwnd == entry.hwnd() && msg.message == WM_KEYDOWN
                        && !entry.composing() && (msg.wParam == VK_ESCAPE as usize
                            || (msg.wParam == VK_RETURN as usize && GetKeyState(VK_SHIFT as i32) >= 0));
                    let outside = msg.hwnd == hwnd;
                    let outside_right = outside && right_click::is_press(msg.message);
                    let outside_left = outside && msg.message == WM_LBUTTONDOWN;
                    if submit || outside_left || outside_right {
                        let commit = (submit && msg.wParam == VK_RETURN as usize) || outside_left;
                        let finished = edit.take().unwrap().take();
                        let capture = OVERLAY.with_borrow_mut(|state| state.as_mut().is_some_and(|o| {
                            let (at,style,value) = finished;
                            o.finish_text(commit,at,style,value);
                            if !outside_right { return false; }
                            o.press_right(true);
                            o.right_click.held()
                        }));
                        if capture { capture_right(hwnd); }
                        InvalidateRect(hwnd,ptr::null(),0);
                        // Don't forward the same click to the newly restored toolbar.
                        continue;
                    }
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
                let request = OVERLAY.with_borrow_mut(|s| {
                    let o = s.as_mut()?;
                    let at = o.text_at.take()?;
                    let value = o.selected_text.and_then(|id|o.marks.text_value(id)).unwrap_or_default();
                    let style = o.focused_text().map_or_else(|| o.physical_style(),|(_,s)|s);
                    Some((at,o.editor_rect?,style,o.monitor.dpi,value))
                });
                if let Some((at,rect,style,dpi,value)) = request {
                    // Finish painting the frozen background without the old text
                    // before giving its tinted pixels to the native IME editor.
                    UpdateWindow(hwnd);
                    let dc = OVERLAY.with_borrow(|s|s.as_ref().unwrap().preview_dc());
                    edit = Some(Entry::open(hwnd,at,rect,style,dpi,dc,&value)?);
                }
            },
        }
    }
    drop(edit);
    let Some(overlay) = OVERLAY.take() else { return Ok(None) };
    if let Some(hex) = overlay.color { super::copy_text(&hex,hwnd as isize)?; }
    drop(window);
    overlay.confirmed.map(|(rect, action)| overlay.frame.crop(rect, action, &overlay.marks)).transpose()
}

fn capture_lost(hwnd: HWND) {
    let result = OVERLAY.with_borrow_mut(|s| s.as_mut().map(Overlay::capture_lost));
    if let Some((redraw, quit)) = result {
        unsafe {
            if redraw { InvalidateRect(hwnd, ptr::null(), 0); }
            if quit { PostQuitMessage(0); }
        }
    }
}

fn capture_right(hwnd: HWND) {
    // Already dragging with the left button? Keep its capture until the right up.
    // SetCapture can call window procedures; no overlay borrow is held here.
    unsafe {
        if GetCapture() != hwnd {
            SetCapture(hwnd);
            if GetCapture() != hwnd { capture_lost(hwnd); }
        }
    }
}

fn quit_overlay(wait_for_right: bool) {
    if OVERLAY.with_borrow_mut(|s| s.as_mut().is_some_and(|o| o.request_exit(wait_for_right))) {
        unsafe { PostQuitMessage(0); }
    }
}

fn is_shift_key(wp: WPARAM) -> bool {
    matches!(wp as u16, VK_SHIFT | VK_LSHIFT | VK_RSHIFT)
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // All pointer events are local to this overlay. Signed client coordinates
    // are relative to the top-left of the virtual desktop, not the primary.
    unsafe {
        match msg {
            WM_CTLCOLOREDIT => return text::brush(wp as _),
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = zeroed();
                let dc = BeginPaint(hwnd, &mut ps);
                let ok = OVERLAY.with_borrow_mut(|slot| slot.as_mut().is_some_and(|o| o.paint(dc, ps.rcPaint)));
                EndPaint(hwnd, &ps);
                if !ok {
                    PostQuitMessage(1);
                }
            }
            WM_ERASEBKGND => return 1,
            // DefWindowProc turns a right button release into WM_CONTEXTMENU.
            // Handle both here without altering the native child EDIT's messages.
            WM_CONTEXTMENU => return 0,
            WM_KEYUP if !is_shift_key(wp) => return DefWindowProcW(hwnd, msg, wp, lp),
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_MOUSEMOVE | WM_LBUTTONUP
            | WM_RBUTTONDOWN | WM_RBUTTONDBLCLK | WM_RBUTTONUP | WM_KEYDOWN | WM_KEYUP | WM_MOUSEWHEEL => {
                let at = (lp as i16 as i32, (lp >> 16) as i16 as i32);
                let shift = GetKeyState(VK_SHIFT as i32) < 0;
                let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
                let result = OVERLAY.with_borrow_mut(|slot| {
                    let overlay = slot.as_mut()?;
                    if overlay.ready_to_exit() { return None; }
                    let before = overlay.visual();
                    match msg {
                        WM_RBUTTONDOWN | WM_RBUTTONDBLCLK => overlay.press_right(false),
                        WM_RBUTTONUP => overlay.release_right(),
                        WM_KEYDOWN | WM_KEYUP if is_shift_key(wp) => {
                            if msg == WM_KEYUP || lp & (1 << 30) == 0 {
                                // Use the aggregate state: releasing one Shift
                                // while the other is held keeps the constraint.
                                overlay.shift_changed(shift);
                            }
                        }
                        WM_KEYDOWN => overlay.key(wp as u16,ctrl,shift,lp & (1 << 30) != 0),
                        WM_MOUSEWHEEL => overlay.scroll((wp >> 16) as i16 as i32),
                        _ => overlay.pointer(msg,at,shift),
                    }
                    overlay.changed(before);
                    let right_held = overlay.right_click.held();
                    let done = overlay.ready_to_exit();
                    let drag = overlay.dragging() || overlay.pressed.is_some();
                    Some((overlay.invalidations(), overlay.cursor(), done, drag, right_held))
                });
                if let Some((redraw, cursor, done, drag, right_held)) = result {
                    if done {
                        if msg == WM_RBUTTONUP && GetCapture() == hwnd { ReleaseCapture(); }
                        PostQuitMessage(0);
                    } else {
                        if right_held {
                            if right_click::is_press(msg) { capture_right(hwnd); }
                        } else if drag && matches!(msg, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK) {
                            SetCapture(hwnd);
                        } else if !drag && GetCapture() == hwnd {
                            ReleaseCapture();
                        }
                        SetCursor(LoadCursorW(ptr::null_mut(), cursor));
                        for rect in redraw.into_iter().flatten() {
                            InvalidateRect(hwnd, &rect.native(), 0);
                        }
                    }
                }
            }
            WM_CAPTURECHANGED => capture_lost(hwnd),
            WM_SYSKEYDOWN if wp == VK_ESCAPE as usize => quit_overlay(true),
            WM_KILLFOCUS if IsChild(hwnd,wp as HWND) != 0 => return 0,
            WM_ACTIVATE if (wp & 0xffff) == WA_INACTIVE as usize => quit_overlay(false),
            WM_CLOSE | WM_CANCELMODE | WM_KILLFOCUS | WM_DISPLAYCHANGE
            | WM_DPICHANGED | WM_DESTROY => quit_overlay(false),
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
    0
}
