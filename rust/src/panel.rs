use crate::{editor::Form, launcher::Launcher};
use flickd_preview::motion::Motion;
use crate::prefs::Prefs;
use gpui::{prelude::*, *};
use gpui_component::{input::{self, Input}, scroll::Scrollbar};

const RAIL: f32 = 182.;
const GUTTER: f32 = 19.;

#[derive(Clone, Copy)]
pub(crate) struct Palette {
    pub base: Rgba, pub sheet: Rgba, pub field: Rgba, pub ink: Rgba, pub soft: Rgba,
    pub accent: Rgba, pub tint: Rgba, pub hover: Rgba, pub line: Rgba,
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
        Self { base, sheet, field, ink, soft, accent, tint, hover, line }
    }

    // The Windows GPUI 0.2.2 quad pipeline ADDS source and destination alpha.
    // Never fill the whole grid a second time: 60% + 60% saturates at 100%.
    fn surfaces(self, glass: bool, opacity: u8) -> (Rgba, Option<Rgba>) {
        if glass { (Rgba { a: opacity as f32 / 100., ..self.base }, None) }
        else { (self.base, Some(self.sheet)) }
    }
}

fn symbol(glyph: &'static str, size: f32) -> Div {
    div().font_family("Segoe MDL2 Assets").text_size(px(size)).line_height(px(size + 2.)).child(glyph)
}

#[derive(Clone,Copy)]
struct GridLayout { density:u8, icon_size:u8, labels:bool }

impl From<&Prefs> for GridLayout {
    fn from(p:&Prefs) -> Self {
        Self { density:p.density, icon_size:p.icon_size, labels:p.labels }
    }
}

fn columns(width: f32, prefs: &GridLayout) -> usize {
    let cell = [86_f32,105.,126.][prefs.density as usize].max(prefs.icon_size as f32 + 24.);
    (((width - RAIL - 2. * GUTTER) / cell).floor() as usize).clamp(1, 16)
}

fn row_height(prefs: &GridLayout, detail: bool) -> f32 {
    let captions = if !prefs.labels { 0. } else if detail { 36. } else { 22. };
    prefs.icon_size as f32 + [24.,39.,54.][prefs.density as usize] + captions
}

fn action(id: &'static str, title: &'static str, c: Palette) -> Stateful<Div> {
    div().id(id).occlude().h(px(31.)).flex_none().flex().items_center().justify_center()
        .rounded(px(10.)).px_3().cursor_pointer().text_size(px(12.)).text_color(c.accent)
        .hover(move |s| s.bg(c.tint)).child(title)
}

impl Launcher {
    fn rail(&self, colors: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let nav = (0..=self.data.groups.len()).map(|index| {
            let group = index.checked_sub(1);
            let active = self.query.trim().is_empty() && group == self.group;
            let count = group.map_or(self.data.items.len(), |i| self.counts[i]);
            let title = group.map_or_else(|| "全部项目".into(), |i| self.data.groups[i].clone());
            div().id(("group", index)).flex().items_center().gap_2().px_3().h(px(42.)).rounded(px(12.))
                .when(self.editable() && !self.saving && !self.has_modal(), |s| s
                    .drag_over::<ExternalPaths>(move |style,_,_,_| style.bg(colors.tint))
                    .on_drop(cx.listener(move |this, files: &ExternalPaths, win, cx| {
                        this.add_paths(files.paths(), group, win, cx);
                    })))
                .cursor_pointer().text_size(px(13.)).text_color(if active {colors.accent} else {colors.ink})
                .when(active, |el| el.bg(colors.tint).font_weight(FontWeight::SEMIBOLD))
                .when(!active, |el| el.hover(move |s| s.bg(colors.hover)))
                .child(symbol(if index == 0 {"\u{e80a}"} else if active {"\u{e838}"} else {"\u{e8b7}"}, 15.))
                .child(div().flex_1().min_w_0().truncate().child(title))
                .child(div().text_size(px(11.)).text_color(colors.soft).child(count.to_string()))
                .on_click(cx.listener(move |this, _, win, cx| this.select_group(group, win, cx)))
                .on_hover(cx.listener(move |this, over: &bool, win, cx| this.hover_category(index,*over,win,cx)))
                .when_some(group.filter(|_| self.managing), |row,g| self.organize_group(row,g,colors,cx))
        });
        div().occlude().w(px(RAIL)).h_full().flex_none().flex().flex_col().px_3().pb_3()
            .child(div().id("brand").h(px(82.)).flex_none().flex().items_center().px_3().gap_3()
                .window_control_area(WindowControlArea::Drag)
                .child(img(self.logo.clone()).size(px(36.)))
                .child(div().font_family("Segoe UI").font_weight(FontWeight::BOLD).text_size(px(21.)).child("FlickD")))
            .child(div().id("rail-title").window_control_area(WindowControlArea::Drag)
                .px_3().pb_2().text_size(px(12.)).text_color(colors.soft).child("我的工作区"))
            .child(div().id("rail").flex_1().min_h_0().overflow_y_scroll().children(nav))
            .when(self.editable(), |rail| rail.child(action("new-group", "＋  新建分组", colors)
                .justify_start().on_click(cx.listener(|this,_,win,cx| this.open_editor(Form::AddGroup,win,cx)))))
            .child(div().id("rail-footer").window_control_area(WindowControlArea::Drag)
                .h(px(32.)).px_2().flex_none().flex().items_center().gap_2().text_color(colors.soft).text_size(px(12.))
                .child(symbol(if self.editable() {"\u{e770}"} else {"\u{e72e}"},13.))
                .child(if self.editable() {"3.0  ·  独立工作区"} else {"3.0  ·  只读预览"}))
    }

