use crate::{editor::Form, launcher::Launcher};
use flickd_preview::motion::Motion;
use crate::prefs::Prefs;
use crate::ui::{self, command, glyph as symbol, CommandState, Tone};
use gpui::{prelude::*, *};
use gpui_component::{Sizable, input::{self, Input}, scroll::{Scrollbar, ScrollbarShow}, tooltip::Tooltip};

pub(crate) mod frame;
mod groups;
pub(crate) use groups::{GroupMenuAction, GroupRail, bind_group_keys};

const GUTTER: f32 = 19.;

fn wake_hint(key: &str, registered: bool, query: &str, managing: bool) -> Option<String> {
    if !registered || key.is_empty() || !query.is_empty() || managing { return None; }
    Some(match key.split_once(',') {
        Some((modifier, _)) => format!("双击 {modifier}  唤起"),
        None => format!("{key}  唤起"),
    })
}

fn routine_feedback(message: &str) -> bool {
    // Until there is a typed launcher status, only known routine outcomes may
    // yield to a hovered label. Unrecognized failures stay visible by default.
    matches!(message, "已保存" | "设置已保存" | "已撤销上一步" | "已移除，原文件未删除"
        | "已贴图" | "已复制路径" | "截图已复制" | "截图已保存" | "识别文字已复制")
        || message.strip_prefix("已添加 ").and_then(|s| s.strip_suffix(" 项，跳过 0 项"))
            .is_some_and(|count| count.parse::<usize>().is_ok())
}

fn panel_status<'a>(message: &'a str, hovered: Option<&'a str>, fallback: &'a str) -> (&'a str, bool) {
    if !message.is_empty() && !routine_feedback(message) { (message, true) }
    else if let Some(name) = hovered { (name, false) }
    else if !message.is_empty() { (message, false) }
    else { (fallback, false) }
}

fn readable_message(id: &'static str, text: String, scroll: &ScrollHandle) -> Div {
    div().relative().flex_1().min_w_0().min_h_0().overflow_hidden()
        .child(div().id(id).size_full().flex().flex_col().overflow_y_scroll().track_scroll(scroll)
            .child(div().flex_none().w_full().min_w_0().pr_3().whitespace_normal().child(text)))
        .child(div().absolute().right_0().top_0().h_full().w_3()
            .child(Scrollbar::vertical(scroll).scrollbar_show(ScrollbarShow::Always)))
}

#[derive(Clone, Copy)]
pub(crate) struct Palette {
    pub base: Rgba, pub sheet: Rgba, pub field: Rgba, pub ink: Rgba, pub soft: Rgba,
    pub accent: Rgba, pub tint: Rgba, pub hover: Rgba, pub line: Rgba,
    pub danger: Rgba, pub scrim: Rgba,
}

impl Palette {
    pub(crate) fn themed(dark: bool, accent: u8) -> Self {
        let mut c = Self::new(dark);
        let (ink,tint) = match (dark,accent) {
            (true,1) => (0xd1b7ff,0x48365f), (false,1) => (0x7042bb,0xefe5ff),
            (true,2) => (0x79e2d1,0x244b4e), (false,2) => (0x00796e,0xd1f4ed),
            (true,3) => (0xffc088,0x533c30), (false,3) => (0xa04916,0xffe8d4),
            _ => return c,
        };
        c.accent = rgb(ink);
        c.tint = rgb(tint);
        c
    }

    pub(crate) fn new(dark: bool) -> Self {
        let [base, sheet, field, ink, soft, accent, tint, hover, line] = if dark {
            [0x151822, 0x1d212e, 0x262b3b, 0xf4f5fc, 0xabb2c8, 0xafbfff,
             0x303c60, 0x292f41, 0x343a4c]
        } else {
            [0xeff2f9, 0xffffff, 0xffffff, 0x1e263a, 0x596984, 0x4059bc,
             0xdfe8ff, 0xeff3fb, 0xdce3ef]
        }.map(rgb);
        let danger = rgb(if dark { 0xffa5ad } else { 0xb33247 });
        let scrim = rgba(0x090e2078);
        Self { base, sheet, field, ink, soft, accent, tint, hover, line, danger, scrim }
    }
}

