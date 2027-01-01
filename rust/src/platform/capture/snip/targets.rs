//! Window and screen picking adapted from LingCore/WinShun (MIT, see WINSHUN-NOTICE.txt),
//! revision 52f9611ef1eba3f502a8642884af3e0b978981a3: WindowSnapshot.cpp,
//! Geometry.cpp (hitChain) and CaptureSession.cpp (updateHover, wheel).

use std::ptr;
use windows_sys::Win32::{
    Foundation::{BOOL, HWND, LPARAM, RECT},
    Graphics::{
        Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
        Gdi::{EnumDisplayMonitors, HDC, HMONITOR},
    },
    UI::WindowsAndMessaging::{
        EnumWindows, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetDesktopWindow,
        GetLayeredWindowAttributes, GetShellWindow, GetWindowLongW, GetWindowRect, IsIconic,
        IsWindow, IsWindowVisible, LWA_ALPHA, WS_CHILD, WS_EX_LAYERED, WS_EX_TRANSPARENT,
    },
};

use super::{monitor_info, selection::{Monitor, Point, Rect}};

struct Display {
    pixels: Rect,
    ui: Option<Monitor>,
}

pub(super) struct Targets {
    desktop: Rect, // native virtual desktop; both lists below are client-relative
    monitors: Vec<Display>,
    windows: Vec<Rect>, // front to back
}

impl Targets {
    #[cfg(test)]
    pub(super) fn synthetic(desktop:Rect, window:Rect, displays:&[(Rect, Monitor)]) -> Self {
        let monitors = displays.iter().map(|&(pixels, ui)| Display { pixels, ui: Some(ui) }).collect();
        Self { desktop, monitors, windows: vec![window] }
    }

    /// Once per explicit snip, on the DPI-aware capture thread before the overlay exists.
    pub fn collect(desktop: Rect) -> Self {
        let mut targets = Self { desktop, monitors: Vec::new(), windows: Vec::new() };
        // Both enumerators call back synchronously. No HWND or callback data escapes.
        let data = (&raw mut targets) as LPARAM;
        unsafe {
            EnumDisplayMonitors(ptr::null_mut(), ptr::null(), Some(add_monitor), data);
            EnumWindows(Some(add_window), data);
        }
        targets
    }

    pub fn pick(&self, at: Point, level: u8) -> Option<Rect> {
        let monitor = || self.monitors.iter().find(|m| m.pixels.contains(at)).map(|m| m.pixels);
        match level {
            0 => {
                monitor()?; // reject gaps in non-rectangular display layouts
                self.windows.iter().copied().find(|r| r.contains(at))
            }
            1 => monitor(),
            2 => Some(Rect::new(0, 0, self.desktop.w, self.desktop.h)),
            _ => None,
        }
    }

    pub(super) fn selection_monitor(&self, selection: Rect, current: Monitor) -> Monitor {
        let area = |r: Rect| i64::from(r.w) * i64::from(r.h);
        let mut best = current;
        let (mut best_area, mut current_area) = (0, 0);
        for display in &self.monitors {
            let Some(ui) = display.ui else { continue };
            let overlap = display.pixels.intersect(selection).map_or(0, area);
            if ui.work == current.work && ui.dpi == current.dpi {
                current_area = current_area.max(overlap);
            }
            if overlap > best_area {
                best = ui;
                best_area = overlap;
            }
        }
        // Near the seam keep the current screen until a challenger has a
        // clear lead. In a virtual-desktop gap leave the toolbar on its old
        // screen; switch at once if only other screens contain the selection.
        if current_area > 0 && (best_area - current_area) * 10 <= area(selection) {
            return current;
        }
        best
    }

    fn client_rect(&self, r: RECT) -> Option<Rect> {
        let d = self.desktop;
        let x = r.left.saturating_sub(d.x).max(0);
        let y = r.top.saturating_sub(d.y).max(0);
        let right = r.right.saturating_sub(d.x).min(d.w);
        let bottom = r.bottom.saturating_sub(d.y).min(d.h);
        (x < right && y < bottom).then(|| Rect::new(x, y, right - x, bottom - y))
    }

    fn push_window(&mut self, bounds: RECT) {
        let Some(r) = self.client_rect(bounds) else { return };
        // Keep spanning windows intact but skip ones entirely between displays.
        if self.monitors.iter().any(|m| r.overlaps(m.pixels)) {
            self.windows.push(r);
        }
    }
}

unsafe extern "system" fn add_monitor(monitor: HMONITOR, _: HDC, rect: *mut RECT, data: LPARAM) -> BOOL {
    // With a null DC and clip region, this is the full monitor, not its work area.
    let targets = unsafe { &mut *(data as *mut Targets) };
    if let Some(pixels) = targets.client_rect(unsafe { *rect }) {
        targets.monitors.push(Display { pixels, ui: monitor_info(targets.desktop, monitor) });
    }
    1
}

unsafe extern "system" fn add_window(hwnd: HWND, data: LPARAM) -> BOOL {
    if let Some(bounds) = window_bounds(hwnd) {
        let targets = unsafe { &mut *(data as *mut Targets) };
        targets.push_window(bounds);
    }
    1
}

