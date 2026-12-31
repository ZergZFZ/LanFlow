use crate::{editor::Form, launcher::Launcher, panel::Palette};
use flickd_preview::workspace::Edit;
use gpui::{prelude::*, *};
use std::{collections::HashSet, rc::Rc};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dialog {
    Move,
    Remove,
}

#[derive(Default)]
pub struct Selection {
    // Only the range anchor is a row position. Edits always take workspace IDs.
    anchor: Option<usize>,
    ids: HashSet<usize>,
    dialog: Option<(Dialog, FocusHandle)>,
    // Replacing Selection on a filter or snapshot change invalidates live drags,
    // even if a different item has since inherited the same numeric ID.
    scope: Rc<()>,
}

impl Selection {
    fn toggle(&mut self, rows: &[usize], pos: usize, shift: bool) {
        let Some(&id) = rows.get(pos) else { return };
        if shift && let Some(start) = self.anchor.filter(|&i| i < rows.len()) {
            self.ids.extend(&rows[start.min(pos)..=start.max(pos)]);
            return;
        }
        if !self.ids.insert(id) {
            self.ids.remove(&id);
        }
        self.anchor = (!self.ids.is_empty()).then_some(pos);
    }

    fn ordered(&self, rows: &[usize]) -> Vec<usize> {
        rows.iter().copied().filter(|id| self.ids.contains(id)).collect()
    }

    fn dragged(&self, drag: &ItemDrag, rows: &[usize]) -> Vec<usize> {
        if !Rc::ptr_eq(&self.scope, &drag.scope) {
            Vec::new()
        } else if drag.checked {
            self.ordered(rows)
        } else {
            vec![drag.id]
        }
    }
}

struct ItemDrag {
    id: usize,
    checked: bool,
    scope: Rc<()>,
}

struct GroupDrag {
    from: usize,
    scope: Rc<()>,
}

struct Preview {
    label: String,
    offset: Point<Pixels>,
    colors: Palette,
}

impl Render for Preview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        // GPUI positions the drag view at pointer - offset. Keep the insertion
        // mark visible under the pointer, regardless of where the drag began.
        div().pl(self.offset.x + px(12.)).pt(self.offset.y + px(12.))
            .child(div().max_w(px(190.)).truncate().px_3().py_2().rounded(px(10.))
                .bg(c.accent).text_color(c.sheet).text_size(px(13.)).child(self.label.clone()))
    }
}

impl Launcher {
    pub(crate) fn smoke_select_range(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        assert!(self.smoke && self.can_organize());
        self.selection.toggle(&self.rows,0,false);
        self.selection.toggle(&self.rows,1,true);
        assert_eq!(self.selection.ordered(&self.rows),self.rows);
        self.ask_batch(Dialog::Remove,win,cx);
    }

    fn can_organize(&self) -> bool {
        self.managing && self.editable() && !self.saving && !self.has_modal()
    }

    fn manual_order(&self) -> bool {
        self.query.trim().is_empty() && self.group.is_some_and(|g| self.data.can_reorder(g))
    }

    fn reorder_target(&self, target: Stateful<Div>, before: Option<usize>, c: Palette,
                      cx: &mut Context<Self>) -> Stateful<Div> {
        let selected = before.is_some_and(|id| self.selection.ids.contains(&id));
        let scope = self.selection.scope.clone();
        target.drag_over::<ItemDrag>(move |style, drag, _, _| {
            if !Rc::ptr_eq(&scope, &drag.scope) || before == Some(drag.id) || (selected && drag.checked) {
                return style;
            }
            if before.is_some() {
                style.rounded_l_none().border_l_2().border_color(c.accent).bg(c.tint)
            } else {
                style.bg(c.accent).text_color(c.sheet)
            }
        }).on_drop(cx.listener(move |this, drag: &ItemDrag, win, cx| {
            if !this.can_organize() || !this.manual_order() { return; }
            let ids = this.selection.dragged(drag, &this.rows);
            if ids.is_empty() || before.is_some_and(|id| ids.contains(&id)) { return; }
            this.save_edit(Edit::Reorder { ids, before }, win, cx);
        }))
    }

