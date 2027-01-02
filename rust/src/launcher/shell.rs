use super::*;
use crate::panel::frame::FramePaint;
use flickd_preview::platform::{desktop, tray::{self, Instance, InstanceGuard, Tray, TrayAction}};
use gpui_component::{Theme, ThemeMode};
use std::{cell::Cell, rc::Rc};

type Actions = async_channel::Receiver<TrayAction>;
type Binding = (Hotkey, async_channel::Receiver<()>);
const STARTUP_HINT: &str = "建议开启开机自动启动：设置 → 常规";

fn register(role: &str, key: &str) -> Result<Binding, String> {
    Hotkey::with_binding(key).map_err(|error| format!(
        "{role}快捷键 {key} 不可用，可能被系统或其他程序占用。请换一个组合键。{error}"
    ))
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Rebind {
    swap: bool,
    panel: bool,
    capture: bool,
}

impl Rebind {
    // A key moving between actions is already ours. Transfer its guard only
    // after commit, rather than unregistering it or competing with ourselves.
    fn plan(mut live: [Option<&str>; 2], saved: &Prefs, next: &Prefs) -> Self {
        let saved = configured_bindings(saved);
        let next = configured_bindings(next);
        // A previously unavailable, unchanged shortcut remains unregistered.
        let [panel, capture] = std::array::from_fn(|i| {
            if saved[i] == next[i] { live[i] } else { next[i] }
        });
        let swap = (panel.is_some() && panel == live[1]) || (capture.is_some() && capture == live[0]);
        if swap { live.swap(0, 1); }
        Self { swap, panel: panel != live[0], capture: capture != live[1] }
    }

    fn commit<T>(self, next: &Prefs, mut register: impl FnMut(&str, &str) -> Result<T, String>,
        save: impl FnOnce() -> Result<(), String>,
    ) -> Result<(Option<T>, Option<T>), String> {
        let [panel, capture] = configured_bindings(next);
        let panel = panel.filter(|_| self.panel).map(|key| register("面板", key)).transpose()?;
        let capture = capture.filter(|_| self.capture).map(|key| register("截图", key)).transpose()?;
        save()?;
        Ok((panel, capture))
    }
}

fn configured_bindings(prefs: &Prefs) -> [Option<&str>; 2] {
    [(!prefs.hotkey.is_empty()).then_some(prefs.hotkey.as_str()), prefs.capture_binding()]
}

fn missing_bindings(prefs: &Prefs, active: [bool; 2]) -> [Option<&str>; 2] {
    let [panel, capture] = configured_bindings(prefs);
    [panel.filter(|_| !active[0]), capture.filter(|_| !active[1])]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PanelMaterial { dark: bool, glass: bool, blur: bool }

impl From<&Prefs> for PanelMaterial {
    fn from(prefs: &Prefs) -> Self {
        Self { dark: prefs.dark, glass: prefs.glass, blur: prefs.blur }
    }
}

#[cfg(test)]
mod tests {
    use super::{Options, Prefs, Rebind, Shell, Store, missing_bindings};

    #[test]
    fn rebind_only_edited_keys_and_reuse_transferred_guards() {
        let live = [Some("Ctrl+Alt+F10"), Some("Ctrl+Alt+S")];
        let saved = Prefs {
            hotkey: "Ctrl+Alt+F10".into(), capture_key: true, capture_hotkey: "Ctrl+Alt+S".into(),
            ..Prefs::default()
        };
        let mut next = saved.clone();
        assert_eq!(Rebind::plan(live, &saved, &next), Rebind::default());
        let capture_only = Rebind { capture: true, ..Rebind::default() };
        assert_eq!(Rebind::plan([live[0], None], &saved, &next), Rebind::default());
        next.capture_hotkey = "Ctrl+Shift+A".into();
        assert_eq!(Rebind::plan(live, &saved, &next), capture_only);
        next.capture_key = false;
        assert_eq!(Rebind::plan(live, &saved, &next), capture_only);
        assert_eq!(Rebind::plan([live[0], None], &saved, &next), Rebind::default());
        next.hotkey = "Ctrl+Alt+S".into();
        assert_eq!(Rebind::plan(live, &saved, &next), Rebind { swap: true, ..capture_only });
        next.capture_key = true;
        next.capture_hotkey = "Ctrl+Alt+F10".into();
        assert_eq!(Rebind::plan(live, &saved, &next), Rebind { swap: true, ..Rebind::default() });
        next.hotkey = "Ctrl,Ctrl".into();
        assert_eq!(Rebind::plan(live, &saved, &next), Rebind { swap: true, panel: true, capture: false });
    }

    #[test]
    fn saving_unrelated_settings_keeps_unavailable_shortcuts_without_retrying_them() {
        let parent = tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
        let (mut store, saved) = Prefs::load(parent.path().to_owned()).unwrap();
        saved.save(&mut store).unwrap();
        let mut next = Prefs { dark: !saved.dark, sidebar_width: 200, ..saved.clone() };
        next.hotkey = "shift, SHIFT".into();
        next.validate().unwrap();
        let plan = Rebind::plan([None, saved.capture_binding()], &saved, &next);
        let guards = plan.commit::<()>(&next, |_, _| panic!("unchanged key retried"), || next.save(&mut store));
        assert_eq!(guards, Ok((None, None)));
        let (_, reloaded) = Prefs::load(parent.path().to_owned()).unwrap();
        assert_eq!(reloaded, next);
        assert_eq!(missing_bindings(&reloaded, [false, true]), [Some(saved.hotkey.as_str()), None]);
        parent.close().unwrap();
    }

    #[test]
    fn edited_conflict_never_writes_and_discards_only_staged_guards() {
        struct Guard<'a>(&'a std::cell::Cell<u32>);
        impl Drop for Guard<'_> {
            fn drop(&mut self) { self.0.set(self.0.get() + 1); }
        }
        let parent = tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
        let (mut store, saved) = Prefs::load(parent.path().to_owned()).unwrap();
        saved.save(&mut store).unwrap();
        let path = parent.path().join("preferences.json");
        let original = std::fs::read(&path).unwrap();
        let next = Prefs { hotkey: "Ctrl+F9".into(), capture_hotkey: "Ctrl+F8".into(), ..saved.clone() };
        let plan = Rebind::plan([Some(&saved.hotkey), saved.capture_binding()], &saved, &next);
        let drops = std::cell::Cell::new(0);
        let result = plan.commit(&next, |role, key| {
            match (role, key) {
                ("面板", "Ctrl+F9") => Ok(Guard(&drops)),
                ("截图", "Ctrl+F8") => Err("occupied".into()),
                _ => panic!("unexpected registration"),
            }
        }, || next.save(&mut store));
        assert_eq!(result.err().as_deref(), Some("occupied"));
        assert_eq!(drops.get(), 1);
        assert_eq!(std::fs::read(&path).unwrap(), original);

        let result = plan.commit(&next, |_, _| Ok(Guard(&drops)), || Err("write failed".into()));
        assert_eq!(result.err().as_deref(), Some("write failed"));
        assert_eq!(drops.get(), 3);
        assert_eq!(std::fs::read(path).unwrap(), original);
        parent.close().unwrap();
    }

    #[test]
    fn startup_suggestion_only_claims_a_normal_fresh_launch_with_a_free_status_line() {
        let parent = tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
        let root = parent.path().join("private-profile");
        let workspace = Store::open_in(root.clone()).unwrap().0;
        let mut shell = Shell {
            integrated: true,
            store: Some(Store::preferences_in(root.clone()).unwrap().0),
            ..Shell::default()
        };
        let normal = Options::default();
        let unregistered = Ok(false);
        let no_check = || -> Result<bool, String> {
            panic!("ineligible launches must not query the process token or write")
        };
        let workspace = Some(&workspace);
        assert_eq!(shell.startup_hint(&normal, workspace, &unregistered, true, no_check), None);

        shell.new_preferences = true;
        for (options, integrated) in [
            (Options { autostart: true, ..Default::default() }, true),
            (Options { demo: Some(1), ..Default::default() }, false),
            (Options { config: Some(root.join("explicit.json")), ..Default::default() }, false),
            (Options { smoke: true, ..Default::default() }, false),
            (Options { smoke_tray: true, ..Default::default() }, false),
        ] {
            shell.integrated = Shell::integrates(&options);
            assert_eq!(shell.integrated, integrated);
            assert_eq!(shell.startup_hint(&options, workspace, &unregistered, true, no_check), None);
        }
        shell.integrated = Shell::integrates(&normal);
        for state in [Ok(true), Err("unreadable startup".into())] {
            assert_eq!(shell.startup_hint(&normal, workspace, &state, true, no_check), None);
        }
        assert_eq!(shell.startup_hint(&normal, None, &unregistered, true, no_check), None);
        assert_eq!(shell.startup_hint(&normal, workspace, &unregistered, false, no_check), None);
        for restricted in [Ok(true), Err("unknown integrity".into())] {
            assert_eq!(shell.startup_hint(&normal, workspace, &unregistered, true, || restricted), None);
        }
        assert!(!root.exists());
        assert_eq!(shell.startup_hint(&normal, workspace, &unregistered, true, || Ok(false)),
            Some("建议开启开机自动启动：设置 → 常规"));
        assert_eq!(shell.startup_hint(&normal, workspace, &unregistered, true, || Ok(false)), None);
        parent.close().unwrap();
    }
}

