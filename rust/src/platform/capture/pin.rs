//! One Win32 thread per pin. Interaction adapted from LingCore/WinShun
//! 52f9611ef1eba3f502a8642884af3e0b978981a3 (MIT, Copyright (c) 2026 LingCore):
//! PinImage.cpp::prepare keeps source pixels; PinWindow.cpp::WM_MOUSEWHEEL
//! accumulates partial notches and setZoom anchors the image at the cursor.
//! Geometry.cpp::zoomSteps/nextZoom/maxZoom supply the percentage ladder
//! and area-based cap, with a native window side limit added here. As in
//! PinWindow.cpp::rotate/flip/setOpacity and Geometry.cpp::nextOpacity,
//! turns keep the window center and opacity changes in tenths (20% floor here).

use std::{
    cell::{Cell, RefCell},
    io,
    mem::{size_of, zeroed},
    ptr::{null, null_mut},
    sync::{Arc, OnceLock, mpsc},
    thread,
};

use image::{RgbaImage, imageops};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
            Input::KeyboardAndMouse::{
                 GetCapture, GetKeyState, ReleaseCapture, SetCapture, VK_0, VK_APPS, VK_C, VK_CONTROL,
                 VK_ESCAPE, VK_F10, VK_H, VK_MENU, VK_NUMPAD0, VK_R, VK_SHIFT, VK_V,
            },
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
            let pin = Pin::new(image);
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Transform {
    Rotate,
    Horizontal,
    Vertical,
}