#[derive(Clone,Copy)]
struct GridLayout { density:u8, icon_size:u8, labels:bool }

impl From<&Prefs> for GridLayout {
    fn from(p:&Prefs) -> Self {
        Self { density:p.density, icon_size:p.icon_size, labels:p.labels }
    }
}

fn columns(workspace_width: f32, prefs: &GridLayout) -> usize {
    let cell = [86_f32,105.,126.][prefs.density as usize].max(prefs.icon_size as f32 + 24.);
    (((workspace_width - 2. * GUTTER) / cell).floor() as usize).clamp(1, 16)
}

fn row_height(prefs: &GridLayout, detail: bool) -> f32 {
    let captions = if !prefs.labels { 0. } else if detail { 36. } else { 22. };
    prefs.icon_size as f32 + [24.,39.,54.][prefs.density as usize] + captions
}

impl Launcher {
    fn header(&self, colors: Palette, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let disabled = self.saving || self.has_dialog();
        let focused = !disabled && self.input.read(cx).focus_handle(cx).is_focused(window);
        let hint = wake_hint(&self.prefs.hotkey, self.hotkey.is_some(), &self.query, self.managing);
        let border = if focused { Rgba { a: 0.7, ..colors.accent } } else { colors.line };
        let tool = |id, icon, name| ui::icon_button(id, icon, name, colors, cx);
        div().flex().items_center().gap_2().h_20().flex_none().pr_4()
            .child(div().occlude().flex_1().min_w_0().flex().items_center().gap_2().h_11().pl_4().pr_1()
                .bg(colors.field).border_1().border_color(border)
                .rounded(rems(0.625))
                .child(symbol("\u{e721}",16.).text_color(colors.accent))
                .child(div().flex_1().min_w_0().overflow_hidden().child(Input::new(&self.input).large().px_0().h_10()
                    .disabled(disabled).appearance(false).bordered(false)))
                .when_some(hint, |el, hint| el.child(div().id("wake-hint").mr_2().max_w(relative(0.55))
                    .flex_none().truncate().text_xs().text_color(colors.soft)
                    .when(hint.len() > 23, |s| {
                        let full = hint.clone();
                        s.tooltip(move |win, cx| Tooltip::new(full.clone()).build(win, cx))
                    })
                    .on_mouse_down(MouseButton::Left, cx.listener(|app, _, win, cx| {
                        if !app.has_modal() && !app.saving { app.focus(win, cx); }
                    })).child(hint)))
                .when(!self.query.is_empty(), |el| el.child(tool("clear", "\u{e894}", "清空搜索").inactive(disabled)
                    .on_click(cx.listener(|this,_,win,cx| this.select_group(this.group,win,cx))))))
            .child(div().id("drag").h_full().w(px(22.)).window_control_area(WindowControlArea::Drag))
            .child(tool("theme", if self.dark {"\u{e706}"} else {"\u{e708}"}, if self.dark {"切换为浅色"} else {"切换为深色"}).inactive(disabled)
                .on_click(cx.listener(|this,_,win,cx| this.switch_theme(win,cx))))
            .child(tool("capture", "\u{e722}", "区域截图").inactive(disabled || self.capture_busy).on_click(cx.listener(|this,_,win,cx| this.begin_capture(win,cx))))
            .when(self.can_configure(), |s| s.child(tool("settings", "\u{e713}", "设置…（Ctrl+,）").inactive(disabled)
                .on_click(cx.listener(|this,_,win,cx| this.open_settings(win,cx)))))
    }

