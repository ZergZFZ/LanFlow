mod changes;
mod shell;
pub use shell::Shell;

use crate::{organizer::Selection, prefs::{Prefs, SIDEBAR_WIDTH_MAX, SIDEBAR_WIDTH_MIN}, settings::Settings};
use crate::{Options, editor::Editor, session::{Session, Snapshot}};
use flickd_preview::store::Store;
use flickd_preview::{icons::IconPool, motion::Motion, platform::{self, Hotkey}, workspace::Workspace};
use gpui::{prelude::*, *};
use gpui_component::input::{InputEvent, InputState};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{collections::HashMap, sync::Arc, time::{Duration, Instant}};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub(crate) struct Launcher {
    shell: Shell,
    pub prefs: Prefs,
    pub settings: Option<Settings>,
    pub(crate) settings_opening: bool,
    pub transfer: crate::transfer::Transfer,
    pub capture_busy: bool,
    pub ocr_result: Option<crate::clipping::OcrReview>,
    pub import: Option<crate::import::ImportReview>,
    pub failed_launch: Option<usize>,
    hover_ticket: u64,
    hover_group: Option<usize>,
    pub(crate) group_rail: crate::panel::GroupRail,
    pub selection: Selection,
    pub startup: bool,
    pub glass_active: bool,
    pub reveal: Motion,
    pub overlay: Motion,
    was_modal: bool,
    pub data: Arc<Workspace>,
    pub editor: Option<Editor>,
    pub managing: bool,
    pub saving: bool,
    pub load_error: Option<String>,
    pub undo: Option<Snapshot>,
    store: Option<Store>,
    writing_workspace: bool,
    edit_revision: usize,
    icon_ids: Vec<usize>,
    next_icon_id: usize,
    pub logo: Arc<Image>,
    pub input: Entity<InputState>,
    compact_search: bool,
    pub query: String,
    pub group: Option<usize>,
    pub rows: Vec<usize>,
    pub counts: Vec<usize>,
    pub cols: usize,
    pub selected: Option<usize>,
    pub hovered: Option<usize>,
    pub heat: HashMap<usize, Motion>,
    pub scroll: UniformListScrollHandle,
    smooth: Motion,
    target: Option<f32>,
    last: Option<Instant>,
    pub dark: bool,
    pub animate: bool,
    pub message: String,
    pub hotkey: Option<Hotkey>,
    pub pool: IconPool,
    cache: HashMap<usize, (Option<Arc<RenderImage>>, u64)>,
    tick: u64,
    pending: bool,
    pub smoke: bool,
    pub painted: usize,
}

fn system_motion() -> bool {
    let mut enabled = 1i32;
    unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut enabled).cast(), 0); }
    enabled != 0
}

fn sidebar_width(viewport: f32, requested: u16) -> f32 {
    // Preserve the R4 toolbar and organizer controls at the 640px minimum.
    const MIN_WORKSPACE: f32 = 458.;
    let preferred = f32::from(requested.clamp(SIDEBAR_WIDTH_MIN, SIDEBAR_WIDTH_MAX));
    preferred.min((viewport - MIN_WORKSPACE).max(f32::from(SIDEBAR_WIDTH_MIN)))
}

fn uses_compact_search(workspace_width: f32) -> bool {
    // Same breakpoint as the R4 736px window with its fixed 182px sidebar.
    workspace_width < 554.
}

fn search_placeholder(compact: bool) -> &'static str {
    if compact { "搜索" } else { "搜索应用、文件夹或别名" }
}

impl Launcher {
    pub fn new(session: Session, mut shell: Shell, options: &Options, window: &mut Window, cx: &mut Context<Self>) -> Self {
        crate::panel::bind_group_keys(cx);
        let Session { data, store, error } = session;
        let viewport: f32 = window.viewport_size().width.into();
        let compact_search = uses_compact_search(viewport - sidebar_width(viewport, shell.initial.sidebar_width));
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(search_placeholder(compact_search)));
        cx.observe_window_bounds(window, |app, win, cx| {
            app.dismiss_group_menu(win, cx);
        }).detach();
        cx.observe_window_activation(window, |app, win, cx| {
            if !win.is_window_active() { app.dismiss_group_menu(win, cx); }
        }).detach();
        input.update(cx, |input, cx| input.focus(window, cx));
        cx.subscribe_in(&input, window, |this: &mut Self, field, event: &InputEvent, win, cx| {
            match event {
                InputEvent::Change => {
                    let query = field.read(cx).value().to_string();
                    if this.query != query { this.filter(query, cx); }
                }
                InputEvent::PressEnter { .. } => {
                    if field.read(cx).focus_handle(cx).is_focused(win)
                        && !this.composing(win, cx) && let Some(pos) = this.selected {
                        this.launch(pos, win, cx);
                    }
                }
                _ => {}
            }
        }).detach();

