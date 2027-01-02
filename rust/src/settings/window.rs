//! The draft stays on Launcher. This second GPUI root owns only the window's
//! render and focus context, never another copy of the preferences or store.
use super::*;
use crate::panel::frame::{opaque_window_frame, opaque_window_outline};
use flickd_preview::platform::desktop::{self, PanelBounds, PanelCapabilities, PanelEdge, preferences};
use gpui_component::{Root, Theme};
use std::{cell::Cell, rc::Rc};

pub(super) fn preview_material_key(prefs: &Prefs) -> (bool, bool, bool) {
    (prefs.dark, prefs.glass, prefs.blur)
}

#[cfg(test)]
mod tests {
    use super::{Prefs, preview_material_key};

    #[test]
    fn theme_only_edit_and_reset_change_the_native_preview_key() {
        let saved = Prefs::default();
        let mut draft = Prefs { dark: !saved.dark, ..saved.clone() };
        assert_ne!(preview_material_key(&draft), preview_material_key(&saved));
        let accent = Prefs { accent: 1, ..draft.clone() };
        assert_eq!(preview_material_key(&accent), preview_material_key(&draft));
        draft = Prefs::default();
        assert_eq!(preview_material_key(&draft), preview_material_key(&saved));
    }
}

pub(super) type FrameProbe = Rc<Cell<Option<FramePaint>>>;

#[derive(Clone, Copy, Debug)]
pub(super) struct FramePaint {
    edge: PanelEdge,
    size: Size<Pixels>,
    is_ocr: bool,
    rail_inset: Option<Pixels>,
    alpha: f32,
}

fn frame_edge(hwnd: isize, dark: bool, root_alpha: bool) -> PanelEdge {
    desktop::apply_frame(hwnd, dark, false, false);
    if desktop::suppress_native_border(hwnd) {
        PanelEdge::Native
    } else if root_alpha {
        let (_, edge) = desktop::apply_panel_frame(hwnd, dark, false, false, PanelCapabilities::current(hwnd));
        edge
    } else {
        PanelEdge::Square
    }
}

struct SettingsView {
    launcher: WeakEntity<Launcher>,
    edge: PanelEdge,
    chrome_clip: Option<PanelBounds>,
    _changes: [Subscription; 5],
}

impl SettingsView {
    fn effective_edge(&self, win: &Window, cx: &App) -> PanelEdge {
        match self.edge {
            _ if desktop::high_contrast() || win.is_maximized() || win.is_fullscreen() => PanelEdge::Square,
            PanelEdge::Gpu if cx.theme().background.a != 0. => PanelEdge::Square,
            edge => edge,
        }
    }

    fn sync_chrome_clip(&mut self, win: &Window, cx: &mut Context<Self>) {
        let Some(hwnd) = movement::hwnd(win) else { return; };
        let next = if desktop::needs_window_region(hwnd, self.effective_edge(win, cx)) {
            let Some(bounds) = PanelBounds::current(hwnd) else { return; };
            Some(bounds)
        } else { None };
        if next == self.chrome_clip { return; }
        self.chrome_clip = next;
        let handle = win.window_handle();
        cx.spawn(async move |view, cx| {
            // SetWindowRgn can dispatch native bounds messages synchronously.
            // Leave the GPUI leases and ignore stale or closed windows.
            if !view.read_with(cx, |view, cx| {
                view.chrome_clip == next && view.launcher.upgrade()
                    .is_some_and(|app| app.read(cx).settings_window() == Some(handle))
            }).unwrap_or(false) { return; }
            if let Some(bounds) = next { bounds.constrain_window_chrome(hwnd); }
            else { desktop::clear_window_chrome_clip(hwnd); }
        }).detach();
    }

    fn refresh_frame(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.sync_chrome_clip(win, cx);
        cx.notify();
    }
}