#[derive(Default)]
pub struct Shell {
    pub(super) integrated: bool,
    pub(super) initial: Prefs,
    pub(super) warning: String,
    pub(super) store: Option<Store>,
    new_preferences: bool,
    no_motion: bool,
    hwnd: isize,
    chrome_clip: Option<(desktop::PanelBounds, desktop::PanelEdge)>,
    frame_caps: desktop::PanelCapabilities,
    backdrop: Option<desktop::Backdrop>,
    edge: desktop::PanelEdge,
    material: Option<PanelMaterial>,
    frame_paint: Rc<Cell<Option<FramePaint>>>,
    revision: u64,
    binding_serial: u64,
    panel_id: u64,
    capture_id: u64,
    capture_binding: Option<Hotkey>,
    events: Vec<Actions>,
    tray: Option<Tray>,
    instance: Option<InstanceGuard>,
}

impl Shell {
    fn integrates(options: &Options) -> bool {
        options.demo.is_none() && options.config.is_none() && !options.smoke && !options.smoke_tray
    }

    pub fn start(options: &Options) -> Option<Self> {
        let mut shell = Self {
            integrated: Self::integrates(options),
            no_motion: options.reduced_motion,
            ..Self::default()
        };
        if options.smoke_tray {
            // Opt-in isolated window test: no instance event, Run key or shortcuts.
            let (tray, events) = Tray::start().expect("create temporary smoke tray icon");
            shell.tray = Some(tray);
            shell.events.push(events);
            shell.initial.hotkey.clear();
            shell.initial.capture_key = false;
        }
        if shell.integrated {
            match tray::single_instance() {
                Ok(Instance::Forwarded) => return None,
                Ok(Instance::Primary(guard)) => {
                    shell.events.push(guard.show_requests());
                    shell.instance = Some(guard);
                }
                Err(e) => shell.warning = e,
            }
            match Tray::start() {
                Ok((tray, events)) => {
                    shell.tray = Some(tray);
                    shell.events.push(events);
                }
                Err(e) => shell.warning = format!("托盘不可用，将使用任务栏：{e}"),
            }
            match Prefs::open() {
                Ok((store, prefs, is_new)) => {
                    shell.store = Some(store);
                    shell.initial = prefs;
                    shell.new_preferences = is_new;
                }
                Err(e) => {
                    shell.initial = Prefs::recovery_defaults();
                    shell.warning = format!("偏好异常，已保留原件且不注册快捷键：{e}");
                }
            }
        }
        if options.light { shell.initial.dark = false; }
        Some(shell)
    }

