//! Call window operations on the GPUI window thread, outside rendering: moving
//! the HWND can synchronously dispatch resize and DPI changes back into GPUI.

mod startup;
pub mod preferences;

pub use startup::{set_startup, startup_enabled, startup_status};

use std::{mem::zeroed, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::{
        Dwm::{
            DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE,
            DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_USE_IMMERSIVE_DARK_MODE,
            DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND,
            DwmExtendFrameIntoClientArea, DwmIsCompositionEnabled, DwmSetWindowAttribute,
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
            && (outside(&rect, pt) || outside_acrylic_client(window, &rect, pt))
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

/// Native keeps the compositor's own backdrop/clip. On older Windows a GPU
/// edge also needs a native guard against the competing square system frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PanelEdge {
    #[default]
    Square,
    Gpu,
    Native,
    LegacyAcrylic,
}

/// Shared with the GPUI frame. This is physical window chrome expressed at 96 DPI.
pub const PANEL_RADIUS: f32 = 12.;

/// Physical client outline and non-client resize insets, relative to the HWND.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PanelBounds {
    width: i32,
    height: i32,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    dpi: u32,
    maximized: bool,
}

impl PanelBounds {
    pub fn current(raw: isize) -> Option<Self> {
        let hwnd = owned(raw)?;
        Self::current_with_origin(hwnd).map(|(bounds, _)| bounds)
    }

    fn current_with_origin(hwnd: HWND) -> Option<(Self, POINT)> {
        use windows_sys::Win32::{Graphics::Gdi::ClientToScreen,
            UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::GetClientRect}};
        unsafe {
            if IsIconic(hwnd) != 0 { return None; }
            let mut outer: RECT = zeroed();
            let mut client: RECT = zeroed();
            let mut origin: POINT = zeroed();
            if GetWindowRect(hwnd, &mut outer) == 0 || GetClientRect(hwnd, &mut client) == 0
                || ClientToScreen(hwnd, &mut origin) == 0 { return None; }
            let left = origin.x - outer.left;
            let top = origin.y - outer.top;
            let dpi = GetDpiForWindow(hwnd);
            (dpi != 0 && client.right > 0 && client.bottom > 0).then_some((Self {
                width: outer.right - outer.left, height: outer.bottom - outer.top,
                left, top, right: left + client.right, bottom: top + client.bottom,
                dpi, maximized: IsZoomed(hwnd) != 0,
            }, POINT { x: outer.left, y: outer.top }))
        }
    }

    pub fn client_size(self) -> (i32, i32) { (self.right - self.left, self.bottom - self.top) }
    pub fn scale(self) -> f32 { self.dpi as f32 / 96. }
    pub fn maximized(self) -> bool { self.maximized }

    fn physical_radius(self) -> f32 { PANEL_RADIUS * self.scale() }

    /// A scanline region preserving all nonzero GPU coverage. Only the GPU
    /// path can keep outside resize bands invisible: GPUI's Win10 acrylic
    /// accent colors every pixel in the HWND region, including those bands.
    fn window_chrome_region(self, clip: ChromeClip) -> windows_sys::Win32::Graphics::Gdi::HRGN {
        use windows_sys::Win32::Graphics::Gdi::*;
        if self.maximized {
            return unsafe { CreateRectRgn(self.left, self.top, self.right, self.bottom) };
        }
        let radius = self.physical_radius();
        let (w, h) = self.client_size();
        if w < 2 * radius.ceil() as i32 || h < 2 * radius.ceil() as i32 { return null_mut(); }
        let row_inset: Vec<i32> = (0..radius.ceil() as i32)
            .map(|y| (0..radius.ceil() as i32).find(|&x| corner_coverage(radius, x, y) > 0.).unwrap_or_default())
            .collect();
        let tangent = row_inset[0];
        let mut rows: Vec<RECT> = Vec::new();
        let (top, bottom) = if clip == ChromeClip::ClientOnly { (self.top, self.bottom) } else { (0, self.height) };
        for y in top..bottom {
            let client_y = y - self.top;
            let from_edge = client_y.min(h - 1 - client_y);
            let (left, right) = if from_edge < 0 {
                // Top/bottom native resize band. Keep it out of both empty
                // arcs, including the projected straight lines outside them.
                (self.left + tangent, self.right - tangent)
            } else if clip == ChromeClip::WithResizeBands && from_edge >= tangent {
                // Left/right native resize band, including at the tangent.
                (0, self.width)
            } else {
                let inset = row_inset.get(from_edge as usize).copied().unwrap_or(0);
                (self.left + inset, self.right - inset)
            };
            if let Some(last) = rows.last_mut() && last.left == left && last.right == right {
                last.bottom = y + 1;
            } else {
                rows.push(RECT { left, top: y, right, bottom: y + 1 });
            }
        }
        if rows.is_empty() { return null_mut(); }

        let header_size = size_of::<RGNDATAHEADER>();
        let rect_bytes = size_of_val(rows.as_slice());
        let bytes = header_size + rect_bytes;
        let header = RGNDATAHEADER {
            dwSize: header_size as u32, iType: RDH_RECTANGLES,
            nCount: rows.len() as u32, nRgnSize: rect_bytes as u32,
            rcBound: if clip == ChromeClip::ClientOnly {
                RECT { left: self.left, top: self.top, right: self.right, bottom: self.bottom }
            } else { RECT { left: 0, top: 0, right: self.width, bottom: self.height } },
        };
        // RGNDATA is a C header followed inline by sorted nonoverlapping RECTs.
        // Both types have u32 alignment; storage lives through the Win32 call.
        let mut data = vec![0u32; bytes.div_ceil(size_of::<u32>())];
        unsafe {
            let ptr = data.as_mut_ptr();
            ptr.cast::<RGNDATAHEADER>().write(header);
            ptr.cast::<u8>().add(header_size).cast::<RECT>().copy_from_nonoverlapping(rows.as_ptr(), rows.len());
            ExtCreateRegion(null_mut(), bytes as u32, ptr.cast())
        }
    }

    pub fn constrain_window_chrome(self, raw: isize) {
        self.constrain_panel_window_chrome(raw, PanelEdge::Gpu);
    }

    pub fn constrain_panel_window_chrome(self, raw: isize, edge: PanelEdge) {
        use windows_sys::Win32::Graphics::Gdi::*;
        use windows_sys::Win32::UI::WindowsAndMessaging::{RemovePropW, SetPropW};
        let Some(hwnd) = owned(raw) else { return; };
        let Some(clip) = ChromeClip::for_edge(edge) else { return; };
        if !legacy_chrome() || (self.maximized && clip != ChromeClip::ClientOnly) { return; }
        // Don't steal a pre-existing region owned by a different subsystem.
        let previous = window_region_mode(hwnd);
        let mut box_rect: RECT = unsafe { zeroed() };
        if previous.is_none() && unsafe { GetWindowRgnBox(hwnd, &mut box_rect) } != 0 { return; }
        let region = self.window_chrome_region(clip);
        if region.is_null() { return; }
        if previous != Some(clip) && unsafe { SetPropW(hwnd, CHROME_REGION_PROP, clip as usize as _) } == 0 {
            unsafe { DeleteObject(region); }
            return;
        }
        // DWM or comctl32 failure must not restore a square acrylic backing.
        // The region still protects the arcs, and smoke reports NC separately.
        let suppressed = install_chrome_suppression(hwnd);
        // USER owns the region on success only.
        if unsafe { SetWindowRgn(hwnd, region, 1) } == 0 {
            unsafe { DeleteObject(region); }
            if let Some(previous) = previous {
                unsafe { SetPropW(hwnd, CHROME_REGION_PROP, previous as usize as _); }
            } else {
                unsafe { RemovePropW(hwnd, CHROME_REGION_PROP); }
                if suppressed { remove_chrome_suppression(hwnd); }
            }
        }
    }

    fn matches_window_chrome(self, region: windows_sys::Win32::Graphics::Gdi::HRGN, clip: ChromeClip) -> bool {
        use windows_sys::Win32::Graphics::Gdi::{GetRgnBox, PtInRegion};
        if clip == ChromeClip::ClientOnly {
            let mut rect: RECT = unsafe { zeroed() };
            if unsafe { GetRgnBox(region, &mut rect) } == 0
                || (rect.left, rect.top, rect.right, rect.bottom) != (self.left, self.top, self.right, self.bottom) {
                return false;
            }
            // The bounding-box check excludes the *entire* non-client area.
            // For a maximized acrylic surface the region is exactly that box.
            if self.maximized { return true; }
        }
        let (l, t, r, b) = (self.left, self.top, self.right - 1, self.bottom - 1);
        let corners = [(l, t, 1, 1), (r, t, -1, 1), (l, b, 1, -1), (r, b, -1, -1)];
        let inside = |x, y| unsafe { PtInRegion(region, x, y) != 0 };
        let radius = self.physical_radius();
        let extent = radius.ceil() as i32;
        let mut partial = 0;
        for (ox, oy, sx, sy) in corners {
            if inside(ox, oy) { return false; }
            for y in 0..extent {
                for x in 0..extent {
                    let aa = corner_coverage(radius, x, y);
                    if inside(ox + sx * x, oy + sy * y) != (aa > 0.) { return false; }
                    partial += usize::from(aa > 0. && aa < 1.);
                }
            }
            // User screenshot: a vertical and horizontal 1px line met at the
            // old square. Test both arms projected out through the entire
            // non-client span, not just the GPU corner's first pixel.
            let outside_x = if sx > 0 { ox } else { self.width - ox - 1 };
            let outside_y = if sy > 0 { oy } else { self.height - oy - 1 };
            for along in (0..extent).take_while(|&d| corner_coverage(radius, d, 0) <= 0.) {
                for n in 0..=outside_x {
                    if inside(ox - sx * n, oy + sy * along) { return false; }
                }
                for n in 0..=outside_y {
                    if inside(ox + sx * along, oy - sy * n) { return false; }
                }
            }
        }
        let mid_x = (l + r) / 2;
        let mid_y = (t + b) / 2;
        partial > 0 && inside(mid_x, mid_y)
            && if clip == ChromeClip::ClientOnly {
                inside(l, mid_y) && inside(r, mid_y) && inside(mid_x, t) && inside(mid_x, b)
            } else {
                inside(0, mid_y) && inside(self.width - 1, mid_y)
                    && inside(mid_x, 0) && inside(mid_x, self.height - 1)
            }
    }

    /// Check the real HWND independently of the GPUI paint measurement.
    /// Check both edges and preserved resize bands, not just the region kind.
    pub fn matches_region(self, raw: isize, clipped: bool) -> bool {
        self.matches_panel_region(raw, PanelEdge::Gpu, clipped)
    }

    pub fn matches_panel_region(self, raw: isize, edge: PanelEdge, clipped: bool) -> bool {
        use windows_sys::Win32::Graphics::Gdi::*;
        let Some(hwnd) = owned(raw) else { return false; };
        unsafe {
            let region = CreateRectRgn(0, 0, 0, 0);
            if region.is_null() { return false; }
            let kind = GetWindowRgn(hwnd, region);
            let valid = if clipped {
                ChromeClip::for_edge(edge).is_some_and(|clip| {
                    let expected_kind = if self.maximized && clip == ChromeClip::ClientOnly { SIMPLEREGION } else { COMPLEXREGION };
                    kind == expected_kind && window_region_mode(hwnd) == Some(clip) && self.matches_window_chrome(region, clip)
                })
            } else { kind == 0 }; // ERROR: no region was assigned to this HWND.
            DeleteObject(region);
            valid
        }
    }
}

