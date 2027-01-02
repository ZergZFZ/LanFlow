//! A settings session owns its draft and controls. Only Save hands values to Launcher.
mod about;
mod movement;
mod pages;
mod shortcut;
mod window;

use crate::{launcher::Launcher, panel::Palette, prefs::{Prefs, SIDEBAR_WIDTH_MAX, SIDEBAR_WIDTH_MIN},
    ui::{self, CommandState, Tone, command, glyph}};
use movement::Movement;
use shortcut::Shortcut;
use flickd_preview::platform::desktop::Backdrop;
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Sizable,
    input::{self, InputEvent, InputState},
    scroll::Scrollbar,
    slider::{SliderEvent, SliderState},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page { General, Hotkey, Appearance, Layout, Data, About }

#[derive(Clone, Copy)]
struct Scale {
    id: &'static str,
    label: &'static str,
    unit: &'static str,
    low: f32,
    high: f32,
}

const OPACITY: Scale = Scale { id: "opacity", label: "不透明度", unit: "%", low: 35., high: 95. };
const ICON_SIZE: Scale = Scale { id: "icon-size", label: "图标大小", unit: " px", low: 32., high: 64. };
const SIDEBAR_WIDTH: Scale = Scale { id: "sidebar-width", label: "左侧栏宽度", unit: " px",
    low: SIDEBAR_WIDTH_MIN as f32, high: SIDEBAR_WIDTH_MAX as f32 };

fn settings_busy(saving: bool, capture_busy: bool) -> bool { saving || capture_busy }

impl Scale {
    fn state(self, initial: u16) -> SliderState {
        // 0.5.1 clamps against the current range in each bound setter. Set
        // the ceiling before the floor so a minimum above 100 stays safe.
        SliderState::new().max(self.high).min(self.low).step(1.).default_value(f32::from(initial))
    }

    fn stepped_value(self, value: f32, delta: f32) -> f32 {
        (value + delta).clamp(self.low, self.high)
    }

