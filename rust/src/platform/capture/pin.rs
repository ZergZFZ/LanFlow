//! One Win32 thread per pin. Interaction adapted from LingCore/WinShun
//! 52f9611ef1eba3f502a8642884af3e0b978981a3 (MIT, Copyright (c) 2026 LingCore):
//! PinImage.cpp::prepare keeps source pixels; PinWindow.cpp::WM_MOUSEWHEEL
//! accumulates partial notches and setZoom anchors the image at the cursor.
//! Geometry.cpp::zoomSteps/nextZoom/maxZoom supply the percentage ladder
//! and area-based cap, with a native window side limit added here.

use std::{
    cell::Cell,
    io,
    mem::{size_of, zeroed},
    ptr::{null, null_mut},
    sync::{Arc, OnceLock, mpsc},
    thread,
};

use image::RgbaImage;
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
            Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture, VK_ESCAPE},
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

pub fn open(image: Arc<RgbaImage>, x: i32, y: i32) -> Result<(), String> {
    let (width, height) = image.dimensions();
    if width.min(height) == 0 || width.max(height) > i32::MAX as u32 {
        return Err("贴图尺寸无效".into());
    }
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("flickd-pin".into())
        .spawn(move || {
            let pin = Pin {
                image,
                zoom: Cell::new(1.0),
                wheel: Cell::new(0),
                drag: Cell::new(None),
            };
            // `pin` stays in this stack frame through the entire message loop.
            let hwnd = match unsafe { pin.create(x, y) } {
                Ok(hwnd) => hwnd,
                Err(error) => {
                    let _ = tx.send(Err(error));
                    return;
                }
            };
            // Activation can message the caller synchronously. Unblock it first.
            unsafe {
                if tx.send(Ok(())).is_ok() {
                    ShowWindow(hwnd, SW_SHOW);
                    let mut msg = zeroed();
                    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
                // Also handle external WM_QUIT and GetMessage errors.
                if IsWindow(hwnd) != 0 {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    DestroyWindow(hwnd);
                }
            }
        })
        .map_err(|e| format!("无法启动贴图线程：{e}"))?;
    rx.recv().map_err(|_| "贴图线程提前退出".to_string())?
}

struct Pin {
    image: Arc<RgbaImage>,
    zoom: Cell<f64>,
    wheel: Cell<i32>,
    drag: Cell<Option<(i32, i32)>>,
}

impl Pin {
    /// # Safety
    /// The caller must keep `self` alive and unmoved until the HWND is destroyed.
    unsafe fn create(&self, x: i32, y: i32) -> Result<HWND, String> {
        static CLASS: OnceLock<Result<(), String>> = OnceLock::new();
        unsafe {
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let instance = GetModuleHandleW(null());
            let name = w!("FlickD.Rust.Capture.Pin");
            CLASS.get_or_init(|| {
                let class = WNDCLASSW {
                    style: CS_DBLCLKS | CS_HREDRAW | CS_VREDRAW,
                    hInstance: instance,
                    hCursor: LoadCursorW(null_mut(), IDC_SIZEALL),
                    lpszClassName: name,
                    lpfnWndProc: Some(window_proc),
                    ..zeroed()
                };
                if RegisterClassW(&class) == 0 {
                    return Err(format!("无法注册贴图窗口：{}", io::Error::last_os_error()));
                }
                Ok(())
            }).clone()?;
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST, name, w!("FlickD 贴图"), WS_POPUP,
                x, y, self.image.width() as i32, self.image.height() as i32,
                null_mut(), null_mut(), instance, null(),
            );
            if hwnd.is_null() {
                return Err(format!("无法创建贴图窗口：{}", io::Error::last_os_error()));
            }
            // The thread owns `self` until after destruction. Reentrant messages
            // use shared borrows only; never hold a mutable borrow over Win32.
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, self as *const Self as isize);
            if GetWindowLongPtrW(hwnd, GWLP_USERDATA) == 0 {
                DestroyWindow(hwnd);
                return Err("无法初始化贴图窗口".into());
            }
            Ok(hwnd)
        }
    }

    fn paint(&self, hwnd: HWND) {
        // BI_BITFIELDS describes the existing RGBA bytes directly, without a
        // second full-size BGRA allocation or a new bitmap on every wheel tick.
        #[repr(C)]
        struct RgbaDib {
            header: BITMAPINFOHEADER,
            masks: [u32; 3],
        }
        let width = self.image.width() as i32;
        let height = self.image.height() as i32;
        unsafe {
            let dib = RgbaDib {
                header: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_BITFIELDS,
                    ..zeroed()
                },
                masks: [0xff, 0xff00, 0xff0000],
            };
            let mut paint = zeroed();
            let dc = BeginPaint(hwnd, &mut paint);
            let mut area = zeroed();
            if !dc.is_null() && GetClientRect(hwnd, &mut area) != 0 {
                SetStretchBltMode(dc, HALFTONE);
                SetBrushOrgEx(dc, 0, 0, null_mut());
                StretchDIBits(
                    dc, 0, 0, area.right, area.bottom, 0, 0, width, height,
                    self.image.as_raw().as_ptr().cast(), (&raw const dib).cast(),
                    DIB_RGB_COLORS, SRCCOPY,
                );
            }
            EndPaint(hwnd, &paint);
        }
    }

    fn resize(&self, hwnd: HWND, anchor: POINT, zoom: f64) {
        let Some(rect) = bounds(hwnd) else { return };
        let scale = |n: u32| ((n as f64 * zoom).round() as i32).max(1);
        let width = scale(self.image.width());
        let height = scale(self.image.height());
        let x = anchored(rect.left, rect.right, anchor.x, width);
        let y = anchored(rect.top, rect.bottom, anchor.y, height);
        if place(hwnd, anchor, x, y, width, height) {
            self.zoom.set(zoom);
            if self.drag.get().is_some() {
                self.start_drag(hwnd, anchor);
            }
        }
    }

    fn start_drag(&self, hwnd: HWND, cursor: POINT) {
        if let Some(rect) = bounds(hwnd) {
            self.drag.set(Some((cursor.x - rect.left, cursor.y - rect.top)));
            unsafe { SetCapture(hwnd) };
        }
    }

    fn menu(&self, hwnd: HWND, cursor: POINT) {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            let top = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0;
            let check = if top { MF_CHECKED } else { MF_UNCHECKED };
            AppendMenuW(menu, MF_STRING, 1, w!("复制"));
            AppendMenuW(menu, MF_STRING, 2, w!("原尺寸"));
            AppendMenuW(menu, MF_STRING | check, 3, w!("置顶"));
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(menu, MF_STRING, 4, w!("关闭\tEsc"));
            let choice = TrackPopupMenu(
                menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                cursor.x, cursor.y, 0, hwnd, null(),
            );
            DestroyMenu(menu);
            if IsWindow(hwnd) == 0 {
                return;
            }
            match choice {
                1 => {
                    if let Err(error) = super::copy_image(&self.image, hwnd as isize) {
                        let text: Vec<_> = error.encode_utf16().chain([0]).collect();
                        MessageBoxW(hwnd, text.as_ptr(), w!("复制失败"), MB_ICONERROR);
                    }
                }
                2 => {
                    self.wheel.set(0);
                    self.resize(hwnd, cursor, 1.0);
                }
                3 => {
                    let after = if top { HWND_NOTOPMOST } else { HWND_TOPMOST };
                    SetWindowPos(hwnd, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                }
                4 => { DestroyWindow(hwnd); }
                _ => {}
            }
        }
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Pin;
        let Some(pin) = state.as_ref() else {
            return DefWindowProcW(hwnd, msg, wp, lp);
        };
        match msg {
            WM_PAINT => pin.paint(hwnd),
            WM_LBUTTONDOWN => {
                if let Some(point) = cursor() {
                    pin.start_drag(hwnd, point);
                }
            }
            WM_MOUSEMOVE => {
                if let Some((dx, dy)) = pin.drag.get()
                    && GetCapture() == hwnd
                    && let (Some(p), Some(r)) = (cursor(), bounds(hwnd))
                {
                    place(hwnd, p, p.x - dx, p.y - dy, r.right - r.left, r.bottom - r.top);
                }
            }
            WM_LBUTTONUP | WM_CANCELMODE | WM_CAPTURECHANGED => {
                pin.drag.set(None);
                if msg != WM_CAPTURECHANGED && GetCapture() == hwnd {
                    ReleaseCapture();
                }
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            WM_MOUSEWHEEL => {
                let (steps, remainder) = wheel_steps(pin.wheel.get(), (wp >> 16) as i16);
                pin.wheel.set(remainder);
                if steps != 0 {
                    let point = POINT { x: lp as i16 as i32, y: (lp >> 16) as i16 as i32 };
                    let zoom = next_zoom(pin.zoom.get(), steps, pin.image.dimensions());
                    if zoom != pin.zoom.get() {
                        pin.resize(hwnd, point, zoom);
                    }
                }
            }
            WM_RBUTTONUP => {
                if let Some(point) = cursor() {
                    pin.menu(hwnd, point);
                }
            }
            WM_LBUTTONDBLCLK | WM_CLOSE => { DestroyWindow(hwnd); }
            WM_KEYDOWN if wp == VK_ESCAPE as usize => { DestroyWindow(hwnd); }
            WM_NCDESTROY => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                PostQuitMessage(0);
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        0
    }
}

fn cursor() -> Option<POINT> {
    unsafe {
        let mut point = zeroed();
        (GetCursorPos(&mut point) != 0).then_some(point)
    }
}

fn bounds(hwnd: HWND) -> Option<RECT> {
    unsafe {
        let mut rect = zeroed();
        (GetWindowRect(hwnd, &mut rect) != 0).then_some(rect)
    }
}

fn place(hwnd: HWND, p: POINT, mut x: i32, mut y: i32, width: i32, height: i32) -> bool {
    unsafe {
        // A virtual desktop's bounding box can contain gaps between monitors.
        let monitor = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..zeroed() };
        if GetMonitorInfoW(monitor, &mut info) != 0 {
            let work = info.rcWork;
            x = reachable(x, width, work.left, work.right);
            y = reachable(y, height, work.top, work.bottom);
        }
        SetWindowPos(hwnd, null_mut(), x, y, width, height, SWP_NOZORDER | SWP_NOACTIVATE) != 0
    }
}