/// Matches the pinned D3D quad shader's `saturate(0.5 - outer_sdf)` at the
/// device pixel center. Its positive subpixel weights must reach DComp intact.
fn corner_coverage(radius: f32, x: i32, y: i32) -> f32 {
    let (dx, dy) = (radius - x as f32 - 0.5, radius - y as f32 - 0.5);
    let (x, y) = (dx.max(0.), dy.max(0.));
    0.5 - ((x * x + y * y).sqrt() + dx.max(dy).min(0.) - radius)
}

pub fn needs_window_region(raw: isize, edge: PanelEdge) -> bool {
    matches!(edge, PanelEdge::Gpu | PanelEdge::LegacyAcrylic)
        && legacy_chrome() && owned(raw).is_some()
}

const CHROME_SUBCLASS: usize = 0x464c_5236;
const CHROME_REGION_PROP: windows_sys::core::PCWSTR = windows_sys::core::w!("FlickD.WindowChrome.R6");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
enum ChromeClip { WithResizeBands = 1, ClientOnly = 2 }

impl ChromeClip {
    fn for_edge(edge: PanelEdge) -> Option<Self> {
        match edge {
            PanelEdge::Gpu => Some(Self::WithResizeBands),
            PanelEdge::LegacyAcrylic => Some(Self::ClientOnly),
            _ => None,
        }
    }
}