    pub(super) fn startup_hint(&self, options: &Options, workspace: Option<&Store>,
        startup: &Result<bool, String>, idle_status: bool,
        low_integrity: impl FnOnce() -> Result<bool, String>,
    ) -> Option<&'static str> {
        if !self.integrated || options.autostart || !self.new_preferences
            || !idle_status || !matches!(startup, Ok(false))
        {
            return None;
        }
        let (prefs, workspace) = (self.store.as_ref()?, workspace?);
        // Do not recommend an action a restricted process may not be able to take.
        (matches!(low_integrity(), Ok(false)) && prefs.claim_startup_hint(workspace))
            .then_some(STARTUP_HINT)
    }

    pub fn has_tray(&self) -> bool { self.tray.as_ref().is_some_and(Tray::is_available) }
}

impl Launcher {
    fn sync_window_chrome(&mut self, win: &Window, cx: &mut Context<Self>) {
        let hwnd = self.shell.hwnd;
        let edge = self.panel_edge();
        let next = if (!win.is_maximized() || edge == desktop::PanelEdge::LegacyAcrylic)
            && !win.is_fullscreen() && desktop::needs_window_region(hwnd, edge)
        {
            let Some(bounds) = desktop::PanelBounds::current(hwnd) else { return; };
            Some((bounds, edge))
        } else { None };
        if self.shell.chrome_clip == next { return; }
        self.shell.chrome_clip = next;
        cx.spawn(async move |view, cx| {
            // Setting a window region can dispatch another native bounds
            // message. Do it after the current GPUI update has returned.
            if view.read_with(cx, |app, _| app.shell.chrome_clip == next).unwrap_or(false) {
                if let Some((bounds, edge)) = next { bounds.constrain_panel_window_chrome(hwnd, edge); }
                else { desktop::clear_window_chrome_clip(hwnd); }
            }
        }).detach();
    }

    pub(crate) fn panel_edge(&self) -> desktop::PanelEdge { self.shell.edge }

    pub(crate) fn panel_backdrop(&self) -> desktop::Backdrop {
        self.shell.backdrop.unwrap_or(desktop::Backdrop::Solid)
    }

    pub(crate) fn panel_paint_probe(&self) -> Option<Rc<Cell<Option<FramePaint>>>> {
        self.smoke.then(|| self.shell.frame_paint.clone())
    }

