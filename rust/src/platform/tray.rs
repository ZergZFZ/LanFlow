use std::{
    cell::OnceCell,
    io,
    mem::{size_of, zeroed},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr,
    rc::{Rc, Weak},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
};

use async_channel::{Receiver, Sender};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT,
            WAIT_OBJECT_0, WPARAM,
        },
        System::{
            LibraryLoader::GetModuleHandleW,
            Threading::{CreateEventW, INFINITE, SetEvent, WaitForSingleObject},
        },
        UI::{
            Shell::{
                NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
                Shell_NotifyIconW,
            },
            WindowsAndMessaging::{
                AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
                DestroyWindow, DispatchMessageW, EndMenu, GetCursorPos, GetMessageW, KillTimer,
                LoadIconW, MF_STRING, MSG, PostMessageW, PostQuitMessage, RegisterClassW,
                RegisterWindowMessageW, SendNotifyMessageW, SetForegroundWindow, SetTimer,
                TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage,
                UnregisterClassW, WM_APP, WM_CLOSE, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WM_TIMER,
                WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
            },
        },
    },
    core::{PCWSTR, w},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TrayAction {
    Show,
    Settings,
    Quit,
}

pub enum Instance {
    Primary(InstanceGuard),
    Forwarded,
}

pub struct InstanceGuard {
    event: Arc<OwnedHandle>,
    stopping: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    requests: Receiver<TrayAction>,
}

impl InstanceGuard {
    /// Subscribe independently of the tray: Explorer may not be running yet.
    pub fn show_requests(&self) -> Receiver<TrayAction> {
        self.requests.clone()
    }
}

/// The auto-reset event is both the session-local lock and a one-bit mailbox.
/// A second launch can signal it even before the first launch starts GPUI.
pub fn single_instance() -> Result<Instance, String> {
    unsafe { single_instance_named(w!("Local\\FlickD.Rust.GPUI.Preview.Show.v1")) }
}

/// # Safety
/// `name` must point to a valid NUL-terminated UTF-16 string for this call.
unsafe fn single_instance_named(name: PCWSTR) -> Result<Instance, String> {
    let raw = unsafe { CreateEventW(ptr::null(), 0, 0, name) };
    let status = unsafe { GetLastError() };
    if raw.is_null() {
        return Err(format!(
            "无法创建单实例事件：{}",
            io::Error::from_raw_os_error(status as i32)
        ));
    }
    // CreateEventW returns a new handle even when the named object existed.
    let event = Arc::new(unsafe { OwnedHandle::from_raw_handle(raw) });
    if status == ERROR_ALREADY_EXISTS {
        if unsafe { SetEvent(event.as_raw_handle()) } == 0 {
            return Err(format!(
                "无法通知已运行的 FlickD：{}",
                io::Error::last_os_error()
            ));
        }
        return Ok(Instance::Forwarded);
    }

    let (tx, requests) = async_channel::bounded(1);
    let stopping = Arc::new(AtomicBool::new(false));
    let stop = stopping.clone();
    let wake = event.clone();
    let worker = thread::Builder::new()
        .name("flickd-instance".into())
        .spawn(move || {
            while unsafe { WaitForSingleObject(wake.as_raw_handle(), INFINITE) } == WAIT_OBJECT_0 {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                // Multiple launches while a Show is queued need just one activation.
                let _ = tx.try_send(TrayAction::Show);
            }
        })
        .map_err(|error| format!("无法启动单实例通知线程：{error}"))?;
    Ok(Instance::Primary(InstanceGuard {
        event,
        stopping,
        worker: Some(worker),
        requests,
    }))
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Release);
        unsafe { SetEvent(self.event.as_raw_handle()) };
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

const CLASS: *const u16 = w!("FlickD.Rust.GPUI.Preview.Tray");
const ICON_ID: u32 = 1;
const TRAY_EVENT: u32 = WM_APP + 1;
const STOP: u32 = WM_APP + 2;
const RETRY_TIMER: usize = 1;