// Only query USER/DWM state. Never message another window, read titles, inspect
// processes, walk children or ask UI Automation for content.
fn window_bounds(hwnd: HWND) -> Option<RECT> {
    unsafe {
        if hwnd == GetDesktopWindow() || hwnd == GetShellWindow() || IsWindow(hwnd) == 0
            || IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0
            || GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_CHILD != 0
        {
            return None;
        }
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if style & WS_EX_TRANSPARENT != 0 {
            return None;
        }
        if style & WS_EX_LAYERED != 0 {
            let (mut alpha, mut flags) = (255, 0);
            if GetLayeredWindowAttributes(hwnd, ptr::null_mut(), &mut alpha, &mut flags) != 0
                && flags & LWA_ALPHA != 0 && alpha == 0
            {
                return None;
            }
        }
        // Match only system surfaces; never retain the class or use it to identify apps.
        let mut class = [0u16; 32];
        let n = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
        let class = class.get(..n as usize)?;
        if class.is_empty() || ["Progman", "WorkerW", "CursorVisualClass", "SysShadow"]
            .iter().any(|name| name.encode_utf16().eq(class.iter().copied()))
        {
            return None;
        }

        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(
            hwnd, DWMWA_CLOAKED as u32, (&raw mut cloaked).cast(), size_of::<u32>() as u32,
        ) < 0 || cloaked != 0 {
            return None;
        }
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        let result = DwmGetWindowAttribute(
            hwnd, DWMWA_EXTENDED_FRAME_BOUNDS as u32, (&raw mut r).cast(), size_of::<RECT>() as u32,
        );
        if (result < 0 || r.left >= r.right || r.top >= r.bottom) && GetWindowRect(hwnd, &mut r) == 0 {
            return None;
        }
        Some(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn native(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }

    fn staggered() -> Targets {
        let mut targets = Targets {
            desktop: Rect::new(-100, -20, 260, 120),
            monitors: Vec::new(),
            windows: Vec::new(),
        };
        for bounds in [native(-100, -20, 0, 80), native(0, 0, 160, 100)] {
            let pixels = targets.client_rect(bounds).unwrap();
            targets.monitors.push(Display { pixels, ui: None });
        }
        targets
    }

    #[test]
    fn frontmost_hit_uses_exclusive_edges_and_no_desktop_fallback() {
        let mut t = staggered();
        t.push_window(native(-80, 0, -40, 30));
        t.push_window(native(-90, -10, -10, 60));
        assert_eq!(t.pick((20, 20), 0), Some(Rect::new(20, 20, 40, 30)));
        for at in [(60, 20), (20, 50)] {
            assert_eq!(t.pick(at, 0), Some(Rect::new(10, 10, 80, 70)));
        }
        assert_eq!(t.pick((0, 0), 0), None);
    }

    #[test]
    fn spanning_window_then_full_monitor_then_virtual_desktop() {
        let mut t = staggered();
        t.push_window(native(-20, 0, 40, 40));
        for at in [(99, 20), (100, 20)] {
            assert_eq!(t.pick(at, 0), Some(Rect::new(80, 20, 60, 40)));
            assert_eq!(t.pick(at, 2), Some(Rect::new(0, 0, 260, 120)));
        }
        assert_eq!(t.pick((99, 20), 1), Some(Rect::new(0, 0, 100, 100)));
        assert_eq!(t.pick((100, 20), 1), Some(Rect::new(100, 20, 160, 100)));
        assert_eq!(t.pick((260, 20), 1), None);
    }

    #[test]
    fn keyboard_monitor_uses_screen_pixels_and_keeps_current_near_seams_or_gaps() {
        let desktop = Rect::new(-100,-20,260,120);
        let a = Monitor { work: Rect::new(0,12,100,68), dpi:96 };
        let b = Monitor { work: Rect::new(100,60,160,60), dpi:144 };
        let t = Targets::synthetic(desktop,Rect::new(0,0,10,10),&[
            (Rect::new(0,0,100,100),a), (Rect::new(100,20,160,100),b),
        ]);
        for (region, current, expected) in [
            (Rect::new(95,21,10,2),a,a),  // Exact tie; outside B's work area.
            (Rect::new(95,21,10,2),b,b),
            (Rect::new(91,21,20,2),a,a),  // Small B lead; keep A.
            (Rect::new(92,21,20,2),a,b),
            (Rect::new(89,21,20,2),b,b),  // Small reverse move cannot flip back.
            (Rect::new(88,21,20,2),b,a),
            (Rect::new(104,21,12,2),a,b), // B's taskbar is still on B.
            (Rect::new(104,1,12,2),a,a),  // No overlap in the upper-right gap.
            (Rect::new(104,1,12,2),b,b),
        ] {
            let actual = t.selection_monitor(region,current);
            assert_eq!((actual.work,actual.dpi),(expected.work,expected.dpi),"{region:?}");
        }
    }

    #[test]
    fn empty_offscreen_and_gap_only_windows_are_not_stored() {
        let mut t = staggered();
        t.push_window(native(-90, 0, -90, 10));
        t.push_window(native(-120, 0, -100, 40));
        t.push_window(native(0, -20, 160, 0));
        assert!(t.windows.is_empty());
        t.push_window(native(-120, -40, 200, 120));
        assert_eq!(t.pick((259, 119), 0), Some(Rect::new(0, 0, 260, 120)));
        assert_eq!(t.pick((110, 10), 0), None);
        assert_eq!(t.pick((110, 10), 1), None);
    }
}
