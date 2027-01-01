//! An owned top-level window, not a child clipped to the launcher's client rect.
//! Only the initial placement and explicit preview/reset commands move it.
use super::{owned, release_raise};
use std::{mem::zeroed, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST},
    UI::{HiDpi::GetDpiForWindow, Input::KeyboardAndMouse::EnableWindow, WindowsAndMessaging::*},
};

fn rect(hwnd: HWND) -> Option<RECT> {
    let mut r = unsafe { zeroed() };
    (unsafe { GetWindowRect(hwnd, &mut r) } != 0).then_some(r)
}

fn placement(main: RECT, work: RECT, width: i32, height: i32, gap: i32, aside: bool) -> RECT {
    let w = width.min(work.right - work.left);
    let h = height.min(work.bottom - work.top);
    let center_x = main.left + (main.right - main.left - w) / 2;
    let center_y = main.top + (main.bottom - main.top - h) / 2;
    let x = |n: i32| n.clamp(work.left, work.right - w);
    let y = |n: i32| n.clamp(work.top, work.bottom - h);
    let at = |a, b| RECT { left: x(a), top: y(b), right: x(a) + w, bottom: y(b) + h };
    if !aside { return at(center_x, center_y); }
    // Use the side with least overlap, preferring the left (rail) on ties.
    [at(main.left - w - gap, center_y), at(main.right + gap, center_y),
        at(center_x, main.bottom + gap), at(center_x, main.top - h - gap)]
        .into_iter().min_by_key(|r| {
            let dx = (r.right.min(main.right) - r.left.max(main.left)).max(0);
            let dy = (r.bottom.min(main.bottom) - r.top.max(main.top)).max(0);
            i64::from(dx) * i64::from(dy)
        }).unwrap()
}

/// Position in physical desktop coordinates. WM_DPICHANGED may resize the
/// window on the first move back from a display with a different scale.
pub fn position(main: isize, dialog: isize, aside: bool) -> bool {
    let (Some(owner), Some(hwnd)) = (owned(main), owned(dialog)) else { return false; };
    if owner == hwnd || unsafe { GetWindow(hwnd, GW_OWNER) } != owner { return false; }
    let Some(panel) = rect(owner) else { return false; };
    unsafe {
        let mut info: MONITORINFO = zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST), &mut info) == 0 { return false; }
        let dpi = GetDpiForWindow(owner).max(96) as i32;
        let scale = |n| (n * dpi + 48) / 96;
        for _ in 0..2 {
            let Some(old) = rect(hwnd) else { return false; };
            let mut client: RECT = zeroed();
            if GetClientRect(hwnd, &mut client) == 0 { return false; }
            let frame_x = old.right - old.left - (client.right - client.left);
            let frame_y = old.bottom - old.top - (client.bottom - client.top);
            let r = placement(panel, info.rcWork, scale(736) + frame_x, scale(506) + frame_y, scale(12), aside);
            if (old.left, old.top, old.right, old.bottom) == (r.left, r.top, r.right, r.bottom) { break; }
            if SetWindowPos(hwnd, null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER) == 0 { return false; }
        }
    }
    true
}

/// Called outside a GPUI update: SetWindowPos and ShowWindow can synchronously
/// dispatch move/resize/paint. Bind before showing to avoid a taskbar flash.
pub fn present(main: isize, dialog: isize, focus: bool) -> bool {
    let (Some(owner), Some(hwnd)) = (owned(main), owned(dialog)) else { return false; };
    if owner == hwnd { return false; }
    release_raise(main);
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, main);
        if GetWindow(hwnd, GW_OWNER) != owner { return false; }
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        SetWindowLongW(hwnd, GWL_EXSTYLE, (style & !WS_EX_APPWINDOW) as i32);
        if !position(main, dialog, false) { return false; }
        ShowWindow(hwnd, if focus { SW_SHOW } else { SW_SHOWNOACTIVATE });
        if !super::is_visible(dialog) { return false; }
        EnableWindow(owner, 0);
    }
    if focus { super::focus_on_request(dialog); }
    true
}

pub fn enable_main(main: isize) {
    if let Some(owner) = owned(main) { unsafe { EnableWindow(owner, 1); } }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_beside_panel_and_realigns_on_negative_monitor() {
        let work = RECT { left: -1920, top: -180, right: 0, bottom: 860 };
        let main = RECT { left: -1800, top: -100, right: -920, bottom: 496 };
        let r = placement(main, work, 736, 506, 12, true);
        assert_eq!((r.left,r.top,r.right), (-908,-55,-172));
        let r = placement(main, work, 736, 506, 12, false);
        assert_eq!((r.left,r.top), (-1728,-55));
    }

    #[test]
    fn constrained_desktop_exposes_grid_without_losing_controls() {
        let work = RECT { left: 0, top: 40, right: 1366, bottom: 768 };
        let main = RECT { left: 243, top: 90, right: 1123, bottom: 686 };
        let r = placement(main, work, 736, 506, 12, true);
        assert_eq!((r.left, r.right), (0, 736));
        let r = placement(main, work, 1472, 1012, 24, true);
        assert_eq!((r.left,r.top,r.right,r.bottom), (0,40,1366,768));
    }
}
