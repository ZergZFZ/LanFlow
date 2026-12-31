use super::*;
use flickd_preview::platform::{desktop, tray::{self, Instance, InstanceGuard, Tray, TrayAction}};
use gpui_component::{Theme, ThemeMode};

type Actions = async_channel::Receiver<TrayAction>;
type Binding = (Hotkey, async_channel::Receiver<()>);
const CAPTURE_KEY: &str = "Ctrl+Alt+S";

#[derive(Default)]
pub struct Shell {
    pub(super) integrated: bool,
    pub(super) initial: Prefs,
    pub(super) warning: String,
    pub(super) store: Option<Store>,
    no_motion: bool,
    hwnd: isize,
    revision: u64,
    binding: u64,
    capture_revision: u64,
    capture_binding: Option<Hotkey>,
    events: Vec<Actions>,
    tray: Option<Tray>,
    instance: Option<InstanceGuard>,
}

impl Shell {
    pub fn start(options: &Options) -> Option<Self> {
        let mut shell = Self {
            integrated: options.demo.is_none() && options.config.is_none() && !options.smoke,
            no_motion: options.reduced_motion,
            ..Self::default()
        };
        if options.smoke_tray {
            // Opt-in isolated window test: no instance event, Run key or shortcuts.
            let (tray, events) = Tray::start().expect("create temporary smoke tray icon");
            shell.tray = Some(tray);
            shell.events.push(events);
            shell.initial.hotkey.clear();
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
                Ok((store, prefs)) => { shell.store = Some(store); shell.initial = prefs; }
                Err(e) => shell.warning = format!("偏好异常，已保留原件并使用默认设置：{e}"),
            }
        }
        if options.light { shell.initial.dark = false; }
        Some(shell)
    }

    pub fn has_tray(&self) -> bool { self.tray.as_ref().is_some_and(Tray::is_available) }
}