impl Render for SettingsView {
    fn render(&mut self, win: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let edge = self.effective_edge(win, cx);
        let (palette, content, probe, is_ocr, rail_inset) = self.launcher.update(cx, |app, cx| {
            let palette = Palette::themed(app.dark, app.prefs.accent);
            let is_ocr = app.ocr_result.is_some();
            let matching = app.settings_window() == Some(win.window_handle());
            let rail_inset = (matching && !is_ocr && edge == PanelEdge::Gpu)
                .then(|| px(1.).max(px(2. / win.scale_factor())));
            let probe = app.settings.as_ref().filter(|_| matching).and_then(|s| s.frame_probe.clone());
            let content = if !matching {
                None
            } else if is_ocr {
                Some(div().size_full().font_family("Microsoft YaHei UI").text_sm()
                    .capture_action(cx.listener(|app, _: &input::Escape, win, cx| {
                        if app.ocr_composing(win, cx) { return; }
                        cx.stop_propagation();
                        app.close_ocr(win, cx);
                    }))
                    .child(app.ocr_overlay(cx)).into_any_element())
            } else {
                Some(app.settings_content(rail_inset, cx))
            };
            (palette, content, probe, is_ocr, rail_inset)
        }).unwrap_or_else(|_| (Palette::new(cx.theme().is_dark()), None, None, false, None));
        // Keep the content solid even when the alpha swap chain paints the
        // corners. DWM still owns the system frame and its shadow.
        opaque_window_frame(palette.sheet, win, edge).children(content)
            .child(opaque_window_outline(palette, win, edge))
            .when_some(probe, |frame, probe| frame.child(canvas(|_, _, _| (), move |bounds, (), _, _| {
                probe.set(Some(FramePaint { edge, size: bounds.size, is_ocr, rail_inset, alpha: palette.sheet.a }));
            }).absolute().top_0().left_0().size_full()))
    }
}

impl Launcher {
    pub(crate) fn smoke_settings_frame(&self, win: &Window, cx: &App) {
        let settings = self.settings.as_ref().expect("settings are open");
        assert!(settings.window == win.window_handle(), "smoke must inspect the settings window");
        let hwnd = settings.movement.dialog;
        let bounds = desktop::PanelBounds::current(hwnd).expect("settings client bounds");
        let paint = settings.frame_probe.as_ref().and_then(|probe| probe.get()).expect("settings frame painted");
        let (width, height) = bounds.client_size();
        for (actual, expected) in [(paint.size.width, width), (paint.size.height, height)] {
            assert!((f32::from(actual) * win.scale_factor() - expected as f32).abs() <= 1., "{bounds:?} {paint:?}");
        }
        let guarded = desktop::needs_window_region(hwnd, paint.edge);
        assert!(bounds.matches_region(hwnd, guarded), "unexpected settings HWND region: {bounds:?} {paint:?}");
        if guarded {
            assert!(desktop::window_chrome_suppressed(hwnd), "settings DWM chrome: {paint:?}");
        }
        assert_eq!(paint.alpha, 1.);
        assert_eq!(paint.is_ocr, self.ocr_result.is_some());
        if desktop::high_contrast() { assert_eq!(paint.edge, PanelEdge::Square); }
        assert_ne!(paint.edge, PanelEdge::LegacyAcrylic);
        if paint.edge == PanelEdge::Gpu {
            assert_eq!(cx.theme().background.a, 0.);
            if !paint.is_ocr {
                let inset = paint.rail_inset.expect("GPU settings rail paints inside the rounded edge");
                assert!((f32::from(inset) * win.scale_factor()) >= 2. - f32::EPSILON);
            }
        } else { assert_eq!(paint.rail_inset, None); }
        eprintln!("settings frame smoke: {bounds:?} {paint:?} chrome_clip={guarded}");
    }

    pub(crate) fn focus_after_review(&self, win: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = &self.settings { s.focus.focus(win); }
        else { self.focus(win, cx); }
    }

    pub(crate) fn settings_window(&self) -> Option<AnyWindowHandle> {
        self.settings.as_ref().map(|s| s.window)
    }

    pub(crate) fn raise_settings(&self, cx: &Context<Self>) {
        let Some(s) = &self.settings else { return; };
        let (handle, hwnd) = (s.window, s.movement.dialog);
        cx.spawn(async move |view, cx| {
            if view.read_with(cx, |app, _| app.settings_window()).ok() == Some(Some(handle)) {
                desktop::focus_on_request(hwnd);
            }
        }).detach();
    }

