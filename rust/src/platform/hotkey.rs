mod binding;
mod gesture;
mod raw;

use binding::Binding;
use std::{
    mem::zeroed,
    ptr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
};
use windows_sys::Win32::{
    Foundation::WAIT_FAILED,
    System::Threading::GetCurrentThreadId,
    UI::{
        Input::KeyboardAndMouse::{MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey},
        WindowsAndMessaging::{
            MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_NOREMOVE, PM_REMOVE,
            PeekMessageW, PostThreadMessageW, QS_ALLINPUT, WM_HOTKEY, WM_QUIT, WM_USER,
        },
    },
};

const HOTKEY_ID: i32 = 1;
const WAKE_FOR_SHUTDOWN: u32 = WM_USER + 1;

/// Each chord owns its thread. Double taps share a process-wide raw input
/// registration, so a replacement can be created before dropping the old guard.
pub struct Hotkey {
    _guard: Guard,
}

enum Guard {
    Chord { _worker: Worker },
    DoubleTap { _subscription: raw::Subscription },
}

impl Hotkey {
    pub fn register() -> Result<(Self, async_channel::Receiver<()>), String> {
        Self::with_binding("Ctrl+Alt+F10")
    }

    /// Validate without touching the desktop or claiming the shortcut.
    pub fn normalize(binding: &str) -> Result<String, String> {
        binding::parse(binding).map(|(_, name)| name)
    }

    pub fn with_binding(binding: &str) -> Result<(Self, async_channel::Receiver<()>), String> {
        let (binding, name) = binding::parse(binding)?;
        let (event_tx, event_rx) = async_channel::bounded(1);
        let guard = match binding {
            Binding::Chord { modifiers, key } => {
                let worker = Worker::start(move || {
                    let registered = unsafe {
                        RegisterHotKey(
                            ptr::null_mut(), HOTKEY_ID, modifiers | MOD_NOREPEAT, key.into(),
                        )
                    };
                    if registered == 0 {
                        let error = std::io::Error::last_os_error();
                        return Err(format!("无法注册 {name}：{error}"));
                    }
                    Ok(Registration::Chord(event_tx))
                })?;
                Guard::Chord { _worker: worker }
            }
            Binding::DoubleTap(key) => Guard::DoubleTap {
                _subscription: raw::Subscription::new(key, event_tx)?,
            },
        };
        Ok((Self { _guard: guard }, event_rx))
    }
}

struct Worker {
    thread_id: u32,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Worker {
    fn start(
        register: impl FnOnce() -> Result<Registration, String> + Send + 'static,
    ) -> Result<Self, String> {
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let worker = thread::Builder::new()
            .name("flickd-hotkey".into())
            .spawn(move || {
                let mut message: MSG = unsafe { zeroed() };
                // Force creation of the thread message queue before publishing
                // its ID. Neither registration depends on GPUI's message loop.
                unsafe { PeekMessageW(&mut message, ptr::null_mut(), 0, 0, PM_NOREMOVE) };
                let thread_id = unsafe { GetCurrentThreadId() };
                let registration = match register() {
                    Ok(registration) => registration,
                    Err(error) => {
                        let _ = ready_tx.send(Err(error));
                        return;
                    }
                };
                if ready_tx.send(Ok(thread_id)).is_err() {
                    return;
                }

                while !worker_stop.load(Ordering::Acquire) {
                    // The wake message normally stops us immediately. A
                    // bounded wait guarantees Drop can still join if posting
                    // fails (e.g. the queue is saturated).
                    let wait = unsafe {
                        MsgWaitForMultipleObjectsEx(
                            0,
                            ptr::null(),
                            1_000,
                            QS_ALLINPUT,
                            MWMO_INPUTAVAILABLE,
                        )
                    };
                    if wait == WAIT_FAILED {
                        break;
                    }
                    while !worker_stop.load(Ordering::Acquire)
                        && unsafe { PeekMessageW(&mut message, ptr::null_mut(), 0, 0, PM_REMOVE) } != 0
                    {
                        if message.message == WM_QUIT {
                            return;
                        }
                        match &registration {
                            Registration::Chord(events) => {
                                if message.hwnd.is_null()
                                    && message.message == WM_HOTKEY
                                    && message.wParam == HOTKEY_ID as usize
                                    && matches!(events.try_send(()), Err(async_channel::TrySendError::Closed(_)))
                                {
                                    return;
                                }
                            }
                            Registration::Raw(window) => window.handle(&message),
                        }
                    }
                }
            })
            .map_err(|error| format!("无法启动全局热键线程：{error}"))?;

        match ready_rx.recv() {
            Ok(Ok(thread_id)) => Ok(Self {
                thread_id,
                stop,
                worker: Some(worker),
            }),
            Ok(Err(error)) => {
                let _ = worker.join();
                Err(error)
            }
            Err(error) => {
                let _ = worker.join();
                Err(format!("全局热键线程提前退出：{error}"))
            }
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            if !worker.is_finished() {
                unsafe { PostThreadMessageW(self.thread_id, WAKE_FOR_SHUTDOWN, 0, 0) };
            }
            let _ = worker.join();
        }
    }
}

enum Registration {
    Chord(async_channel::Sender<()>),
    Raw(raw::Window),
}

impl Drop for Registration {
    fn drop(&mut self) {
        if matches!(self, Self::Chord(_)) {
            unsafe { UnregisterHotKey(ptr::null_mut(), HOTKEY_ID) };
        }
    }
}