fn window_region_mode(hwnd: HWND) -> Option<ChromeClip> {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetPropW;
    match unsafe { GetPropW(hwnd, CHROME_REGION_PROP) as usize } {
        1 => Some(ChromeClip::WithResizeBands),
        2 => Some(ChromeClip::ClientOnly),
        _ => None,
    }
}

fn outside_acrylic_client(hwnd: HWND, outer: &RECT, screen: POINT) -> bool {
    if window_region_mode(hwnd) != Some(ChromeClip::ClientOnly) { return false; }
    let Some((bounds, _)) = PanelBounds::current_with_origin(hwnd) else { return false; };
    let (x, y) = (screen.x - outer.left, screen.y - outer.top);
    !acrylic_contains(bounds, x, y)
}

fn acrylic_contains(bounds: PanelBounds, x: i32, y: i32) -> bool {
    let (dx, dy) = ((x - bounds.left).min(bounds.right - 1 - x), (y - bounds.top).min(bounds.bottom - 1 - y));
    dx >= 0 && dy >= 0 && (bounds.maximized || corner_coverage(bounds.physical_radius(), dx, dy) > 0.)
}

// No application pointers or callbacks are retained. GPUI/DefWindowProc still
// handles sizing; acrylic redirects only its thin inner perimeter to resize.
unsafe extern "system" fn suppress_chrome_paint(
    hwnd: HWND, message: u32, wparam: usize, lparam: isize, id: usize, _: usize,
) -> isize {
    use windows_sys::Win32::UI::{Shell::{DefSubclassProc, RemoveWindowSubclass},
        WindowsAndMessaging::{RemovePropW, WM_NCACTIVATE, WM_NCDESTROY, WM_NCHITTEST, WM_NCPAINT}};
    unsafe {
        match message {
            WM_NCPAINT => 0,
            WM_NCACTIVATE => DefSubclassProc(hwnd, message, wparam, -1),
            WM_NCHITTEST => {
                let hit = DefSubclassProc(hwnd, message, wparam, lparam);
                round_resize_hit(hwnd, hit, lparam)
            }
            WM_NCDESTROY => {
                RemovePropW(hwnd, CHROME_REGION_PROP);
                RemoveWindowSubclass(hwnd, Some(suppress_chrome_paint), id);
                DefSubclassProc(hwnd, message, wparam, lparam)
            }
            _ => DefSubclassProc(hwnd, message, wparam, lparam),
        }
    }
}

