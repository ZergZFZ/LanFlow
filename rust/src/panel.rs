use crate::launcher::Launcher;
use flickd_preview::motion::Motion;
use gpui::{prelude::*, *};
use gpui_component::{Theme, ThemeMode, input::{self, Input}, scroll::Scrollbar};

const RAIL: f32 = 182.;
const GUTTER: f32 = 19.;
const ROW: f32 = 107.;

#[derive(Clone, Copy)]
struct Palette {
    base: Rgba, sheet: Rgba, field: Rgba, ink: Rgba, soft: Rgba,
    accent: Rgba, tint: Rgba, hover: Rgba, line: Rgba,
}

impl Palette {
    fn new(dark: bool) -> Self {
        let [base, sheet, field, ink, soft, accent, tint, hover, line] = if dark {
            [0x151822, 0x1d212e, 0x262b3b, 0xf4f5fc, 0xabb2c8, 0xafbfff,
             0x303c60, 0x292f41, 0x343a4c]
        } else {
            [0xeff2f9, 0xffffff, 0xffffff, 0x1e263a, 0x596984, 0x4059bc,
             0xdfe8ff, 0xeff3fb, 0xdce3ef]
        }.map(rgb);
        Self { base, sheet, field, ink, soft, accent, tint, hover, line }
    }
}

fn symbol(glyph: &'static str, size: f32) -> Div {
    div().font_family("Segoe MDL2 Assets").text_size(px(size)).line_height(px(size + 2.)).child(glyph)
}

fn columns(width: f32) -> usize {
    (((width - RAIL - 2. * GUTTER) / 105.).floor() as usize).clamp(1, 16)
}

impl Launcher {
    fn rail(&self, colors: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let nav = (0..=self.data.groups.len()).map(|index| {
            let group = index.checked_sub(1);
            let active = self.query.trim().is_empty() && group == self.group;
            let count = group.map_or(self.data.items.len(), |i| self.counts[i]);
            let title = group.map_or_else(|| "全部项目".into(), |i| self.data.groups[i].clone());
            div().id(("group", index)).flex().items_center().gap_2().px_3().h(px(42.)).rounded(px(12.))
                .cursor_pointer().text_size(px(13.)).text_color(if active {colors.accent} else {colors.ink})
                .when(active, |el| el.bg(colors.tint).font_weight(FontWeight::SEMIBOLD))
                .when(!active, |el| el.hover(move |s| s.bg(colors.hover)))
                .child(symbol(if index == 0 {"\u{e80a}"} else if active {"\u{e838}"} else {"\u{e8b7}"}, 15.))
                .child(div().flex_1().min_w_0().truncate().child(title))
                .child(div().text_size(px(11.)).text_color(colors.soft).child(count.to_string()))
                .on_click(cx.listener(move |this, _, win, cx| this.select_group(group, win, cx)))
        });
        div().w(px(RAIL)).h_full().flex_none().flex().flex_col().px_3().pb_3()
            .child(div().id("brand").h(px(82.)).flex_none().flex().items_center().px_3().gap_3()
                .window_control_area(WindowControlArea::Drag)
                .child(img(self.logo.clone()).size(px(36.)))
                .child(div().font_family("Segoe UI").font_weight(FontWeight::BOLD).text_size(px(21.)).child("FlickD")))
            .child(div().px_3().pb_2().text_size(px(12.)).text_color(colors.soft).child("我的工作区"))
            .child(div().id("rail").flex_1().min_h_0().overflow_y_scroll().children(nav))
            .child(div().pt_3().px_2().flex().items_center().gap_2().text_color(colors.soft).text_size(px(12.))
                .child(symbol("\u{e72e}",13.)).child("3.0  ·  只读预览"))
    }

    fn header(&self, colors: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let tool = |id: &'static str, glyph: &'static str| div().id(id).flex().items_center().justify_center()
            .cursor_pointer().rounded(px(10.)).size(px(34.)).text_color(colors.soft)
            .hover(move |s| s.bg(colors.tint).text_color(colors.ink)).child(symbol(glyph,15.));
        div().flex().items_center().gap_2().h(px(80.)).flex_none().pr_4()
            .child(div().flex_1().min_w_0().flex().items_center().gap_2().h(px(46.)).px_4()
                .bg(colors.field).border_1().border_color(colors.line).rounded(px(16.))
                .child(symbol("\u{e721}",17.).text_color(colors.accent))
                .child(div().flex_1().min_w_0().child(Input::new(&self.input).appearance(false).bordered(false)))
                .when(!self.query.is_empty(), |el| el.child(tool("clear", "\u{e894}")
                    .on_click(cx.listener(|this,_,win,cx| this.select_group(this.group,win,cx))))))
            .child(div().id("drag").h_full().w(px(22.)).window_control_area(WindowControlArea::Drag))
            .child(tool("theme", if self.dark {"\u{e706}"} else {"\u{e708}"}).on_click(cx.listener(|this,_,win,cx| {
                this.dark = !this.dark;
                Theme::change(if this.dark {ThemeMode::Dark} else {ThemeMode::Light}, Some(win),cx);
                this.focus(win,cx);
                cx.notify();
            })))
            .child(tool("minimize", "\u{e921}").on_click(|_,win,_| win.minimize_window()))
            .child(tool("quit", "\u{e8bb}").on_click(|_,_,cx| cx.quit()))
    }