    pub(super) fn smoke_corners(&self) {
        use desktop::{Backdrop, PanelEdge};
        let bounds = desktop::PanelBounds::current(self.shell.hwnd).expect("open HWND client bounds");
        let paint = self.shell.frame_paint.get().expect("panel frame was painted");
        let native_edge = self.panel_edge();
        let edge = if bounds.maximized() || paint.fullscreen { PanelEdge::Square } else { native_edge };
        let clip = !paint.fullscreen && (!bounds.maximized() || native_edge == PanelEdge::LegacyAcrylic)
            && desktop::needs_window_region(self.shell.hwnd, native_edge);
        assert_eq!(self.shell.chrome_clip, clip.then_some((bounds, native_edge)));
        assert!(bounds.matches_panel_region(self.shell.hwnd, native_edge, clip),
            "unexpected HWND region: {bounds:?} {native_edge:?}");
        assert_eq!(desktop::window_chrome_suppressed(self.shell.hwnd), clip,
            "unexpected DWM/native paint state: {bounds:?} {edge:?}");
        assert_eq!(paint.edge, edge);
        assert_eq!(self.glass_active, self.panel_backdrop() != Backdrop::Solid);
        let (w, h) = bounds.client_size();
        assert!((paint.pixels.0 - w as f32).abs() <= 1. && (paint.pixels.1 - h as f32).abs() <= 1.,
            "client {w}x{h}, paint {paint:?}");
        match edge {
            PanelEdge::Gpu | PanelEdge::LegacyAcrylic => {
                assert!((paint.radius - desktop::PANEL_RADIUS * bounds.scale()).abs() < 0.01);
                assert!((paint.hairline - 1.).abs() < 0.01);
            }
            PanelEdge::Native => {
                assert!(paint.radius > 0. && paint.radius < desktop::PANEL_RADIUS * bounds.scale());
                assert!((paint.hairline - 1.).abs() < 0.01);
            }
            PanelEdge::Square => assert_eq!((paint.radius, paint.hairline), (0., 0.)),
        }
        if self.glass_active {
            assert!((0.35..=0.95).contains(&paint.alpha));
        } else { assert_eq!(paint.alpha, 1.); }
        eprintln!("rounding smoke: {:?} {bounds:?} {paint:?} chrome_clip={clip} nc_suppressed={clip}", self.panel_backdrop());
    }

    pub(crate) fn smoke_assert_native_material(&self, dark: bool, glass: bool, blur: bool) {
        assert_eq!(self.shell.material, Some(PanelMaterial { dark, glass, blur }));
    }

    pub(super) async fn smoke_native_chrome_switches(view: &WeakEntity<Self>, cx: &mut AsyncWindowContext) {
        use desktop::{Backdrop, PanelBounds, PanelEdge};
        let (saved, original, original_backdrop, initial_size) = view.update_in(cx, |app, _, _| {
            assert!(app.smoke && !app.shell.integrated && app.settings.is_none());
            (app.prefs.clone(), app.shell.material.unwrap(), app.panel_backdrop(),
                PanelBounds::current(app.shell.hwnd).unwrap().client_size())
        }).unwrap();
        for dark in [false, true] {
            for blur in [false, true, false] {
                view.update_in(cx, |app, win, cx| {
                    app.set_preview_material(dark, true, blur, win, cx);
                    cx.notify();
                }).unwrap();
                Timer::after(Duration::from_millis(120)).await;
                let acrylic = view.update_in(cx, |app, _, _| {
                    assert_eq!(PanelBounds::current(app.shell.hwnd).unwrap().client_size(), initial_size);
                    assert_eq!(app.prefs, saved);
                    app.smoke_assert_native_material(dark, true, blur);
                    app.smoke_corners();
                    // Win10 with composition/transparency enabled must keep real acrylic.
                    let acrylic = app.panel_edge() == PanelEdge::LegacyAcrylic;
                    if blur && desktop::supports_legacy_panel_blur(app.shell.hwnd) {
                        assert!(acrylic, "eligible Win10 blur must not fall back to transparent");
                    }
                    if acrylic {
                        assert!(blur);
                        assert_eq!(app.panel_backdrop(), Backdrop::GpuiBlur);
                    }
                    acrylic.then_some(app.shell.hwnd)
                }).unwrap();
                if let Some(hwnd) = acrylic {
                    assert!(desktop::probe_acrylic_resize(hwnd), "legacy acrylic resize hit targets");
                }
            }
        }
        view.update_in(cx, |app, win, cx| {
            app.apply_material(original, win, cx);
            cx.notify();
        }).unwrap();
        Timer::after(Duration::from_millis(120)).await;
        view.update_in(cx, |app, _, _| {
            assert_eq!(app.panel_backdrop(), original_backdrop);
            assert_eq!(app.prefs, saved);
            app.smoke_corners();
        }).unwrap();
        eprintln!("native chrome smoke ok: both themes, same-size transparent/acrylic switches and restore");
    }