impl Transform {
    fn apply(self, image: &mut Arc<RgbaImage>) {
        // No permanent second bitmap. Flips reuse the buffer unless another
        // owner still needs these pixels; a quarter turn swaps the dimensions.
        match self {
            Self::Rotate => *image = Arc::new(imageops::rotate90(image.as_ref())),
            Self::Horizontal => imageops::flip_horizontal_in_place(Arc::make_mut(image)),
            Self::Vertical => imageops::flip_vertical_in_place(Arc::make_mut(image)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Copy,
    Transform(Transform),
    Zoom(i32),
    ResetZoom,
    Opacity(i32),
    ToggleTop,
    Close,
}

fn shortcut(key: u16, ctrl: bool, shift: bool) -> Option<Command> {
    match (key, ctrl, shift) {
        (VK_ESCAPE, _, _) => Some(Command::Close),
        (VK_C, true, false) => Some(Command::Copy),
        (VK_R, false, false) => Some(Command::Transform(Transform::Rotate)),
        (VK_H, false, false) => Some(Command::Transform(Transform::Horizontal)),
        (VK_V, false, false) => Some(Command::Transform(Transform::Vertical)),
        (VK_0 | VK_NUMPAD0, false, false) => Some(Command::ResetZoom),
        _ => None,
    }
}

fn menu_key(key: u16, ctrl: bool, shift: bool, alt: bool) -> bool {
    !ctrl && !alt && matches!((key, shift), (VK_APPS, false) | (VK_F10, true))
}

#[derive(Default)]
struct MenuGate(Cell<bool>);

impl MenuGate {
    fn run(&self, open: impl FnOnce()) {
        if self.0.replace(true) { return; }
        struct Reset<'a>(&'a Cell<bool>);
        impl Drop for Reset<'_> { fn drop(&mut self) { self.0.set(false); } }
        let _reset = Reset(&self.0);
        open();
    }
}

struct Pin {
    image: RefCell<Arc<RgbaImage>>,
    zoom: Cell<f64>,
    wheel: Cell<i32>,
    opacity: Cell<u8>, // tenths
    opacity_wheel: Cell<i32>,
    drag: Cell<Option<(i32, i32)>>,
    menu_gate: MenuGate,
    menu_key_down: Cell<Option<u16>>,
}

impl Pin {
    fn new(image: Arc<RgbaImage>) -> Self {
        Self {
            image: RefCell::new(image),
            zoom: Cell::new(1.0),
            wheel: Cell::new(0),
            opacity: Cell::new(10),
            opacity_wheel: Cell::new(0),
            drag: Cell::new(None),
            menu_gate: MenuGate::default(),
            menu_key_down: Cell::new(None),
        }
    }

    // Paint and copy always see the same full-resolution orientation. Hold an
    // Arc, never a RefCell guard, across potentially reentrant Win32 calls.
    fn snapshot(&self) -> Arc<RgbaImage> {
        Arc::clone(&self.image.borrow())
    }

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
            let (width, height) = self.image.borrow().dimensions();
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST, name, w!("FlickD 贴图"), WS_POPUP,
                x, y, width as i32, height as i32,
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
        let image = self.snapshot();
        let width = image.width() as i32;
        let height = image.height() as i32;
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
                    image.as_raw().as_ptr().cast(), (&raw const dib).cast(),
                    DIB_RGB_COLORS, SRCCOPY,
                );
            }
            EndPaint(hwnd, &paint);
        }
    }

    fn resize(&self, hwnd: HWND, anchor: Option<POINT>, zoom: f64, (w, h): (u32, u32)) -> bool {
        let Some(rect) = bounds(hwnd) else { return false };
        let scale = |n: u32| ((n as f64 * zoom).round() as i32).max(1);
        let (width, height) = (scale(w), scale(h));
        let (point, x, y) = match anchor {
            Some(p) => (
                p,
                anchored(rect.left, rect.right, p.x, width),
                anchored(rect.top, rect.bottom, p.y, height),
            ),
            None => centered(rect, width, height),
        };
        if !place(hwnd, point, x, y, width, height) {
            return false;
        }
        self.zoom.set(zoom);
        if self.drag.get().is_some() && let Some(p) = cursor() {
            self.start_drag(hwnd, p);
        }
        true
    }

    fn start_drag(&self, hwnd: HWND, cursor: POINT) {
        if let Some(rect) = bounds(hwnd) {
            self.drag.set(Some((cursor.x - rect.left, cursor.y - rect.top)));
            unsafe { SetCapture(hwnd) };
        }
    }

    fn wheel_command(&self, ctrl: bool, delta: i16) -> Option<Command> {
        // Touchpads can send a fraction of a notch before Ctrl changes state.
        let wheel = if ctrl { &self.opacity_wheel } else { &self.wheel };
        let (steps, remainder) = wheel_steps(wheel.get(), delta);
        wheel.set(remainder);
        match (steps, ctrl) {
            (0, _) => None,
            (_, true) => Some(Command::Opacity(steps)),
            (_, false) => Some(Command::Zoom(steps)),
        }
    }

    fn change_opacity(&self, hwnd: HWND, steps: i32) {
        let (tenths, alpha) = next_opacity(self.opacity.get(), steps);
        if tenths == self.opacity.get() {
            return;
        }
        unsafe {
            // Only pay for a layered window's redirected surface while translucent.
            let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            let layered = style & WS_EX_LAYERED != 0;
            if !layered && SetWindowLongW(hwnd, GWL_EXSTYLE, (style | WS_EX_LAYERED) as i32) == 0 {
                return;
            }
            let ok = SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA) != 0;
            if ok {
                self.opacity.set(tenths);
            }
            if (ok && tenths == 10) || (!ok && !layered) {
                SetWindowLongW(hwnd, GWL_EXSTYLE, (style & !WS_EX_LAYERED) as i32);
            }
            if !layered || tenths == 10 {
                InvalidateRect(hwnd, null(), 0);
            }
        }
    }

    fn execute(&self, hwnd: HWND, command: Command, anchor: Option<POINT>) {
        let (w, h) = self.image.borrow().dimensions();
        match command {
            Command::Copy => {
                if let Err(error) = super::copy_image(&self.snapshot(), hwnd as isize) {
                    let text: Vec<_> = error.encode_utf16().chain([0]).collect();
                    unsafe { MessageBoxW(hwnd, text.as_ptr(), w!("复制失败"), MB_ICONERROR) };
                }
            }
            Command::Transform(transform) => {
                if transform == Transform::Rotate && w != h
                    && !self.resize(hwnd, None, self.zoom.get(), (h, w))
                {
                    return;
                }
                transform.apply(&mut self.image.borrow_mut());
                // Square rotations and flips do not cause a WM_SIZE.
                unsafe { InvalidateRect(hwnd, null(), 0) };
            }
            Command::Zoom(steps) => {
                let zoom = next_zoom(self.zoom.get(), steps, (w, h));
                if zoom != self.zoom.get() {
                    self.resize(hwnd, anchor, zoom, (w, h));
                }
            }
            Command::ResetZoom => {
                self.wheel.set(0);
                self.resize(hwnd, anchor, 1.0, (w, h));
            }
            Command::Opacity(steps) => self.change_opacity(hwnd, steps),
            Command::ToggleTop => unsafe {
                let top = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0;
                let after = if top { HWND_NOTOPMOST } else { HWND_TOPMOST };
                SetWindowPos(hwnd, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            },
            Command::Close => unsafe { DestroyWindow(hwnd); },
        }
    }

    fn menu(&self, hwnd: HWND, cursor: POINT) {
        self.menu_gate.run(|| self.show_menu(hwnd, cursor));
    }

    fn show_menu(&self, hwnd: HWND, cursor: POINT) {
        let items = [
            (Some(Command::Copy), w!("复制图片\tCtrl+C")),
            (None, null()),
            (Some(Command::Transform(Transform::Rotate)), w!("顺时针旋转 90°\tR")),
            (Some(Command::Transform(Transform::Horizontal)), w!("水平翻转\tH")),
            (Some(Command::Transform(Transform::Vertical)), w!("垂直翻转\tV")),
            (None, null()),
            (Some(Command::Zoom(1)), w!("放大\t滚轮向上")),
            (Some(Command::Zoom(-1)), w!("缩小\t滚轮向下")),
            (Some(Command::ResetZoom), w!("原尺寸\t0")),
            (Some(Command::Opacity(1)), w!("更不透明\tCtrl+滚轮向上")),
            (Some(Command::Opacity(-1)), w!("更透明\tCtrl+滚轮向下")),
            (None, null()),
            (Some(Command::ToggleTop), w!("置顶")),
            (Some(Command::Close), w!("关闭\tEsc")),
        ];
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            let top = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0;
            for (i, &(command, label)) in items.iter().enumerate() {
                let flags = match command {
                    None => MF_SEPARATOR,
                    Some(Command::ToggleTop) if top => MF_STRING | MF_CHECKED,
                    Some(Command::Opacity(steps))
                        if next_opacity(self.opacity.get(), steps).0 == self.opacity.get() =>
                    {
                        MF_STRING | MF_GRAYED
                    }
                    _ => MF_STRING,
                };
                AppendMenuW(menu, flags, i + 1, label);
            }
            let choice = TrackPopupMenu(
                menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                cursor.x, cursor.y, 0, hwnd, null(),
            );
            DestroyMenu(menu);
            if choice > 0 && IsWindow(hwnd) != 0
                && let Some(&(Some(command), _)) = items.get(choice as usize - 1)
            {
                self.execute(hwnd, command, Some(cursor));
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
                // MK_CONTROL is behind windows-sys's optional SystemServices feature.
                const MK_CONTROL: usize = 0x0008;
                if let Some(command) = pin.wheel_command(wp & MK_CONTROL != 0, (wp >> 16) as i16) {
                    let point = POINT { x: lp as i16 as i32, y: (lp >> 16) as i16 as i32 };
                    pin.execute(hwnd, command, Some(point));
                }
            }
            WM_RBUTTONUP => {
                if let Some(point) = cursor() {
                    pin.menu(hwnd, point);
                }
            }
            WM_CONTEXTMENU => {
                // Pointer menus are handled by WM_RBUTTONUP above; only the
                // keyboard sentinel is accepted here to avoid a second popup.
                if lp == -1 && let Some(point) = keyboard_menu_point(hwnd) { pin.menu(hwnd, point); }
            }
            WM_LBUTTONDBLCLK | WM_CLOSE => { DestroyWindow(hwnd); }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
                let shift = GetKeyState(VK_SHIFT as i32) < 0;
                let alt = GetKeyState(VK_MENU as i32) < 0;
                if menu_key(wp as u16, ctrl, shift, alt) {
                    // Consume both initial and repeated keydowns so DefWindowProc
                    // cannot generate a duplicate WM_CONTEXTMENU for the shortcut.
                    pin.menu_key_down.set(Some(wp as u16));
                    if lp & (1 << 30) == 0 && let Some(point) = keyboard_menu_point(hwnd) { pin.menu(hwnd, point); }
                    return 0;
                }
                if msg == WM_SYSKEYDOWN { return DefWindowProcW(hwnd, msg, wp, lp); }
                let Some(command) = shortcut(wp as u16, ctrl, shift) else {
                    return DefWindowProcW(hwnd, msg, wp, lp);
                };
                // Ignore auto-repeat, especially for large rotations and copies.
                if lp & (1 << 30) == 0 {
                    pin.execute(hwnd, command, None);
                }
            }
            WM_KEYUP | WM_SYSKEYUP if pin.menu_key_down.get() == Some(wp as u16) => {
                pin.menu_key_down.set(None);
                return 0;
            }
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

fn keyboard_menu_point(hwnd: HWND) -> Option<POINT> {
    let hit = bounds(hwnd)?;
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..zeroed() };
        let work = (GetMonitorInfoW(monitor, &mut info) != 0).then_some(info.rcWork);
        Some(menu_anchor(hit, work))
    }
}