    fn tile(&mut self, pos: usize, colors: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = self.rows[pos];
        let icon = self.icon(id);
        let item = &self.data.items[id];
        let selected = self.selected == Some(pos);
        let hover = self.heat.get(&id).map_or(0., Motion::value);
        let side = 46. + 3. * hover;
        let name = item.name.clone();
        let picture = match icon {
            Some(image) => img(image).size(px(side)).object_fit(ObjectFit::Contain).into_any_element(),
            None => {
                let tone = [0x5675d8,0x398879,0xb57342,0x6862c8,0xb95c78,0x407d9e][id%6];
                div().size(px(side-3.)).rounded(px(13.)).bg(rgb(tone)).text_color(rgb(0xffffff))
                    .text_size(px(19.)).font_weight(FontWeight::SEMIBOLD).flex().items_center().justify_center()
                    .child(name.chars().next().unwrap_or('?').to_string()).into_any_element()
            }
        };
        div().w(relative(1./self.cols as f32)).h_full().p_1()
            .child(div().id(("app",id)).size_full().flex().flex_col().items_center().justify_center()
                .rounded(px(18.)).border_1().border_color(if selected {colors.accent} else {colors.sheet})
                .bg(if selected {colors.tint} else {Rgba { a: hover, ..colors.hover }})
                .when(item.enabled, |s| s.cursor_pointer())
                .child(div().h(px(55.)).flex().items_center().justify_center().child(picture))
                .child(div().w_full().px_2().text_center().truncate().text_size(px(13.)).child(name))
                .when(!item.enabled || !self.query.trim().is_empty(), |s| s.child(div().text_size(px(11.))
                    .w_full().px_1().text_center().truncate().text_color(colors.soft)
                    .child(if item.enabled {self.data.groups[item.group].clone()} else if item.path.is_empty() {"示例".into()} else {"不可用".into()})))
                .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                    if *over {
                        this.hovered = Some(id);
                        this.heat.entry(id).or_insert(Motion::new(0.));
                    } else if this.hovered == Some(id) { this.hovered = None; }
                    cx.notify();
                }))
                .on_click(cx.listener(move |this, _, win, cx| {
                    if this.rows.get(pos) == Some(&id) { this.launch(pos,win,cx); }
                })))
    }

    fn grid(&self, colors: Palette, cx: &mut Context<Self>) -> AnyElement {
        if self.rows.is_empty() {
            return div().flex_1().flex().flex_col().gap_3().items_center().justify_center()
                .text_color(colors.soft).child(symbol("\u{e721}",28.))
                .child(if self.query.is_empty() {"这个分组还是空的"} else {"没有匹配的项目，按 Esc 返回"}).into_any_element();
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
                    rows.push(div().w_full().flex().h(px(ROW))
                        .children((start..end).map(|pos| this.tile(pos,colors,cx))));
                }
                rows
            })).track_scroll(self.scroll.clone()).size_full();
        div().relative().flex_1().min_h_0().overflow_hidden()
            .child(wheel).child(list).child(Scrollbar::vertical(&self.scroll)).into_any_element()
    }
}

impl Render for Launcher {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cols = columns(window.viewport_size().width.into());
        if cols != self.cols {
            self.cols = cols;
            if let Some(pos) = self.selected { self.scroll.scroll_to_item(pos/cols, ScrollStrategy::Top); }
        }
        self.update_motion(window);
        self.pool.begin_frame();
        let c = Palette::new(self.dark);
        let title = if !self.query.trim().is_empty() { "搜索结果" } else {
            self.group.map_or("全部项目", |i| self.data.groups[i].as_str())
        };
        let status = if !self.message.is_empty() { &self.message } else { &self.data.notice };
        div().size_full().flex().bg(c.base).text_color(c.ink).font_family("Microsoft YaHei UI").text_size(px(14.))
            .capture_action(cx.listener(|this, _: &input::MoveUp, win, cx| this.navigate(-1,win,cx)))
            .capture_action(cx.listener(|this, _: &input::MoveDown, win, cx| this.navigate(1,win,cx)))
            .capture_action(cx.listener(|this, _: &input::Escape, win, cx| {
                if this.composing(win,cx) { return; }
                cx.stop_propagation();
                if !this.query.is_empty() { this.select_group(this.group,win,cx); } else { win.minimize_window(); }
            }))
            .child(self.rail(c,cx))
            .child(div().flex_1().min_w_0().h_full().flex().flex_col()
                .child(self.header(c,cx))
                .child(div().flex_1().min_h_0().mr_4().px(px(GUTTER-8.)).pb_2().flex().flex_col()
                    .bg(c.sheet).rounded(px(22.)).border_1().border_color(c.line)
                    .child(div().id("title").flex_none().flex().items_center().h(px(55.)).px_3().gap_3()
                        .window_control_area(WindowControlArea::Drag)
                        .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).truncate().child(title.to_owned()))
                        .child(div().text_size(px(12.)).text_color(c.soft).child(format!("{} 项",self.rows.len())))
                        .child(div().flex_1())
                        .child(div().text_size(px(12.)).text_color(c.soft).child("↑ ↓  选择     Enter  打开")))
                    .child(self.grid(c,cx)))
                .child(div().flex().items_center().h(px(43.)).flex_none().pl_2().pr_6().gap_3().text_size(px(12.)).text_color(c.soft)
                    .child(div().flex_1().truncate().child(status.clone()))
                    .child(if self.hotkey.is_some() {"Ctrl + Alt + F10  唤起"} else {"Esc  收起"})))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn grid_adapts_without_zero_columns() {
        for (width,count) in [(0.,1),(640.,4),(880.,6),(1070.,8)] {
            assert_eq!(super::columns(width), count);
        }
    }
}