pub struct Tray {
    hwnd: usize,
    available: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Tray {
    pub fn start() -> Result<(Self, Receiver<TrayAction>), String> {
        let (ready, result) = mpsc::sync_channel(1);
        let (tx, rx) = async_channel::bounded(16);
        let available = Arc::new(AtomicBool::new(false));
        let status = available.clone();
        let worker = thread::Builder::new()
            .name("flickd-tray".into())
            .spawn(move || {
                let window = match TrayWindow::create(tx, status) {
                    Ok(window) => window,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return;
                    }
                };
                if ready.send(Ok(window.icon.hWnd as usize)).is_err() {
                    return;
                }
                let mut msg: MSG = unsafe { zeroed() };
                while unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) } > 0 {
                    unsafe {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
                window.set_available(false);
            })
            .map_err(|error| format!("无法启动托盘线程：{error}"))?;
        match result
            .recv()
            .unwrap_or_else(|_| Err("托盘线程提前退出".into()))
        {
            Ok(hwnd) => Ok((
                Self {
                    hwnd,
                    available,
                    worker: Some(worker),
                },
                rx,
            )),
            Err(error) => {
                let _ = worker.join();
                Err(error)
            }
        }
    }

    /// Check before hiding the last window, including after Explorer restarts.
    pub fn is_available(&self) -> bool {
        self.available.load(Ordering::Acquire)
            && self
                .worker
                .as_ref()
                .is_some_and(|worker| !worker.is_finished())
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.available.store(false, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            if !worker.is_finished() {
                // A window message also reaches the nested TrackPopupMenu loop.
                unsafe { SendNotifyMessageW(self.hwnd as HWND, STOP, 0, 0) };
            }
            let _ = worker.join();
        }
    }
}

// One window per tray thread. The weak reference permits reentrant callbacks
// (popup menus, Shell calls) without borrowing mutable state across FFI.
thread_local! {
    static WINDOW: OnceCell<Weak<TrayWindow>> = const { OnceCell::new() };
}

struct TrayWindow {
    module: HINSTANCE,
    icon: NOTIFYICONDATAW,
    taskbar_created: u32,
    actions: Sender<TrayAction>,
    available: Arc<AtomicBool>,
}

// Only a transition to unavailable should bring the panel to the front.
// A retry timer must not keep stealing focus while Explorer is offline.
fn availability_action(was_available: bool, available: bool) -> Option<TrayAction> {
    (was_available && !available).then_some(TrayAction::Show)
}

impl TrayWindow {
    fn create(actions: Sender<TrayAction>, available: Arc<AtomicBool>) -> Result<Rc<Self>, String> {
        let module = unsafe { GetModuleHandleW(ptr::null()) };
        if module.is_null() {
            return Err(format!("无法获取应用模块：{}", io::Error::last_os_error()));
        }
        // MAKEINTRESOURCEW(1). LoadIconW returns a shared, non-owned icon.
        let image = unsafe { LoadIconW(module, ptr::without_provenance(1)) };
        if image.is_null() {
            return Err(format!("无法加载应用图标：{}", io::Error::last_os_error()));
        }
        let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        if taskbar_created == 0 {
            return Err(format!("无法注册任务栏消息：{}", io::Error::last_os_error()));
        }
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: module,
            lpszClassName: CLASS,
            ..unsafe { zeroed() }
        };
        if unsafe { RegisterClassW(&class) } == 0 {
            return Err(format!("无法注册托盘窗口类：{}", io::Error::last_os_error()));
        }
        // A hidden top-level window, not HWND_MESSAGE: only top-level windows
        // receive Explorer's TaskbarCreated broadcast.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                CLASS,
                CLASS,
                WS_POPUP,
                0,
                0,
                0,
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                module,
                ptr::null(),
            )
        };
        if hwnd.is_null() {
            let error = io::Error::last_os_error();
            unsafe { UnregisterClassW(CLASS, module) };
            return Err(format!("无法创建托盘窗口：{error}"));
        }
        let mut tip = [0; 128];
        for (slot, unit) in tip.iter_mut().zip("FlickD · 轻启".encode_utf16()) {
            *slot = unit;
        }
        let icon = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: ICON_ID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: TRAY_EVENT,
            hIcon: image,
            szTip: tip,
            ..unsafe { zeroed() }
        };
        let window = Rc::new(Self {
            module,
            icon,
            taskbar_created,
            actions,
            available,
        });
        if unsafe { Shell_NotifyIconW(NIM_ADD, &window.icon) } == 0 {
            return Err("无法添加 Windows 托盘图标，主窗口将保持可见".into());
        }
        WINDOW
            .with(|slot| slot.set(Rc::downgrade(&window)))
            .map_err(|_| "托盘窗口已存在")?;
        window.set_available(true);
        Ok(window)
    }

    fn set_available(&self, available: bool) {
        let previous = self.available.swap(available, Ordering::AcqRel);
        if let Some(action) = availability_action(previous, available) {
            let _ = self.actions.try_send(action);
        }
    }

    fn restore(&self) {
        // TaskbarCreated can also be broadcast on a DPI change, with the old
        // icon still present. A successful modify confirms it is reachable.
        let restored = unsafe {
            Shell_NotifyIconW(NIM_ADD, &self.icon) != 0
                || Shell_NotifyIconW(NIM_MODIFY, &self.icon) != 0
        };
        self.set_available(restored);
        unsafe {
            if restored {
                KillTimer(self.icon.hWnd, RETRY_TIMER);
            } else {
                SetTimer(self.icon.hWnd, RETRY_TIMER, 3_000, None);
            }
        }
    }
}