fn menu_anchor(rect: RECT, work: Option<RECT>) -> POINT {
    let (mut point, _, _) = centered(rect, 0, 0);
    if let Some(work) = work && work.left < work.right && work.top < work.bottom {
        point.x = point.x.clamp(work.left, work.right - 1);
        point.y = point.y.clamp(work.top, work.bottom - 1);
    }
    point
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

fn centered(rect: RECT, width: i32, height: i32) -> (POINT, i32, i32) {
    // Keep the same physical center pixel even across odd/even size changes.
    let point = POINT {
        x: rect.left + (rect.right - rect.left) / 2,
        y: rect.top + (rect.bottom - rect.top) / 2,
    };
    (point, point.x - width / 2, point.y - height / 2)
}

fn next_opacity(tenths: u8, steps: i32) -> (u8, u8) {
    let value = (i32::from(tenths) + steps).clamp(2, 10);
    (value as u8, ((value * 255 + 5) / 10) as u8)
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
    fn orientation_is_lossless_and_flips_follow_the_displayed_axes() {
        let source = Arc::new(RgbaImage::from_fn(3, 2, |x, y| {
            let n = (3 * y + x + 1) as u8;
            image::Rgba([n, 10 + n, 20 + n, 255 - n])
        }));
        let pin = Pin::new(source.clone());
        let values = || pin.snapshot().pixels().map(|p| p[0]).collect::<Vec<_>>();
        Transform::Rotate.apply(&mut pin.image.borrow_mut());
        assert_eq!(pin.snapshot().dimensions(), (2, 3));
        assert_eq!(values(), [4, 1, 5, 2, 6, 3]);
        let buffer = pin.snapshot().as_raw().as_ptr();
        Transform::Horizontal.apply(&mut pin.image.borrow_mut());
        assert_eq!(values(), [1, 4, 2, 5, 3, 6]);
        Transform::Vertical.apply(&mut pin.image.borrow_mut());
        assert_eq!(values(), [3, 6, 2, 5, 1, 4]);
        assert_eq!(pin.snapshot().as_raw().as_ptr(), buffer);
        Transform::Rotate.apply(&mut pin.image.borrow_mut());
        assert_eq!(pin.snapshot(), source);
    }

    #[test]
    fn shared_pixels_are_not_modified_by_a_flip() {
        let mut image = Arc::new(RgbaImage::from_fn(2, 1, |x, _| image::Rgba([x as u8; 4])));
        let source = image.clone();
        Transform::Horizontal.apply(&mut image);
        assert_eq!(source.get_pixel(0, 0)[0], 0);
        assert_eq!(image.get_pixel(0, 0)[0], 1);
    }

    #[test]
    fn opacity_is_clamped_and_wheel_modes_do_not_share_partial_steps() {
        assert_eq!(next_opacity(10, -1), (9, 230));
        assert_eq!(next_opacity(9, -100), (2, 51));
        assert_eq!(next_opacity(2, 100), (10, 255));
        let pin = Pin::new(Arc::new(RgbaImage::new(1, 1)));
        assert_eq!(pin.wheel_command(false, 90), None);
        assert_eq!(pin.wheel_command(true, -60), None);
        assert_eq!(pin.wheel_command(false, 30), Some(Command::Zoom(1)));
        assert_eq!(pin.wheel_command(true, -60), Some(Command::Opacity(-1)));
    }

    #[test]
    fn keyboard_commands_match_their_modifiers() {
        assert_eq!(shortcut(VK_C, true, false), Some(Command::Copy));
        assert_eq!(shortcut(VK_C, false, false), None);
        assert_eq!(shortcut(VK_V, true, false), None);
        assert_eq!(shortcut(VK_R, false, true), None);
        for key in [VK_0, VK_NUMPAD0] {
            assert_eq!(shortcut(key, false, false), Some(Command::ResetZoom));
        }
        for (key, transform) in [(VK_R, Transform::Rotate), (VK_H, Transform::Horizontal),
                                 (VK_V, Transform::Vertical)] {
            assert_eq!(shortcut(key, false, false), Some(Command::Transform(transform)));
        }
    }

    #[test]
    fn pin_menu_keyboard_shortcuts_anchor_on_screen_and_reject_reentry() {
        assert!(menu_key(VK_APPS, false, false, false));
        assert!(menu_key(VK_F10, false, true, false));
        assert!(!menu_key(VK_F10, false, false, false));
        assert!(!menu_key(VK_F10, true, true, false));
        assert!(!menu_key(VK_APPS, false, false, true));
        let rect = RECT { left: -2000, top: 0, right: -1900, bottom: 100 };
        let work = RECT { left: -1920, top: 0, right: 0, bottom: 1080 };
        let anchor = menu_anchor(rect, Some(work));
        assert_eq!((anchor.x,anchor.y),(-1920,50));
        let gate = MenuGate::default();
        let calls = Cell::new(0);
        gate.run(|| { calls.set(1); gate.run(|| panic!("duplicate menu")); });
        gate.run(|| calls.set(calls.get()+1));
        assert_eq!(calls.get(),2);
    }

    #[test]
    fn rotations_keep_the_center_without_drift_on_a_negative_monitor() {
        let before = RECT { left: -990, top: -100, right: -689, bottom: 100 };
        let (center, x, y) = centered(before, 200, 301);
        assert_eq!((center.x, center.y), (-840, 0));
        let after = RECT { left: x, top: y, right: x + 200, bottom: y + 301 };
        let (_, left, top) = centered(after, 301, 200);
        assert_eq!((left, top), (before.left, before.top));
    }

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
