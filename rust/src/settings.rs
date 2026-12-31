//! A settings session owns its draft and controls. Only Save hands values to Launcher.
mod movement;
mod pages;
mod shortcut;

use crate::{launcher::Launcher, panel::Palette, prefs::Prefs};
use movement::Movement;
use shortcut::Shortcut;
use gpui::{prelude::*, *};
use gpui_component::{
    input::{self, InputEvent, InputState},
    scroll::Scrollbar,
    slider::{SliderEvent, SliderState},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page { General, Hotkey, Appearance, Layout, Data }

const PAGES: [(Page, &str, &str); 5] = [
    (Page::General, "常规", "\u{e713}"),
    (Page::Hotkey, "快捷键", "\u{e765}"),
    (Page::Appearance, "外观", "\u{e790}"),
    (Page::Layout, "布局", "\u{e80a}"),
    (Page::Data, "数据", "\u{e896}"),
];

pub struct Settings {
    page: Page,
    draft: Prefs,
    startup: bool,
    hotkey: Entity<InputState>,
    capture_hotkey: Entity<InputState>,
    recording: Option<shortcut::Recording>,
    record_focus: [FocusHandle; 2],
    icon_size: Entity<SliderState>,
    opacity: Entity<SliderState>,
    focus: FocusHandle,
    save_focus: FocusHandle,
    scroll: ScrollHandle,
    movement: Movement,
    _subscriptions: [Subscription; 8],
}

impl Settings {
    pub(crate) fn preview_opacity(&self, cx: &App) -> Option<u8> {
        (self.page == Page::Appearance).then(|| self.opacity.read(cx).value().end() as u8)
    }

    pub(crate) fn preview_palette(&self) -> Option<Palette> {
        (self.page == Page::Appearance).then(|| Palette::themed(self.draft.dark,self.draft.accent))
    }

    pub(crate) fn preview_layout(&self, cx: &App) -> Option<(u8, u8, bool)> {
        (self.page == Page::Layout).then(|| (
            self.draft.density, self.icon_size.read(cx).value().end() as u8, self.draft.labels,
        ))
    }

    pub(crate) fn smoke_page(&mut self, index: usize) {
        self.select_page(PAGES[index].0);
    }

    pub(crate) fn smoke_peek(&mut self, win:&Window, open:bool) {
        assert!(matches!(self.page,Page::Appearance | Page::Layout));
        self.movement.peek(win.viewport_size());
        assert_eq!(self.movement.offset.x < px(0.),open);
    }

    fn select_page(&mut self, page: Page) {
        self.recording = None;
        self.page = page;
        self.scroll.set_offset(point(px(0.), px(0.)));
    }

    fn composing(&self, win: &mut Window, cx: &mut Context<Launcher>) -> bool {
        [&self.hotkey, &self.capture_hotkey].into_iter().any(|field|
            field.update(cx, |input, cx| input.marked_text_range(win, cx).is_some()))
    }

    fn tab(&self, reverse: bool, win: &mut Window, cx: &mut Context<Launcher>) {
        if self.composing(win, cx) { return; }
        if reverse { win.focus_prev(); } else { win.focus_next(); }
        // GPUI tab groups order the controls but don't trap focus inside a modal.
        if !self.focus.contains_focused(win, cx) {
            if reverse {
                self.save_focus.focus(win);
            } else {
                self.focus.focus(win);
                win.focus_next();
            }
        }
    }

    fn values(&self, cx: &App) -> Prefs {
        let mut next = self.draft.clone();
        next.hotkey = self.hotkey.read(cx).value().trim().to_owned();
        next.set_capture_input(self.capture_hotkey.read(cx).value().trim());
        next.icon_size = self.icon_size.read(cx).value().end() as u8;
        next.opacity = self.opacity.read(cx).value().end() as u8;
        next
    }
}

impl Launcher {
    pub fn open_settings(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.saving || self.has_modal() || !self.can_configure() { return; }
        let mut draft = self.prefs.clone();
        draft.dark = self.dark;
        let hotkey = cx.new(|cx| InputState::new(win, cx)
            .default_value(draft.hotkey.clone()).placeholder("已停用 · 输入或录入快捷键"));
        let capture_hotkey = cx.new(|cx| InputState::new(win, cx)
            .default_value(draft.capture_binding().unwrap_or_default().to_owned())
            .placeholder("已停用 · 输入或录入快捷键"));
        let icon_size = cx.new(|_| SliderState::new().min(32.).max(64.).default_value(draft.icon_size as f32));
        let opacity = cx.new(|_| SliderState::new().min(35.).max(95.).default_value(draft.opacity as f32));
        let slider_changed = |this: &mut Self, _: Entity<SliderState>, _: &SliderEvent, cx: &mut Context<Self>| {
            this.message.clear();
            cx.notify();
        };
        let input_changed = |this: &mut Self, _: Entity<InputState>, event: &InputEvent, cx: &mut Context<Self>| {
            if matches!(event, InputEvent::Change) {
                this.message.clear();
                cx.notify();
            }
        };
        let record_focus = [cx.focus_handle().tab_stop(true), cx.focus_handle().tab_stop(true)];
        let subscriptions = [
            cx.subscribe(&icon_size, slider_changed),
            cx.subscribe(&opacity, slider_changed),
            cx.subscribe(&hotkey, input_changed),
            cx.subscribe(&capture_hotkey, input_changed),
            cx.on_blur(&record_focus[0], win, |this, _, cx| { this.stop_recording(Some(Shortcut::Panel), cx); }),
            cx.on_blur(&record_focus[1], win, |this, _, cx| { this.stop_recording(Some(Shortcut::Capture), cx); }),
            cx.observe_window_activation(win, |this, win, cx| {
                if !win.is_window_active() {
                    if let Some(s) = &mut this.settings { s.movement.release(); }
                    this.stop_recording(None, cx);
                }
            }),
            cx.observe_window_bounds(win, |this, win, cx| {
                if let Some(s) = &mut this.settings {
                    s.movement.resize(win.viewport_size());
                    cx.notify();
                }
            }),
        ];
        let focus = cx.focus_handle();
        focus.focus(win);
        self.settings = Some(Settings {
            page: Page::General, draft, startup: self.startup, hotkey, capture_hotkey,
            recording: None, record_focus, icon_size, opacity,
            focus, save_focus: cx.focus_handle().tab_stop(true), scroll: ScrollHandle::new(),
            movement: Movement::default(), _subscriptions: subscriptions,
        });
        self.message.clear();
        cx.notify();
    }

    pub fn close_settings(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.saving { return; }
        let Some(settings) = self.settings.take() else { return; };
        if settings.page == Page::Appearance {
            self.set_material(self.prefs.glass,self.prefs.blur,win,cx);
        }
        self.transfer = Default::default();
        self.message.clear();
        self.focus(win, cx);
        cx.notify();
    }

    fn reset_settings_draft(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = &mut self.settings else { return; };
        if self.saving || s.composing(win, cx) { return; }
        s.recording = None;
        s.draft = Prefs::default();
        // Windows startup isn't a preference. Discard any pending change, never opt in.
        s.startup = self.startup;
        s.hotkey.update(cx, |v, cx| v.set_value(s.draft.hotkey.clone(), win, cx));
        s.capture_hotkey.update(cx, |v, cx| v.set_value(s.draft.capture_binding().unwrap_or_default().to_owned(), win, cx));
        s.icon_size.update(cx, |v, cx| v.set_value(s.draft.icon_size as f32, win, cx));
        s.opacity.update(cx, |v, cx| v.set_value(s.draft.opacity as f32, win, cx));
        if s.page == Page::Appearance {
            let (glass,blur) = (s.draft.glass,s.draft.blur);
            self.set_material(glass,blur,win,cx);
        }
        self.message.clear();
        cx.notify();
    }

    pub(crate) fn save_settings_draft(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.stop_recording(None, cx);
        let Some(s) = &self.settings else { return; };
        if self.saving || !self.can_configure() || s.composing(win, cx) { return; }
        self.message.clear();
        self.apply_settings(s.values(cx), s.startup, win, cx);
        cx.notify();
    }

    pub fn settings_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(s) = &self.settings else { return div().into_any_element(); };
        let c = Palette::themed(self.dark, self.prefs.accent);
        let transfer = (s.page == Page::Data).then(|| self.transfer_page(cx));
        let ui = Ui { s, c, busy: self.saving, cx };
        let body = match s.page {
            Page::General => ui.general().child(div().text_size(px(12.)).text_color(c.soft)
                .child(format!("数据目录：{}", self.data_directory()))),
            Page::Hotkey => ui.hotkey(),
            Page::Appearance => ui.appearance(self.glass_active, s.draft.glass),
            Page::Layout => ui.layout(),
            Page::Data => div().child(transfer.unwrap()),
        };
        let main = div().min_w_0().flex_1().h_full().flex().flex_col()
            .child(ui.header())
            .child(div().relative().flex_1().min_h_0().overflow_hidden()
                .child(div().id("settings-scroll").size_full().overflow_y_scroll().track_scroll(&s.scroll)
                    .child(body.px(px(20.)).pb(px(14.))))
                .child(Scrollbar::vertical(&s.scroll)))
            .when(!self.saving && !self.message.is_empty(), |el| el.child(
                div().id("settings-error").flex_none().max_h(px(62.)).overflow_y_scroll()
                    .mx(px(20.)).mb_2().px_3().py_2().rounded(px(9.)).text_size(px(12.))
                    .line_height(px(18.)).bg(rgba(0xd43f5814))
                    .text_color(rgb(if self.dark { 0xffa5ad } else { 0xb33247 }))
                    .child(self.message.clone())))
            .child(ui.footer());

        div().id("settings-modal").absolute().top_0().left_0().size_full().occlude()
            .when(!matches!(s.page, Page::Appearance | Page::Layout), |el| el.bg(rgba(0x090e2078)))
            .flex().items_center().justify_center().p(movement::MARGIN)
            .track_focus(&s.focus).tab_group().key_context("Input")
            .capture_action(cx.listener(|this, _: &input::Escape, win, cx| {
                // InputState::escape clears the marked range. Check before it bubbles.
                if let Some(s) = &this.settings && s.composing(win, cx) { return; }
                cx.stop_propagation();
                if this.stop_recording(None, cx) { return; }
                this.close_settings(win, cx);
            }))
            .on_action(|_: &input::Escape, _, cx| cx.stop_propagation())
            .on_action(cx.listener(|this, _: &input::IndentInline, win, cx| {
                if let Some(s) = &this.settings && !this.saving { s.tab(false, win, cx); }
            }))
            .on_action(cx.listener(|this, _: &input::OutdentInline, win, cx| {
                if let Some(s) = &this.settings && !this.saving { s.tab(true, win, cx); }
            }))
            .child(ui.drag_events())
            .child(div().size_full().max_w(movement::WIDTH).max_h(movement::HEIGHT).flex().overflow_hidden()
                .relative().left(s.movement.offset.x).top(s.movement.offset.y)
                .bg(c.sheet).border_1().border_color(c.line).rounded(px(20.)).shadow_xl()
                .text_color(c.ink).text_size(px(13.)).line_height(px(20.))
                .child(ui.rail()).child(main))
            .into_any_element()
    }
}