    pub fn organize_tile(&self, tile: Stateful<Div>, pos: usize, id: usize, c: Palette,
                         cx: &mut Context<Self>) -> Stateful<Div> {
        let checked = self.selection.ids.contains(&id);
        let tile = tile
            .when(checked, |el| el.bg(c.tint).border_color(c.accent))
            .when(!checked && self.selected == Some(pos), |el| el.border_color(c.accent))
            .child(div().absolute().top(px(6.)).right(px(6.)).size(px(17.)).rounded_full()
                .border_1().border_color(if checked { c.accent } else { c.line }).bg(c.field)
                .when(checked, |mark| mark.flex().items_center().justify_center()
                    .bg(c.accent).text_color(c.sheet).font_family("Segoe MDL2 Assets")
                    .text_size(px(10.)).child("\u{e73e}")));
        if !self.can_organize() { return tile; }

        let count = if checked { self.selection.ids.len() } else { 1 };
        let drag = ItemDrag { id, checked, scope: self.selection.scope.clone() };
        // Bind both handlers to the same stateful element. Crossing GPUI's drag
        // threshold consumes its pending click; mouse-down must not toggle first.
        let tile = tile.on_drag(drag, move |_, offset, _, cx| {
            cx.new(|_| Preview { label: format!("移动 {count} 项"), offset, colors: c })
        }).on_click(cx.listener(move |this, ev: &ClickEvent, win, cx| {
            cx.stop_propagation();
            if !this.can_organize() || this.rows.get(pos) != Some(&id) || !ev.standard_click() { return; }
            if ev.click_count() == 2 && !ev.modifiers().shift {
                this.open_editor(Form::EditItem(id), win, cx);
                return;
            }
            this.selection.toggle(&this.rows, pos, ev.modifiers().shift);
            this.selected = Some(pos);
            this.message.clear();
            this.focus(win, cx);
            cx.notify();
        }));
        if self.manual_order() { self.reorder_target(tile, Some(id), c, cx) } else { tile }
    }

    pub fn organize_group(&self, row: Stateful<Div>, group: usize, c: Palette,
                          cx: &mut Context<Self>) -> Stateful<Div> {
        if !self.can_organize() || self.data.groups.len() < 2 { return row; }
        let drag = GroupDrag { from: group, scope: self.selection.scope.clone() };
        let label = self.data.groups[group].clone();
        row.cursor_grab()
            .on_drag(drag, move |_, offset, _, cx| {
                cx.new(|_| Preview { label: label.clone(), offset, colors: c })
            })
            .drag_over::<GroupDrag>(move |style, drag, _, _| {
                if group == drag.from { return style; }
                // `to` is the final index: moving down inserts below the target.
                let style = style.bg(c.tint).border_color(c.accent);
                if group > drag.from { style.border_b_2() } else { style.border_t_2() }
            })
            .on_drop(cx.listener(move |this, drag: &GroupDrag, win, cx| {
                if this.can_organize() && Rc::ptr_eq(&this.selection.scope, &drag.scope) && group != drag.from {
                    this.save_edit(Edit::ReorderGroup { from: drag.from, to: group }, win, cx);
                }
            }))
            .drag_over::<ItemDrag>(move |style, _, _, _| style.bg(c.tint).border_1().border_color(c.accent))
            .on_drop(cx.listener(move |this, drag: &ItemDrag, win, cx| {
                if !this.can_organize() { return; }
                let ids = this.selection.dragged(drag, &this.rows);
                this.move_to_group(ids, group, win, cx);
            }))
    }

    fn move_to_group(&mut self, mut ids: Vec<usize>, group: usize, win: &mut Window, cx: &mut Context<Self>) {
        ids.retain(|&id| self.data.items[id].group != group);
        if !ids.is_empty() {
            self.save_edit(Edit::BatchMove { ids, group }, win, cx);
        }
    }

