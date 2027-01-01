use super::*;
use gpui_component::{input::Input, slider::Slider};

fn material_hint(prefs: &Prefs, actual: Backdrop) -> &'static str {
    match (prefs.glass, prefs.blur, actual) {
        (true, _, Backdrop::Solid) => "当前为实色。仍可调整和保存不透明度，透明或磨砂可用时才生效。",
        (true, true, Backdrop::Transparent) => "当前为透明，磨砂不可用。可调节不透明度。",
        _ => "移开设置可预览背景。透明或磨砂模式下可调节不透明度。",
    }
}

#[cfg(test)]
mod tests {
    use super::{Backdrop, Prefs, material_hint};

    #[test]
    fn material_hint_reports_only_actual_fallback_and_keeps_opacity_explained() {
        let mut draft = Prefs { glass: true, blur: true, ..Prefs::default() };
        assert!(material_hint(&draft, Backdrop::Transparent).starts_with("当前为透明，磨砂不可用"));
        for backdrop in [Backdrop::System, Backdrop::GpuiBlur] {
            assert!(!material_hint(&draft, backdrop).contains("不可用"));
        }
        for blur in [false, true] {
            draft.blur = blur;
            let hint = material_hint(&draft, Backdrop::Solid);
            assert!(hint.contains("当前为实色") && hint.contains("可调整和保存") && hint.contains("才生效"));
        }
        draft.blur = false;
        assert!(!material_hint(&draft, Backdrop::Transparent).contains("不可用"));
        draft.glass = false;
        assert!(!material_hint(&draft, Backdrop::Solid).contains("当前为实色"));
    }
}

impl Ui<'_, '_> {
    fn change(&self, id: impl Into<ElementId>,
        edit: impl Fn(&mut Settings, &mut Window, &mut Context<Launcher>) + 'static,
    ) -> Stateful<Div> {
        self.button(id).on_click(self.cx.listener(move |this, _, win, cx| {
            if this.settings_busy() { return; }
            let Some(s) = &mut this.settings else { return; };
            if s.composing(win, cx) { return; }
            let material = window::preview_material_key(&s.draft);
            edit(s, win, cx);
            if material != window::preview_material_key(&s.draft) { this.preview_material(cx); }
            this.message.clear();
            cx.notify();
        }))
    }

    fn note(&self, text: impl Into<SharedString>) -> Div {
        div().text_xs().line_height(rems(1.125)).text_color(self.c.soft).child(text.into())
    }

    fn toggle(&self, id: &'static str, title: &'static str, hint: &'static str, field: fn(&mut Settings) -> &mut bool,
        checked: bool,
    ) -> Stateful<Div> {
        let c = self.c;
        // The whole row owns focus and activation. The mark must not create a
        // second tab stop or toggle twice when the user clicks it directly.
        self.change(id, move |s, _, _| {
            let value = field(s);
            *value = !*value;
        }).h_auto().min_h(rems(3.75)).py_2().gap_3()
            .child(div().flex_1().min_w_0().flex().flex_col().gap_1()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .when(!hint.is_empty(), |el| el.child(self.note(hint))))
            .child(div().size_4().flex_none().flex().items_center().justify_center().rounded_sm()
                .border_1().border_color(if checked { c.accent } else { c.soft })
                .when(checked, |el| el.bg(c.accent).text_color(c.sheet).child(glyph(ui::CHECK, 12.))))
    }

    fn choice(&self, id: impl Into<ElementId>, selected: bool,
        edit: impl Fn(&mut Settings, &mut Window, &mut Context<Launcher>) + 'static,
    ) -> Stateful<Div> {
        let c = self.c;
        self.change(id, edit).flex_1().min_w_0().gap_2().border_color(c.line)
            .when(selected, |el| el.bg(c.tint).border_color(c.accent).text_color(c.accent)
                .font_weight(FontWeight::SEMIBOLD))
    }

    fn choice_row(&self, label: &'static str, controls: Div) -> Div {
        div().flex_none().flex().items_center().gap_2()
            .child(div().w(rems(5.75)).flex_none().child(label))
            .child(controls.flex_1().min_w_0().flex().gap_2())
    }

