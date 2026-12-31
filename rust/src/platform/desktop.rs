//! Call window operations on the GPUI window thread, outside rendering: moving
//! the HWND can synchronously dispatch resize and DPI changes back into GPUI.

mod startup;

pub use startup::{set_startup, startup_enabled};

use std::{mem::zeroed, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::{
        Dwm::{
            DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE,
            DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
            DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
        },
        Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
    },
    System::Threading::GetCurrentThreadId,
    UI::{
        Controls::MARGINS,
        Input::KeyboardAndMouse::{
            GetActiveWindow, GetAsyncKeyState, GetFocus, IsWindowEnabled, SetActiveWindow,
            SetFocus, VK_LBUTTON, VK_RBUTTON,
        },
        WindowsAndMessaging::{
            GA_ROOT, GWL_EXSTYLE, GetAncestor, GetCursorPos, GetForegroundWindow, GetWindowLongW,
            GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed,
            SW_HIDE, SW_RESTORE, SW_SHOW, SWP_NOACTIVATE, SWP_NOZORDER, SetForegroundWindow,
            SetWindowPos, ShowWindow, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOPMOST,
            HWND_TOPMOST, HWND_NOTOPMOST, SWP_NOMOVE, SWP_NOSIZE, SWP_NOOWNERZORDER,
        },
    },
};

fn owned(raw: isize) -> Option<HWND> {
    let hwnd = raw as HWND;
    let mut pid = 0;
    unsafe {
        (!hwnd.is_null()
            && GetWindowThreadProcessId(hwnd, &mut pid) == GetCurrentThreadId()
            && pid == std::process::id()
            && GetAncestor(hwnd, GA_ROOT) == hwnd)
            .then_some(hwnd)
    }
}

fn centered(start: i32, end: i32, low: i32, high: i32) -> Option<(i32, i32)> {
    let available = high.checked_sub(low)?;
    let size = end.checked_sub(start)?.min(available);
    (size > 0).then(|| (low + (available - size) / 2, size))
}

fn center_on_pointer(hwnd: HWND) {
    unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        if GetCursorPos(&mut pt) == 0 {
            return;
        }
        let monitor = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut info: MONITORINFO = zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return;
        }
        let work = info.rcWork;
        // GPUI applies WM_DPICHANGED's suggested bounds during SetWindowPos.
        // Re-read the resulting physical size once; don't scale it a second time.
        for _ in 0..2 {
            let mut rect: RECT = zeroed();
            if GetWindowRect(hwnd, &mut rect) == 0 {
                return;
            }
            let Some((x, w)) = centered(rect.left, rect.right, work.left, work.right) else {
                return;
            };
            let Some((y, h)) = centered(rect.top, rect.bottom, work.top, work.bottom) else {
                return;
            };
            if (rect.left, rect.top, rect.right, rect.bottom) == (x, y, x + w, y + h)
                || SetWindowPos(hwnd, null_mut(), x, y, w, h, SWP_NOACTIVATE | SWP_NOZORDER) == 0
            {
                return;
            }
        }
    }
}

// With show=false GPUI defers the normal placement until its own activate(),
// which would synthesize input. Size the hidden HWND without activating it.
pub fn size_hidden(hwnd: isize, width: i32, height: i32) {
    let Some(window) = owned(hwnd) else { return; };
    unsafe {
        if IsWindowVisible(window) != 0 || width <= 0 || height <= 0 { return; }
        let mut info: MONITORINFO = zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        let display = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTONEAREST);
        if GetMonitorInfoW(display, &mut info) == 0 { return; }
        let work = info.rcWork;
        let Some((x,w)) = centered(0,width,work.left,work.right) else { return; };
        let Some((y,h)) = centered(0,height,work.top,work.bottom) else { return; };
        SetWindowPos(window, null_mut(), x, y, w, h, SWP_NOACTIVATE | SWP_NOZORDER);
    }
}

pub fn is_raised(hwnd: isize) -> bool {
    owned(hwnd).is_some_and(|window| unsafe {
        GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0
    })
}