fn round_resize_hit(hwnd: HWND, hit: isize, lparam: isize) -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GWL_STYLE, HTBOTTOM, HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, WS_THICKFRAME};
    let Some(clip) = window_region_mode(hwnd) else { return hit; };
    let native_resize = matches!(hit as u32, HTLEFT | HTRIGHT | HTTOP | HTBOTTOM);
    let acrylic_perimeter = clip == ChromeClip::ClientOnly && matches!(hit as u32, HTCLIENT | HTCAPTION);
    if !(native_resize || acrylic_perimeter)
        || unsafe { GetWindowLongW(hwnd, GWL_STYLE) as u32 } & WS_THICKFRAME == 0 { return hit; }
    let Some((bounds, origin)) = PanelBounds::current_with_origin(hwnd) else { return hit; };
    if bounds.maximized { return hit; }
    // WM_NCHITTEST packs signed screen coordinates (including negative monitors).
    let x = lparam as i16 as i32 - origin.x;
    let y = (lparam >> 16) as i16 as i32 - origin.y;
    if acrylic_perimeter { acrylic_resize_hit(bounds, hit as u32, x, y) as isize }
    else { diagonal_resize_hit(bounds, hit as u32, x, y) as isize }
}

fn acrylic_resize_hit(bounds: PanelBounds, hit: u32, x: i32, y: i32) -> u32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{HTBOTTOM, HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT, HTTOP};
    if bounds.maximized || !matches!(hit, HTCLIENT | HTCAPTION) || !acrylic_contains(bounds, x, y) { return hit; }
    let (left, top, right, bottom) = (x - bounds.left, y - bounds.top, bounds.right - 1 - x, bounds.bottom - 1 - y);
    // Dedicated ~4 DIP inner perimeter: the main panel's outer gutters keep
    // real controls clear. Directional corner reach follows the same arc as
    // R6. Pixels outside the arc are never promoted to resize handles.
    let grab = (4. * bounds.scale()).round() as i32;
    let hit = if left < grab { HTLEFT }
        else if right < grab { HTRIGHT }
        else if top < grab { HTTOP }
        else if bottom < grab { HTBOTTOM }
        else { return hit; };
    diagonal_resize_hit(bounds, hit, x, y)
}

