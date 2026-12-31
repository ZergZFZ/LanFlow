use std::{
    mem::zeroed,
    ptr,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread::{self, JoinHandle},
};
use windows_sys::Win32::{
    Foundation::WAIT_FAILED,
    System::Threading::GetCurrentThreadId,
    UI::{
        Input::KeyboardAndMouse::{
            RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, VK_F10,
        },
        WindowsAndMessaging::{
            MsgWaitForMultipleObjectsEx, PeekMessageW, PostThreadMessageW, MSG,
            MWMO_INPUTAVAILABLE, PM_NOREMOVE, PM_REMOVE, QS_ALLINPUT, WM_HOTKEY, WM_QUIT, WM_USER,
        },
    },
};

const HOTKEY_ID: i32 = 1;
const WAKE_FOR_SHUTDOWN: u32 = WM_USER + 1;

/// The global preview hotkey. Dropping it unregisters it on its owner thread.
pub struct Hotkey {
    thread_id: u32,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Hotkey {
    pub fn register() -> Result<(Self, async_channel::Receiver<()>), String> {
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (event_tx, event_rx) = async_channel::bounded(1);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let worker = thread::Builder::new()
            .name("flickd-hotkey".into())
            .spawn(move || {
                let mut message: MSG = unsafe { zeroed() };
                // Force creation of the thread message queue before publishing
                // its ID; there is no HWND and no dependency on GPUI's loop.
                unsafe { PeekMessageW(&mut message, ptr::null_mut(), 0, 0, PM_NOREMOVE) };
                let thread_id = unsafe { GetCurrentThreadId() };
                let registered = unsafe {
                    RegisterHotKey(
                        ptr::null_mut(),
                        HOTKEY_ID,
                        MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                        u32::from(VK_F10),
                    )
                };
                if registered == 0 {
                    let error = std::io::Error::last_os_error();
                    let _ = ready_tx.send(Err(format!("无法注册 Ctrl+Alt+F10：{error}")));
                    return;
                }
                let _registration = Registration;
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
                        if message.hwnd.is_null()
                            && message.message == WM_HOTKEY
                            && message.wParam == HOTKEY_ID as usize
                            && matches!(event_tx.try_send(()), Err(async_channel::TrySendError::Closed(_)))
                        {
                            return;
                        }
                    }
                }
            })
            .map_err(|error| format!("无法启动全局热键线程：{error}"))?;

        match ready_rx.recv() {
            Ok(Ok(thread_id)) => Ok((
                Self {
                    thread_id,
                    stop,
                    worker: Some(worker),
                },
                event_rx,
            )),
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

impl Drop for Hotkey {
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

struct Registration;

impl Drop for Registration {
    fn drop(&mut self) {
        unsafe { UnregisterHotKey(ptr::null_mut(), HOTKEY_ID) };
    }
}