    fn slider(&self, scale: Scale, state: &Entity<SliderState>, focus: &FocusHandle, enabled: bool) -> Div {
        let c = self.c;
        let enabled = enabled && !self.busy;
        let value = state.read(self.cx).value().end();
        let step = |delta: f32| {
            let state = state.clone();
            let limit = if delta > 0. { value >= scale.high } else { value <= scale.low };
            let id = (scale.id, usize::from(delta > 0.));
            let action = if delta > 0. { "增大" } else { "减小" };
            ui::step_button(id, delta > 0., c, self.cx)
                .inactive(!enabled || limit).tooltip(format!("{action}{}", scale.label))
                .on_click(self.cx.listener(move |app, _, win, cx| {
                    if app.settings_busy() || app.settings.is_none() { return; }
                    scale.adjust(&state, delta, win, cx);
                    app.message.clear();
                    cx.notify();
                }))
        };
        let track = div().id(scale.id).flex_1().min_w_0().h_8().px_2().flex().items_center()
            .rounded(self.cx.theme().radius).border_1().border_color(transparent_black());
        let track = if enabled {
            let keys = state.clone();
            let pointer_focus = focus.clone();
            track.track_focus(focus).focus(move |s| s.border_color(c.ink))
                .hover(move |s| s.bg(c.hover)).active(move |s| s.bg(c.tint))
                // The slider thumb stops mouse-down bubbling before GPUI's default focus handler.
                .capture_any_mouse_down(self.cx.listener(move |app, event: &MouseDownEvent, win, cx| {
                    if app.settings_busy() {
                        cx.stop_propagation();
                        win.prevent_default();
                        return;
                    }
                    if event.button == MouseButton::Left { pointer_focus.focus(win); }
                }))
                .capture_key_down(self.cx.listener(move |app, event: &KeyDownEvent, win, cx| {
                    if app.settings_busy() || app.settings.is_none() || event.keystroke.modifiers != Modifiers::default() { return; }
                    let delta = match event.keystroke.key.as_str() {
                        "left" => -1., "right" => 1.,
                        "home" => scale.low - scale.high, "end" => scale.high - scale.low,
                        _ => return,
                    };
                    cx.stop_propagation();
                    win.prevent_default();
                    scale.adjust(&keys, delta, win, cx);
                    app.message.clear();
                    cx.notify();
                }))
                .child(Slider::new(state).bg(c.accent).text_color(c.sheet))
        } else {
            // The library removes the thumb when disabled. Keep the same 6/16
            // track + thumb silhouette, but no hit target, focus or hover.
            let fraction = relative(((value - scale.low) / (scale.high - scale.low)).clamp(0., 1.));
            track.opacity(ui::DISABLED).child(div().relative().w_full().h_1p5().rounded_full().bg(c.line)
                .child(div().w(fraction).h_full().rounded_full().bg(c.soft))
                .child(div().absolute().left(fraction).ml(-rems(0.5)).top(-rems(0.3125))
                    .size_4().rounded_full().bg(c.sheet).border_1().border_color(c.soft)))
        };
        div().h_8().flex_none().flex().items_center().gap_2()
            .child(div().w(rems(5.75)).flex_none().when(!enabled, |s| s.text_color(c.soft)).child(scale.label))
            .child(step(-1.))
            .child(track)
            .child(step(1.))
            .child(div().w_16().flex_none().text_right().text_color(if enabled { c.ink } else { c.soft })
                .font_weight(FontWeight::SEMIBOLD).child(format!("{value:.0}{}", scale.unit)))
    }

    pub(super) fn general(&self) -> Div {
        let s = self.s;
        let rows = [
            self.toggle("startup", "开机自动启动", "登录 Windows 后自动运行 FlickD，无需手动打开。",
                |s| &mut s.startup, s.startup),
            self.toggle("follow-cursor", "跟随鼠标唤起", "在鼠标所在屏幕的工作区居中显示面板。",
                |s| &mut s.draft.follow_cursor, s.draft.follow_cursor),
            self.toggle("hover-groups", "悬停切换分类", "停留 160 毫秒后自动切换。搜索和整理时暂停。",
                |s| &mut s.draft.hover_groups, s.draft.hover_groups),
            self.toggle("hide-outside", "点击面板外部时隐藏", "普通模式下，点击其他窗口后自动收起。",
                |s| &mut s.draft.hide_outside, s.draft.hide_outside),
            self.toggle("close-to-tray", "关闭时收起到托盘", "按 Alt+F4 关闭主窗口后，FlickD 仍在后台运行。",
                |s| &mut s.draft.close_to_tray, s.draft.close_to_tray),
        ];
        div().flex().flex_col().pt_1()
            .children(rows.into_iter().map(|row| div().flex_none().border_b_1().border_color(self.c.line).child(row)))
            .child(self.note("恢复默认不会更改开机启动设置。").mt_4())
    }