    fn header(&self, colors: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let tool = |id: &'static str, glyph: &'static str| div().id(id).occlude().flex().items_center().justify_center()
            .cursor_pointer().rounded(px(10.)).size(px(34.)).text_color(colors.soft)
            .hover(move |s| s.bg(colors.tint).text_color(colors.ink)).child(symbol(glyph,15.));
        div().flex().items_center().gap_2().h(px(80.)).flex_none().pr_4()
            .child(div().occlude().flex_1().min_w_0().flex().items_center().gap_2().h(px(46.)).px_4()
                .bg(colors.field).border_1().border_color(colors.line).rounded(px(16.))
                .child(symbol("\u{e721}",17.).text_color(colors.accent))
                .child(div().flex_1().min_w_0().child(Input::new(&self.input).disabled(self.saving || self.has_modal()).appearance(false).bordered(false)))
                .when(!self.query.is_empty(), |el| el.child(tool("clear", "\u{e894}")
                    .on_click(cx.listener(|this,_,win,cx| this.select_group(this.group,win,cx))))))
            .child(div().id("drag").h_full().w(px(22.)).window_control_area(WindowControlArea::Drag))
            .child(tool("theme", if self.dark {"\u{e706}"} else {"\u{e708}"})
                .on_click(cx.listener(|this,_,win,cx| this.switch_theme(win,cx))))
            .child(tool("capture", "\u{e722}").on_click(cx.listener(|this,_,win,cx| this.begin_capture(win,cx))))
            .when(self.can_configure(), |s| s.child(tool("settings", "\u{e713}")
                .on_click(cx.listener(|this,_,win,cx| this.open_settings(win,cx)))))
            .child(tool("minimize", "\u{e921}").on_click(cx.listener(|this,_,win,_| this.minimize(win))))
            .child(tool("quit", "\u{e8bb}").on_click(cx.listener(|this,_,win,cx| {
                if !this.has_modal() && this.should_close(win,cx) { cx.quit(); }
            })))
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
                    .text_size(px(19.)).font_weight(FontWeight::SEMIBOLD).flex().items_center().justify_center()
                    .child(name.chars().next().unwrap_or('?').to_string()).into_any_element()
            }
        };
        div().w(relative(1./self.cols as f32)).h_full().p_1()
            .child(div().id(("app",id)).occlude().relative().size_full().flex().flex_col().items_center().justify_center()
                .rounded(px(18.)).border_1().border_color(if selected {colors.accent} else {rgba(0)})
                .bg(if selected {colors.tint} else {Rgba { a: hover, ..colors.hover }})
                .when(item.enabled || self.managing, |s| s.cursor_pointer())
                .child(div().size(px(layout.icon_size as f32 + 7.)).flex_none().flex().items_center().justify_center()
                    .child(picture))
                .when(layout.labels, |s| s.child(div().w_full().px_2().text_center().truncate().text_size(px(13.)).child(name)))
                .when(layout.labels && (!self.query.trim().is_empty() || (!item.enabled && layout.density != 0)), |s| s.child(div().text_size(px(11.))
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

    fn grid(&self, colors: Palette, layout:GridLayout, cx: &mut Context<Self>) -> AnyElement {
        if self.rows.is_empty() {
            let blank = self.query.is_empty();
            return div().flex_1().flex().flex_col().gap_3().items_center().justify_center()
                .px_5().text_center().text_color(colors.soft).child(symbol(if blank {"\u{e8b7}"} else {"\u{e721}"},28.))
                .child(self.load_error.clone().unwrap_or_else(|| {
                    if !blank { "没有匹配的项目，按 Esc 返回".into() }
                    else if !self.editable() { "这个工作区没有可显示的项目".into() }
                    else if self.group.is_none() { "拖入应用、文件或文件夹，自动加入「常用」".into() }
                    else { "拖入应用、文件或文件夹，添加到当前分组".into() }
                }))
                .when(blank && self.editable(), |el| el.child(action("empty-add", "＋ 添加项目", colors).bg(colors.tint)
                    .on_click(cx.listener(|this,_,win,cx| this.open_editor(Form::AddItem,win,cx)))))
                .into_any_element();
        }
        // Capture inside the list only. GPUI's default wheel handler must not
        // apply the same delta a second time during event bubbling.
        let view = cx.weak_entity();
        let wheel = canvas(|_,_,_| (), move |_,_,win,_| {
            win.on_mouse_event(move |ev: &ScrollWheelEvent,phase,_,cx| {
                if phase.capture() { let _ = view.update(cx, |this,cx| this.wheel(ev,cx)); }
            });
        }).absolute().size_full();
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
        div().relative().flex_1().min_h_0().overflow_hidden()
            .child(wheel).child(list)
            .when(!self.has_modal(),|el|el.child(div().absolute().right_0().top_0().h_full().w(px(12.))
                .occlude().child(Scrollbar::vertical(&self.scroll)))).into_any_element()
    }
}

impl Render for Launcher {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut layout = GridLayout::from(&self.prefs);
        if let Some((density,icon_size,labels)) = self.settings.as_ref().and_then(|s| s.preview_layout(cx)) {
            layout.density = density;
            layout.icon_size = icon_size;
            layout.labels = labels;
        }
        let cols = columns(window.viewport_size().width.into(), &layout);
        if cols != self.cols {
            self.cols = cols;
            if let Some(pos) = self.selected { self.scroll.scroll_to_item(pos/cols, ScrollStrategy::Top); }
        }
        self.update_motion(window);
        self.pool.begin_frame();
        let c = self.settings.as_ref().and_then(|s|s.preview_palette())
            .unwrap_or_else(||Palette::themed(self.dark, self.prefs.accent));
        let opacity = self.settings.as_ref().and_then(|s| s.preview_opacity(cx)).unwrap_or(self.prefs.opacity);
        let (base, sheet) = c.surfaces(self.glass_active, opacity);
        let hint = if self.managing { "".into() } else if self.hotkey.is_some() {
            match self.prefs.hotkey.split_once(',') {
                Some((key,_)) => format!("双击 {key}  唤起"),
                None => format!("{}  唤起", self.prefs.hotkey),
            }
        } else if self.can_configure() && !self.prefs.hotkey.is_empty() { "热键未注册".into() }
          else { "Esc  收起".into() };
        let title = if !self.query.trim().is_empty() { "搜索结果" } else {
            self.group.map_or("全部项目", |i| self.data.groups[i].as_str())
        };
        let status = if !self.prefs.labels && self.hovered.is_some() && !self.saving {
                self.hovered.and_then(|i| self.data.items.get(i)).map(|item| item.name.clone()).unwrap_or_default()
            }
            else if !self.message.is_empty() { self.message.clone() }
            else if self.managing { "单击多选 · Shift 连选 · 双击编辑 · 拖至分组移动".into() }
            else if self.has_saved() { "Rust 工作区".into() }
            else { self.data.notice.clone() };
        div().relative().size_full().flex().overflow_hidden().bg(base).text_color(c.ink).font_family("Microsoft YaHei UI").text_size(px(14.))
            .capture_action(cx.listener(|this, _: &input::MoveUp, win, cx| this.navigate(-1,win,cx)))
            .capture_action(cx.listener(|this, _: &input::MoveDown, win, cx| this.navigate(1,win,cx)))
            .capture_action(cx.listener(|this, _: &input::Escape, win, cx| {
                if this.settings.is_some() { return; }
                if this.ocr_result.is_some() { cx.stop_propagation(); this.close_ocr(win,cx); return; }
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
            .child(self.rail(c,cx))
            .child(div().flex_1().min_w_0().h_full().flex().flex_col().opacity(if self.glass_active { 1. } else {0.67 + 0.33 * self.reveal.value()})
                .child(self.header(c,cx))
                .child(div().id("workspace").flex_1().min_h_0().mr_4().px(px(GUTTER-8.)).pb_2().flex().flex_col()
                    .when_some(sheet, |s, fill| s.bg(fill)).overflow_hidden().rounded(px(22.))
                    .when(!self.glass_active, |s| s.border_1().border_color(c.line))
                    .when(self.editable() && !self.saving && !self.has_modal() && self.query.is_empty(), |s| s
                        .drag_over::<ExternalPaths>(move |style,_,_,_| style.bg(c.tint).border_color(c.accent))
                        .on_drop(cx.listener(|this, files: &ExternalPaths, win, cx| {
                            this.add_paths(files.paths(), this.group, win, cx);
                        })))
                    .child(div().flex_none().flex().items_center().h(px(55.)).px_2().gap_1()
                        .child(div().id("title").h_full().flex_1().min_w_0().flex().items_center().gap_2()
                            .window_control_area(WindowControlArea::Drag)
                            .child(div().min_w_0().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).truncate().child(title.to_owned()))
                            .child(div().flex_none().text_size(px(12.)).text_color(c.soft).child(format!("{} 项",self.rows.len()))))
                        .when(!self.editable(), |s| s.child(div().text_size(px(12.)).text_color(c.soft).child("↑ ↓  选择     Enter  打开")))
                        .when(self.editable(), |s| s
                            .when_some(self.group.filter(|_| self.managing && self.query.is_empty()), |s,group| s
                                .child(action("rename-group","改名",c).on_click(cx.listener(move |this,_,win,cx|
                                    this.open_editor(Form::RenameGroup(group),win,cx))))
                                .when(self.counts[group] == 0, |s| s.child(action("remove-group","删除空组",c)
                                    .on_click(cx.listener(move |this,_,win,cx| this.open_editor(Form::RemoveGroup(group),win,cx))))))
                            .when(!self.managing && self.query.is_empty(), |s| s.child(action("add-item","＋ 添加",c)
                                .on_click(cx.listener(|this,_,win,cx| this.open_editor(Form::AddItem,win,cx)))))
                            .child(action("manage",if self.managing {"完成"} else {"整理"},c).bg(c.tint)
                                .on_click(cx.listener(|this,_,win,cx| this.toggle_manage(win,cx))))))
                    .child(self.grid(c,layout,cx))
                    .when(self.managing, |s| s.child(self.organize_bar(c,cx))))
                .child(div().flex().items_center().h(px(43.)).flex_none().pl_2().pr_6().gap_3().text_size(px(12.)).text_color(c.soft)
                    .child(div().flex_1().min_w_0().truncate().child(status))
                    .when(self.undo.is_some(), |s| s.child(action("undo", "撤销上一步", c)
                        .on_click(cx.listener(|this,_,win,cx| this.undo_last(win,cx)))))
                    .child(hint)))
            .when(self.has_modal(), |s| s.child(div().absolute().top_0().left_0().size_full().opacity(0.5 + 0.5*self.overlay.value())
                .child(if self.editor.is_some() { self.editor_overlay(cx) }
                    else if self.settings.is_some() { self.settings_overlay(cx) }
                    else if self.ocr_result.is_some() { self.ocr_overlay(cx) }
                    else { self.organize_overlay(c,cx) })))
    }
}

#[cfg(test)]
mod tests {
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
        for (width,count) in [(0.,1),(640.,4),(880.,6),(1070.,8)] {
            assert_eq!(super::columns(width, &super::GridLayout::from(&super::Prefs::default())), count);
        }
    }

    #[test]
    fn layout_reserves_room_for_the_largest_icon_and_search_caption() {
        for density in 0..=2 {
            for icon_size in 32..=64 {
                let mut p = super::GridLayout { density, icon_size, labels:true };
                assert!(super::row_height(&p,true) >= icon_size as f32 + 54.);
                assert!(420. / super::columns(640.,&p) as f32 >= icon_size as f32 + 20.);
                let labeled = super::row_height(&p,false);
                p.labels = false;
                assert!(super::row_height(&p,false) < labeled);
            }
        }
    }
}