    fn tile(&mut self, pos: usize, colors: Palette, layout:&GridLayout, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = self.rows[pos];
        let icon = self.icon(id);
        let item = &self.data.items[id];
        let selected = !self.managing && self.selected == Some(pos);
        let hover = self.heat.get(&id).map_or(0., Motion::value);
        let side = layout.icon_size as f32 + if self.glass_active { 0. } else { 3. * hover };
        let name = item.name.clone();
        let picture = match icon {
            Some(image) => img(image).size(px(side)).object_fit(ObjectFit::Contain).into_any_element(),
            None => {
                div().size(px(side-3.)).text_color(colors.ink)
                    .text_xl().font_weight(FontWeight::SEMIBOLD).flex().items_center().justify_center()
                    .child(name.chars().next().unwrap_or('?').to_string()).into_any_element()
            }
        };
        div().w(relative(1./self.cols as f32)).h_full().p_1()
            .child(div().id(("app",id)).occlude().relative().size_full().flex().flex_col().items_center().justify_center()
                .rounded(rems(0.625)).border_1().border_color(if selected {colors.accent} else {Rgba::default()})
                .bg(if selected {colors.tint} else {Rgba { a: hover, ..colors.hover }})
                .when(item.enabled || self.managing, |s| s.cursor_pointer())
                .child(div().size(px(layout.icon_size as f32 + 7.)).flex_none().flex().items_center().justify_center()
                    .child(picture))
                .when(layout.labels, |s| s.child(div().w_full().px_2().text_center().truncate().text_sm().line_height(rems(1.25)).child(name)))
                .when(layout.labels && (!self.query.trim().is_empty() || (!item.enabled && layout.density != 0)), |s| s.child(div().text_xs().line_height(rems(1.))
                    .w_full().px_1().text_center().truncate().text_color(colors.soft)
                    .child(if item.enabled {self.data.groups[item.group].clone()} else if item.path.is_empty() {"示例".into()} else {"不可用".into()})))
                .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                    if *over {
                        this.hovered = Some(id);
                        this.heat.entry(id).or_insert(Motion::new(0.));
                    } else if this.hovered == Some(id) { this.hovered = None; }
                    cx.notify();
                }))
                .when(self.managing, |tile| self.organize_tile(tile,pos,id,colors,cx))
                .when(!self.managing, |tile| tile.on_click(cx.listener(move |this, _, win, cx| {
                    if !this.managing && this.rows.get(pos) == Some(&id) { this.launch(pos,win,cx); }
                }))))
    }

    fn grid(&self, colors: Palette, layout: GridLayout, cx: &mut Context<Self>) -> AnyElement {
        if let Some(error) = &self.load_error {
            return div().flex_1().min_h_0().flex().flex_col().gap_2().px_5().pt_3()
                .child(div().flex_none().flex().flex_wrap().items_center().gap_2()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("无法加载工作区"))
                    .child(div().text_xs().text_color(colors.soft).child("Page Up / Page Down 滚动说明")))
                .child(readable_message("workspace-load-error", error.clone(), &self.group_rail.load_error_scroll))
                .into_any_element();
        }
        if self.rows.is_empty() {
            let blank = self.query.is_empty();
            return div().flex_1().flex().flex_col().gap_3().items_center().justify_center()
                .px_5().text_center().text_color(colors.soft).child(symbol(if blank {"\u{e8b7}"} else {"\u{e721}"},28.))
                .child(if !blank { "没有匹配的项目。按 Esc 清空搜索。" }
                    else if !self.editable() { "这个工作区没有可显示的项目" }
                    else if self.group.is_none() { "拖入应用、文件或文件夹，自动加入「常用」" }
                    else { "拖入应用、文件或文件夹，添加到当前分组" })
                .when(blank && self.editable(), |el| el.child(ui::labeled_button("empty-add", ui::ADD, "添加项目…", Tone::Outline, colors, cx).inactive(self.saving)
                    .tooltip("添加项目…（Ctrl+N）")
                    .on_click(cx.listener(|this,_,win,cx| this.open_editor(Form::AddItem,win,cx)))))
                .into_any_element();
        }
        let list = uniform_list("tiles",self.rows.len().div_ceil(self.cols),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                this.painted = this.painted.wrapping_add(1);
                let mut rows = Vec::with_capacity(range.len());
                for row in range {
                    let start = row * this.cols;
                    let end = (start + this.cols).min(this.rows.len());
                    rows.push(div().w_full().flex().h(px(row_height(&layout,!this.query.trim().is_empty())))
                        .children((start..end).map(|pos| this.tile(pos,colors,&layout,cx))));
                }
                rows
            })).track_scroll(self.scroll.clone()).size_full();
        self.scroll_results(list, cx)
    }

    pub(crate) fn scroll_results(&self, list: impl IntoElement, cx: &mut Context<Self>) -> AnyElement {
        // Capture inside the list only. GPUI's default wheel handler must not
        // apply the same delta a second time during event bubbling.
        let view = cx.weak_entity();
        let wheel = canvas(|_,_,_| (), move |_,_,win,_| {
            win.on_mouse_event(move |ev: &ScrollWheelEvent,phase,_,cx| {
                if phase.capture() { let _ = view.update(cx, |this,cx| this.wheel(ev,cx)); }
            });
        }).absolute().size_full();
        div().relative().flex_1().min_h_0().overflow_hidden()
            .child(wheel).child(list)
            .when(!self.has_modal(),|el|el.child(div().absolute().right_0().top_0().h_full().w(px(12.))
                .occlude().child(Scrollbar::vertical(&self.scroll)))).into_any_element()
    }

    pub(crate) fn smoke_load_error_scroll(&self) -> ScrollHandle {
        assert!(self.smoke);
        self.group_rail.load_error_scroll.clone()
    }

    pub(crate) fn smoke_feedback_scroll(&self) -> ScrollHandle {
        assert!(self.smoke);
        self.group_rail.current_feedback_scroll()
    }

    fn scroll_panel_message(&self, next: bool, win: &mut Window, cx: &mut Context<Self>) {
        if self.has_modal() || self.composing(win, cx) { cx.propagate(); return; }
        let scroll = if self.load_error.is_some() { self.group_rail.load_error_scroll.clone() }
            else if !self.message.is_empty() && !routine_feedback(&self.message) { self.group_rail.current_feedback_scroll() }
            else { cx.propagate(); return; };
        if scroll.max_offset().height <= px(0.) { cx.propagate(); return; }
        let page = scroll.bounds().size.height.max(px(1.));
        let y = (scroll.offset().y + if next { -page } else { page }).clamp(-scroll.max_offset().height, px(0.));
        scroll.set_offset(point(px(0.), y));
        cx.stop_propagation();
        cx.notify();
    }
}