fn reachable(origin: i32, size: i32, start: i32, end: i32) -> i32 {
    let grip = size.min(24).min(end - start);
    origin.clamp(start.saturating_sub(size - grip), end - grip)
}

fn anchored(start: i32, end: i32, cursor: i32, new_size: i32) -> i32 {
    let old_size = (end - start).max(1) as f64;
    let fraction = (cursor as f64 - start as f64) / old_size;
    (cursor as f64 - fraction * new_size as f64).round() as i32
}

fn wheel_steps(previous: i32, delta: i16) -> (i32, i32) {
    let total = previous + i32::from(delta);
    (total / WHEEL_DELTA as i32, total % WHEEL_DELTA as i32)
}

fn next_zoom(zoom: f64, steps: i32, (width, height): (u32, u32)) -> f64 {
    const PIXEL_LIMIT: f64 = 64.0 * 1024.0 * 1024.0;
    let limit = (PIXEL_LIMIT / (width as f64 * height as f64))
        .sqrt()
        .min(32767.0 / width.max(height) as f64)
        .clamp(1.0, 8.0);
    let mut percent = (zoom * 100.0).round() as i32;
    for _ in 0..steps.unsigned_abs() {
        // At a breakpoint, stepping down uses the interval below the point.
        let interval = match percent - i32::from(steps < 0) {
            ..60 => 5,
            60..300 => 10,
            300..600 => 20,
            _ => 50,
        };
        let next = percent + steps.signum() * interval;
        if next < 10 || next as f64 / 100.0 > limit {
            break;
        }
        percent = next;
    }
    percent as f64 / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_resolution_wheel_preserves_signed_remainder() {
        assert_eq!(wheel_steps(0, 45), (0, 45));
        assert_eq!(wheel_steps(45, -60), (0, -15));
        assert_eq!(wheel_steps(-15, -240), (-2, -15));
        assert_eq!(wheel_steps(90, 160), (2, 10));
    }

    #[test]
    fn zoom_breakpoints_are_reversible_and_bounded() {
        let size = (640, 480);
        for (base, lower, higher) in [
            (0.6, 0.55, 0.7), (1.0, 0.9, 1.1), (3.0, 2.9, 3.2), (6.0, 5.8, 6.5),
        ] {
            assert_eq!(next_zoom(base, -1, size), lower);
            assert_eq!(next_zoom(lower, 1, size), base);
            assert_eq!(next_zoom(base, 1, size), higher);
            assert_eq!(next_zoom(higher, -1, size), base);
        }
        assert_eq!(next_zoom(1.0, -100, size), 0.1);
        assert_eq!(next_zoom(1.0, 100, size), 8.0);
        assert_eq!(next_zoom(1.0, 100, (4096, 4096)), 2.0);
        assert_eq!(next_zoom(1.0, 100, (32000, 100)), 1.0);
    }

    #[test]
    fn zoom_preserves_cursor_pixel_on_negative_monitor() {
        let x = anchored(-1800, -1400, -1700, 600);
        assert_eq!(x, -1850);
        assert_eq!(anchored(x, x + 600, -1700, 400), -1800);
    }

    #[test]
    fn keep_a_grip_on_real_monitor_even_for_oversized_pins() {
        assert_eq!(reachable(-5000, 3000, -1920, 0), -4896);
        assert_eq!(reachable(10, 3000, -1920, 0), -24);
        assert_eq!(reachable(-1000, 3000, -1920, 0), -1000);
        assert_eq!(reachable(-2000, 10, -1920, 0), -1920);
        assert_eq!(reachable(500, 10, -1920, 0), -10);
    }
}
