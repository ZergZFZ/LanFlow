//! Native title-bar dragging is unconstrained by the launcher. Placement is
//! explicit; switching pages, previewing a value and changing DPI never recenter.
use super::*;
use flickd_preview::platform::desktop::preferences;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

pub(super) fn hwnd(win: &Window) -> Option<isize> {
    match HasWindowHandle::window_handle(win).ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

#[derive(Clone, Copy)]
pub(super) struct Movement {
    pub main: isize,
    pub dialog: isize,
    pub aside: bool,
}

impl Launcher {
    pub(crate) fn place_settings(&mut self, aside: bool, cx: &mut Context<Self>) {
        let Some(s) = &self.settings else { return; };
        let Movement { main, dialog, .. } = s.movement;
        let handle = s.window;
        cx.spawn(async move |view, cx| {
            if view.read_with(cx, |app, _| app.settings_window()).ok() != Some(Some(handle)) { return; }
            if preferences::position(main, dialog, aside) {
                let _ = view.update(cx, |app, cx| {
                    if let Some(s) = &mut app.settings && s.window == handle {
                        s.movement.aside = aside;
                        cx.notify();
                    }
                });
            }
        }).detach();
    }
}

impl Ui<'_, '_> {
    pub(super) fn drag_handle(&self) -> Div {
        // The focusable parent would otherwise prevent_default on the first
        // mouse-down and suppress Windows' HTCAPTION drag loop.
        div().occlude().window_control_area(WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, self.cx.listener(|app, ev: &MouseDownEvent, win, cx| {
                // Let Windows handle the first press, including monitor transitions.
                if ev.click_count == 2 {
                    win.prevent_default();
                    cx.stop_propagation();
                    app.place_settings(false, cx);
                }
            }))
    }
}