/// Query the real hit-test procedure with no cursor movement, buttons, or
/// activation. Call only on the owning window thread, outside a GPUI update.
pub fn probe_acrylic_resize(raw: isize) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_NCHITTEST};
    let Some(hwnd) = owned(raw) else { return false; };
    let Some((bounds, origin)) = PanelBounds::current_with_origin(hwnd) else { return false; };
    if bounds.maximized || window_region_mode(hwnd) != Some(ChromeClip::ClientOnly) { return false; }
    acrylic_resize_probes(bounds).into_iter().all(|(x, y, expected)| {
        let (Ok(x), Ok(y)) = (i16::try_from(origin.x + x), i16::try_from(origin.y + y)) else { return false; };
        let pos = (x as u16 as u32 | (y as u16 as u32) << 16) as isize;
        unsafe { SendMessageW(hwnd, WM_NCHITTEST, 0, pos) as u32 == expected }
    })
}

fn acrylic_resize_probes(bounds: PanelBounds) -> [(i32, i32, u32); 8] {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let (l, t, r, b) = (bounds.left, bounds.top, bounds.right - 1, bounds.bottom - 1);
    let (mx, my) = ((l + r) / 2, (t + b) / 2);
    let radius = bounds.physical_radius();
    let c = (0..radius.ceil() as i32).find(|&y| corner_coverage(radius, 0, y) >= 1.)
        .unwrap_or(radius.ceil() as i32 - 1);
    [(l, my, HTLEFT), (r, my, HTRIGHT), (mx, t, HTTOP), (mx, b, HTBOTTOM),
        (l, t + c, HTTOPLEFT), (r, t + c, HTTOPRIGHT), (l, b - c, HTBOTTOMLEFT), (r, b - c, HTBOTTOMRIGHT)]
}

fn diagonal_resize_hit(bounds: PanelBounds, hit: u32, x: i32, y: i32) -> u32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT,
        HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT};
    let distance = bounds.physical_radius().ceil() as i32;
    let near_left = x < bounds.left + distance;
    let near_right = x >= bounds.right - distance;
    let near_top = y < bounds.top + distance;
    let near_bottom = y >= bounds.bottom - distance;
    match hit {
        HTLEFT if near_top => HTTOPLEFT,
        HTLEFT if near_bottom => HTBOTTOMLEFT,
        HTRIGHT if near_top => HTTOPRIGHT,
        HTRIGHT if near_bottom => HTBOTTOMRIGHT,
        HTTOP if near_left => HTTOPLEFT,
        HTTOP if near_right => HTTOPRIGHT,
        HTBOTTOM if near_left => HTBOTTOMLEFT,
        HTBOTTOM if near_right => HTBOTTOMRIGHT,
        _ => hit,
    }
}

fn has_chrome_subclass(hwnd: HWND) -> bool {
    use windows_sys::Win32::UI::Shell::GetWindowSubclass;
    let mut data = 0;
    unsafe { GetWindowSubclass(hwnd, Some(suppress_chrome_paint), CHROME_SUBCLASS, &mut data) != 0 }
}

fn install_chrome_suppression(hwnd: HWND) -> bool {
    use windows_sys::Win32::{Graphics::Dwm::{DWMNCRP_DISABLED, DWMWA_NCRENDERING_POLICY},
        UI::Shell::{RemoveWindowSubclass, SetWindowSubclass}};
    if has_chrome_subclass(hwnd) { return true; }
    // On Win10, the Win11 border-color attribute is unavailable. Disable
    // only this HWND's native painting; the system may also remove its shadow.
    if unsafe { SetWindowSubclass(hwnd, Some(suppress_chrome_paint), CHROME_SUBCLASS, 0) } == 0 {
        return false;
    }
    if attribute(hwnd, DWMWA_NCRENDERING_POLICY, DWMNCRP_DISABLED) { return true; }
    unsafe { RemoveWindowSubclass(hwnd, Some(suppress_chrome_paint), CHROME_SUBCLASS); }
    false
}

fn remove_chrome_suppression(hwnd: HWND) {
    use windows_sys::Win32::{Graphics::Dwm::{DWMNCRP_USEWINDOWSTYLE, DWMWA_NCRENDERING_POLICY},
        UI::Shell::RemoveWindowSubclass};
    if has_chrome_subclass(hwnd) {
        unsafe { RemoveWindowSubclass(hwnd, Some(suppress_chrome_paint), CHROME_SUBCLASS); }
        attribute(hwnd, DWMWA_NCRENDERING_POLICY, DWMNCRP_USEWINDOWSTYLE);
    }
}

