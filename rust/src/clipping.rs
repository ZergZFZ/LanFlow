mod review;
mod save;
pub(crate) use review::OcrReview;
pub(crate) use save::dialog::{SaveFormat, pick_save_path};
use review::Preview;
use crate::launcher::Launcher;
use flickd_preview::platform::{capture::{self, Action}, desktop};
use gpui::{prelude::*, *};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::Arc;

enum Output { Cancelled, Message(&'static str), Pinned, Text(String, Preview), Save(image::RgbaImage) }

fn window_hwnd(win: &Window) -> Option<isize> {
    match HasWindowHandle::window_handle(win).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}

pub(crate) fn copy_window_text(text: &str, win: &Window, cx: &App, smoke: bool) -> Result<(), String> {
    if let Some(fake) = cx.try_global::<FakeClipboard>() {
        if !smoke || fake.owner != Window::window_handle(win) { return Err("剪贴板测试窗口不匹配。".into()); }
        return (fake.write)(text);
    }
    // A failed/deferred smoke setup must never fall through to Win32.
    if smoke { return Err("未设置隔离剪贴板后端。".into()); }
    let owner = window_hwnd(win).ok_or("复制需要有效的窗口。")?;
    capture::copy_text(text, owner)
}

pub(crate) struct FakeClipboard {
    owner: AnyWindowHandle,
    write: Box<dyn Fn(&str) -> Result<(), String>>,
}

impl Global for FakeClipboard {}

impl FakeClipboard {
    pub(crate) fn scoped<R>(win: &mut Window, cx: &mut App, write: impl Fn(&str) -> Result<(), String> + 'static,
        run: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        assert!(cx.try_global::<Self>().is_none());
        cx.set_global(Self { owner: Window::window_handle(win), write: Box::new(write) });
        let result = run(win, cx);
        cx.remove_global::<Self>();
        result
    }
}

impl Output {
    fn message(&self) -> Option<&'static str> {
        match self {
            Self::Message(message) => Some(message),
            Self::Pinned => Some("已贴图"),
            _ => None,
        }
    }
}

fn keeps_review(result: &Result<Output, String>) -> bool {
    !matches!(result, Ok(Output::Text(..)))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Origin { Panel, Shortcut }

impl Origin {
    fn hides_panel(self, visible: bool) -> bool { self == Self::Panel && visible }

    fn prepare(self, hwnd: isize) -> bool {
        let visible = desktop::is_visible(hwnd);
        if self.hides_panel(visible) { desktop::hide(hwnd); }
        visible
    }
}

fn restore_panel(origin: Origin, was_visible: bool, saving: bool, result: &Result<Output, String>) -> bool {
    match result {
        Ok(Output::Pinned) => false,
        Ok(Output::Text(..)) => true,
        Err(_) => !saving || origin == Origin::Panel,
        _ => origin.hides_panel(was_visible),
    }
}

impl Launcher {
    pub(crate) fn screenshot_save_pending(&self) -> bool { save::pending() }

    /// Test the actual HWND transitions in the isolated tray smoke without
    /// calling snip::select, generating OS input, or touching the clipboard.
    pub(crate) fn smoke_capture_visibility(hwnd: isize) {
        assert!(Origin::Shortcut.prepare(hwnd) && desktop::is_visible(hwnd));
        assert!(Origin::Panel.prepare(hwnd) && !desktop::is_visible(hwnd));
        assert!(!Origin::Shortcut.prepare(hwnd) && !desktop::is_visible(hwnd));
        eprintln!("capture smoke ok: shortcut keeps visible/hidden, panel button hides");
    }

    pub fn begin_capture(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.has_modal() { return; }
        self.capture_region(Origin::Panel, win, cx);
    }

    pub(crate) fn capture_from_shortcut(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.has_modal() && (self.settings_window() != Some(Window::window_handle(win)) || self.ocr_result.is_some()) {
            return;
        }
        self.capture_region(Origin::Shortcut, win, cx);
    }

    fn capture_region(&mut self, origin: Origin, win: &mut Window, cx: &mut Context<Self>) {
        if self.capture_busy || self.saving || self.smoke { return; }
        let Some(hwnd) = window_hwnd(win) else { return; };
        let remember = self.remembers_screenshot_folder();
        self.capture_busy = true;
        // A shortcut freezes the current scene, including our visible panel.
        // Don't repaint a disabled toolbar or clear its status before the grab.
        if origin == Origin::Panel { self.message.clear(); cx.notify(); }
        cx.spawn_in(win, async move |view,cx| {
            let was_visible = origin.prepare(hwnd);
            let hidden = origin.hides_panel(was_visible);
            // Only wait for the compositor when we actually hid something.
            let Ok(job) = view.update_in(cx, |_,_,cx| cx.background_executor().spawn(async move {
                if hidden {
                    unsafe { windows_sys::Win32::Graphics::Dwm::DwmFlush(); }
                }
                let Some(shot) = capture::snip::select()? else { return Ok(Output::Cancelled); };
                let image = shot.image;
                match shot.action {
                    Action::Copy => { capture::copy_image(&image,hwnd)?; Ok(Output::Message("截图已复制")) }
                    Action::Pin => { capture::pin::open(Arc::new(image),shot.x,shot.y)?; Ok(Output::Pinned) }
                    Action::Ocr => {
                        let result = capture::ocr::recognize_with_lines(&image)?;
                        Ok(Output::Text(result.text, Preview::new(image, result.bounds)))
                    }
                    Action::CopyText => {
                        let text = capture::ocr::recognize(&image)?;
                        capture::copy_text(&text,hwnd)?;
                        Ok(Output::Message("识别文字已复制"))
                    }
                    Action::Save => Ok(Output::Save(image)),
                }
            })) else { return; };
            let result = job.await;
            let saving = matches!(result, Ok(Output::Save(..)));
            // A visible launcher may still be topmost. Lower it before the
            // picker, without changing its visibility or taking focus.
            let result = if let Ok(Output::Save(image)) = result {
                if !hidden && was_visible { desktop::release_raise(hwnd); }
                save::run(hwnd, image, remember, cx.background_executor().clone()).await.map(|saved| {
                    if saved { Output::Message("截图已保存") } else { Output::Cancelled }
                })
            } else { result };
            let restore = restore_panel(origin, was_visible, saving, &result);
            if restore {
                desktop::show(hwnd, false);
            } else if let Err(error) = &result {
                use windows_sys::{core::w, Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR}};
                let text: Vec<_> = error.encode_utf16().chain([0]).collect();
                unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), w!("FlickD · 截图保存失败"), MB_ICONERROR) };
            }
            let _ = view.update_in(cx, |app,win,cx| {
                app.capture_busy = false;
                // During re-selection every output other than new OCR leaves
                // this exact input entity (including undo and selection) intact.
                // A successful pin still leaves the launcher hidden.
                if keeps_review(&result) && let Some(review) = &mut app.ocr_result {
                    let feedback = result.map(|output| output.message());
                    if app.settings.is_none() && let Ok(Some(message)) = &feedback {
                        app.message = (*message).into();
                    }
                    review.resume(feedback, win, cx);
                    cx.notify();
                    return;
                }
                if !restore && (saving || app.settings.is_some()) {
                    cx.notify();
                    return;
                }
                app.release_ocr(win);
                match result {
                    Ok(Output::Text(text, preview)) => app.open_review(text, preview, win, cx),
                    Ok(Output::Pinned) => app.message = "已贴图".into(),
                    Ok(Output::Message(message)) if app.settings.is_none() => app.message = message.into(),
                    Ok(_) => {}
                    Err(error) => app.message = error,
                }
                if restore && app.ocr_result.is_none() { app.focus_after_review(win,cx); }
                cx.notify();
            });
        }).detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{Origin::*, Output, Preview, keeps_review, restore_panel};

    #[test]
    fn only_the_panel_button_hides_a_visible_launcher() {
        assert!(Panel.hides_panel(true));
        assert!(!Panel.hides_panel(false));
        for visible in [false, true] {
            assert!(!Shortcut.hides_panel(visible));
            for result in [Output::Cancelled, Output::Message("截图已复制"), Output::Pinned] {
                assert!(!restore_panel(Shortcut, visible, false, &Ok(result)));
            }
        }
    }

    #[test]
    fn shortcut_save_never_reveals_the_panel() {
        for result in [Ok(Output::Message("截图已保存")), Ok(Output::Cancelled), Err("写入失败".into())] {
            for visible in [false, true] {
                assert!(!restore_panel(Shortcut, visible, true, &result));
            }
            assert!(restore_panel(Panel, true, true, &result));
        }
    }

    #[test]
    fn capture_preserves_review_and_pin_behavior() {
        for result in [Ok(Output::Cancelled), Ok(Output::Message("截图已复制"))] {
            assert!(!restore_panel(Shortcut, false, false, &result));
            assert!(restore_panel(Panel, true, false, &result));
        }
        assert!(!restore_panel(Panel, true, false, &Ok(Output::Pinned)));
        assert!(restore_panel(Shortcut, false, false, &Err("识别失败".into())));
    }

    #[test]
    fn reselect_replaces_the_draft_only_after_new_ocr() {
        let results = [
            Ok(Output::Cancelled),
            Ok(Output::Message("截图已复制")),
            Ok(Output::Message("识别文字已复制")),
            Ok(Output::Message("截图已保存")),
            Ok(Output::Pinned),
            Ok(Output::Save(image::RgbaImage::new(1,1))),
            Err("重选失败".into()),
        ];
        assert!(results.iter().all(keeps_review));
        assert!(!restore_panel(Panel, true, false, &Ok(Output::Pinned)));
        let fresh = Ok(Output::Text("新识别".into(), Preview::new(image::RgbaImage::new(1,1), vec![])));
        assert!(!keeps_review(&fresh));
        assert!(restore_panel(Panel, true, false, &fresh));
    }
}
