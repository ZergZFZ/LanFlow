mod changes;
mod shell;
pub use shell::Shell;

use crate::{organizer::Selection, prefs::Prefs, settings::Settings};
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
    pub transfer: crate::transfer::Transfer,
    pub capture_busy: bool,
    pub ocr_result: Option<Entity<InputState>>,
    hover_ticket: u64,
    hover_group: Option<usize>,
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

impl Launcher {
    pub fn new(session: Session, mut shell: Shell, options: &Options, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let Session { data, store, error } = session;
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("搜索应用、文件夹或别名"));
        input.update(cx, |input, cx| input.focus(window, cx));
        cx.subscribe_in(&input, window, |this: &mut Self, field, event: &InputEvent, win, cx| {
            match event {
                InputEvent::Change => {
                    let query = field.read(cx).value().to_string();
                    if this.query != query { this.filter(query, cx); }
                }
                InputEvent::PressEnter { .. } => {
                    if !this.composing(win, cx) && let Some(pos) = this.selected {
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
        let mut counts = vec![0; data.groups.len()];
        for item in &data.items { counts[item.group] += 1; }
        let mut app = Self {
            startup: shell.integrated && platform::desktop::startup_enabled(),
            shell, prefs, settings: None, transfer: Default::default(), selection: Selection::default(), glass_active: false,
            capture_busy: false, ocr_result: None, hover_ticket: 0, hover_group: None,
            reveal: Motion::new(0.), overlay: Motion::new(1.), was_modal: false,
            editor: None, managing: false, saving: false, writing_workspace: false, load_error: error, store,
            undo: None, edit_revision: 0, icon_ids: (0..data.items.len()).collect(),
            next_icon_id: data.items.len(),
            logo: Arc::new(Image::from_bytes(ImageFormat::Png,
                include_bytes!("../../native/FlickD.Desktop/Assets/FlickD.png").to_vec())),
            rows: data.search(None, ""), data, input, query: String::new(), group: None, counts,
            cols: 1, selected: None, hovered: None, heat: HashMap::new(),
            scroll: UniformListScrollHandle::new(), smooth: Motion::new(0.), target: None,
            last: None, dark: false, animate: false,
            message, hotkey: None, pool, cache: HashMap::new(), tick: 0, pending: false,
            smoke: options.smoke, painted: 0,
        };
        app.connect(window,cx);
        app
    }

    /// Exercise this app's own event model without launching targets, touching
    /// the user's configuration, registering hotkeys or sending OS input.
    fn smoke_test(window: &Window, cx: &Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            Timer::after(Duration::from_millis(500)).await;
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
            this.update_in(cx, |this, win, cx| {
                let y = this.scroll.0.borrow().base_handle.offset().y;
                assert!((f32::from(y)+186.).abs() < 1., "wheel stopped at {y:?}");
                this.select_group(Some(2), win, cx);
                assert!(this.rows.iter().all(|&id| this.data.items[id].group == 2));
                this.input.update(cx, |f,cx| f.set_value("jsq", win, cx));
            }).unwrap();
            Timer::after(Duration::from_millis(250)).await;
            this.update_in(cx, |this, win, cx| {
                assert_eq!(this.rows.first(), Some(&1));
                assert_eq!(this.selected, Some(0));
                win.dispatch_action(Box::new(gpui_component::input::MoveDown), cx);
            }).unwrap();
            Timer::after(Duration::from_millis(250)).await;
            this.update_in(cx, |this, win, cx| {
                assert_eq!(this.selected, Some(1));
                win.dispatch_action(Box::new(gpui_component::input::Escape), cx);
            }).unwrap();
            Timer::after(Duration::from_millis(250)).await;
            this.update_in(cx, |this, _, _| {
                let icons = this.cache.values().filter(|(icon,_)| icon.is_some()).count();
                assert!(this.painted > 0 && icons > 0 && this.query.is_empty());
                assert_eq!(this.rows, this.data.search(Some(2), ""));
                eprintln!("smoke ok: grid_passes={} icons={} group_items={}", this.painted, icons, this.rows.len());
            }).unwrap();
            Self::smoke_edits(this, cx).await;
        }).detach();
    }

    pub fn composing(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.input.update(cx, |f, cx| f.marked_text_range(window, cx).is_some())
    }

    pub fn has_modal(&self) -> bool {
        self.editor.is_some() || self.settings.is_some() || self.organizer_modal() || self.ocr_result.is_some()
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |f, cx| f.focus(window, cx));
    }

    fn hover_allowed(&self, cx: &App) -> bool {
        self.prefs.hover_groups && !self.managing && !self.has_modal() && !self.saving && !self.pending
            && !self.capture_busy && self.query.is_empty() && !cx.has_active_drag()
    }

    pub fn hover_category(&mut self, index: usize, over: bool, win: &mut Window, cx: &mut Context<Self>) {
        if !over && self.hover_group != Some(index) { return; }
        self.hover_ticket = self.hover_ticket.wrapping_add(1);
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
        self.hover_ticket = self.hover_ticket.wrapping_add(1);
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

    pub fn launch(&mut self, pos: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending || self.saving || self.has_modal() { return; }
        let Some(&id) = self.rows.get(pos) else { return; };
        if self.managing {
            self.open_editor(crate::editor::Form::EditItem(id), window, cx);
            return;
        }
        if self.smoke { return; }
        let item = &self.data.items[id];
        self.selected = Some(pos);
        if !item.enabled {
            self.message = "此项为演示示例、已停用或不支持启动".into();
            cx.notify();
            return;
        }
        self.pending = true;
        self.message = format!("正在打开 {}…", item.name);
        cx.notify();
        let data = self.data.clone();
        let revision = self.edit_revision;
        let result = cx.background_executor().spawn(async move {
            let path = data.items[id].launch_path().ok_or("目标不可用，请检查路径或文件类型")?;
            platform::launch(path)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = result.await;
            let _ = this.update_in(cx, |this, win, cx| {
                this.pending = false;
                if this.edit_revision != revision || this.has_modal() || this.saving || this.managing { return; }
                match result {
                    Ok(()) => {
                        this.message.clear();
                        if this.selected == Some(pos) && this.rows.get(pos) == Some(&id) {
                            this.select_group(this.group, win, cx);
                            this.collapse(win,cx);
                        }
                    }
                    Err(error) => this.message = error,
                }
                cx.notify();
            });
        }).detach();
    }

    pub fn update_motion(&mut self, window: &mut Window) {
        let now = Instant::now();
        let dt = self.last.map_or(1./120., |t| (now-t).as_secs_f32().min(0.05));
        let mut moving = false;
        let modal = self.has_modal();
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