pub fn window_chrome_suppressed(raw: isize) -> bool {
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_NCRENDERING_ENABLED, DwmGetWindowAttribute};
    owned(raw).is_some_and(|hwnd| {
        let mut nc_enabled = 1i32;
        has_chrome_subclass(hwnd) && unsafe {
            DwmGetWindowAttribute(hwnd, DWMWA_NCRENDERING_ENABLED as u32,
                (&raw mut nc_enabled).cast(), size_of::<i32>() as u32) >= 0 && nc_enabled == 0
        }
    })
}

pub fn clear_window_chrome_clip(raw: isize) {
    use windows_sys::Win32::{Graphics::Gdi::SetWindowRgn, UI::WindowsAndMessaging::RemovePropW};
    let Some(hwnd) = owned(raw) else { return; };
    remove_chrome_suppression(hwnd);
    if window_region_mode(hwnd).is_some() && unsafe { SetWindowRgn(hwnd, null_mut(), 1) } != 0 {
        unsafe { RemovePropW(hwnd, CHROME_REGION_PROP); }
    }
}

pub fn high_contrast() -> bool {
    use windows_sys::Win32::UI::{
        Accessibility::{HIGHCONTRASTW, HCF_HIGHCONTRASTON},
        WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SystemParametersInfoW},
    };
    unsafe {
        let mut contrast: HIGHCONTRASTW = zeroed();
        contrast.cbSize = size_of::<HIGHCONTRASTW>() as u32;
        SystemParametersInfoW(SPI_GETHIGHCONTRAST, contrast.cbSize, (&raw mut contrast).cast(), 0) == 0
            || contrast.dwFlags & HCF_HIGHCONTRASTON != 0
    }
}

fn transparency_enabled() -> bool {
    use windows_sys::{core::w, Win32::{Foundation::ERROR_SUCCESS,
        System::Registry::{HKEY_CURRENT_USER, RegGetValueW, RRF_RT_REG_DWORD},
    }};
    unsafe {
        let mut enabled = 0u32;
        let mut size = size_of::<u32>() as u32;
        let status = RegGetValueW(HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("EnableTransparency"), RRF_RT_REG_DWORD, null_mut(), (&raw mut enabled).cast(), &mut size);
        status == ERROR_SUCCESS && enabled != 0
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PanelCapabilities {
    alpha: bool,
    transparency: bool,
}

impl PanelCapabilities {
    pub fn current(raw: isize) -> Self {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION};
        let Some(hwnd) = owned(raw) else { return Self::default(); };
        // This ex-style is set by GPUI exactly when it uses a premultiplied
        // DirectComposition swap chain. The other swap chain ignores alpha.
        let alpha = unsafe {
            let mut composition = 0;
            GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_NOREDIRECTIONBITMAP != 0
                && DwmIsCompositionEnabled(&mut composition) >= 0 && composition != 0
                && GetSystemMetrics(SM_REMOTESESSION) == 0
        } && !high_contrast();
        Self { alpha, transparency: alpha && transparency_enabled() }
    }
}

fn windows_build() -> Option<u32> {
    use std::sync::OnceLock;
    use windows_sys::{core::w, Win32::{Foundation::ERROR_SUCCESS,
        System::Registry::{HKEY_LOCAL_MACHINE, RegGetValueW, RRF_RT_REG_SZ}}};
    static BUILD: OnceLock<Option<u32>> = OnceLock::new();
    *BUILD.get_or_init(|| {
        let mut build = [0u16; 16];
        let mut size = size_of_val(&build) as u32;
        let status = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"), w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ, null_mut(), build.as_mut_ptr().cast(), &mut size) };
        if status != ERROR_SUCCESS { return None; }
        String::from_utf16_lossy(&build).trim_end_matches('\0').parse().ok()
    })
}

fn legacy_chrome() -> bool { windows_build().is_some_and(|build| build < 22000) }

// GPUI's acrylic backend requires 17763+, and is only needed before DWM's
// public system backdrop attribute arrived in build 22621.
fn supports_legacy_blur() -> bool { windows_build().is_some_and(|build| (17763..22621).contains(&build)) }

/// Capability predicate for the Win10 path, independent of the chosen prefs.
pub fn supports_legacy_panel_blur(raw: isize) -> bool {
    legacy_chrome() && supports_legacy_blur() && PanelCapabilities::current(raw).transparency
}

/// Opaque secondary windows rely on the native frame, not the launcher's GPU
/// silhouette. These windows own their own solid GPUI surface.
pub fn apply_frame(hwnd: isize, dark: bool, glass: bool, blur: bool) -> Backdrop {
    let Some(window) = owned(hwnd) else {
        return Backdrop::Solid;
    };
    attribute(window, DWMWA_USE_IMMERSIVE_DARK_MODE, i32::from(dark));
    attribute(window, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND);
    apply_backdrop(window, glass && PanelCapabilities::current(hwnd).transparency, blur)
}

fn apply_backdrop(window: HWND, eligible: bool, blur: bool) -> Backdrop {
    unsafe {
        let mut margins: MARGINS = zeroed();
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

pub fn apply_panel_frame(raw: isize, dark: bool, glass: bool, blur: bool, caps: PanelCapabilities) -> (Backdrop, PanelEdge) {
    let Some(hwnd) = owned(raw) else { return (Backdrop::Solid, PanelEdge::Square); };
    attribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, i32::from(dark));
    let backdrop = apply_backdrop(hwnd, glass && caps.transparency, blur);
    // Win11 can shape the whole native visual, including its own backdrop.
    // Other alpha-backed modes use GPUI's SDF as the only visible edge.
    let edge = match backdrop {
        Backdrop::System => PanelEdge::Native,
        Backdrop::GpuiBlur if attribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND) => PanelEdge::Native,
        Backdrop::GpuiBlur => PanelEdge::LegacyAcrylic,
        _ if caps.alpha => PanelEdge::Gpu,
        _ => PanelEdge::Square,
    };
    if caps.alpha {
        let prefer = if matches!(edge, PanelEdge::Gpu) { DWMWCP_DONOTROUND } else { DWMWCP_ROUND };
        attribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, prefer);
        // Retain WS_THICKFRAME and DWM default shadow generation; remove only
        // the visible system border, not the resize frame or the drop shadow.
        attribute(hwnd, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE as i32);
    } else {
        attribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND);
        attribute(hwnd, DWMWA_BORDER_COLOR, -1); // DWMWA_COLOR_DEFAULT
    }
    (backdrop, edge)
}

