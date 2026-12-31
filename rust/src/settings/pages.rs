use super::*;
use crate::prefs::DEFAULT_CAPTURE_HOTKEY;
use gpui_component::{input::Input, slider::Slider};

impl Ui<'_, '_> {
    fn change(&self, id: impl Into<ElementId>,
        edit: impl Fn(&mut Settings, &mut Window, &mut Context<Launcher>) + 'static,
    ) -> Stateful<Div> {
        self.button(id).on_click(self.cx.listener(move |this, _, win, cx| {
            let Some(s) = &mut this.settings else { return; };
            if this.saving || s.composing(win, cx) { return; }
            let material = (s.draft.glass,s.draft.blur);
            edit(s, win, cx);
            let (glass,blur) = (s.draft.glass,s.draft.blur);
            if s.page == Page::Appearance && material != (glass,blur) {
                this.set_material(glass,blur,win,cx);
            }
            this.message.clear();
            cx.notify();
        }))
    }

    fn note(&self, text: &'static str) -> Div {
        div().text_size(px(12.)).line_height(px(18.)).text_color(self.c.soft).child(text)
    }

    fn toggle(&self, title: &'static str, hint: &'static str, field: fn(&mut Settings) -> &mut bool,
        checked: bool,
    ) -> Stateful<Div> {
        let c = self.c;
        self.change(title, move |s, _, _| {
            let value = field(s);
            *value = !*value;
        }).h_auto().min_h(px(54.)).px_3().py_2().gap_3().border_color(c.line)
            .child(div().flex_1().min_w_0().flex().flex_col().gap(px(2.))
                .child(div().font_weight(FontWeight::MEDIUM).child(title))
                .when(!hint.is_empty(), |el| el.child(self.note(hint))))
            .child(div().w(px(36.)).h(px(21.)).flex_none().flex().items_center().px(px(3.))
                .rounded_full().bg(if checked { c.accent } else { c.line })
                .when(checked, |el| el.justify_end())
                .child(div().size(px(15.)).rounded_full().bg(if checked { c.sheet } else { c.soft })))
    }

    fn choice(&self, id: impl Into<ElementId>, selected: bool,
        edit: impl Fn(&mut Settings, &mut Window, &mut Context<Launcher>) + 'static,
    ) -> Stateful<Div> {
        let c = self.c;
        self.change(id, edit).flex_1().min_w_0().gap_2().border_color(c.line)
            .when(selected, |el| el.bg(c.tint).border_color(c.tint).text_color(c.accent)
                .font_weight(FontWeight::SEMIBOLD))
    }

    fn slider(&self, label: &'static str, state: &Entity<SliderState>, unit: &str,
        low: f32, high: f32, enabled: bool,
    ) -> Div {
        let c = self.c;
        let value = state.read(self.cx).value().end();
        let step = |delta: f32| {
            let state = state.clone();
            let disabled = !enabled || (delta < 0. && value <= low) || (delta > 0. && value >= high);
            self.change((label, usize::from(delta > 0.)), move |_, win, cx| {
                if disabled { return; }
                state.update(cx, |v, cx| v.set_value((v.value().end() + delta).clamp(low, high), win, cx));
            }).size(px(28.)).rounded(px(8.)).text_color(c.soft).border_color(c.line)
                .when(disabled, |el| el.opacity(0.4).tab_stop(false).cursor_default())
                .child(glyph(if delta > 0. { "\u{e710}" } else { "\u{e738}" }, 11.))
        };
        div().h(px(45.)).flex_none().flex().items_center().gap_2().px_1()
            .when(!enabled, |el| el.opacity(0.5))
            .child(div().w(px(82.)).child(label))
            .child(step(-1.))
            .child(div().flex_1().min_w_0().px_2().child(Slider::new(state)
                .bg(c.accent).text_color(c.sheet).disabled(self.busy || !enabled)))
            .child(step(1.))
            .child(div().w(px(50.)).text_right().text_color(c.accent)
                .font_weight(FontWeight::SEMIBOLD).child(format!("{value:.0}{unit}")))
    }