impl Launcher {
    pub(super) fn connect(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if let Ok(handle) = HasWindowHandle::window_handle(win)
            && let RawWindowHandle::Win32(raw) = handle.as_raw() {
            self.shell.hwnd = raw.hwnd.get();
        }
        self.appearance(win,cx);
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
                        TrayAction::Quit if !app.saving => cx.quit(),
                        TrayAction::Quit => { app.message = "正在保存，请稍后退出".into(); cx.notify(); }
                        TrayAction::Show if !app.capture_busy => app.show(false,win,cx),
                        TrayAction::Settings if !app.capture_busy => app.show(true,win,cx),
                        _ => {}
                    }).is_err() { break; }
                }
            }).detach();
        }
        if self.shell.integrated && !self.prefs.hotkey.is_empty() {
            match Hotkey::with_binding(&self.prefs.hotkey) {
                Ok(binding) => self.listen(Some(binding),win,cx),
                Err(e) => self.message = e,
            }
        }
        if self.shell.integrated && self.prefs.capture_key {
            match Hotkey::with_binding(CAPTURE_KEY) {
                Ok(binding) => self.listen_capture(Some(binding),win,cx),
                Err(e) => self.message = format!("截图快捷键不可用：{e}"),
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
            this.update_in(cx, |app,win,cx| {
                assert!(desktop::is_visible(app.shell.hwnd));
                assert!(desktop::is_raised(app.shell.hwnd));
                app.shell.tray.take();
                assert!(app.should_close(win,cx));
                eprintln!("tray smoke ok: hidden start, show, close-to-tray, restore, remove, exit fallback");
                cx.quit();
            }).unwrap();
        }).detach();
    }

    fn listen(&mut self, binding: Option<Binding>, win: &Window, cx: &Context<Self>) {
        self.shell.binding += 1;
        let revision = self.shell.binding;
        self.hotkey = binding.map(|(guard, events)| {
            cx.spawn_in(win, async move |this, cx| {
                while events.recv().await.is_ok() {
                    if this.update_in(cx, |app, win, cx| {
                        if app.shell.binding != revision || app.saving || app.capture_busy { return; }
                        if desktop::is_active(app.shell.hwnd) {
                            if !app.has_modal() && !app.composing(win,cx) { app.collapse(win,cx); }
                        } else { app.show(false,win,cx); }
                    }).is_err() { break; }
                }
            }).detach();
            guard
        });
    }

    fn listen_capture(&mut self, binding: Option<Binding>, win: &Window, cx: &Context<Self>) {
        self.shell.capture_revision += 1;
        let revision = self.shell.capture_revision;
        self.shell.capture_binding = binding.map(|(guard,events)| {
            cx.spawn_in(win, async move |this,cx| {
                while events.recv().await.is_ok() {
                    if this.update_in(cx, |app,win,cx| {
                        if app.shell.capture_revision == revision { app.begin_capture(win,cx); }
                    }).is_err() { break; }
                }
            }).detach();
            guard
        });
    }

    // Run native moves outside update_in: WM_DPICHANGED and focus notifications
    // can synchronously reenter the GPUI window. Never synthesize Alt for focus.
    fn show(&mut self, settings: bool, win: &mut Window, cx: &mut Context<Self>) {
        if !self.has_modal() && !settings { self.focus(win,cx); }
        self.shell.revision += 1;
        let revision = self.shell.revision;
        let hwnd = self.shell.hwnd;
        let follow = self.prefs.follow_cursor && !self.has_modal();
        cx.spawn_in(win, async move |this, cx| {
            if this.update_in(cx, |app,_,_| app.shell.revision == revision).ok() != Some(true) { return; }
            let previous = unsafe { GetForegroundWindow() as isize };
            let mut active = desktop::show(hwnd, follow);
            if !active {
                Timer::after(Duration::from_millis(50)).await;
                let valid = this.update_in(cx, |app,_,_| app.shell.revision == revision && !app.capture_busy).ok() == Some(true);
                let front = unsafe { GetForegroundWindow() as isize };
                if valid && (front == previous || front == hwnd || front == 0) {
                    active = desktop::focus_on_request(hwnd);
                }
            }
            let _ = this.update_in(cx, |app,win,cx| {
                if app.shell.revision != revision { return; }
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
        self.shell.revision += 1;
        let revision = self.shell.revision;
        if !self.shell.has_tray() { self.minimize(win); return; }
        cx.spawn_in(win, async move |this, cx| {
            if let Ok(Some(hwnd)) = this.update_in(cx, |app,_,_| {
                (revision == app.shell.revision && app.shell.has_tray()).then_some(app.shell.hwnd)
            }) { desktop::hide(hwnd); }
        }).detach();
    }

    pub fn minimize(&mut self, win: &mut Window) {
        desktop::release_raise(self.shell.hwnd);
        win.minimize_window();
    }

    pub fn should_close(&mut self, win: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.saving || self.capture_busy { return false; }
        if self.shell.has_tray() && self.prefs.close_to_tray {
            self.collapse(win,cx);
            return false;
        }
        true
    }

    fn appearance(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.dark = self.prefs.dark;
        self.animate = self.prefs.motion && !self.shell.no_motion && system_motion();
        self.set_material(self.prefs.glass,self.prefs.blur,win,cx);
    }

    pub(crate) fn set_material(&mut self, glass: bool, blur: bool, win: &mut Window, cx: &mut Context<Self>) {
        Theme::change(if self.dark { ThemeMode::Dark } else { ThemeMode::Light }, Some(win), cx);
        win.set_background_appearance(WindowBackgroundAppearance::Opaque);
        let backdrop = desktop::apply_frame(self.shell.hwnd, self.dark, glass, blur);
        match backdrop {
            desktop::Backdrop::Transparent => win.set_background_appearance(WindowBackgroundAppearance::Transparent),
            desktop::Backdrop::GpuiBlur => win.set_background_appearance(WindowBackgroundAppearance::Blurred),
            _ => {}
        }
        if self.smoke { eprintln!("frame backend: {backdrop:?}"); }
        self.glass_active = backdrop != desktop::Backdrop::Solid;
        if self.glass_active { Theme::global_mut(cx).background = Hsla::transparent_black(); }
    }

    pub fn can_configure(&self) -> bool {
        self.shell.store.is_some() || (self.saving && !self.writing_workspace)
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
        if self.saving || self.editor.is_some() || self.organizer_modal() { return; }
        if let Err(error) = next.validate() { self.message = error; cx.notify(); return; }
        let Some(mut store) = self.shell.store.take() else { return; };
        let integrated = self.shell.integrated;
        let old_startup = self.startup;
        let change_login = integrated && startup != old_startup;
        let rebind = integrated && (next.hotkey != self.prefs.hotkey
            || (self.settings.is_some() && !next.hotkey.is_empty() && self.hotkey.is_none()));
        let rebind_capture = integrated && (next.capture_key != self.prefs.capture_key
            || (self.settings.is_some() && next.capture_key && self.shell.capture_binding.is_none()));
        self.saving = true;
        self.message = "正在保存设置…".into();
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            // Keep the existing registration alive until both commits succeed.
            let result = (|| -> Result<(Option<Binding>,Option<Binding>),String> {
                let binding = if rebind && !next.hotkey.is_empty() {
                    Some(Hotkey::with_binding(&next.hotkey)?)
                } else { None };
                let capture_binding = if rebind_capture && next.capture_key {
                    Some(Hotkey::with_binding(CAPTURE_KEY)?)
                } else { None };
                if change_login { desktop::set_startup(startup)?; }
                if let Err(error) = next.save(&mut store) {
                    if change_login && let Err(rollback) = desktop::set_startup(old_startup) {
                        return Err(format!("{error}；启动项回退失败：{rollback}"));
                    }
                    return Err(error);
                }
                Ok((binding,capture_binding))
            })();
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
                        if rebind { app.listen(binding,win,cx); }
                        if rebind_capture { app.listen_capture(capture_binding,win,cx); }
                        if next.density != app.prefs.density || next.icon_size != app.prefs.icon_size
                            || next.labels != app.prefs.labels { app.reset_scroll(); }
                        app.prefs = next;
                        app.appearance(win,cx);
                        app.settings = None;
                        app.transfer = Default::default();
                        app.message = if app.prefs.glass && !app.glass_active {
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