// Raise only the launcher and never attach input queues. Windows may deny
// foreground activation independently of this window's stacking order.
fn set_raised(window: HWND, raised: bool) {
    let after = if raised { HWND_TOPMOST } else { HWND_NOTOPMOST };
    unsafe {
        SetWindowPos(window, after, 0, 0, 0, 0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER);
    }
}

pub fn release_raise(hwnd: isize) {
    if let Some(window) = owned(hwnd) && is_raised(hwnd) { set_raised(window,false); }
}

/// Show and raise the panel. Visibility alone doesn't mean it can receive input.
pub fn show(hwnd: isize, follow_cursor: bool) -> bool {
    let Some(window) = owned(hwnd) else {
        return false;
    };
    unsafe {
        if IsIconic(window) != 0 || (follow_cursor && IsZoomed(window) != 0) {
            ShowWindow(window, SW_RESTORE);
        }
        if follow_cursor {
            center_on_pointer(window);
        }
        if IsWindowVisible(window) == 0 {
            ShowWindow(window, SW_SHOW);
        }
        set_raised(window, true);
    }
    focus_on_request(hwnd)
}

/// Only for a user-requested reveal on the GPUI window thread. A later
/// verification must not restore, move or raise a panel the user has dismissed.
pub fn focus_on_request(hwnd: isize) -> bool {
    // is_visible also verifies process, window thread and top-level ownership.
    if !is_visible(hwnd) {
        return false;
    }
    let window = hwnd as HWND;
    unsafe {
        if IsWindowEnabled(window) == 0 {
            return false;
        }
        if GetForegroundWindow() != window {
            SetForegroundWindow(window);
        }
        // Never use thread-local activation or focus to override a denied request.
        if !is_active(hwnd) {
            return false;
        }
        if GetActiveWindow() != window {
            SetActiveWindow(window);
            if GetActiveWindow() != window || !is_active(hwnd) {
                return false;
            }
        }
        if GetFocus() != window {
            SetFocus(window);
        }
        // Both setters return the previous HWND and can dispatch messages.
        GetFocus() == window && GetActiveWindow() == window && is_active(hwnd)
    }
}

pub fn hide(hwnd: isize) {
    if let Some(window) = owned(hwnd) {
        unsafe { ShowWindow(window, SW_HIDE) };
        release_raise(hwnd);
    }
}

pub fn is_visible(hwnd: isize) -> bool {
    owned(hwnd).is_some_and(|window| unsafe {
        IsWindowVisible(window) != 0 && IsIconic(window) == 0
    })
}

pub fn is_active(hwnd: isize) -> bool {
    is_visible(hwnd) && unsafe { GetForegroundWindow() == hwnd as HWND }
}

fn outside(rect: &RECT, pt: POINT) -> bool {
    pt.x < rect.left || pt.x >= rect.right || pt.y < rect.top || pt.y >= rect.bottom
}

/// Snapshot only: the caller decides whether focus loss should hide the panel.
pub fn outside_click(hwnd: isize) -> bool {
    let Some(window) = owned(hwnd) else {
        return false;
    };
    unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        let mut rect: RECT = zeroed();
        // Only the high bit means down now. Check both physical buttons even
        // when the user has swapped primary and secondary in Windows.
        (GetAsyncKeyState(VK_LBUTTON as i32) < 0 || GetAsyncKeyState(VK_RBUTTON as i32) < 0)
            && GetCursorPos(&mut pt) != 0
            && GetWindowRect(window, &mut rect) != 0
            && outside(&rect, pt)
    }
}