struct Ui<'a, 'app> {
    s: &'a Settings,
    c: Palette,
    busy: bool,
    cx: &'a Context<'app, Launcher>,
}

fn glyph(icon: &'static str, size: f32) -> Div {
    div().font_family("Segoe MDL2 Assets").text_size(px(size)).line_height(px(size + 2.)).child(icon)
}

impl Ui<'_, '_> {
    fn button(&self, id: impl Into<ElementId>) -> Stateful<Div> {
        let c = self.c;
        div().id(id).flex().items_center().justify_center().flex_none().h(px(34.)).rounded(px(10.))
            .border_1().border_color(transparent_black())
            .when(!self.busy, |el| el.tab_index(0).cursor_pointer()
                .hover(move |st| st.border_color(c.accent)).focus(move |st| st.border_color(c.accent)))
            .when(self.busy, |el| el.opacity(0.58))
    }

    fn rail(&self) -> Div {
        let c = self.c;
        let nav = PAGES.into_iter().enumerate().map(|(i, (page, name, icon))| {
            let active = page == self.s.page;
            self.button(("settings-tab", i)).h(px(39.)).justify_start().gap_3().px_3()
                .when(active, |el| el.bg(c.tint).text_color(c.accent).font_weight(FontWeight::SEMIBOLD))
                .child(glyph(icon, 15.)).child(name)
                .on_click(self.cx.listener(move |this, _, win, cx| {
                    let Some(s) = &mut this.settings else { return; };
                    if this.saving || s.composing(win, cx) { return; }
                    let was_preview = s.page == Page::Appearance;
                    if s.page == Page::Data && page != Page::Data { this.transfer = Default::default(); }
                    s.select_page(page);
                    if page == Page::Hotkey {
                        s.hotkey.update(cx, |input, cx| input.focus(win, cx));
                    }
                    if page == Page::Appearance {
                        let (glass,blur) = (s.draft.glass,s.draft.blur);
                        this.set_material(glass,blur,win,cx);
                    } else if was_preview {
                        this.set_material(this.prefs.glass,this.prefs.blur,win,cx);
                    }
                    cx.notify();
                    // Slider measures its track on first paint, then draws at that width.
                    if matches!(page, Page::Layout | Page::Appearance) {
                        cx.on_next_frame(win, |_, _, cx| cx.notify());
                    }
                }))
        });
        div().w(px(138.)).h_full().flex_none().flex().flex_col().px(px(10.)).gap_1()
            .bg(c.base).border_r_1().border_color(c.line)
            .child(self.drag_handle().flex().items_center().flex_none().h(px(55.)).px_3().text_size(px(18.))
                .font_weight(FontWeight::SEMIBOLD).child("设置"))
            .children(nav).child(div().flex_1())
            .child(self.button("settings-reset").mb(px(14.)).gap_2().text_size(px(12.)).text_color(c.soft)
                .child(glyph("\u{e777}", 13.)).child("恢复默认")
                .on_click(self.cx.listener(|this, _, win, cx| this.reset_settings_draft(win, cx))))
    }