    pub(super) fn general(&self) -> Div {
        let s = self.s;
        div().flex().flex_col().gap_2()
            .child(self.toggle("开机自动启动", "登录 Windows 后自动运行 FlickD。",
                |s| &mut s.startup, s.startup))
            .child(self.toggle("跟随鼠标唤起", "唤起时在鼠标所在屏幕的工作区居中。",
                |s| &mut s.draft.follow_cursor, s.draft.follow_cursor))
            .child(self.toggle("悬停切换分类", "停留 160 毫秒自动切换；搜索和整理时暂停。",
                |s| &mut s.draft.hover_groups, s.draft.hover_groups))
            .child(self.toggle("点击面板外部时隐藏", "普通模式下点击其他窗口时自动收起。",
                |s| &mut s.draft.hide_outside, s.draft.hide_outside))
            .child(self.toggle("关闭时收起到托盘", "点击关闭按钮后，FlickD 仍在后台运行。",
                |s| &mut s.draft.close_to_tray, s.draft.close_to_tray))
            .child(self.note("恢复默认不会更改已有的开机启动设置。"))
    }

    fn shortcut_card(&self, target: Shortcut, title: &'static str, hint: &'static str,
        presets: &[(&'static str, &'static str)]) -> Div {
        let c = self.c;
        let field = target.input(self.s);
        let current = field.read(self.cx).value();
        let recording = self.s.recording == Some(target);
        let choices = presets.iter().map(|&(name, value)| {
            self.choice((name, target as usize), current.trim().eq_ignore_ascii_case(value), move |s, win, cx| {
                s.recording = None;
                target.input(s).update(cx, |input, cx| input.set_value(value, win, cx));
            }).flex_basis(px(104.)).h(px(30.)).text_size(px(12.)).child(name)
        });
        let record = self.change(("shortcut-record", target as usize), move |s, win, _| {
            s.recording = if s.recording == Some(target) { None } else { Some(target) };
            s.record_focus[target as usize].focus(win);
        }).track_focus(&self.s.record_focus[target as usize])
            .when(recording, |el| el.capture_key_down(self.cx.listener(Launcher::record_key_down)).bg(c.tint))
            .border_color(if recording { c.accent } else { c.line }).text_color(c.accent).gap_2()
            .child(glyph("\u{e765}", 14.)).child(if recording { "请按组合键 · Esc 取消" } else { "录制组合键" });

        div().flex().flex_col().flex_grow().flex_basis(px(248.)).min_w_0().gap_2()
            .border_1().border_color(c.line).rounded(px(12.)).p(px(12.))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(self.note(hint))
            .child(Input::new(field).disabled(self.busy).rounded(px(9.)).bg(c.field))
            .child(record)
            .child(div().flex().flex_wrap().gap(px(6.)).children(choices))
            .when(target == Shortcut::Capture, |el| el.child(
                self.toggle("启用截图快捷键", "关闭后保留上方组合键。",
                    |s| &mut s.draft.capture_key, self.s.draft.capture_key)))
    }

    pub(super) fn hotkey(&self) -> Div {
        div().flex().flex_col().gap_2()
            .child(div().flex().flex_wrap().gap(px(12.))
                .child(self.shortcut_card(Shortcut::Panel, "唤起与隐藏面板", "留空停用，也可选择双击修饰键。", &[
                    ("Ctrl+Alt+F10", "Ctrl+Alt+F10"), ("Alt+Space", "Alt+Space"),
                    ("双击 Shift", "Shift,Shift"), ("双击 Ctrl", "Ctrl,Ctrl"), ("双击 Alt", "Alt,Alt"), ("禁用", ""),
                ]))
                .child(self.shortcut_card(Shortcut::Capture, "区域截图", "框选后可复制、保存、贴图或识字。", &[
                    (DEFAULT_CAPTURE_HOTKEY, DEFAULT_CAPTURE_HOTKEY), ("Ctrl+Shift+S", "Ctrl+Shift+S"),
                    ("Alt+Shift+A", "Alt+Shift+A"), ("Ctrl+Alt+F9", "Ctrl+Alt+F9"),
                ])))
            .child(self.note("手动输入、录制或选择预设。组合键：Ctrl、Alt、Shift 或 Win + 字母、数字、F1–F24 或 Space。"))
    }