pub fn suppress_native_border(raw: isize) -> bool {
    !high_contrast() && owned(raw).is_some_and(|hwnd|
        attribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND)
            && attribute(hwnd, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE as i32))
}

#[cfg(test)]
mod tests {
    use super::{ChromeClip, PanelBounds, POINT, RECT, centered, outside};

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

    #[test]
    fn win10_region_removes_both_arms_but_keeps_aa_and_resize_at_fractional_dpi() {
        use windows_sys::Win32::Graphics::Gdi::DeleteObject;
        for dpi in [96, 109, 120, 144, 168, 192, 240, 288, 384] {
            for (w, h) in [(792, 640), (793, 641)] {
                for (left, top, right, bottom) in [(8, 0, 8, 8), (11, 0, 13, 12), (0, 0, 0, 0)] {
                    let panel = PanelBounds { width: w + left + right, height: h + top + bottom,
                        left, top, right: left + w, bottom: top + h, dpi, maximized: false };
                    assert_eq!(panel.client_size(), (w, h));
                    let region = panel.window_chrome_region(ChromeClip::WithResizeBands);
                    assert!(!region.is_null());
                    let valid = panel.matches_window_chrome(region, ChromeClip::WithResizeBands);
                    unsafe { DeleteObject(region); }
                    assert!(valid, "GDI leaked the square frame or clipped AA/resize pixels: {panel:?}");
                }
            }
        }
    }

    #[test]
    fn win10_diagonal_resize_uses_nearby_native_edge_hits_not_the_empty_corner() {
        use windows_sys::Win32::{Graphics::Gdi::{DeleteObject, PtInRegion}, UI::WindowsAndMessaging::*};
        let panel = PanelBounds { width: 808, height: 648, left: 8, top: 0,
            right: 800, bottom: 640, dpi: 96, maximized: false };
        let region = panel.window_chrome_region(ChromeClip::WithResizeBands);
        assert!(!region.is_null());
        for (x, y, side, diagonal) in [(2, 10, HTLEFT, HTTOPLEFT), (805, 10, HTRIGHT, HTTOPRIGHT),
            (2, 629, HTLEFT, HTBOTTOMLEFT), (805, 629, HTRIGHT, HTBOTTOMRIGHT)] {
            assert_ne!(unsafe { PtInRegion(region, x, y) }, 0);
            assert_eq!(super::diagonal_resize_hit(panel, side, x, y), diagonal);
            assert_eq!(super::diagonal_resize_hit(panel, HTCAPTION, x, y), HTCAPTION);
        }
        assert_eq!(super::diagonal_resize_hit(panel, HTLEFT, 2, 320), HTLEFT);
        unsafe { DeleteObject(region); }
    }