    pub(super) fn connect(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if let Ok(handle) = HasWindowHandle::window_handle(win)
            && let RawWindowHandle::Win32(raw) = handle.as_raw() {
            self.shell.hwnd = raw.hwnd.get();
        }
        self.appearance(win,cx);
        cx.observe_window_bounds(win, |app, win, cx| app.sync_window_chrome(win, cx)).detach();
        // Refresh system capabilities without replacing the saved/draft material.
        cx.observe_window_activation(win, |app, win, cx| {
            if win.is_window_active() && desktop::PanelCapabilities::current(app.shell.hwnd) != app.shell.frame_caps {
                if let Some(material) = app.shell.material { app.apply_material(material, win, cx); }
            }
            // GPUI refreshes the Window on activation, but the cached panel
            // view also has to redraw its own focused/unfocused edge.
            cx.notify();
        }).detach();
        cx.observe_window_appearance(win, |app, win, cx| {
            if let Some(material) = app.shell.material { app.apply_material(material, win, cx); }
            cx.notify();
        }).detach();
        if !self.shell.integrated && !self.shell.has_tray() { return; }
        let hwnd = self.shell.hwnd;
        if !desktop::is_visible(hwnd) {
            let scale = win.scale_factor();
            cx.spawn_in(win, async move |_,_| {
                desktop::size_hidden(hwnd, (crate::INITIAL_SIZE.0 * scale).round() as i32,
                    (crate::INITIAL_SIZE.1 * scale).round() as i32);
            }).detach();
        }
        cx.on_app_quit(|app, _| {
            app.hotkey.take();
            app.shell.capture_binding.take();
            app.shell.tray.take();
            app.shell.instance.take();
            async {}
        }).detach();
        for events in self.shell.events.drain(..) {
            cx.spawn_in(win, async move |this, cx| {
                while let Ok(action) = events.recv().await {
                    if this.update_in(cx, |app, win, cx| match action {
                        TrayAction::Quit if app.update_installing() => app.report_installing(cx),
                        TrayAction::Quit if !app.saving && !app.screenshot_save_pending() => cx.quit(),
                        TrayAction::Quit => { app.message = "正在保存，请稍后退出".into(); cx.notify(); }
                        TrayAction::Show if !app.capture_busy => app.show(false,win,cx),
                        TrayAction::Settings if !app.capture_busy => app.show(true,win,cx),
                        _ => {}
                    }).is_err() { break; }
                }
            }).detach();
        }
        if self.shell.integrated && !self.prefs.hotkey.is_empty() {
            match register("面板", &self.prefs.hotkey) {
                Ok(binding) => self.listen(false, Some(binding),win,cx),
                Err(e) => self.message = e,
            }
        }
        if self.shell.integrated && let Some(key) = self.prefs.capture_binding() {
            match register("截图", key) {
                Ok(binding) => self.listen(true, Some(binding),win,cx),
                Err(e) => self.message = e,
            }
        }
        cx.observe_window_activation(win, |app, win, cx| {
            let hwnd = app.shell.hwnd;
            if win.is_window_active() {
                if app.message == "请点击搜索框开始输入" && !app.has_modal() && !app.capture_busy {
                    app.message.clear(); app.focus(win,cx); cx.notify();
                }
                return;
            }
            let revision = app.shell.revision;
            cx.spawn_in(win, async move |this,cx| {
                Timer::after(Duration::from_millis(140)).await;
                if this.update_in(cx, |app,_,_| app.shell.revision == revision).ok() == Some(true)
                    && !desktop::is_active(hwnd) { desktop::release_raise(hwnd); }
            }).detach();
            if !app.auto_hide() || !desktop::outside_click(hwnd)
                || app.composing(win,cx) { return; }
            cx.spawn_in(win, async move |this, cx| {
                Timer::after(Duration::from_millis(100)).await;
                let _ = this.update_in(cx, |app, win, cx| {
                    if revision == app.shell.revision && app.auto_hide() && desktop::is_visible(hwnd)
                        && !desktop::is_active(hwnd) && !app.composing(win,cx) { app.collapse(win,cx); }
                });
            }).detach();
        }).detach();
    }

    fn auto_hide(&self) -> bool {
        self.prefs.hide_outside && !self.has_modal() && !self.saving && !self.managing && !self.pending && !self.capture_busy
    }