impl Render for Launcher {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut layout = GridLayout::from(&self.prefs);
        if let Some((density,icon_size,labels)) = self.settings.as_ref().map(|s| s.preview_layout(cx)) {
            layout.density = density;
            layout.icon_size = icon_size;
            layout.labels = labels;
        }
        let rail_width = self.effective_sidebar_width(window, cx);
        let workspace_width = f32::from(window.viewport_size().width) - rail_width;
        self.sync_search_placeholder(workspace_width, window, cx);
        let searching = self.load_error.is_none() && !self.managing && !self.query.trim().is_empty() && !self.rows.is_empty();
        let cols = if searching { 1 } else { columns(workspace_width, &layout) };
        if cols != self.cols {
            self.cols = cols;
            if let Some(pos) = self.selected { self.scroll.scroll_to_item(pos/cols, ScrollStrategy::Top); }
        }
        self.update_motion(window);
        self.pool.begin_frame();
        let c = self.settings.as_ref().map(|s|s.preview_palette())
            .unwrap_or_else(||Palette::themed(self.dark, self.prefs.accent));
        let opacity = self.settings.as_ref().map(|s| s.preview_opacity(cx)).unwrap_or(self.prefs.opacity);
        let (base, sheet) = c.surfaces(self.glass_active, opacity);
        let results = if searching { self.search_results(c, cx) } else { self.grid(c, layout, cx) };
        let title = if !self.query.trim().is_empty() { "搜索结果" } else {
            self.group.map_or("全部项目", |i| self.data.groups[i].as_str())
        };
        let hovered = if !layout.labels && !self.saving {
            self.hovered.and_then(|i| self.data.items.get(i)).map(|item| item.name.as_str())
        } else { None };
        let fallback = if self.managing { "Ctrl+Shift+S 选取 · Alt+M 移至 · Enter 编辑" }
            else if self.has_saved() { "" }
            else { &self.data.notice };
        let (status, important_status) = panel_status(&self.message, hovered, fallback);
        let status = status.to_owned();
        let status_scroll = self.group_rail.feedback_scroll(if important_status { &status } else { "" });
        // Reserve hover space when names are hidden, so pointing at a tile
        // never moves the grid out from under the pointer.
        let footer = !layout.labels || !status.is_empty() || self.undo.is_some();
        let dialog_dim = self.panel_content_opacity();
        let reveal = if self.glass_active { 1. } else { 0.67 + 0.33 * self.reveal.value() };
        self.panel_frame(base, window, c).relative().size_full().flex().overflow_hidden().text_color(c.ink).font_family("Microsoft YaHei UI").text_sm()
            .key_context(groups::CONTEXT)
            .capture_action(cx.listener(Self::rename_selected_group))
            .capture_action(cx.listener(Self::open_selected_group_menu))
            .capture_action(cx.listener(Self::tab_from_group_menu))
            .capture_action(cx.listener(Self::back_tab_from_group_menu))
            .capture_action(cx.listener(Self::previous_launcher_group))
            .capture_action(cx.listener(Self::next_launcher_group))
            .capture_action(cx.listener(Self::open_launcher_settings))
            .capture_action(cx.listener(Self::add_launcher_item))
            .capture_action(cx.listener(Self::toggle_launcher_organizer))
            .capture_action(cx.listener(|this, _: &input::MovePageUp, win, cx| this.scroll_panel_message(false, win, cx)))
            .capture_action(cx.listener(|this, _: &input::MovePageDown, win, cx| this.scroll_panel_message(true, win, cx)))
            .capture_action(cx.listener(|this, _: &input::MoveUp, win, cx| this.navigate(-1,win,cx)))
            .capture_action(cx.listener(|this, _: &input::MoveDown, win, cx| this.navigate(1,win,cx)))
            .on_key_down(cx.listener(Self::organizer_key))
            .capture_action(cx.listener(|this, _: &input::Escape, win, cx| {
                if this.dismiss_group_menu(win, cx) { cx.stop_propagation(); return; }
                if this.settings.is_some() { return; }
                if this.ocr_result.is_some() {
                    if this.ocr_composing(win, cx) { return; }
                    cx.stop_propagation();
                    this.close_ocr(win,cx);
                    return;
                }
                if this.import.is_some() {
                    cx.stop_propagation();
                    this.cancel_import(win, cx);
                    return;
                }
                if this.organizer_modal() {
                    cx.stop_propagation();
                    if !this.saving { this.dismiss_organizer(cx); this.focus(win,cx); }
                    return;
                }
                if let Some(editor) = &this.editor {
                    if editor.composing(win,cx) { return; }
                    cx.stop_propagation();
                    this.close_editor(win,cx);
                    return;
                }
                if this.composing(win,cx) { return; }
                cx.stop_propagation();
                if !this.query.is_empty() { this.select_group(this.group,win,cx); }
                else if this.managing { this.toggle_manage(win,cx); }
                else if !this.saving { this.collapse(win,cx); }
            }))
            .when(!self.has_modal() && !self.managing && !cx.has_active_drag(), |s| s.child(
                div().id("empty-drag-surface").absolute().top_0().left_0().size_full()
                    .window_control_area(WindowControlArea::Drag)))
            .child(self.rail(rail_width,window.rem_size(),c,cx).opacity(dialog_dim))
            .child(div().flex_1().min_w_0().h_full().flex().flex_col().opacity(reveal * dialog_dim)
                .child(self.header(c,window,cx))
                .child(div().id("workspace").flex_1().min_h_0().mr_4().pb_2().flex().flex_col()
                    .when(!footer, |s| s.mb_4())
                    .when_some(sheet, |s, fill| s.bg(fill)).overflow_hidden().rounded(rems(1.))
                    .when(!self.glass_active, |s| s.border_1().border_color(c.line))
                    .when(self.editable() && !self.saving && !self.has_modal() && self.query.is_empty(), |s| s
                        .drag_over::<ExternalPaths>(move |style,_,_,_| style.bg(c.tint).border_color(c.accent))
                        .on_drop(cx.listener(|this, files: &ExternalPaths, win, cx| {
                            this.add_paths(files.paths(), this.group, win, cx);
                        })))
                    .child(div().flex_none().flex().items_center().h(rems(3.5)).mx_4().gap_2()
                        .border_b_1().border_color(c.line)
                        .child(div().id("title").h_full().flex_1().min_w_0().flex().items_center().gap_2()
                            .window_control_area(WindowControlArea::Drag)
                            .child(div().min_w_0().text_lg().font_weight(FontWeight::SEMIBOLD).truncate().child(title.to_owned()))
                            .child(div().flex_none().text_xs().text_color(c.soft).child(format!("{} 项",self.rows.len()))))
                        .when(!self.editable() && !self.rows.is_empty() && self.load_error.is_none(), |s| {
                            s.child(div().text_xs().text_color(c.soft).child("↑ ↓  选择     Enter  打开"))
                        })
                        .when(self.editable(), |s| s
                            .when(!self.managing && self.query.is_empty(), |s| s.child(ui::labeled_button("add-item",ui::ADD,"添加…",Tone::Outline,c,cx).inactive(self.saving)
                                .tooltip("添加项目…（Ctrl+N）")
                                .on_click(cx.listener(|this,_,win,cx| this.open_editor(Form::AddItem,win,cx)))))
                            .child(ui::labeled_button("manage", if self.managing { ui::CHECK } else { ui::ORGANIZE },
                                    if self.managing {"完成"} else {"整理"}, Tone::Outline,c,cx)
                                .inactive(self.saving).when(self.managing, |s| s.bg(c.tint).border_color(c.accent))
                                .tooltip(if self.managing { "完成整理（Ctrl+Shift+M）" } else { "整理（Ctrl+Shift+M）" })
                                .on_click(cx.listener(|this,_,win,cx| this.toggle_manage(win,cx))))))
                    .child(results)
                    .when(self.managing, |s| s.child(self.organize_bar(c,cx))))
                 .when(footer, |s| s.child(div().flex().items_center().h_11().flex_none().pl_4().pr_8().gap_3().text_xs().text_color(c.soft)
                      .child(if important_status {
                          div().h_full().flex_1().min_w_0().py_1().flex().text_color(c.ink)
                              .child(readable_message("workspace-status", status, &status_scroll)).into_any_element()
                      } else {
                          div().id("workspace-status").flex_1().min_w_0().truncate().child(status).into_any_element()
                      })
                    .when(self.undo.is_some(), |s| s.child(command("undo", "撤销上一步", Tone::Ghost,c,cx).small().compact().inactive(self.saving)
                        .on_click(cx.listener(|this,_,win,cx| this.undo_last(win,cx))))))))
            .children(self.group_menu_layer())
            .when(self.has_dialog() && self.settings.is_none() && !self.settings_opening, |s| {
                let overlay = if self.editor.is_some() { self.editor_overlay(cx) }
                    else if self.ocr_result.is_some() { self.ocr_overlay(cx) }
                    else if self.import.is_some() { self.import_overlay(cx) }
                    else { self.organize_overlay(c,cx) };
                s.child(self.panel_modal_layer(window, overlay))
            })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn workspace_failures_and_recovery_paths_take_priority_over_hover() {
        use super::panel_status;
        let restore = format!("{}synthetic-backup.json", crate::session::RESTORE_COPY_STATUS);
        for important in ["写入失败，请检查目录权限", "已保存 · 当前系统使用实色背景", "已添加 1 项，跳过 2 项", &restore] {
            assert_eq!(panel_status(important, Some("项目名称"), ""), (important, true));
        }
        for routine in ["已保存", "已复制路径", "已添加 2 项，跳过 0 项"] {
            assert_eq!(panel_status(routine, Some("项目名称"), ""), ("项目名称", false));
            assert_eq!(panel_status(routine, None, ""), (routine, false));
        }
    }

