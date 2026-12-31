use crate::launcher::Launcher;
use flickd_preview::platform::{capture::{self, Action}, desktop};
use gpui::{prelude::*, *};
use gpui_component::input::{Input, InputState};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{path::PathBuf, sync::Arc};

enum Output { Cancelled, Message(&'static str), Pinned, Text(String), Save(Arc<image::RgbaImage>) }

impl Launcher {
    pub fn begin_capture(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.capture_busy || self.saving || self.has_modal() || self.smoke { return; }
        let Ok(handle) = HasWindowHandle::window_handle(win) else { return; };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else { return; };
        let hwnd = handle.hwnd.get();
        self.capture_busy = true;
        self.message.clear();
        cx.notify();
        cx.spawn_in(win, async move |view,cx| {
            let was_visible = desktop::is_visible(hwnd);
            if was_visible { desktop::hide(hwnd); }
            // Invisible hotkey captures need no delay. If we just hid the panel,
            // synchronize with one compositor presentation off the GPUI thread.
            let Ok(job) = view.update_in(cx, |_,_,cx| cx.background_executor().spawn(async move {
                if was_visible {
                    unsafe { windows_sys::Win32::Graphics::Dwm::DwmFlush(); }
                }
                let Some(shot) = capture::snip::select()? else { return Ok(Output::Cancelled); };
                let image = Arc::new(shot.image);
                match shot.action {
                    Action::Copy => { capture::copy_image(&image,hwnd)?; Ok(Output::Message("截图已复制")) }
                    Action::Pin => { capture::pin::open(image,shot.x,shot.y)?; Ok(Output::Pinned) }
                    Action::Ocr => capture::ocr::recognize(&image).map(Output::Text),
                    Action::CopyText => {
                        let text = capture::ocr::recognize(&image)?;
                        capture::copy_text(&text,hwnd)?;
                        Ok(Output::Message("识别文字已复制"))
                    }
                    Action::Save => Ok(Output::Save(image)),
                }
            })) else { return; };
            let mut result = job.await;
            if !matches!(result,Ok(Output::Pinned))
                && (was_visible || !matches!(result,Ok(Output::Cancelled | Output::Message(_)))) {
                desktop::show(hwnd,false);
            }
            if let Ok(Output::Save(image)) = &result {
                let image = image.clone();
                let Ok(dialog) = view.update_in(cx, |app,_,cx| {
                    let root = PathBuf::from(app.data_directory());
                    let folder = if root.is_dir() { root.as_path() } else { root.parent().unwrap_or(root.as_path()) };
                    cx.prompt_for_new_path(folder,Some("FlickD-截图.png"))
                }) else { return; };
                result = match dialog.await {
                    Ok(Ok(Some(path))) => {
                        let Ok(save) = view.update_in(cx, |_,_,cx| cx.background_executor().spawn(async move {
                            capture::save_png(&image,&path)
                        })) else { return; };
                        save.await.map(|()| Output::Message("截图已保存"))
                    }
                    Ok(Ok(None)) => Ok(Output::Cancelled),
                    _ => Err("无法打开截图保存对话框".into()),
                };
            }
            let _ = view.update_in(cx, |app,win,cx| {
                app.capture_busy = false;
                match result {
                    Ok(Output::Text(text)) => app.show_ocr(text,win,cx),
                    Ok(Output::Pinned) => app.message = "已贴图".into(),
                    Ok(Output::Message(message)) => { app.message = message.into(); app.focus(win,cx); }
                    Ok(_) => app.focus(win,cx),
                    Err(error) => { app.message = error; app.focus(win,cx); }
                }
                cx.notify();
            });
        }).detach();
    }

    pub(crate) fn show_ocr(&mut self, text: String, win: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(win,cx).multi_line(true).rows(8).default_value(text));
        input.update(cx, |input,cx| input.focus(win,cx));
        self.ocr_result = Some(input);
    }

    pub fn close_ocr(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.ocr_result = None;
        self.focus(win,cx);
        cx.notify();
    }

    pub fn ocr_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(input) = self.ocr_result.as_ref() else { return div().into_any_element(); };
        let c = crate::panel::Palette::themed(self.dark,self.prefs.accent);
        let button = |id: &'static str, label: &'static str| div().id(id).px_3().py_2()
            .rounded(px(10.)).cursor_pointer().bg(c.tint).text_color(c.accent).child(label);
        div().absolute().top_0().left_0().size_full().occlude().bg(rgba(0x090e2078))
            .flex().items_center().justify_center().child(div().w(px(500.)).max_w_full().p_4()
                .rounded(px(18.)).bg(c.sheet).border_1().border_color(c.line).text_color(c.ink)
                .flex().flex_col().gap_3().child("本地 OCR · 可编辑结果")
                .child(Input::new(input))
                .child(div().flex().justify_end().gap_2()
                    .child(button("ocr-close","关闭").on_click(cx.listener(|app,_,win,cx| app.close_ocr(win,cx))))
                    .child(button("ocr-copy","复制文字").on_click(cx.listener(|app,_,win,cx| {
                        if let Some(input) = app.ocr_result.as_ref() {
                            cx.write_to_clipboard(ClipboardItem::new_string(input.read(cx).value().to_string()));
                            app.message = "识别文字已复制".into();
                            app.close_ocr(win,cx);
                        }
                    }))))).into_any_element()
    }
}