        let pool = IconPool::new();
        let events = pool.events.clone();
        cx.spawn_in(window, async move |this, cx| {
            while events.recv().await.is_ok() {
                if this.update_in(cx, |this, win, cx| this.receive_icons(win, cx)).is_err() { break; }
            }
        }).detach();

        if options.smoke_tray { Self::smoke_tray(window,cx); }
        else if options.smoke { Self::smoke_test(window, cx); }
        let prefs = std::mem::take(&mut shell.initial);
        let message = std::mem::take(&mut shell.warning);
        let startup_status = if shell.integrated { platform::desktop::startup_status() } else { Ok(false) };
        let mut counts = vec![0; data.groups.len()];
        for item in &data.items { counts[item.group] += 1; }
        let mut app = Self {
            startup: matches!(startup_status, Ok(true)),
            shell, prefs, settings: None, settings_opening: false, transfer: Default::default(), selection: Selection::default(), glass_active: false,
            capture_busy: false, ocr_result: None, import: None, failed_launch: None,
            hover_ticket: 0, hover_group: None, group_rail: Default::default(),
            reveal: Motion::new(0.), overlay: Motion::new(1.), was_modal: false,
            editor: None, managing: false, saving: false, writing_workspace: false, load_error: error, store,
            undo: None, edit_revision: 0, icon_ids: (0..data.items.len()).collect(),
            next_icon_id: data.items.len(),
            logo: Arc::new(Image::from_bytes(ImageFormat::Png,
                include_bytes!("../../native/FlickD.Desktop/Assets/FlickD.png").to_vec())),
            rows: data.search(None, ""), data, input, compact_search, query: String::new(), group: None, counts,
            cols: 1, selected: None, hovered: None, heat: HashMap::new(),
            scroll: UniformListScrollHandle::new(), smooth: Motion::new(0.), target: None,
            last: None, dark: false, animate: false,
            message, hotkey: None, pool, cache: HashMap::new(), tick: 0, pending: false,
            smoke: options.smoke, painted: 0,
        };
        app.connect(window,cx);
        // Check after hotkey registration so no startup warning is displaced.
        let idle_status = app.message.is_empty() && app.load_error.is_none() && app.data.notice.is_empty();
        if let Some(hint) = app.shell.startup_hint(options, app.store.as_ref(), &startup_status,
            idle_status, Store::is_low_integrity)
        {
            app.message = hint.into();
        }
        app
    }

    pub(crate) fn effective_sidebar_width(&self, win: &Window, cx: &App) -> f32 {
        let requested = self.settings.as_ref().map_or(self.prefs.sidebar_width, |settings| settings.preview_sidebar_width(cx));
        sidebar_width(win.viewport_size().width.into(), requested)
    }

    pub(crate) fn sync_search_placeholder(&mut self, workspace_width: f32, win: &mut Window, cx: &mut Context<Self>) {
        let compact = uses_compact_search(workspace_width);
        if compact != self.compact_search {
            self.compact_search = compact;
            // Keep the existing input entity/value/IME state when a width preview
            // or a resize crosses the breakpoint.
            self.input.update(cx, |field, cx| field.set_placeholder(search_placeholder(compact), win, cx));
        }
    }

    /// Optional visual review of the real GPUI window. Only the isolated smoke
    /// process can enter this path; it never loads a real workspace or binds keys.
    async fn smoke_visual(view: &WeakEntity<Self>, cx: &mut AsyncWindowContext, stage: &str) {
        let Some(stage_file) = std::env::var_os("FLICKD_SMOKE_VISUAL").map(std::path::PathBuf::from) else { return; };
        let r5 = stage.starts_with("r5-");
        if !std::env::var("FLICKD_SMOKE_VISUAL_STAGES").ok().map_or(!r5, |allowed| {
            allowed.split(',').any(|entry| entry.trim() == stage)
        }) { return; }
        view.update_in(cx, |app,win,cx| {
            assert!(app.smoke && !app.shell.integrated);
            // The older visual script requests a solid baseline. R5 stages
            // capture the current material without changing the smoke flow.
            if !r5 { app.set_material(false, false, win, cx); }
            cx.notify();
        }).unwrap();
        // Wait for the scene to paint before signalling to the screenshot reviewer.
        Timer::after(Duration::from_millis(350)).await;
        std::fs::write(&stage_file, stage).expect("write visual stage");
        for _ in 0..900 {
            if stage_file.with_extension(stage).is_file() { return; }
            Timer::after(Duration::from_millis(100)).await;
        }
    }

    /// Exercise this app's own event model without launching targets, touching
    /// the user's configuration, registering hotkeys or sending OS input.
    fn smoke_test(window: &Window, cx: &Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            Timer::after(Duration::from_millis(500)).await;
            Self::smoke_visual(&this, cx, "main").await;
            Self::smoke_visual(&this, cx, "r5-main").await;
            this.update_in(cx, |this, _, cx| {
                let handle = this.scroll.0.borrow().base_handle.clone();
                let bounds = handle.bounds();
                assert!(bounds.size.width > px(200.) && bounds.size.height > px(100.));
                assert!(handle.max_offset().height > px(1000.));
                this.wheel(&ScrollWheelEvent {
                    position: bounds.center(),
                    delta: ScrollDelta::Lines(point(0., -6.)),
                    ..Default::default()
                }, cx);
            }).unwrap();
            Timer::after(Duration::from_millis(500)).await;
            let original = this.update_in(cx, |this, win, cx| {
                let y = this.scroll.0.borrow().base_handle.offset().y;
                assert!((f32::from(y)+186.).abs() < 1., "wheel stopped at {y:?}");
                let original = win.viewport_size();
                win.resize(size(px(640.), px(440.)));
                this.select_group(Some(2), win, cx);
                assert!(this.rows.iter().all(|&id| this.data.items[id].group == 2));
                original
            }).unwrap();
            Timer::after(Duration::from_millis(240)).await;
            this.update_in(cx, |this, win, cx| {
                let size = win.viewport_size();
                assert!((f32::from(size.width) - 640.).abs() < 2., "{size:?}");
                eprintln!("compact search smoke: {size:?}");
                this.smoke_corners();
                this.input.update(cx, |f,cx| f.set_value("jsq", win, cx));
            }).unwrap();
            Timer::after(Duration::from_millis(250)).await;
            this.update_in(cx, |this, win, cx| {
                assert_eq!(this.rows.first(), Some(&1));
                assert_eq!(this.selected, Some(0));
                assert_eq!(this.cols, 1, "search results must use one item per row");
                assert!(this.data.items[1].match_reason(&this.query).is_some());
                win.dispatch_action(Box::new(gpui_component::input::MoveDown), cx);
            }).unwrap();
            Timer::after(Duration::from_millis(250)).await;
            this.update_in(cx, |this, _, _| {
                assert_eq!(this.selected, Some(1));
            }).unwrap();
            Self::smoke_search_retry(&this, cx).await;
            this.update_in(cx, |_, win, cx| {
                win.dispatch_action(Box::new(gpui_component::input::Escape), cx);
            }).unwrap();
            Timer::after(Duration::from_millis(250)).await;
            this.update_in(cx, |this, win, _| {
                win.resize(original);
                let icons = this.cache.values().filter(|(icon,_)| icon.is_some()).count();
                assert!(this.painted > 0 && icons > 0 && this.query.is_empty());
                assert_eq!(this.rows, this.data.search(Some(2), ""));
                eprintln!("smoke ok: grid_passes={} icons={} group_items={}", this.painted, icons, this.rows.len());
            }).unwrap();
            Timer::after(Duration::from_millis(240)).await;
            this.update_in(cx, |app, _, _| app.smoke_corners()).unwrap();
            Self::smoke_edits(this, cx).await;
        }).detach();
    }

    async fn smoke_search_retry(view: &WeakEntity<Self>, cx: &mut AsyncWindowContext) {
        // The disabled demo result remains inspectable, but its launch backend
        // must never be called. The enabled result can fail and be tried again.
        view.update_in(cx, |app, win, cx| {
            let disabled = app.selected.unwrap();
            assert!(!app.data.items[app.rows[disabled]].enabled);
            app.launch_with(disabled, win, cx, |_| panic!("disabled result launched"), true);
            assert!(!app.pending);
            assert!(app.message.contains("不支持启动"));
            app.launch_with(0, win, cx, |_| Err("模拟路径暂不可用".into()), true);
            assert!(app.pending);
            app.launch_with(0, win, cx, |_| panic!("pending result launched twice"), true);
        }).unwrap();

        for _ in 0..100 {
            if view.read_with(cx, |app, _| !app.pending).unwrap() { break; }
            Timer::after(Duration::from_millis(25)).await;
        }
        view.update_in(cx, |app, win, cx| {
            assert!(!app.pending);
            assert_eq!(app.failed_launch, app.rows.first().copied());
            assert_eq!(app.message, "模拟路径暂不可用");
            assert!(app.input.read(cx).focus_handle(cx).is_focused(win));
        }).unwrap();

        // Root's Tab navigation reaches Copy, then Retry; reversing both steps
        // returns to the input without copying or launching anything.
        let mut copy_focus = None;
        for (step, key) in ["tab", "tab", "shift-tab", "shift-tab"].into_iter().enumerate() {
            cx.update(|win, cx| {
                win.draw(cx).clear();
                win.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
            }).unwrap();
            let focus = view.update_in(cx, |app, win, cx| {
                assert_eq!(app.input.read(cx).focus_handle(cx).is_focused(win), step == 3);
                assert_eq!(app.selected, Some(0));
                assert!(!app.pending);
                win.focused(cx).expect("search or an inspector control should be focused")
            }).unwrap();
            match step {
                0 => copy_focus = Some(focus),
                1 => assert!(Some(&focus) != copy_focus.as_ref()),
                2 => assert!(Some(&focus) == copy_focus.as_ref()),
                _ => {}
            }
        }
        view.update_in(cx, |app, win, cx| {
            assert!(app.input.read(cx).focus_handle(cx).is_focused(win));
            app.launch_with(0, win, cx, |_| Ok(()), true);
            assert!(app.pending && app.failed_launch.is_none());
            // Continue inspecting results before the response: no successful
            // launch may collapse the smoke window for a different selection.
            app.navigate(1, win, cx);
        }).unwrap();
        for _ in 0..100 {
            if view.read_with(cx, |app, _| !app.pending).unwrap() { break; }
            Timer::after(Duration::from_millis(25)).await;
        }
        view.read_with(cx, |app, _| {
            assert!(!app.pending && app.failed_launch.is_none() && app.message.is_empty());
            assert_eq!(app.selected, Some(1));
        }).unwrap();
    }

    pub fn composing(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.input.update(cx, |f, cx| f.marked_text_range(window, cx).is_some())
    }

    pub fn has_modal(&self) -> bool {
        self.has_dialog() || self.group_menu_index().is_some()
    }

    pub(crate) fn has_dialog(&self) -> bool {
        self.editor.is_some() || self.settings_opening || self.settings.is_some() || self.organizer_modal()
            || self.ocr_result.is_some() || self.import.is_some()
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |f, cx| f.focus(window, cx));
    }

    fn hover_allowed(&self, cx: &App) -> bool {
        self.prefs.hover_groups && !self.managing && !self.has_modal() && !self.saving && !self.pending
            && !self.capture_busy && self.query.is_empty() && !cx.has_active_drag()
    }

    pub(crate) fn cancel_group_hover(&mut self) {
        self.hover_ticket = self.hover_ticket.wrapping_add(1);
    }

    pub fn hover_category(&mut self, index: usize, over: bool, win: &mut Window, cx: &mut Context<Self>) {
        if !over && self.hover_group != Some(index) { return; }
        self.cancel_group_hover();
        self.hover_group = over.then_some(index);
        let group = index.checked_sub(1);
        if !over || group == self.group || !self.hover_allowed(cx) { return; }
        let ticket = self.hover_ticket;
        cx.spawn_in(win, async move |this,cx| {
            Timer::after(Duration::from_millis(160)).await;
            let _ = this.update_in(cx, |app,win,cx| {
                if app.hover_ticket != ticket || !app.hover_allowed(cx) || index > app.data.groups.len()
                    || !win.is_window_active() || app.composing(win,cx) { return; }
                app.select_group(group,win,cx);
            });
        }).detach();
    }

    pub fn select_group(&mut self, group: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_modal() || self.saving { return; }
        self.group = group;
        if !self.query.is_empty() {
            self.input.update(cx, |f, cx| f.set_value("", window, cx));
        }
        self.filter(String::new(), cx);
        self.focus(window, cx);
    }

    fn filter(&mut self, query: String, cx: &mut Context<Self>) {
        self.failed_launch = None;
        self.cancel_group_hover();
        self.hover_group = None;
        self.selection = Selection::default();
        self.rows = self.data.search(self.group, &query);
        self.selected = (!query.trim().is_empty() && !self.rows.is_empty()).then_some(0);
        self.query = query;
        self.reset_scroll();
        self.hovered = None;
        self.heat.clear();
        self.message.clear();
        cx.notify();
    }

    pub fn reset_scroll(&mut self) {
        self.target = None;
        self.scroll = UniformListScrollHandle::new();
    }

    pub fn navigate(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_modal() || self.saving { return; }
        if self.composing(window,cx) { return; }
        cx.stop_propagation();
        if self.rows.is_empty() { return; }
        let pos = self.selected.map_or(0, |pos| pos.saturating_add_signed(delta).min(self.rows.len()-1));
        self.target = None;
        self.scroll.scroll_to_item(pos / self.cols, ScrollStrategy::Top);
        self.selected = Some(pos);
        cx.notify();
    }

    pub(crate) fn launch_busy(&self) -> bool {
        self.pending || self.saving || self.has_modal() || self.capture_busy
    }

    pub fn launch(&mut self, pos: usize, window: &mut Window, cx: &mut Context<Self>) {
        let allow_open = !self.smoke;
        self.launch_with(pos, window, cx, |item| {
            let path = item.launch_path().ok_or("目标不可用，请检查路径或文件类型")?;
            platform::launch(path)
        }, allow_open);
    }

    // The isolated window smoke can supply a deterministic result without Shell or disk I/O.
    fn launch_with(&mut self, pos: usize, window: &mut Window, cx: &mut Context<Self>,
        open: impl FnOnce(&flickd_preview::workspace::Item) -> Result<(), String> + Send + 'static,
        allow_open: bool,
    ) {
        if self.launch_busy() { return; }
        let Some(&id) = self.rows.get(pos) else { return; };
        if self.managing {
            self.open_editor(crate::editor::Form::EditItem(id), window, cx);
            return;
        }
        if !allow_open { return; }
        self.selected = Some(pos);
        if !self.data.items[id].enabled {
            self.message = "此项为演示示例、已停用或不支持启动".into();
            cx.notify();
            return;
        }
        self.failed_launch = None;
        self.pending = true;
        self.message = format!("正在打开 {}…", self.data.items[id].name);
        // Keyboard activation of the inspector button disables that button for the
        // duration of the request. Keep a live focus target for the next keystroke.
        if !self.query.trim().is_empty() { self.focus(window, cx); }
        cx.notify();
        let data = self.data.clone();
        let revision = self.edit_revision;
        let result = cx.background_executor().spawn(async move { open(&data.items[id]) });
        cx.spawn_in(window, async move |this, cx| {
            let result = result.await;
            let _ = this.update_in(cx, |this, win, cx| {
                this.pending = false;
                if this.edit_revision != revision || this.has_modal() || this.saving || this.managing || this.capture_busy {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(()) => {
                        this.message.clear();
                        if this.selected == Some(pos) && this.rows.get(pos) == Some(&id) {
                            this.select_group(this.group, win, cx);
                            this.collapse(win,cx);
                        }
                    }
                    Err(error) => {
                        if this.selected == Some(pos) && this.rows.get(pos) == Some(&id) {
                            this.failed_launch = Some(id);
                            this.message = error;
                        } else {
                            this.message.clear();
                        }
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    pub fn update_motion(&mut self, window: &mut Window) {
        let now = Instant::now();
        let dt = self.last.map_or(1./120., |t| (now-t).as_secs_f32().min(0.05));
        let mut moving = false;
        let modal = self.has_dialog();
        if modal && !self.was_modal { self.overlay.snap(0.); self.target = None; self.hovered = None; }
        self.was_modal = modal;
        for fade in [&mut self.reveal, &mut self.overlay] {
            if self.animate && fade.value() < 0.995 { moving |= fade.step(1., dt, 35.); }
            else { fade.snap(1.); }
        }
        if let Some(target) = self.target {
            let handle = self.scroll.0.borrow().base_handle.clone();
            let goal = target.clamp(-f32::from(handle.max_offset().height), 0.);
            // A scrollbar drag or a layout change wins over a pending wheel glide.
            let position = f32::from(handle.offset().y);
            if (position - self.smooth.value()).abs() > 1. {
                self.smooth.snap(position);
                self.target = None;
            } else if !self.animate || !self.smooth.step(goal, dt, 27.) || (self.smooth.value()-goal).abs() < 0.4 {
                self.smooth.snap(goal);
                self.target = None;
            } else { moving = true; }
            handle.set_offset(point(px(0.),px(self.smooth.value())));
        }
        self.heat.retain(|id, scale| {
            let goal = if Some(*id) == self.hovered { 1. } else { 0. };
            if self.animate { moving |= scale.step(goal, dt, 36.); } else { scale.snap(goal); }
            goal > 0. || scale.value() > 0.
        });
        self.last = moving.then_some(now);
        if moving { window.request_animation_frame(); }
    }

    pub fn wheel(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        if self.has_modal() { return; }
        let handle = self.scroll.0.borrow().base_handle.clone();
        if !handle.bounds().contains(&event.position) { return; }
        let delta = f32::from(event.delta.pixel_delta(px(31.)).y);
        if delta == 0. { return; }
        cx.stop_propagation();
        let current = f32::from(handle.offset().y);
        let from = self.target.filter(|target| (*target-current)*delta > 0.).unwrap_or(current);
        self.smooth.snap(current);
        let next = (from + delta).clamp(-f32::from(handle.max_offset().height), 0.);
        if event.delta.precise() || !self.animate {
            self.target = None;
            handle.set_offset(point(px(0.),px(next)));
        } else { self.target = Some(next); }
        cx.notify();
    }

    pub fn icon(&mut self, id: usize) -> Option<Arc<RenderImage>> {
        self.tick += 1;
        let token = self.icon_ids[id];
        if let Some((image, stamp)) = self.cache.get_mut(&token) {
            *stamp = self.tick;
            return image.clone();
        }
        let item = &self.data.items[id];
        if item.enabled { self.pool.request(token, &item.path, item.icon.as_deref(), 128); }
        None
    }

    fn receive_icons(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while let Some((id, icon)) = self.pool.try_recv() {
            if self.cache.len() >= 384 {
                if let Some((&first,_)) = self.cache.iter().min_by_key(|(_,(_,stamp))| *stamp) {
                    if let Some((Some(image),_)) = self.cache.remove(&first) { let _ = window.drop_image(image); }
                }
            }
            let image = icon.and_then(|icon| image::RgbaImage::from_raw(icon.width,icon.height,icon.bgra))
                .map(|pixels| Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])));
            self.cache.insert(id, (image, self.tick));
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{search_placeholder, sidebar_width, uses_compact_search};
    use crate::prefs::{SIDEBAR_WIDTH_DEFAULT, SIDEBAR_WIDTH_MAX, SIDEBAR_WIDTH_MIN};

    #[test]
    fn sidebar_reserves_workspace_at_small_sizes_and_restores_preference() {
        for (viewport, requested, actual) in [
            (640., SIDEBAR_WIDTH_MIN, 80.),
            (640., 120, 120.),
            (640., SIDEBAR_WIDTH_DEFAULT, 182.),
            (640., SIDEBAR_WIDTH_MAX, 182.),
            (680., SIDEBAR_WIDTH_MAX, 222.),
            (880., SIDEBAR_WIDTH_MIN, 80.),
            (880., 120, 120.),
            (880., SIDEBAR_WIDTH_DEFAULT, 182.),
            (880., SIDEBAR_WIDTH_MAX, 240.),
            (880., 40, 80.),
            (880., 400, 240.),
        ] {
            assert_eq!(sidebar_width(viewport, requested), actual);
            assert!(viewport - actual >= 458.);
        }
    }

    #[test]
    fn search_hint_uses_the_remaining_width_not_the_window_width() {
        let wide = "搜索应用、文件夹或别名";
        for (viewport, requested, expected) in [
            (640., SIDEBAR_WIDTH_MIN, wide),
            (640., 120, "搜索"),
            (640., SIDEBAR_WIDTH_DEFAULT, "搜索"),
            (760., SIDEBAR_WIDTH_DEFAULT, wide),
            (760., SIDEBAR_WIDTH_MAX, "搜索"),
            (760., SIDEBAR_WIDTH_DEFAULT, wide),
            (880., SIDEBAR_WIDTH_MAX, wide),
        ] {
            let compact = uses_compact_search(viewport - sidebar_width(viewport, requested));
            assert_eq!(search_placeholder(compact), expected);
        }
    }
}