    pub(super) fn smoke_tray(win: &Window, cx: &Context<Self>) {
        cx.spawn_in(win, async move |this, cx| {
            Timer::after(Duration::from_millis(250)).await;
            this.update_in(cx, |app,win,cx| {
                assert!(app.smoke && app.shell.has_tray() && !app.shell.integrated);
                assert!(!app.startup && app.hotkey.is_none() && !app.editable() && !app.can_configure());
                assert!(app.shell.capture_binding.is_none());
                assert!(!desktop::is_visible(app.shell.hwnd));
                app.show(false,win,cx);
            }).unwrap();
            Timer::after(Duration::from_millis(500)).await;
            this.update_in(cx, |app,win,cx| {
                assert!(desktop::is_visible(app.shell.hwnd));
                assert!(app.painted > 0);
                assert!(desktop::is_raised(app.shell.hwnd),"panel did not enter the topmost band");
                if desktop::is_active(app.shell.hwnd) {
                    assert!(app.input.read(cx).focus_handle(cx).is_focused(win));
                }
                eprintln!("tray smoke: visible, raised=true, active={}, viewport={:?}, translucent={}",
                    desktop::is_active(app.shell.hwnd), win.viewport_size(), app.glass_active);
                assert!(!app.should_close(win,cx));
            }).unwrap();
            Timer::after(Duration::from_millis(250)).await;
            this.update_in(cx, |app,win,cx| {
                assert!(!desktop::is_visible(app.shell.hwnd));
                assert!(!desktop::is_raised(app.shell.hwnd));
                app.show(false,win,cx);
            }).unwrap();
            Timer::after(Duration::from_millis(300)).await;
            let hwnd = this.update_in(cx, |app,_,_| {
                assert!(desktop::is_visible(app.shell.hwnd));
                assert!(desktop::is_raised(app.shell.hwnd));
                app.shell.hwnd
            }).unwrap();
            Self::smoke_capture_visibility(hwnd);
            this.update_in(cx, |app,win,cx| {
                app.shell.tray.take();
                assert!(app.should_close(win,cx));
                eprintln!("tray smoke ok: hidden start, show, close-to-tray, restore, remove, exit fallback");
                cx.quit();
            }).unwrap();
        }).detach();
    }

    fn listen(&mut self, capture: bool, binding: Option<Binding>, win: &Window, cx: &Context<Self>) {
        self.shell.binding_serial += 1;
        let id = self.shell.binding_serial;
        let guard = binding.map(|(guard, events)| {
            cx.spawn_in(win, async move |this, cx| {
                while events.recv().await.is_ok() {
                    if this.update_in(cx, |app, win, cx| {
                        if app.saving || app.capture_busy || app.update_installing() { return; }
                        let capture = app.shell.capture_id == id;
                        if !capture && app.shell.panel_id != id { return; }
                        // RegisterHotKey consumes these chords before GPUI sees KeyDown.
                        if let Some(dialog) = app.settings_window() {
                            let view = cx.weak_entity();
                            cx.defer(move |cx| {
                                let _ = dialog.update(cx, |_, win, cx| {
                                    let _ = view.update(cx, |app, cx| {
                                        // Installation can begin between receipt and deferred dispatch.
                                        if app.update_installing() || app.settings_window() != Some(dialog)
                                            || app.record_registered_shortcut(capture, win, cx) { return; }
                                        if capture { app.capture_from_shortcut(win, cx); }
                                        else { app.raise_settings(cx); }
                                    });
                                });
                            });
                            return;
                        }
                        if capture { app.capture_from_shortcut(win, cx); return; }
                        if desktop::is_active(app.shell.hwnd) {
                            if !app.has_modal() && !app.composing(win,cx) { app.collapse(win,cx); }
                        } else { app.show(false,win,cx); }
                    }).is_err() { break; }
                }
            }).detach();
            guard
        });
        if capture {
            self.shell.capture_id = id;
            self.shell.capture_binding = guard;
        } else {
            self.shell.panel_id = id;
            self.hotkey = guard;
        }
    }

    // Run native moves outside update_in: WM_DPICHANGED and focus notifications
    // can synchronously reenter the GPUI window. Never synthesize Alt for focus.
    fn show(&mut self, settings: bool, win: &mut Window, cx: &mut Context<Self>) {
        if self.update_installing() { return; }
        if self.settings.is_some() { self.raise_settings(cx); return; }
        if self.settings_opening { return; }
        if self.message == STARTUP_HINT { self.message.clear(); }
        if !self.has_modal() && !settings { self.focus(win,cx); }
        self.shell.revision += 1;
        let revision = self.shell.revision;
        let hwnd = self.shell.hwnd;
        let follow = self.prefs.follow_cursor && !self.has_modal();
        cx.spawn_in(win, async move |this, cx| {
            if this.update_in(cx, |app,_,_| app.shell.revision == revision && !app.update_installing()).ok() != Some(true) { return; }
            let previous = unsafe { GetForegroundWindow() as isize };
            let mut active = desktop::show(hwnd, follow);
            if !active {
                Timer::after(Duration::from_millis(50)).await;
                let valid = this.update_in(cx, |app,_,_| app.shell.revision == revision
                    && !app.capture_busy && !app.update_installing()).ok() == Some(true);
                let front = unsafe { GetForegroundWindow() as isize };
                if valid && (front == previous || front == hwnd || front == 0) {
                    active = desktop::focus_on_request(hwnd);
                }
            }
            let _ = this.update_in(cx, |app,win,cx| {
                if app.shell.revision != revision || app.update_installing() { return; }
                if !app.has_modal() {
                    app.reveal.snap(0.);
                    if settings && app.can_configure() { app.open_settings(win,cx); }
                    else {
                        app.focus(win,cx);
                        if !active { app.message = "请点击搜索框开始输入".into(); }
                        else if app.message == "请点击搜索框开始输入" { app.message.clear(); }
                    }
                }
                cx.notify();
            });
            // No activation means there may never be a blur event. Give the
            // user time to click the panel, then stop floating above other apps.
            if !active {
                Timer::after(Duration::from_secs(3)).await;
                if this.update_in(cx, |app,_,_| app.shell.revision == revision).ok() == Some(true)
                    && !desktop::is_active(hwnd) { desktop::release_raise(hwnd); }
            }
        }).detach();
    }