    pub fn organize_bar(&self, c: Palette, cx: &mut Context<Self>) -> AnyElement {
        let count = self.selection.ids.len();
        let active = self.can_organize();
        let all = active && count < self.rows.len();
        let clear = active && count > 0;
        let edit = active && count == 1;
        let transfer = clear && self.data.groups.len() > 1;
        let danger = rgb(if self.dark { 0xffa5ad } else { 0xb33247 });
        div().flex_none().w_full().h(px(42.)).flex().items_center().gap(px(4.))
            .border_t_1().border_color(c.line).text_size(px(12.))
            .child(div().pl_1().flex_1().min_w_0().truncate().text_color(c.soft)
                .child(format!("已选 {count} 项")))
            .child(button("select-all", "全选", all, c).when(all, |el| el
                .on_click(cx.listener(|this, _, _, cx| {
                    if !this.can_organize() { return; }
                    this.selection.ids.extend(&this.rows);
                    this.selection.anchor = Some(0);
                    cx.notify();
                }))))
            .child(button("clear-selection", "清空", clear, c).when(clear, |el| el
                .on_click(cx.listener(|this, _, _, cx| {
                    if !this.can_organize() { return; }
                    this.selection = Selection::default();
                    this.selected = None;
                    cx.notify();
                }))))
            .child(button("edit-selected", "编辑", edit, c).when(edit, |el| el
                .on_click(cx.listener(|this, _, win, cx| {
                    if !this.can_organize() || this.selection.ids.len() != 1 { return; }
                    if let Some(&id) = this.selection.ids.iter().next() {
                        this.open_editor(Form::EditItem(id), win, cx);
                    }
                }))))
            .child(button("move-selected", "移至…", transfer, c).when(transfer, |el| el
                .on_click(cx.listener(|this, _, win, cx| this.ask_batch(Dialog::Move, win, cx)))))
            .child(button("remove-selected", "移除", clear, c).text_color(danger).when(clear, |el| el
                .on_click(cx.listener(|this, _, win, cx| this.ask_batch(Dialog::Remove, win, cx)))))
            .when(active && self.manual_order() && self.rows.len() > 1, |el| {
                let end = div().id("drop-at-end").flex_none().rounded(px(9.)).py_1().px_2()
                    .bg(c.hover).text_color(c.soft).child("拖至末尾");
                el.child(self.reorder_target(end, None, c, cx))
            }).into_any_element()
    }

    fn ask_batch(&mut self, dialog: Dialog, win: &mut Window, cx: &mut Context<Self>) {
        if !self.can_organize() || self.selection.ids.is_empty() { return; }
        let focus = cx.focus_handle();
        focus.focus(win);
        self.selection.dialog = Some((dialog, focus));
        cx.notify();
    }

    pub fn organizer_modal(&self) -> bool {
        self.selection.dialog.is_some()
    }

    pub fn dismiss_organizer(&mut self, cx: &mut Context<Self>) {
        self.selection.dialog = None;
        cx.notify();
    }