    #[test]
    fn legacy_acrylic_keeps_all_aa_but_excludes_every_non_client_band() {
        use windows_sys::Win32::Graphics::Gdi::{DeleteObject, GetRgnBox, PtInRegion, SIMPLEREGION};
        for dpi in [96, 109, 120, 144, 168, 192, 288, 384] {
            for (w, h) in [(640, 440), (793, 641)] {
                for (left, top, right, bottom) in [(8, 0, 8, 8), (11, 2, 13, 12)] {
                    let panel = PanelBounds { width: w + left + right, height: h + top + bottom,
                        left, top, right: left + w, bottom: top + h, dpi, maximized: false };
                    let region = panel.window_chrome_region(ChromeClip::ClientOnly);
                    assert!(!region.is_null());
                    assert!(panel.matches_window_chrome(region, ChromeClip::ClientOnly), "{panel:?}");
                    assert!(!panel.matches_window_chrome(region, ChromeClip::WithResizeBands));
                    // Direct reproduction probes: last visible client pixel,
                    // then first pixel of the false right and bottom strips.
                    assert_ne!(unsafe { PtInRegion(region, panel.right - 1, top + h / 2) }, 0);
                    assert_eq!(unsafe { PtInRegion(region, panel.right, top + h / 2) }, 0);
                    assert_ne!(unsafe { PtInRegion(region, left + w / 2, panel.bottom - 1) }, 0);
                    assert_eq!(unsafe { PtInRegion(region, left + w / 2, panel.bottom) }, 0);
                    unsafe { DeleteObject(region); }

                    let expanded = PanelBounds { maximized: true, ..panel };
                    let region = expanded.window_chrome_region(ChromeClip::ClientOnly);
                    let mut rect: RECT = unsafe { std::mem::zeroed() };
                    assert_eq!(unsafe { GetRgnBox(region, &mut rect) }, SIMPLEREGION);
                    assert!(expanded.matches_window_chrome(region, ChromeClip::ClientOnly));
                    assert_ne!(unsafe { PtInRegion(region, left, top) }, 0);
                    unsafe { DeleteObject(region); }
                }
            }
        }
    }

    #[test]
    fn legacy_acrylic_inset_handles_eight_directions_without_stealing_inner_hits() {
        use super::acrylic_resize_hit as hit;
        use windows_sys::Win32::{Graphics::Gdi::{DeleteObject, PtInRegion}, UI::WindowsAndMessaging::*};
        for dpi in [96, 109, 120, 144, 192, 288, 384] {
            let panel = PanelBounds { width: 809, height: 652, left: 8, top: 2,
                right: 800, bottom: 640, dpi, maximized: false };
            let region = panel.window_chrome_region(ChromeClip::ClientOnly);
            assert!(!region.is_null());
            let (l, t, r, b) = (panel.left, panel.top, panel.right - 1, panel.bottom - 1);
            let (mx, my) = ((l + r) / 2, (t + b) / 2);
            for (x, y, expected) in super::acrylic_resize_probes(panel) {
                assert_ne!(unsafe { PtInRegion(region, x, y) }, 0, "dpi={dpi} ({x}, {y})");
                assert_eq!(hit(panel, HTCLIENT, x, y), expected);
                assert_eq!(hit(panel, HTCAPTION, x, y), expected);
                for native in [HTCLOSE, HTMAXBUTTON, HTMINBUTTON, HTVSCROLL] {
                    assert_eq!(hit(panel, native, x, y), native);
                }
            }
            let grab = (4. * panel.scale()).round() as i32;
            for (x, y) in [(l + grab, my), (r - grab, my), (mx, t + grab), (mx, b - grab), (l, t), (r + 1, my)] {
                assert_eq!(hit(panel, HTCLIENT, x, y), HTCLIENT);
                assert_eq!(hit(panel, HTCAPTION, x, y), HTCAPTION);
            }
            assert_eq!(hit(PanelBounds { maximized: true, ..panel }, HTCLIENT, l, my), HTCLIENT);
            unsafe { DeleteObject(region); }
        }
    }
}