    fn header(&self) -> Div {
        let title = PAGES[self.s.page as usize].1;
        div().h(px(58.)).flex_none().flex().items_center().pr(px(14.))
            .child(self.drag_handle().flex_1().min_w_0().h_full().flex().items_center().pl(px(22.)).gap_3()
                .child(div().flex_none().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().flex_1().min_w_0().truncate().text_right().pr(px(14.)).text_size(px(12.))
                    .text_color(self.c.soft).child("拖动查看预览 · 双击复位")))
            .when(matches!(self.s.page,Page::Layout | Page::Appearance), |el|el.child(
                self.button("settings-peek").px_2().text_size(px(12.)).text_color(self.c.accent)
                    .child(if self.s.movement.offset == Point::default() { "移开预览" } else { "回到中央" })
                    .on_click(self.cx.listener(|this,_,win,cx| {
                        if let Some(s) = &mut this.settings {
                            s.movement.peek(win.viewport_size());
                            cx.notify();
                        }
                    }))))
            .child(self.button("settings-close").w(px(34.)).text_color(self.c.soft).child(glyph("\u{e8bb}", 13.))
                .on_click(self.cx.listener(|this, _, win, cx| this.close_settings(win, cx))))
    }

    fn footer(&self) -> Div {
        let c = self.c;
        if self.s.page == Page::Data {
            return div().flex_none().h(px(56.)).flex().items_center().justify_end().px_4()
                .border_t_1().border_color(c.line)
                .child(self.button("data-close").w(px(106.)).border_color(c.line).child("关闭设置")
                    .on_click(self.cx.listener(|this, _, win, cx| this.close_settings(win,cx))));
        }
        div().flex_none().h(px(62.)).flex().items_center().gap_2().px(px(20.)).border_t_1().border_color(c.line)
            .child(div().flex_1().min_w_0().text_color(c.soft).text_size(px(12.)).child("保存后生效"))
            .child(self.button("settings-cancel").w(px(76.)).border_color(c.line).child("取消")
                .on_click(self.cx.listener(|this, _, win, cx| this.close_settings(win, cx))))
            .child(div().id("settings-save").track_focus(&self.s.save_focus).flex_none().h(px(34.))
                .flex().items_center().justify_center().rounded(px(10.)).cursor_pointer()
                .border_1().border_color(c.accent).w(px(84.)).bg(c.accent)
                .text_color(c.sheet).font_weight(FontWeight::SEMIBOLD)
                .hover(move |st| st.bg(c.accent).opacity(0.88)).focus(move |st| st.border_color(c.ink))
                .child(if self.busy { "保存中…" } else { "保存" })
                .on_click(self.cx.listener(|this, _, win, cx| this.save_settings_draft(win, cx))))
    }
}