    pub(super) fn appearance(&self, glass_active: bool, glass_requested: bool) -> Div {
        let p = &self.s.draft;
        let theme = |dark: bool, name: &'static str, icon: &'static str| {
            let sample = Palette::themed(dark, p.accent);
            self.choice(name, p.dark == dark, move |s, _, _| s.draft.dark = dark)
                .h(px(48.)).child(div().size(px(28.)).rounded(px(8.)).flex().items_center().justify_center()
                    .bg(sample.base).text_color(sample.accent).child(glyph(icon, 15.))).child(name)
        };
        let swatches = ["蓝色", "紫色", "青色", "橙色"].into_iter().enumerate().map(|(i, name)| {
            let selected = p.accent == i as u8;
            let tone = Palette::themed(p.dark, i as u8);
            self.choice(("settings-accent", i), selected, move |s, _, _| s.draft.accent = i as u8)
                .child(div().size(px(16.)).rounded_full().bg(tone.accent).text_color(tone.sheet)
                    .flex().items_center().justify_center().when(selected, |el| el.child(glyph("\u{e73e}", 10.))))
                .child(name)
        });
        let material = |id: usize, title: &'static str, glass: bool, blur: bool| {
            self.choice(("material",id), p.glass == glass && (!glass || p.blur == blur), move |s,_,_| {
                s.draft.glass = glass;
                s.draft.blur = blur;
            }).child(title)
        };
        let glass_hint = if glass_requested && !glass_active {
            "系统透明效果不可用，已回退实色。请检查 Windows 透明效果及高对比度设置。"
        } else { "面板边缘实时预览。透明可看见后方窗口，磨砂会模糊背景；数值越低越透。" };
        div().flex().flex_col().gap_2()
            .child(div().flex().gap_2().child(theme(false, "浅色", "\u{e706}"))
                .child(theme(true, "深色", "\u{e708}")))
            .child(div().flex().gap_2().children(swatches))
            .child(div().mt_1().flex().gap_2().child(material(0,"实色",false,false))
                .child(material(1,"透明",true,false)).child(material(2,"磨砂",true,true)))
            .child(self.note(glass_hint))
            .child(self.slider("不透明度", &self.s.opacity, "%", 35., 95., p.glass))
            .child(self.toggle("动态效果", "启用平滑滚动和悬停动画，遵循系统动画设置。",
                |s| &mut s.draft.motion, p.motion))
    }

    pub(super) fn layout(&self) -> Div {
        let p = &self.s.draft;
        let choices = ["紧凑", "标准", "宽松"].into_iter().enumerate().map(|(i, label)| {
            self.choice(("settings-density", i), p.density == i as u8, move |s, _, _| s.draft.density = i as u8)
                .child(label)
        });
        div().flex().flex_col().gap_2()
            .child(self.preview())
            .child(div().flex().gap_2().children(choices))
            .child(self.slider("图标大小", &self.s.icon_size, " px", 32., 64., true))
            .child(self.toggle("显示项目名称", "", |s| &mut s.draft.labels, p.labels))
    }

    fn preview(&self) -> Div {
        let p = &self.s.draft;
        let sample = Palette::themed(p.dark, p.accent);
        let side = self.s.icon_size.read(self.cx).value().end() * 0.75;
        let cell = [64., 79., 94.][p.density.min(2) as usize];
        let tiles = [("文件", "\u{e8b7}"), ("浏览器", "\u{e774}"), ("照片", "\u{eb9f}"), ("音乐", "\u{e8d6}")]
            .into_iter().enumerate().map(|(i, (label, icon))| {
                div().w(px(cell)).flex().flex_col().items_center().gap_1()
                    .child(div().size(px(side)).rounded(px(side * 0.28)).flex().items_center().justify_center()
                        .bg(if i == 0 { sample.accent } else { sample.tint })
                        .text_color(if i == 0 { sample.sheet } else { sample.accent })
                        .child(glyph(icon, side * 0.52)))
                    .when(p.labels, |el| el.child(div().text_size(px(11.)).line_height(px(16.)).child(label)))
            });
        div().flex().flex_none().h(px(100.)).items_center().justify_center().rounded(px(12.))
            .bg(sample.base).text_color(sample.ink).children(tiles)
    }
}