    pub fn collapse(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.message == STARTUP_HINT { self.message.clear(); cx.notify(); }
        self.shell.revision += 1;
        let revision = self.shell.revision;
        if !self.shell.has_tray() { self.minimize(win); return; }
        cx.spawn_in(win, async move |this, cx| {
            if let Ok(Some(hwnd)) = this.update_in(cx, |app,_,_| {
                (revision == app.shell.revision && app.shell.has_tray() && !app.capture_busy
                    && !app.settings_opening && app.settings.is_none())
                    .then_some(app.shell.hwnd)
            }) { desktop::hide(hwnd); }
        }).detach();
    }

    pub fn minimize(&mut self, win: &mut Window) {
        desktop::release_raise(self.shell.hwnd);
        win.minimize_window();
    }

    pub fn should_close(&mut self, win: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.update_installing() { self.report_installing(cx); return false; }
        if self.settings.is_some() || self.settings_opening { self.raise_settings(cx); return false; }
        if self.saving || self.capture_busy { return false; }
        if self.shell.has_tray() && self.prefs.close_to_tray {
            self.collapse(win,cx);
            return false;
        }
        true
    }

    fn report_installing(&mut self, cx: &mut Context<Self>) {
        self.message = "正在应用更新，请等待完成后再退出。".into();
        cx.notify();
    }

    fn appearance(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.dark = self.prefs.dark;
        self.animate = self.prefs.motion && !self.shell.no_motion && system_motion();
        self.apply_material(PanelMaterial::from(&self.prefs), win, cx);
    }

    pub(crate) fn set_material(&mut self, glass: bool, blur: bool, win: &mut Window, cx: &mut Context<Self>) {
        self.apply_material(PanelMaterial { dark: self.dark, glass, blur }, win, cx);
    }

    pub(crate) fn set_preview_material(&mut self, dark: bool, glass: bool, blur: bool, win: &mut Window, cx: &mut Context<Self>) {
        let material = PanelMaterial { dark, glass, blur };
        if self.shell.material != Some(material) { self.apply_material(material, win, cx); }
    }

    pub(crate) fn restore_saved_material(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        let saved = PanelMaterial::from(&self.prefs);
        if self.shell.material != Some(saved) { self.apply_material(saved, win, cx); }
    }

    fn apply_material(&mut self, material: PanelMaterial, win: &mut Window, cx: &mut Context<Self>) {
        let PanelMaterial { dark, glass, blur } = material;
        // Settings chrome and shared component tokens keep the committed theme;
        // the owner's panel already paints its preview palette from the draft.
        Theme::change(if self.dark { ThemeMode::Dark } else { ThemeMode::Light }, Some(win), cx);
        self.shell.material = Some(material);
        let caps = desktop::PanelCapabilities::current(self.shell.hwnd);
        self.shell.frame_caps = caps;
        // 'Opaque' here disables Win32's accent surface. The GPUI DComp swap
        // chain still clears to alpha zero and can expose its rounded corners.
        win.set_background_appearance(WindowBackgroundAppearance::Opaque);
        let (backdrop, edge) = desktop::apply_panel_frame(self.shell.hwnd, dark, glass, blur, caps);
        if backdrop == desktop::Backdrop::GpuiBlur {
            win.set_background_appearance(WindowBackgroundAppearance::Blurred);
        }
        self.shell.backdrop = Some(backdrop);
        self.shell.edge = edge;
        self.sync_window_chrome(win, cx);
        if self.smoke { eprintln!("frame backend: {backdrop:?} {edge:?} {caps:?}"); }
        self.glass_active = backdrop != desktop::Backdrop::Solid;
        let palette = crate::panel::Palette::themed(self.dark, self.prefs.accent);
        let theme = Theme::global_mut(cx);
        // The shared Component Root paints this token. With alpha-capable
        // frames the launcher's quad and settings' own opaque surface provide
        // their complete backgrounds; don't fill the launcher's corners here.
        theme.background = if edge != desktop::PanelEdge::Square { Hsla::transparent_black() } else { palette.base.into() };
        theme.foreground = palette.ink.into();
        theme.muted_foreground = palette.soft.into();
        theme.primary = palette.accent.into();
        theme.primary_foreground = palette.sheet.into();
        theme.input = palette.soft.into();
        theme.border = palette.line.into();
        theme.ring = palette.accent.into();
        theme.danger = palette.danger.into();
    }