    #[test]
    fn wake_hint_yields_to_search_and_only_advertises_live_bindings() {
        use super::wake_hint;
        assert_eq!(wake_hint("Shift,Shift",true,"",false).as_deref(),Some("双击 Shift  唤起"));
        assert_eq!(wake_hint("Ctrl+Alt+F10",true,"",false).as_deref(),Some("Ctrl+Alt+F10  唤起"));
        assert_eq!(wake_hint("Ctrl+Alt+F10",false,"",false), None);
        assert_eq!(wake_hint("",false,"",false), None);
        assert_eq!(wake_hint("Alt,Alt",true,"拼音",false), None);
        assert_eq!(wake_hint("Alt,Alt",true,"",true), None);
    }

    #[test]
    fn selection_ink_is_readable_in_all_eight_palettes() {
        let luminance = |color: gpui::Rgba| {
            let channel = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
            0.2126 * channel(color.r) + 0.7152 * channel(color.g) + 0.0722 * channel(color.b)
        };
        for dark in [false, true] {
            for accent in 0..4 {
                let c = super::Palette::themed(dark, accent);
                for (ink, surface) in [(c.accent, c.tint), (c.sheet, c.accent), (c.ink, c.hover), (c.soft, c.sheet)] {
                    let (a, b) = (luminance(ink), luminance(surface));
                    assert!((a.max(b) + 0.05) / (a.min(b) + 0.05) >= 4.5, "dark={dark} accent={accent}");
                }
            }
        }
    }