    fn adjust(self, state: &Entity<SliderState>, delta: f32, win: &mut Window, cx: &mut App) {
        state.update(cx, |s, cx| {
            let value = s.value().end();
            let next = self.stepped_value(value, delta);
            if next != value { s.set_value(next, win, cx); }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{ICON_SIZE, OPACITY, Prefs, SIDEBAR_WIDTH, settings_busy};

    #[test]
    fn settings_controls_are_busy_during_either_save_or_capture() {
        assert!(!settings_busy(false, false));
        assert!(settings_busy(false, true));
        assert!(settings_busy(true, false));
        assert!(settings_busy(true, true));
    }

    #[test]
    fn layout_and_appearance_sliders_initialize_at_defaults_and_bounds() {
        let prefs = Prefs::default();
        for (scale, values) in [
            (SIDEBAR_WIDTH, [80, prefs.sidebar_width, 240]),
            (ICON_SIZE, [32, u16::from(prefs.icon_size), 64]),
            (OPACITY, [35, u16::from(prefs.opacity), 95]),
        ] {
            for value in values {
                assert_eq!(scale.state(value).value().end(), f32::from(value), "{}", scale.id);
            }
        }
    }

    #[test]
    fn sidebar_width_steps_one_pixel_and_stops_at_endpoints() {
        for (value, delta, expected) in [
            (80., -1., 80.), (80., 1., 81.), (182., -1., 181.), (182., 1., 183.),
            (240., -1., 239.), (240., 1., 240.), (182., -160., 80.), (182., 160., 240.),
        ] {
            assert_eq!(SIDEBAR_WIDTH.stepped_value(value, delta), expected);
        }
    }
}

const PAGES: [(Page, &str, &str); 6] = [
    (Page::General, "常规", "\u{e713}"),
    (Page::Hotkey, "快捷键", "\u{e765}"),
    (Page::Appearance, "外观", "\u{e790}"),
    (Page::Layout, "布局", "\u{e80a}"),
    (Page::Data, "数据", "\u{e896}"),
    (Page::About, "关于与更新", "\u{e946}"),
];

pub struct Settings {
    owner: AnyWindowHandle,
    window: AnyWindowHandle,
    page: Page,
    about: about::About,
    draft: Prefs,
    startup: bool,
    hotkey: Entity<InputState>,
    capture_hotkey: Entity<InputState>,
    recording: Option<shortcut::Recording>,
    record_error: Option<(Shortcut, String)>,
    record_focus: [FocusHandle; 2],
    icon_size: Entity<SliderState>,
    icon_size_focus: FocusHandle,
    sidebar_width: Entity<SliderState>,
    sidebar_width_focus: FocusHandle,
    opacity: Entity<SliderState>,
    opacity_focus: FocusHandle,
    focus: FocusHandle,
    tab_end: FocusHandle,
    scroll: ScrollHandle,
    movement: Movement,
    frame_probe: Option<window::FrameProbe>,
    _subscriptions: [Subscription; 8],
}

impl Settings {
    pub(crate) fn preview_opacity(&self, cx: &App) -> u8 {
        self.opacity.read(cx).value().end() as u8
    }

    pub(crate) fn preview_palette(&self) -> Palette {
        Palette::themed(self.draft.dark,self.draft.accent)
    }

    pub(crate) fn preview_layout(&self, cx: &App) -> (u8, u8, bool) {
        (self.draft.density, self.icon_size.read(cx).value().end() as u8, self.draft.labels)
    }

    /// The draft's preferred width; the main window limits only its displayed width.
    pub(crate) fn preview_sidebar_width(&self, cx: &App) -> u16 {
        self.sidebar_width.read(cx).value().end() as u16
    }

    pub(crate) fn smoke_page(&mut self, index: usize, win: &mut Window) {
        self.select_page(PAGES[index].0, win);
    }

    pub(crate) fn smoke_focus_slider(&self, win: &mut Window) {
        match self.page {
            Page::Layout => self.icon_size_focus.focus(win),
            Page::Appearance if self.draft.glass => self.opacity_focus.focus(win),
            _ => panic!("no active slider on this settings page"),
        }
    }

    pub(crate) fn smoke_focus_sidebar_width(&self, win: &mut Window) {
        assert!(self.page == Page::Layout);
        self.sidebar_width_focus.focus(win);
    }

    pub(crate) fn smoke_sidebar_width_focused(&self, win: &Window) -> bool {
        self.sidebar_width_focus.is_focused(win)
    }

    pub(crate) fn smoke_solid_preview(&mut self, dark: bool) {
        self.draft.glass = false;
        self.draft.blur = false;
        self.draft.dark = dark;
        self.draft.accent = 2;
    }

    fn select_page(&mut self, page: Page, win: &mut Window) {
        // Do not leave Esc/Tab routed to a slider removed by the page change.
        if page != self.page && [&self.icon_size_focus, &self.sidebar_width_focus, &self.opacity_focus]
            .into_iter().any(|focus| focus.is_focused(win)) {
            self.focus.focus(win);
        }
        if self.page == Page::About && page != self.page {
            self.about.leave_page();
        }
        self.recording = None;
        self.page = page;
        self.scroll.set_offset(point(px(0.), px(0.)));
    }

    fn composing(&self, win: &mut Window, cx: &mut Context<Launcher>) -> bool {
        [&self.hotkey, &self.capture_hotkey].into_iter()
            .chain((self.page == Page::About).then_some(self.about.filter()))
            .any(|field|
            field.update(cx, |input, cx| input.marked_text_range(win, cx).is_some()))
    }

    fn tab(&self, reverse: bool, win: &mut Window, cx: &mut Context<Launcher>) {
        if self.composing(win, cx) { return; }
        if reverse { win.focus_prev(); } else { win.focus_next(); }
        // GPUI tab groups order the controls but don't trap focus inside a modal.
        if !self.focus.contains_focused(win, cx) {
            if reverse {
                // A disabled Save (or Data's Close) must not break reverse Tab.
                self.tab_end.focus(win);
                win.focus_prev();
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
        next.sidebar_width = self.preview_sidebar_width(cx);
        next.opacity = self.opacity.read(cx).value().end() as u8;
        next
    }
}

impl Launcher {
    fn settings_busy(&self) -> bool {
        settings_busy(self.saving, self.capture_busy) || self.update_installing()
            || self.settings.as_ref().is_some_and(|s| s.about.writing_export())
    }

    fn init_settings(&mut self, owner: AnyWindowHandle, movement: Movement, win: &mut Window, cx: &mut Context<Self>) {
        self.settings_opening = false;
        let mut draft = self.prefs.clone();
        draft.dark = self.dark;
        let hotkey = cx.new(|cx| InputState::new(win, cx)
            .default_value(draft.hotkey.clone()).placeholder("已停用 · 输入或录入快捷键"));
        let capture_hotkey = cx.new(|cx| InputState::new(win, cx)
            .default_value(draft.capture_binding().unwrap_or_default().to_owned())
            .placeholder("已停用 · 输入或录入快捷键"));
        let icon_size = cx.new(|_| ICON_SIZE.state(draft.icon_size.into()));
        let sidebar_width = cx.new(|_| SIDEBAR_WIDTH.state(draft.sidebar_width));
        let opacity = cx.new(|_| OPACITY.state(draft.opacity.into()));
        let about = about::About::new(win, cx);
        let slider_changed = |this: &mut Self, _: Entity<SliderState>, _: &SliderEvent, cx: &mut Context<Self>| {
            if this.settings_busy() || this.settings.is_none() { return; }
            this.message.clear();
            cx.notify();
        };
        let input_changed = |this: &mut Self, _: Entity<InputState>, event: &InputEvent, cx: &mut Context<Self>| {
            if this.settings_busy() || !matches!(event, InputEvent::Change) { return; }
            let Some(s) = &mut this.settings else { return; };
            s.record_error = None;
            this.message.clear();
            cx.notify();
        };
        let record_focus = [cx.focus_handle().tab_stop(true), cx.focus_handle().tab_stop(true)];
        let subscriptions = [
            cx.subscribe(&icon_size, slider_changed),
            cx.subscribe(&sidebar_width, slider_changed),
            cx.subscribe(&opacity, slider_changed),
            cx.subscribe(&hotkey, input_changed),
            cx.subscribe(&capture_hotkey, input_changed),
            cx.on_blur(&record_focus[0], win, |this, _, cx| { this.stop_recording(Some(Shortcut::Panel), cx); }),
            cx.on_blur(&record_focus[1], win, |this, _, cx| { this.stop_recording(Some(Shortcut::Capture), cx); }),
            cx.observe_window_activation(win, |this, win, cx| {
                if !win.is_window_active() {
                    this.stop_recording(None, cx);
                }
            }),
        ];
        let focus = cx.focus_handle();
        focus.focus(win);
        self.settings = Some(Settings {
            page: Page::General, about, draft, startup: self.startup, hotkey, capture_hotkey,
            recording: None, record_error: None, record_focus,
            icon_size, icon_size_focus: cx.focus_handle().tab_stop(true),
            sidebar_width, sidebar_width_focus: cx.focus_handle().tab_stop(true),
            opacity, opacity_focus: cx.focus_handle().tab_stop(true),
            focus, tab_end: cx.focus_handle(), scroll: ScrollHandle::new(),
            owner, window: win.window_handle(), movement, frame_probe: self.smoke.then(Default::default),
            _subscriptions: subscriptions,
        });
        self.message.clear();
        cx.notify();
    }

    fn reset_settings_draft(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.settings_busy() { return; }
        let Some(s) = &mut self.settings else { return; };
        if s.page == Page::About || s.composing(win, cx) { return; }
        s.recording = None;
        s.record_error = None;
        let material = window::preview_material_key(&s.draft);
        s.draft = Prefs::default();
        // Windows startup isn't a preference. Discard any pending change, never opt in.
        s.startup = self.startup;
        s.hotkey.update(cx, |v, cx| v.set_value(s.draft.hotkey.clone(), win, cx));
        s.capture_hotkey.update(cx, |v, cx| v.set_value(s.draft.capture_binding().unwrap_or_default().to_owned(), win, cx));
        s.icon_size.update(cx, |v, cx| v.set_value(s.draft.icon_size as f32, win, cx));
        s.sidebar_width.update(cx, |v, cx| v.set_value(f32::from(s.draft.sidebar_width), win, cx));
        s.opacity.update(cx, |v, cx| v.set_value(s.draft.opacity as f32, win, cx));
        if material != window::preview_material_key(&s.draft) { self.preview_material(cx); }
        self.message.clear();
        cx.notify();
    }

    pub(crate) fn smoke_reset_settings_draft(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        assert!(self.smoke);
        self.reset_settings_draft(win, cx);
    }

    pub(crate) fn save_settings_draft(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.settings_busy() || !self.can_configure() { return; }
        self.stop_recording(None, cx);
        let Some(s) = &self.settings else { return; };
        if s.page == Page::About || s.composing(win, cx) { return; }
        if s.shortcut_errors(cx).iter().any(Option::is_some) { return; }
        self.message.clear();
        let (values, startup) = (s.values(cx), s.startup);
        self.with_settings_owner(cx, move |app, main, cx| {
            if !app.settings_busy() { app.apply_settings(values, startup, main, cx); }
        });
        cx.notify();
    }

    fn select_settings_page(&mut self, page: Page, win: &mut Window, cx: &mut Context<Self>) {
        if self.settings_busy() { return; }
        let Some(s) = &mut self.settings else { return; };
        if s.composing(win, cx) { return; }
        if s.page == Page::Data && page != Page::Data { self.transfer = Default::default(); }
        s.select_page(page, win);
        if page == Page::Hotkey {
            s.hotkey.update(cx, |input, cx| input.focus(win, cx));
        }
        cx.notify();
        // Slider measures its track on first paint, then draws at that width.
        if matches!(page, Page::Layout | Page::Appearance) {
            cx.on_next_frame(win, |_, _, cx| cx.notify());
        }
    }

    fn settings_content(&self, rail_inset: Option<Pixels>, cx: &mut Context<Self>) -> AnyElement {
        let Some(s) = &self.settings else { return div().into_any_element(); };
        let c = Palette::themed(self.dark, self.prefs.accent);
        let transfer = (s.page == Page::Data).then(|| self.transfer_page(cx));
        let ui = Ui { s, c, busy: self.settings_busy(), saving: self.saving, errors: s.shortcut_errors(cx), cx };
        let body = match s.page {
            Page::General => {
                let directory = self.data_directory();
                ui.general().child(div().text_xs().text_color(c.soft).mt_2()
                    .child(format!("数据目录：{directory}")))
                    .when(!directory.is_empty() && matches!(flickd_preview::store::Store::is_low_integrity(), Ok(true)), |el| {
                        // Explain the preferred location only. Rendering never creates,
                        // probes, opens, or reads screenshot directories or history.
                        let screenshots = std::path::Path::new(&directory).join("Screenshots");
                        el.child(div().text_xs().text_color(c.soft).mt_2()
                            .child(format!("低完整性截图首选目录：{}", screenshots.display())))
                    })
            }
            Page::Hotkey => ui.hotkey(self.inactive_shortcuts()),
            Page::Appearance => ui.appearance(self.panel_backdrop()),
            Page::Layout => ui.layout(),
            Page::Data => div().child(transfer.unwrap()),
            Page::About => ui.about(self),
        };
        let main = div().min_w_0().flex_1().h_full().flex().flex_col()
            .child(ui.header())
            .child(div().relative().flex_1().min_h_0().overflow_hidden()
                .child(div().id("settings-scroll").size_full().overflow_y_scroll().track_scroll(&s.scroll)
                    .child(body.px_4().pb_4()))
                .child(Scrollbar::vertical(&s.scroll)))
            .when(s.page != Page::About && !self.saving && !self.message.is_empty(), |el| el.child(
                div().id("settings-error").flex_none().max_h(rems(4.)).overflow_y_scroll()
                    .mx_4().mb_2().px_3().py_2().rounded(cx.theme().radius).text_xs()
                    .line_height(rems(1.125)).bg(Hsla::from(c.danger).opacity(0.08))
                    .text_color(c.danger)
                    .child(self.message.clone())))
            .child(ui.footer())
            .child(div().track_focus(&s.tab_end).size_0());

        div().id("settings-window").size_full().flex().overflow_hidden()
            .font_family("Microsoft YaHei UI").text_color(c.ink).text_sm().line_height(rems(1.25))
            .track_focus(&s.focus).tab_group().key_context("Input")
            .capture_action(cx.listener(|this, _: &input::Escape, win, cx| {
                if this.settings_busy() { cx.stop_propagation(); return; }
                // InputState::escape clears the marked range. Check before it bubbles.
                if let Some(s) = &this.settings && s.composing(win, cx) { return; }
                cx.stop_propagation();
                if this.stop_recording(None, cx) { return; }
                if this.back_about(win, cx) { return; }
                this.close_settings(win, cx);
            }))
            .on_action(|_: &input::Escape, _, cx| cx.stop_propagation())
            .on_action(cx.listener(|this, _: &input::IndentInline, win, cx| {
                if let Some(s) = &this.settings && !this.settings_busy() { s.tab(false, win, cx); }
            }))
            .on_action(cx.listener(|this, _: &input::OutdentInline, win, cx| {
                if let Some(s) = &this.settings && !this.settings_busy() { s.tab(true, win, cx); }
            }))
            .capture_action(cx.listener(|this, _: &input::MovePageUp, win, cx| this.about_scroll("pageup", win, cx)))
            .capture_action(cx.listener(|this, _: &input::MovePageDown, win, cx| this.about_scroll("pagedown", win, cx)))
            .capture_action(cx.listener(|this, _: &input::MoveHome, win, cx| this.about_scroll("home", win, cx)))
            .capture_action(cx.listener(|this, _: &input::MoveEnd, win, cx| this.about_scroll("end", win, cx)))
            .child(ui.rail(rail_inset)).child(main)
            .into_any_element()
    }
}

struct Ui<'a, 'app> {
    s: &'a Settings,
    c: Palette,
    busy: bool,
    saving: bool,
    errors: [Option<String>; 2],
    cx: &'a Context<'app, Launcher>,
}

impl Ui<'_, '_> {
    // Custom focus owners (shortcut recording, navigation and whole-row choices)
    // retain the existing focus handles. Plain commands use the shared Button.
    fn button(&self, id: impl Into<ElementId>) -> Stateful<Div> {
        let c = self.c;
        div().id(id).flex().items_center().justify_center().flex_none().h_8().rounded(self.cx.theme().radius)
            .border_1().border_color(transparent_black())
            .when(!self.busy, |el| el.tab_index(0).cursor_default()
                .hover(move |st| st.border_color(c.accent))
                .focus(move |st| st.border_color(c.ink).shadow(vec![BoxShadow {
                    color: c.ink.into(), offset: Point::default(), blur_radius: px(0.), spread_radius: px(1.),
                }]))
                .active(move |st| st.bg(c.tint).border_color(c.accent)))
            .when(self.busy, |el| el.opacity(ui::DISABLED))
    }

    fn rail(&self, inset: Option<Pixels>) -> Div {
        let c = self.c;
        let nav = PAGES.into_iter().enumerate().map(|(i, (page, name, icon))| {
            let active = page == self.s.page;
            self.button(("settings-tab", i)).h_10().rounded_lg().justify_start().gap_2().px_3()
                .when(active, |el| el.bg(c.tint).text_color(c.accent).font_weight(FontWeight::SEMIBOLD))
                .child(glyph(icon, 16.)).child(name)
                .on_click(self.cx.listener(move |this, _, win, cx| this.select_settings_page(page, win, cx)))
        });
        div().relative().w(rems(8.75)).h_full().flex_none().flex().flex_col().px_2().gap_1()
            .border_r_1().border_color(c.line)
            .when(inset.is_none(), |rail| rail.bg(c.base))
            .when_some(inset, |rail, inset| {
                // Stay inside the shared frame's antialiased edge: a second
                // painted fill on the outer arc would accumulate alpha.
                let radius = px(flickd_preview::platform::desktop::PANEL_RADIUS) - inset;
                rail.child(div().absolute().left(inset).right_0().top(inset).bottom(inset)
                    .rounded_tl(radius).rounded_bl(radius).bg(c.base))
            })
            .child(self.drag_handle().flex().items_center().flex_none().h(rems(3.5)).px_3().text_lg()
                .font_weight(FontWeight::SEMIBOLD).child("设置"))
            .children(nav).child(div().flex_1())
            .when(self.s.page != Page::About, |nav| nav.child(self.button("settings-reset").mb_3().gap_2().justify_start().px_3().text_sm().text_color(c.soft)
                .child(glyph("\u{e777}", 16.)).child("恢复默认")
                .on_click(self.cx.listener(|this, _, win, cx| this.reset_settings_draft(win, cx)))))
    }

    fn header(&self) -> Div {
        let title = PAGES[self.s.page as usize].1;
        div().h(rems(3.5)).flex_none().flex().items_center().pr_4().gap_2().border_b_1().border_color(self.c.line)
            .child(self.drag_handle().flex_1().min_w_0().h_full().flex().items_center().pl_4().gap_3()
                .child(div().flex_none().text_lg().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().flex_1().min_w_0().truncate().text_right().text_xs()
                    .text_color(self.c.soft).child("拖动查看预览 · 双击复位")))
            .when(matches!(self.s.page,Page::Layout | Page::Appearance), |el|el.child(
                command("settings-peek", if !self.s.movement.aside { "移开预览" } else { "回到中央" },
                        Tone::Ghost, self.c, self.cx).tab_stop(true).inactive(self.busy).small().compact()
                    .on_click(self.cx.listener(|this,_,_,cx| {
                        if this.settings_busy() { return; }
                        if let Some(s) = &this.settings { this.place_settings(!s.movement.aside, cx); }
                    }))))
            .child(self.button("settings-close").w_8().text_color(self.c.soft).child(glyph("\u{e8bb}", 16.))
                .on_click(self.cx.listener(|this, _, win, cx| this.close_settings(win, cx))))
    }

    fn footer(&self) -> Div {
        let c = self.c;
        let read_only = matches!(self.s.page, Page::Data | Page::About);
        let close = command(if read_only { "data-close" } else { "settings-cancel" }, if read_only { "关闭设置" } else { "取消" },
            Tone::Outline, c, self.cx).tab_stop(true).inactive(self.busy).min_w_20()
            .on_click(self.cx.listener(|this, _, win, cx| this.close_settings(win, cx)));
        let footer = div().flex_none().h(rems(3.5)).flex().items_center().gap_2().px_4().border_t_1().border_color(c.line);
        if read_only {
            return footer.justify_end().child(close);
        }
        let invalid = self.errors.iter().any(Option::is_some);
        footer
            .child(div().flex_1().min_w_0().text_xs().text_color(if invalid { c.danger } else { c.soft })
                .child(if self.busy && !self.saving { "截图期间暂不能修改设置" }
                    else if invalid { "请先检查「快捷键」中的错误。" } else { "保存后生效" }))
            .child(close)
            .child(command("settings-save", if self.saving { "保存中…" } else { "保存" },
                    if self.busy || invalid { Tone::Outline } else { Tone::Primary }, c, self.cx)
                .tab_stop(true).min_w_20().inactive(self.busy || invalid)
                .on_click(self.cx.listener(|this, _, win, cx| this.save_settings_draft(win, cx))))
    }
}
