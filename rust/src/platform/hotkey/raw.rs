//! A keyboard has only one raw-input target per process. Share the window
//! across overlapping guards; dropping either guard must not break the other.
use super::{Registration, Worker, gesture::DoubleTap};
use async_channel::Sender;
use std::{
    mem::zeroed,
    ptr,
    sync::{Arc, Mutex},
};
use windows_sys::{
    Win32::{
        Foundation::HWND,
        UI::{
            Input::{
                GetRawInputData, GetRegisteredRawInputDevices, HRAWINPUT,
                KeyboardAndMouse::{
                    GetAsyncKeyState, VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN,
                    VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT,
                },
                RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RAWKEYBOARD, RID_INPUT, RIDEV_INPUTSINK,
                RIDEV_REMOVE, RIM_TYPEKEYBOARD, RegisterRawInputDevices,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_MESSAGE, MSG, RI_KEY_BREAK,
                WM_INPUT,
            },
        },
    },
    w,
};

struct Listener {
    target: u16,
    taps: DoubleTap,
    events: Sender<()>,
}

type Listeners = Arc<Mutex<Vec<Listener>>>;

struct Shared {
    _worker: Worker,
    listeners: Listeners,
}

// Serializes start and final join. The worker only takes the inner listeners
// lock, never this one, and we release that inner lock before joining.
static SHARED: Mutex<Option<Shared>> = Mutex::new(None);

pub(super) struct Subscription(Sender<()>);

impl Subscription {
    pub(super) fn new(target: u16, events: Sender<()>) -> Result<Self, String> {
        let mut shared = SHARED.lock().unwrap_or_else(|e| e.into_inner());
        let listener = Listener {
            target,
            taps: DoubleTap::default(),
            events: events.clone(),
        };
        if let Some(active) = shared.as_ref() {
            let mut listeners = active.listeners.lock().unwrap_or_else(|e| e.into_inner());
            // An unexpected worker exit drains all listeners; start fresh.
            if !listeners.is_empty() {
                listeners.push(listener);
                return Ok(Self(events));
            }
        }
        let listeners = Arc::new(Mutex::new(vec![listener]));
        let sink = listeners.clone();
        let worker = Worker::start(move || Window::new(sink).map(Registration::Raw))?;
        *shared = Some(Shared { _worker: worker, listeners });
        Ok(Self(events))
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let mut shared = SHARED.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(active) = shared.as_ref() {
            let mut listeners = active.listeners.lock().unwrap_or_else(|e| e.into_inner());
            listeners.retain(|listener| !listener.events.same_channel(&self.0));
            if !listeners.is_empty() {
                return;
            }
        }
        *shared = None;
    }
}

pub(super) struct Window {
    hwnd: HWND,
    listeners: Listeners,
}

const GENERIC_DESKTOP: u16 = 1;
const KEYBOARD: u16 = 6;

// Never replace a keyboard target owned by a different library in this process.
fn keyboard_target() -> Result<Option<HWND>, String> {
    let mut count = 0;
    let size = size_of::<RAWINPUTDEVICE>() as u32;
    let error = || format!("无法查询双击热键状态：{}", std::io::Error::last_os_error());
    if unsafe { GetRegisteredRawInputDevices(ptr::null_mut(), &mut count, size) } == u32::MAX {
        return Err(error());
    }
    if count == 0 {
        return Ok(None);
    }
    let mut devices = vec![unsafe { zeroed::<RAWINPUTDEVICE>() }; count as usize];
    let read = unsafe { GetRegisteredRawInputDevices(devices.as_mut_ptr(), &mut count, size) };
    if read == u32::MAX {
        return Err(error());
    }
    Ok(devices.into_iter().take(read as usize)
        .find(|d| d.usUsagePage == GENERIC_DESKTOP && d.usUsage == KEYBOARD)
        .map(|d| d.hwndTarget))
}

fn keyboard(hwnd: HWND, flags: u32) -> bool {
    let device = RAWINPUTDEVICE {
        usUsagePage: GENERIC_DESKTOP,
        usUsage: KEYBOARD,
        dwFlags: flags,
        hwndTarget: hwnd,
    };
    unsafe { RegisterRawInputDevices(&device, 1, size_of::<RAWINPUTDEVICE>() as u32) != 0 }
}

impl Window {
    fn new(listeners: Listeners) -> Result<Self, String> {
        if keyboard_target()?.is_some() {
            return Err("当前进程已有键盘输入监听，请使用组合键".into());
        }
        let hwnd = unsafe {
            CreateWindowExW(
                0, w!("STATIC"), ptr::null(), 0, 0, 0, 0, 0, HWND_MESSAGE,
                ptr::null_mut(), ptr::null_mut(), ptr::null(),
            )
        };
        if hwnd.is_null() {
            return Err(format!("无法创建双击热键窗口：{}", std::io::Error::last_os_error()));
        }
        if !keyboard(hwnd, RIDEV_INPUTSINK) {
            let error = std::io::Error::last_os_error();
            unsafe { DestroyWindow(hwnd) };
            return Err(format!("无法注册双击热键：{error}"));
        }
        Ok(Self { hwnd, listeners })
    }

    pub(super) fn handle(&self, message: &MSG) {
        if message.hwnd != self.hwnd || message.message != WM_INPUT {
            return;
        }
        let (modifier, pressed) = classify(message.lParam as HRAWINPUT);
        // Required for foreground WM_INPUT cleanup. No character translation.
        unsafe { DefWindowProcW(self.hwnd, WM_INPUT, message.wParam, message.lParam) };
        // Another modifier may have been held before this window was created.
        // Query only modifier states, and only on a candidate press.
        let chord = pressed && modifier != 0 && [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
            .into_iter()
            .any(|key| key != modifier && unsafe { GetAsyncKeyState(key.into()) < 0 });
        let mut listeners = self.listeners.lock().unwrap_or_else(|e| e.into_inner());
        for listener in listeners.iter_mut() {
            if listener.taps.update(!chord && modifier == listener.target, pressed, message.time) {
                let _ = listener.events.try_send(());
            }
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        if keyboard_target() == Ok(Some(self.hwnd)) {
            keyboard(ptr::null_mut(), RIDEV_REMOVE);
        }
        unsafe { DestroyWindow(self.hwnd) };
        for listener in self.listeners.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
            listener.events.close();
        }
    }
}

// Reduce each packet immediately to a modifier or interruption. Never retain,
// translate or forward the original input. Treat unreadable input as a break.
fn classify(handle: HRAWINPUT) -> (u16, bool) {
    let mut raw: RAWINPUT = unsafe { zeroed() };
    let mut size = size_of::<RAWINPUT>() as u32;
    let header = size_of::<RAWINPUTHEADER>() as u32;
    let read = unsafe {
        GetRawInputData(handle, RID_INPUT, ptr::from_mut(&mut raw).cast(), &mut size, header)
    };
    if read == u32::MAX
        || read < header + size_of::<RAWKEYBOARD>() as u32
        || raw.header.dwType != RIM_TYPEKEYBOARD
    {
        return (0, false);
    }
    // SAFETY: the packet type and size were verified above.
    let key = unsafe { raw.data.keyboard };
    let modifier = match key.VKey {
        VK_LSHIFT | VK_RSHIFT | VK_SHIFT => VK_SHIFT,
        VK_LCONTROL | VK_RCONTROL | VK_CONTROL => VK_CONTROL,
        VK_LMENU | VK_RMENU | VK_MENU => VK_MENU,
        _ => 0,
    };
    (modifier, u32::from(key.Flags) & RI_KEY_BREAK == 0)
}