    #[test]
    fn windows_grid_uses_only_one_background_alpha_layer() {
        for dark in [false,true] {
            let c = super::Palette::new(dark);
            for percent in 35..=95 {
                let (base,sheet) = c.surfaces(true,percent);
                assert!(sheet.is_none());
                assert_eq!((base.a*100.).round() as u8,percent);
                let (base,sheet) = c.surfaces(false,percent);
                assert_eq!((base.a,sheet.unwrap().a),(1.,1.));
            }
        }
    }

    #[test]
    fn grid_adapts_without_zero_columns() {
        for (remaining,count) in [(0.,1),(458.,4),(520.,4),(560.,4),(640.,5),(698.,6),(760.,6),(800.,7),(888.,8)] {
            assert_eq!(super::columns(remaining, &super::GridLayout::from(&super::Prefs::default())), count);
        }
    }

    #[test]
    fn layout_reserves_room_for_the_largest_icon_and_search_caption() {
        for density in 0..=2 {
            for icon_size in 32..=64 {
                let mut p = super::GridLayout { density, icon_size, labels:true };
                assert!(super::row_height(&p,true) >= icon_size as f32 + 54.);
                assert!(420. / super::columns(458.,&p) as f32 >= icon_size as f32 + 20.);
                let labeled = super::row_height(&p,false);
                p.labels = false;
                assert!(super::row_height(&p,false) < labeled);
            }
        }
    }
}