    pub fn open_settings(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.settings.is_some() { self.raise_settings(cx); return; }
        if self.saving || self.capture_busy || self.has_modal() || !self.can_configure() { return; }
        let Some(main) = movement::hwnd(win) else { return; };
        let owner = win.window_handle();
        let focus = !self.smoke;
        let opts = WindowOptions {
            titlebar: Some(TitlebarOptions { title: Some("FlickD · 设置".into()),
                appears_transparent: true, ..Default::default() }),
            display_id: win.display(cx).map(|d| d.id()),
            show: false, focus: false, is_minimizable: false, is_resizable: false,
            window_background: WindowBackgroundAppearance::Opaque,
            ..Default::default()
        };
        // open_window draws immediately. Return the launcher's entity lease
        // before creating it, and establish the modal guard before losing focus.
        self.settings_opening = true;
        cx.notify();
        cx.spawn(async move |view, cx| {
            let Some(launcher) = view.upgrade() else { return; };
            let mut dialog = None;
            let opened = cx.open_window(opts, |win, cx| {
                dialog = movement::hwnd(win);
                let edge = dialog.map_or(PanelEdge::Square, |dialog| {
                    launcher.update(cx, |app, cx| {
                        let edge = frame_edge(dialog, app.dark, cx.theme().background.a == 0.);
                        app.init_settings(owner, Movement { main, dialog, aside: false }, win, cx);
                        edge
                    })
                });
                let guard = launcher.downgrade();
                win.on_window_should_close(cx, move |win, cx| {
                    guard.update(cx, |app, cx| {
                        if app.settings_window() != Some(win.window_handle()) { return true; }
                        app.close_settings(win, cx);
                        false // finish in the owner's context, then remove the dialog
                    }).unwrap_or(true)
                });
                let content = cx.new(|cx: &mut Context<SettingsView>| {
                    let mut view = SettingsView {
                        launcher: launcher.downgrade(), edge, chrome_clip: None,
                        _changes: [
                            cx.observe(&launcher, |_, _, cx| cx.notify()),
                            cx.observe_window_bounds(win, SettingsView::refresh_frame),
                            cx.observe_window_appearance(win, SettingsView::refresh_frame),
                            cx.observe_window_activation(win, SettingsView::refresh_frame),
                            cx.observe_global_in::<Theme>(win, SettingsView::refresh_frame),
                        ],
                    };
                    view.sync_chrome_clip(win, cx);
                    view
                });
                cx.new(|cx| Root::new(content, win, cx))
            });
            if let Ok(handle) = opened {
                if let Some(dialog) = dialog && preferences::present(main, dialog, focus) { return; }
                let _ = handle.update(cx, |_, win, _| win.remove_window());
            }
            let _ = view.update(cx, |app, cx| {
                app.settings_opening = false;
                app.settings = None;
                app.message = "无法打开设置窗口，请重试".into();
                cx.notify();
            });
        }).detach();
    }

    /// Actions initiated in the dialog that affect the main window (material,
    /// hotkeys, search focus, images) must execute with the owner's Window.
    pub(crate) fn with_settings_owner(&self, cx: &mut Context<Self>,
        run: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(s) = &self.settings else { return; };
        let (owner, dialog) = (s.owner, s.window);
        let view = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = owner.update(cx, |_, win, cx| {
                let _ = view.update(cx, |app, cx| {
                    if app.settings_window() == Some(dialog) { run(app, win, cx); }
                });
            });
        });
    }

    pub(crate) fn preview_material(&self, cx: &mut Context<Self>) {
        self.with_settings_owner(cx, |app, main, cx| {
            let Some(s) = &app.settings else { return; };
            let (dark, glass, blur) = preview_material_key(&s.draft);
            app.set_preview_material(dark, glass, blur, main, cx);
            cx.notify();
        });
    }

    pub(crate) fn smoke_preview_native_theme(&mut self, cx: &mut Context<Self>) {
        assert!(self.smoke && self.settings.is_some());
        let (dark, glass, blur) = preview_material_key(&self.prefs);
        let draft = &mut self.settings.as_mut().unwrap().draft;
        (draft.dark, draft.glass, draft.blur) = (!dark, glass, blur);
        self.preview_material(cx);
        self.with_settings_owner(cx, move |app, main, cx| {
            assert_eq!(preview_material_key(&app.prefs), (dark, glass, blur));
            app.smoke_assert_native_material(!dark, glass, blur);

            // Cancel the theme-only draft without committing preferences.
            app.finish_settings(main, cx);
            app.smoke_assert_native_material(dark, glass, blur);
            app.focus(main, cx);
            cx.notify();
        });
    }

    pub(super) fn close_settings(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.settings_busy() || self.settings_window() != Some(win.window_handle()) { return; }
        if self.ocr_result.is_some() { self.close_ocr(win, cx); return; }
        // Invalidate update work at the close request, not after the deferred
        // owner callback. Checking/downloading never prevents closing settings.
        if let Some(s) = &mut self.settings { s.about.close(); }
        self.with_settings_owner(cx, |app, main, cx| {
            if app.saving || app.update_installing() { return; }
            app.finish_settings(main, cx);
            app.message.clear();
            app.focus(main, cx);
            cx.notify();
        });
    }

    pub(crate) fn finish_settings(&mut self, main: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.settings.take() else { return; };
        debug_assert!(main.window_handle() == s.owner);
        self.transfer = Default::default();
        self.restore_saved_material(main, cx);
        // Re-enable the owner before destroying the focused window so Windows
        // can restore the previous application focus without a topmost raise.
        preferences::enable_main(s.movement.main);
        let dialog = s.window;
        cx.defer(move |cx| { let _ = dialog.update(cx, |_, win, _| win.remove_window()); });
    }
}