    pub fn can_configure(&self) -> bool {
        self.shell.store.is_some() || (self.saving && !self.writing_workspace)
    }

    pub(crate) fn remembers_screenshot_folder(&self) -> bool { self.shell.integrated }

    pub(crate) fn inactive_shortcuts(&self) -> [Option<&str>; 2] {
        if !self.shell.integrated { return [None; 2]; }
        missing_bindings(&self.prefs, [self.hotkey.is_some(), self.shell.capture_binding.is_some()])
    }

    pub fn data_directory(&self) -> String {
        self.shell.store.as_ref().or(self.store.as_ref())
            .map(|s| s.directory().display().to_string()).unwrap_or_default()
    }

    pub fn switch_theme(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.saving || self.has_modal() { return; }
        if self.can_configure() {
            self.apply_settings(Prefs { dark: !self.dark, ..self.prefs.clone() }, self.startup, win,cx);
        } else {
            self.prefs.dark = !self.dark;
            self.appearance(win,cx);
            cx.notify();
        }
    }

    pub fn apply_settings(&mut self, mut next: Prefs, startup: bool, win: &mut Window, cx: &mut Context<Self>) {
        if self.saving || (self.has_modal() && self.settings.is_none()) { return; }
        if let Err(error) = next.validate() { self.message = error; cx.notify(); return; }
        let Some(mut store) = self.shell.store.take() else { return; };
        let integrated = self.shell.integrated;
        let old_startup = self.startup;
        let change_login = integrated && startup != old_startup;
        let plan = if integrated {
            Rebind::plan([
                self.hotkey.as_ref().map(|_| self.prefs.hotkey.as_str()),
                self.shell.capture_binding.as_ref().map(|_| self.prefs.capture_hotkey.as_str()),
            ], &self.prefs, &next)
        } else { Rebind::default() };
        self.saving = true;
        self.message = "正在保存设置…".into();
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            // Keep the existing registration alive until both commits succeed.
            let result = plan.commit(&next, register, || {
                if change_login { desktop::set_startup(startup)?; }
                if let Err(error) = next.save(&mut store) {
                    if change_login && let Err(rollback) = desktop::set_startup(old_startup) {
                        return Err(format!("{error}；启动项回退失败：{rollback}"));
                    }
                    return Err(error);
                }
                Ok(())
            });
            let actual = if change_login { desktop::startup_enabled() } else { old_startup };
            (store, next, actual, result)
        });
        cx.spawn_in(win, async move |this, cx| {
            let (store, next, actual, result) = job.await;
            let _ = this.update_in(cx, |app,win,cx| {
                app.shell.store = Some(store);
                app.saving = false;
                app.startup = actual;
                match result {
                    Err(error) => app.message = error,
                    Ok((binding,capture_binding)) => {
                        if plan.swap {
                            std::mem::swap(&mut app.hotkey, &mut app.shell.capture_binding);
                            std::mem::swap(&mut app.shell.panel_id, &mut app.shell.capture_id);
                        }
                        if plan.panel { app.listen(false,binding,win,cx); }
                        if plan.capture { app.listen(true,capture_binding,win,cx); }
                        if next.density != app.prefs.density || next.icon_size != app.prefs.icon_size
                            || next.labels != app.prefs.labels { app.reset_scroll(); }
                        app.prefs = next;
                        app.appearance(win,cx);
                        app.finish_settings(win, cx);
                        let [panel, capture] = app.inactive_shortcuts();
                        let solid_fallback = app.prefs.glass && !app.glass_active;
                        app.message = if panel.is_some() || capture.is_some() {
                            let roles = match (panel, capture) {
                                (Some(_), Some(_)) => "面板、截图",
                                (Some(_), None) => "面板",
                                _ => "截图",
                            };
                            let fallback = if solid_fallback { " · 当前系统使用实色背景" } else { "" };
                            format!("设置已保存 · {roles}快捷键未生效{fallback}")
                        } else if solid_fallback {
                            "已保存 · 当前系统使用实色背景".into()
                        } else { "设置已保存".into() };
                        app.focus(win,cx);
                    }
                }
                cx.notify();
            });
        }).detach();
    }
}