    pub fn organize_overlay(&self, c: Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some((kind, focus)) = &self.selection.dialog else { return div().into_any_element() };
        let count = self.selection.ids.len();
        let removing = *kind == Dialog::Remove;
        let title = if removing { format!("移除 {count} 个项目？") } else { format!("将 {count} 个项目移至…") };
        let cancel = button("batch-cancel", "取消", true, c)
            .on_click(cx.listener(|this, _, win, cx| {
                this.dismiss_organizer(cx);
                this.focus(win, cx);
            }));
        let mut card = div().w(px(350.)).p_5().flex().flex_col().gap_3().bg(c.sheet)
            .rounded(px(18.)).border_1().border_color(c.line).text_size(px(13.))
            .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(16.)).child(title));
        if removing {
            let danger = rgb(if self.dark { 0xffa5ad } else { 0xb33247 });
            card = card.child(div().text_color(c.soft).child("只从工作区移除，不会删除原文件。"))
                .child(div().flex().justify_end().gap_2().child(cancel)
                    .child(div().id("batch-confirm").h(px(30.)).px_3().flex().items_center().rounded(px(9.))
                        .cursor_pointer().bg(danger).text_color(c.sheet).child("确认移除")
                        .hover(|s| s.opacity(0.88))
                        .on_click(cx.listener(|this, _, win, cx| {
                            let ids = this.selection.ordered(&this.rows);
                            this.dismiss_organizer(cx);
                            this.focus(win, cx);
                            if this.can_organize() && !ids.is_empty() {
                                this.save_edit(Edit::BatchRemove(ids), win, cx);
                            }
                        }))));
        } else {
            let mut groups = self.selection.ids.iter().map(|&id| self.data.items[id].group);
            let common = groups.next().filter(|&first| groups.all(|g| g == first));
            let list = div().id("batch-destinations").overflow_y_scroll().max_h(px(220.))
                .children(self.data.groups.iter().enumerate().map(|(group, title)| {
                    let same = common == Some(group);
                    div().id(("batch-group", group)).h(px(36.)).flex().items_center().gap_2()
                        .px_3().rounded(px(9.)).child(div().min_w_0().flex_1().truncate().child(title.clone()))
                        .when(same, |el| el.text_color(c.soft).child("当前分组"))
                        .when(!same, |el| el.cursor_pointer().hover(move |s| s.bg(c.tint))
                            .on_click(cx.listener(move |this, _, win, cx| {
                                let ids = this.selection.ordered(&this.rows);
                                this.dismiss_organizer(cx);
                                this.focus(win, cx);
                                if this.can_organize() { this.move_to_group(ids, group, win, cx); }
                            })))
                }));
            card = card.child(list).child(div().flex().justify_end().child(cancel));
        }
        div().absolute().top_0().left_0().size_full().occlude().bg(rgba(0x090e205e))
            .track_focus(focus).key_context("Input").flex().items_center().justify_center()
            .child(card).into_any_element()
    }
}

fn button(id: &'static str, text: &'static str, enabled: bool, c: Palette) -> Stateful<Div> {
    div().id(id).flex_none().h(px(30.)).px(px(7.)).rounded(px(9.)).flex().items_center()
        .justify_center().text_color(c.accent).child(text)
        .when(enabled, |el| el.cursor_pointer().hover(move |s| s.bg(c.tint)))
        .when(!enabled, |el| el.opacity(0.42))
}

#[cfg(test)]
mod tests {
    use super::{Selection, ItemDrag};

    #[test]
    fn ranges_follow_filtered_order_and_keep_the_anchor() {
        let rows = [8, 2, 12, 1, 7];
        let mut sel = Selection::default();
        sel.toggle(&rows, 4, false);
        sel.toggle(&rows, 2, false);
        sel.toggle(&rows, 0, true);
        assert_eq!(sel.ordered(&rows), [8, 2, 12, 7]);
        assert_eq!(sel.anchor, Some(2));
        sel.toggle(&rows, 1, false);
        assert_eq!(sel.ordered(&rows), [8, 12, 7]);
    }

    #[test]
    fn drag_uses_checked_set_or_single_origin_and_expires_on_reset() {
        let rows = [5, 9, 3];
        let mut sel = Selection::default();
        sel.toggle(&rows, 2, false);
        sel.toggle(&rows, 0, false);
        let mut drag = ItemDrag { id: 3, checked: true, scope: sel.scope.clone() };
        assert_eq!(sel.dragged(&drag, &rows), [5, 3]);
        drag.id = 9;
        drag.checked = false;
        assert_eq!(sel.dragged(&drag, &rows), [9]);
        assert!(Selection::default().dragged(&drag, &rows).is_empty());
    }
}