    fn shortcut_row(&self, target: Shortcut, title: &'static str) -> Div {
        let c = self.c;
        let recording = !self.busy && self.s.recording.is_some_and(|r| r.target == target);
        let field = target.input(self.s);
        let error = self.errors[target as usize].as_ref();
        let rejected = self.s.record_error.as_ref().is_some_and(|(row, _)| *row == target);
        let mut input = Input::new(field).disabled(self.busy).bg(c.field)
            .when(error.is_some(), |el| el.border_color(c.danger));
        if !self.busy && !field.read(self.cx).value().is_empty() {
            input = input.suffix(self.change(("shortcut-clear", target as usize), move |s, win, cx| {
                s.recording = None;
                target.input(s).update(cx, |input, cx| input.set_value("", win, cx));
            }).size_5().tab_stop(false).text_color(c.soft)
                .child(glyph("\u{e8bb}", 12.)));
        }
        let record = self.change(("shortcut-record", target as usize), move |s, win, _| {
            s.record_error = None;
            s.recording = (!recording).then(|| shortcut::Recording::new(target));
            s.record_focus[target as usize].focus(win);
        }).when(!self.busy, |el| el.track_focus(&self.s.record_focus[target as usize]))
            .w(rems(6.25)).gap_2().border_color(c.line).text_base()
            .when(recording, |el| el.bg(c.accent).text_color(c.sheet)
                .capture_key_down(self.cx.listener(Launcher::record_key_down))
                .on_modifiers_changed(self.cx.listener(Launcher::record_modifier)))
            .child(glyph(if recording { "\u{e8bb}" } else { "\u{e765}" }, 16.))
            .child(if recording { "取消" } else { "录入" });
        div().flex().flex_col().gap_1().flex_none()
            .child(div().flex().items_center().gap_2().h_8()
                .child(div().w(rems(3.25)).flex_none().child(title))
                .child(div().flex_1().min_w_0().child(input))
                .child(record))
            .when_some(error, |row, reason| row.child(div().ml(rems(3.75)).flex().items_center().gap_2()
                .child(self.note(reason.clone()).min_w_0().flex_1().text_color(c.danger))
                .when(rejected, |el| el.child(command(("shortcut-revert", target as usize), "保留原值", Tone::Ghost, c, self.cx)
                    .tab_stop(true).inactive(self.busy).small().compact().on_click(self.cx.listener(|app, _, _, cx| {
                        if app.settings_busy() { return; }
                        if let Some(s) = &mut app.settings { s.record_error = None; cx.notify(); }
                    }))))))
    }

    pub(super) fn hotkey(&self, [panel, capture]: [Option<&str>; 2]) -> Div {
        let hint = if !self.busy && self.s.recording.is_some() {
            "请按快捷键，或双击 Shift、Ctrl、Alt 中的一个。按 Esc 取消录入。"
        } else {
            "可直接输入组合键、F1–F24、PrintScreen 或双击键（如 Shift,Shift）。留空停用。"
        };
        div().flex().flex_col().gap_4().pt_6()
            .child(self.shortcut_row(Shortcut::Panel, "呼出"))
            .child(self.shortcut_row(Shortcut::Capture, "截图"))
            .child(self.note(hint).ml(rems(3.75)))
            .when_some(panel, |el, key| el.child(self.note(format!("已保存的呼出快捷键 {key} 未生效。"))))
            .when_some(capture, |el, key| el.child(self.note(format!("已保存的截图快捷键 {key} 未生效。"))))
    }