impl Drop for TrayWindow {
    fn drop(&mut self) {
        unsafe {
            KillTimer(self.icon.hWnd, RETRY_TIMER);
            Shell_NotifyIconW(NIM_DELETE, &self.icon);
            DestroyWindow(self.icon.hWnd);
            UnregisterClassW(CLASS, self.module);
        }
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let window = WINDOW.with(|slot| slot.get().and_then(Weak::upgrade));
    if let Some(window) = window {
        match msg {
            STOP => unsafe {
                EndMenu();
                PostQuitMessage(0);
            },
            WM_CLOSE => return 0, // Only the owner tears down the hidden window.
            TRAY_EVENT if wp == ICON_ID as usize => {
                let action = match lp as u32 {
                    WM_LBUTTONUP => Some(TrayAction::Show),
                    WM_RBUTTONUP => popup(hwnd),
                    _ => None,
                };
                if let Some(action) = action {
                    let _ = window.actions.try_send(action);
                }
            }
            WM_TIMER if wp == RETRY_TIMER => window.restore(),
            _ if msg == window.taskbar_created => window.restore(),
            _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
        }
        return 0;
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

const SHOW: usize = 1;
const SETTINGS: usize = 2;
const QUIT: usize = 3;

fn menu_action(id: usize) -> Option<TrayAction> {
    match id {
        SHOW => Some(TrayAction::Show),
        SETTINGS => Some(TrayAction::Settings),
        QUIT => Some(TrayAction::Quit),
        _ => None,
    }
}

fn popup(hwnd: HWND) -> Option<TrayAction> {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return None;
        }
        let mut point: POINT = zeroed();
        let mut selected = 0;
        if AppendMenuW(menu, MF_STRING, SHOW, w!("显示主面板")) != 0
            && AppendMenuW(menu, MF_STRING, SETTINGS, w!("设置")) != 0
            && AppendMenuW(menu, MF_STRING, QUIT, w!("退出")) != 0
            && GetCursorPos(&mut point) != 0
        {
            SetForegroundWindow(hwnd);
            selected = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                0,
                hwnd,
                ptr::null(),
            );
            PostMessageW(hwnd, WM_NULL, 0, 0);
        }
        DestroyMenu(menu);
        menu_action(selected as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forwards_show_without_tray_and_releases_event_on_drop() {
        use std::time::{Duration, Instant};

        let name: Vec<u16> = format!("Local\\FlickD.Tests.Tray.Show.{}", std::process::id())
            .encode_utf16()
            .chain([0])
            .collect();
        // The closure borrows the terminated buffer for every invocation.
        let launch = || unsafe { single_instance_named(name.as_ptr()) }.unwrap();
        let Instance::Primary(guard) = launch() else {
            panic!("test event already exists");
        };
        let requests = guard.show_requests();
        assert!(requests.is_empty());
        assert!(matches!(launch(), Instance::Forwarded));
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match requests.try_recv() {
                Ok(action) => {
                    assert_eq!(action, TrayAction::Show);
                    break;
                }
                Err(async_channel::TryRecvError::Empty) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("did not receive forwarded Show: {error}"),
            }
        }

        drop(guard);
        assert!(requests.is_closed());
        assert!(requests.is_empty());
        assert!(matches!(launch(), Instance::Primary(_)));
    }

    #[test]
    fn menu_commands_are_distinct_and_cancel_is_not_quit() {
        assert_eq!(menu_action(SHOW), Some(TrayAction::Show));
        assert_eq!(menu_action(SETTINGS), Some(TrayAction::Settings));
        assert_eq!(menu_action(QUIT), Some(TrayAction::Quit));
        assert_eq!(menu_action(0), None);
        assert_eq!(menu_action(usize::MAX), None);
    }

    #[test]
    fn only_losing_a_working_icon_requests_show() {
        assert_eq!(availability_action(true, false), Some(TrayAction::Show));
        assert_eq!(availability_action(false, false), None);
        assert_eq!(availability_action(false, true), None);
        assert_eq!(availability_action(true, true), None);
    }
}