fn attribute(hwnd: HWND, key: i32, value: i32) -> bool {
    unsafe {
        DwmSetWindowAttribute(hwnd, key as u32, (&raw const value).cast(), size_of::<i32>() as u32)
            >= 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backdrop { Solid, Transparent, System, GpuiBlur }

fn transparency_allowed() -> bool {
    use windows_sys::{core::w, Win32::{
        Foundation::ERROR_SUCCESS,
        System::Registry::{HKEY_CURRENT_USER, RegGetValueW, RRF_RT_REG_DWORD},
        UI::{Accessibility::{HIGHCONTRASTW, HCF_HIGHCONTRASTON}, WindowsAndMessaging::{
            SPI_GETHIGHCONTRAST, SystemParametersInfoW, GetSystemMetrics, SM_REMOTESESSION,
        }},
    }};
    unsafe {
        let mut contrast: HIGHCONTRASTW = zeroed();
        contrast.cbSize = size_of::<HIGHCONTRASTW>() as u32;
        if GetSystemMetrics(SM_REMOTESESSION) != 0
            || SystemParametersInfoW(SPI_GETHIGHCONTRAST, contrast.cbSize, (&raw mut contrast).cast(), 0) == 0
            || contrast.dwFlags & HCF_HIGHCONTRASTON != 0 { return false; }
        let mut enabled = 0u32;
        let mut size = size_of::<u32>() as u32;
        let status = RegGetValueW(HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("EnableTransparency"), RRF_RT_REG_DWORD, null_mut(), (&raw mut enabled).cast(), &mut size);
        status == ERROR_SUCCESS && enabled != 0
    }
}

// GPUI's Windows acrylic backend requires build 17763 or later. Only request
// that path on systems predating the public system backdrop API.
fn supports_legacy_blur() -> bool {
    use windows_sys::{core::w, Win32::{Foundation::ERROR_SUCCESS,
        System::Registry::{HKEY_LOCAL_MACHINE, RegGetValueW, RRF_RT_REG_SZ}}};
    let mut build = [0u16; 16];
    let mut size = size_of_val(&build) as u32;
    let status = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE,
        w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"), w!("CurrentBuildNumber"),
        RRF_RT_REG_SZ, null_mut(), build.as_mut_ptr().cast(), &mut size) };
    status == ERROR_SUCCESS && String::from_utf16_lossy(&build).trim_end_matches('\0')
        .parse::<u32>().is_ok_and(|number| (17763..22621).contains(&number))
}

/// Reset any previous GPUI blur before calling; never enable both backends.
pub fn apply_frame(hwnd: isize, dark: bool, glass: bool, blur: bool) -> Backdrop {
    let Some(window) = owned(hwnd) else {
        return Backdrop::Solid;
    };
    attribute(window, DWMWA_USE_IMMERSIVE_DARK_MODE, i32::from(dark));
    attribute(window, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND);
    unsafe {
        let composition = GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_NOREDIRECTIONBITMAP != 0;
        let mut margins: MARGINS = zeroed();
        let eligible = glass && composition && transparency_allowed();
        if eligible && blur && attribute(window, DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_TRANSIENTWINDOW) {
            margins.cxLeftWidth = -1;
            if DwmExtendFrameIntoClientArea(window, &margins) >= 0 {
                return Backdrop::System;
            }
            margins.cxLeftWidth = 0;
        }
        attribute(window, DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_NONE);
        DwmExtendFrameIntoClientArea(window, &margins);
        if eligible {
            if blur && supports_legacy_blur() { return Backdrop::GpuiBlur; }
            return Backdrop::Transparent;
        }
    }
    Backdrop::Solid
}

#[cfg(test)]
mod tests {
    use super::{POINT, RECT, centered, outside};

    #[test]
    fn excludes_right_and_bottom_edges_only() {
        let rect = RECT { left: -320, top: -100, right: -20, bottom: 100 };
        assert!(!outside(&rect, POINT { x: -320, y: -100 }));
        assert!(!outside(&rect, POINT { x: -21, y: 99 }));
        assert!(outside(&rect, POINT { x: -20, y: 99 }));
        assert!(outside(&rect, POINT { x: -21, y: 100 }));
    }

    #[test]
    fn centers_in_signed_work_area_after_dpi_resize() {
        assert_eq!(centered(0, 800, -1920, 0), Some((-1360, 800)));
        assert_eq!(centered(-1360, -160, -1920, 0), Some((-1560, 1200)));
        assert_eq!(centered(-250, 251, 40, 1080), Some((309, 501)));
    }

    #[test]
    fn bounds_oversize_and_rejects_invalid_rects() {
        assert_eq!(centered(100, 2500, -900, -40), Some((-900, 860)));
        assert_eq!(centered(0, 0, 0, 1), None);
        assert_eq!(centered(0, 1, 8, 2), None);
        assert_eq!(centered(i32::MIN, i32::MAX, 0, 1), None);
    }
}