    pub(super) fn appearance(&self, actual: Backdrop) -> Div {
        let p = &self.s.draft;
        let theme = |dark: bool, name: &'static str| {
            self.choice(("theme", usize::from(dark)), p.dark == dark, move |s, _, _| s.draft.dark = dark)
                .child(ui::check_slot(p.dark == dark)).child(name)
        };
        let swatches = ["蓝色", "紫色", "青色", "橙色"].into_iter().enumerate().map(|(i, name)| {
            let selected = p.accent == i as u8;
            let tone = Palette::themed(p.dark, i as u8);
            self.choice(("settings-accent", i), selected, move |s, _, _| s.draft.accent = i as u8)
                .child(div().size_4().rounded_full().bg(tone.accent).text_color(tone.sheet)
                    .flex().items_center().justify_center().when(selected, |el| el.child(glyph(ui::CHECK, 12.))))
                .child(name)
        });
        let material = |id: usize, title: &'static str, glass: bool, blur: bool| {
            let selected = p.glass == glass && (!glass || p.blur == blur);
            self.choice(("material",id), selected, move |s,_,_| {
                s.draft.glass = glass;
                s.draft.blur = blur;
            }).child(ui::check_slot(selected)).child(title)
        };
        let glass_hint = material_hint(p, actual);
        div().flex().flex_col().gap_6().pt_6()
            .child(self.choice_row("主题", div().child(theme(false, "浅色")).child(theme(true, "深色"))))
            .child(self.choice_row("强调色", div().children(swatches)))
            .child(div().flex_none().flex().flex_col().gap_2()
                .child(self.choice_row("背景材质", div().child(material(0,"实色",false,false))
                    .child(material(1,"透明",true,false)).child(material(2,"磨砂",true,true))))
                .child(self.note(glass_hint).ml(rems(6.25))))
            .child(self.slider(OPACITY, &self.s.opacity, &self.s.opacity_focus, p.glass))
            .child(div().flex_none().border_t_1().border_color(self.c.line).pt_3()
                .child(self.toggle("motion", "动态效果", "启用平滑滚动和悬停动画，遵循系统动画设置。",
                    |s| &mut s.draft.motion, p.motion)))
    }

    pub(super) fn layout(&self) -> Div {
        let p = &self.s.draft;
        let choices = ["紧凑", "标准", "宽松"].into_iter().enumerate().map(|(i, label)| {
            self.choice(("settings-density", i), p.density == i as u8, move |s, _, _| s.draft.density = i as u8)
                .child(ui::check_slot(p.density == i as u8)).child(label)
        });
        div().flex().flex_col().gap_6().pt_4()
            .child(self.preview())
            .child(self.choice_row("布局密度", div().children(choices)))
            .child(div().flex_none().flex().flex_col().gap_2()
                .child(self.slider(ICON_SIZE, &self.s.icon_size, &self.s.icon_size_focus, true))
                .child(self.slider(SIDEBAR_WIDTH, &self.s.sidebar_width, &self.s.sidebar_width_focus, true)))
            .child(div().flex_none().border_t_1().border_color(self.c.line).pt_1()
                .child(self.toggle("show-labels", "显示项目名称", "", |s| &mut s.draft.labels, p.labels)))
    }

    fn preview(&self) -> Div {
        let p = &self.s.draft;
        let sample = Palette::themed(p.dark, p.accent);
        let side = self.s.icon_size.read(self.cx).value().end() * 0.75;
        let cell = [64., 79., 94.][p.density.min(2) as usize];
        let tiles = [("文件", "\u{e8b7}"), ("浏览器", "\u{e774}"), ("照片", "\u{eb9f}"), ("音乐", "\u{e8d6}")]
            .into_iter().map(|(label, icon)| {
                div().w(px(cell)).flex().flex_col().items_center().gap_1()
                    .child(div().size(px(side)).flex().items_center().justify_center()
                        .text_color(sample.accent).child(glyph(icon, side * 0.82)))
                    .when(p.labels, |el| el.child(div().text_xs().line_height(rems(1.)).child(label)))
            });
        div().flex().flex_none().h(rems(7.)).items_center().justify_center().rounded_lg()
            .bg(sample.base).text_color(sample.ink).children(tiles)
    }
}
