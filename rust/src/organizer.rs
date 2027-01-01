use crate::{editor::{Form, keyboard::{ButtonPress, DestinationPicker, Highlight, command_focus, cycle_focus, destination_name}}, launcher::Launcher, panel::Palette, ui::{command, glyph, surfaces::{modal_scope, modal_surface}, CommandState, Tone, CHECK}};
use flickd_preview::workspace::Edit;
use gpui::{prelude::*, *};
use gpui_component::{Sizable, input};
use std::{collections::HashSet, rc::Rc};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dialog {
    Move,
    Remove,
}

enum BatchDialog {
    Move(DestinationPicker),
    Remove { cancel: FocusHandle, confirm: FocusHandle },
}

#[derive(Default)]
pub struct Selection {
    // Only the range anchor is a row position. Edits always take workspace IDs.
    anchor: Option<usize>,
    ids: HashSet<usize>,
    dialog: Option<BatchDialog>,
    press: ButtonPress,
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
            .child(div().max_w(rems(12.)).truncate().px_3().py_2().rounded_md()
                .bg(c.accent).text_color(c.sheet).text_sm().child(self.label.clone()))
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

    pub(crate) fn smoke_batch_focus(&self, win: &Window) -> Option<(Option<usize>, bool)> {
        assert!(self.smoke);
        let BatchDialog::Move(picker) = self.selection.dialog.as_ref()? else { return None; };
        Some((picker.row(), picker.list_focused(win)))
    }

    fn can_organize(&self) -> bool {
        self.managing && self.editable() && !self.saving && !self.has_modal()
    }

    fn organizer_key_reserved(&self, shortcut: &str) -> bool {
        // Do not shadow this application's configurable global shortcuts. If
        // another application/IME consumes the chord, GPUI never receives it.
        [Some(self.prefs.hotkey.as_str()), self.prefs.capture_binding()].into_iter().flatten()
            .any(|binding| binding.eq_ignore_ascii_case(shortcut))
    }

    pub(crate) fn organizer_key(&mut self, ev: &KeyDownEvent, win: &mut Window, cx: &mut Context<Self>) {
        let modifiers = ev.keystroke.modifiers;
        let select = ev.keystroke.key.eq_ignore_ascii_case("s") && modifiers.number_of_modifiers() == 2
            && modifiers.control && modifiers.shift;
        let move_selected = ev.keystroke.key.eq_ignore_ascii_case("m") && modifiers.number_of_modifiers() == 1
            && modifiers.alt;
        if !select && !move_selected { return; }
        if !self.can_organize() || self.launch_busy() || cx.has_active_drag() || !self.query.trim().is_empty()
            || !self.input.focus_handle(cx).is_focused(win) || self.composing(win, cx)
            || self.organizer_key_reserved(if select { "Ctrl+Shift+S" } else { "Alt+M" }) { return; }
        cx.stop_propagation();
        if ev.is_held { return; }
        if select {
            let Some(pos) = self.selected else { return; };
            self.selection.toggle(&self.rows, pos, false);
            self.message.clear();
            cx.notify();
        } else {
            self.ask_batch(Dialog::Move, win, cx);
        }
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
            .child(div().absolute().top_2().right_2().size_4().rounded_full()
                .border_1().border_color(if checked { c.accent } else { c.soft }).bg(c.field)
                .when(checked, |mark| mark.flex().items_center().justify_center()
                    .bg(c.accent).text_color(c.sheet).child(glyph(CHECK, 12.))));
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
        if group >= self.data.groups.len() { return; }
        ids.retain(|&id| self.data.items.get(id).is_some_and(|item| item.group != group));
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
        let button = |id: &'static str, label: &'static str, enabled: bool, tone| {
            command(id, label, tone, c, cx).small().compact().inactive(!enabled)
        };
        div().flex_none().mx_3().h_11().flex().items_center().gap_1()
            .border_t_1().border_color(c.line).text_xs()
            .child(div().pl_1().flex_1().min_w_0().truncate().text_color(c.soft)
                .child(format!("已选 {count} 项")))
            .child(button("select-all", "全选", all, Tone::Ghost).when(all, |el| el
                .on_click(cx.listener(|this, _, _, cx| {
                    if !this.can_organize() { return; }
                    this.selection.ids.extend(&this.rows);
                    this.selection.anchor = Some(0);
                    cx.notify();
                }))))
            .child(button("clear-selection", "清空", clear, Tone::Ghost).when(clear, |el| el
                .on_click(cx.listener(|this, _, _, cx| {
                    if !this.can_organize() { return; }
                    this.selection = Selection::default();
                    this.selected = None;
                    cx.notify();
                }))))
            .child(button("edit-selected", "编辑…", edit, Tone::Ghost).when(edit, |el| el
                .on_click(cx.listener(|this, _, win, cx| {
                    if !this.can_organize() || this.selection.ids.len() != 1 { return; }
                    if let Some(&id) = this.selection.ids.iter().next() {
                        this.open_editor(Form::EditItem(id), win, cx);
                    }
                }))))
            .child(button("move-selected", "移至…", transfer, Tone::Ghost).when(transfer, |el| el
                .on_click(cx.listener(|this, _, win, cx| this.ask_batch(Dialog::Move, win, cx)))))
            .child(button("remove-selected", "移除…", clear, Tone::QuietDanger).when(clear, |el| el
                .on_click(cx.listener(|this, _, win, cx| this.ask_batch(Dialog::Remove, win, cx)))))
            .when(active && self.manual_order() && self.rows.len() > 1, |el| {
                let end = div().id("drop-at-end").flex_none().rounded_md().py_1().px_2()
                    .bg(c.hover).text_color(c.soft).child("拖至末尾");
                el.child(self.reorder_target(end, None, c, cx))
            }).into_any_element()
    }

    fn ask_batch(&mut self, dialog: Dialog, win: &mut Window, cx: &mut Context<Self>) {
        if !self.can_organize() || self.selection.ids.is_empty() { return; }
        self.selection.press.clear();
        self.selection.dialog = Some(match dialog {
            Dialog::Move if self.data.groups.len() > 1 => {
                let mut groups = self.selection.ids.iter().map(|&id| self.data.items[id].group);
                let common = groups.next().filter(|&first| groups.all(|group| group == first));
                let picker = DestinationPicker::new(self.data.groups.len(), None, common, cx);
                picker.focus_initial(win);
                BatchDialog::Move(picker)
            }
            Dialog::Move => return,
            Dialog::Remove => {
                let cancel = cx.focus_handle();
                cancel.focus(win);
                BatchDialog::Remove { cancel, confirm: cx.focus_handle() }
            }
        });
        cx.notify();
    }

    pub fn organizer_modal(&self) -> bool {
        self.selection.dialog.is_some()
    }

    pub fn dismiss_organizer(&mut self, cx: &mut Context<Self>) {
        self.selection.dialog = None;
        self.selection.press.clear();
        cx.notify();
    }

    fn cancel_batch(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.saving || !self.organizer_modal() { return; }
        self.dismiss_organizer(cx);
        self.focus(win, cx);
    }

    fn move_batch_to(&mut self, group: usize, win: &mut Window, cx: &mut Context<Self>) {
        if self.saving || !self.editable() { return; }
        let Some(BatchDialog::Move(picker)) = &self.selection.dialog else { return; };
        if !picker.enabled(group) || group >= self.data.groups.len() { return; }
        let ids = self.selection.ordered(&self.rows);
        self.cancel_batch(win, cx);
        if self.can_organize() { self.move_to_group(ids, group, win, cx); }
    }

    fn confirm_batch_remove(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.saving || !self.editable() || !matches!(self.selection.dialog, Some(BatchDialog::Remove { .. })) { return; }
        let ids = self.selection.ordered(&self.rows);
        self.cancel_batch(win, cx);
        if self.can_organize() && !ids.is_empty() { self.save_edit(Edit::BatchRemove(ids), win, cx); }
    }

    fn batch_tab(&mut self, reverse: bool, win: &mut Window, _cx: &Context<Self>) {
        self.selection.press.clear();
        if self.saving { return; }
        match &self.selection.dialog {
            Some(BatchDialog::Move(picker)) if self.editable() => picker.tab(win),
            Some(BatchDialog::Remove { cancel, confirm }) if self.editable() => {
                let stops = [((), cancel.clone()), ((), confirm.clone())];
                if let Some((_, handle)) = cycle_focus(&stops, reverse, win) { handle.focus(win); }
            }
            _ => {}
        }
    }

    fn batch_highlight(&mut self, to: Highlight, win: &Window, cx: &mut Context<Self>) {
        if !self.saving && self.editable() && let Some(BatchDialog::Move(picker)) = &mut self.selection.dialog
            && picker.move_highlight(to, win) {
            self.selection.press.clear();
            cx.notify();
        } else {
            cx.propagate();
        }
    }

    fn batch_key_down(&mut self, ev: &KeyDownEvent, win: &mut Window, cx: &mut Context<Self>) {
        let focus = match &self.selection.dialog {
            Some(BatchDialog::Move(picker)) => picker.focused_control(win),
            Some(BatchDialog::Remove { cancel, .. }) if cancel.is_focused(win) => Some(cancel.clone()),
            Some(BatchDialog::Remove { confirm, .. }) if self.editable() && confirm.is_focused(win) => Some(confirm.clone()),
            _ => None,
        };
        if self.selection.press.press(ev, focus) { cx.stop_propagation(); }
    }

    pub(crate) fn batch_key_up(&mut self, ev: &KeyUpEvent, win: &mut Window, cx: &mut Context<Self>) {
        if !self.selection.press.release(ev, win) || self.saving { return; }
        match &self.selection.dialog {
            Some(BatchDialog::Move(picker)) if picker.back_focused(win) => self.cancel_batch(win, cx),
            Some(BatchDialog::Move(picker)) if picker.list_focused(win) => {
                if let Some(row) = picker.row() { self.move_batch_to(row, win, cx); }
            }
            Some(BatchDialog::Remove { cancel, .. }) if cancel.is_focused(win) => self.cancel_batch(win, cx),
            Some(BatchDialog::Remove { confirm, .. }) if confirm.is_focused(win) => self.confirm_batch_remove(win, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    pub fn organize_overlay(&self, c: Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(dialog) = &self.selection.dialog else { return div().into_any_element() };
        let count = self.selection.ids.len();
        let removing = matches!(dialog, BatchDialog::Remove { .. });
        let title = if removing { format!("移除 {count} 个项目？") } else { format!("将 {count} 个项目移至…") };
        let cancel = command("batch-cancel", "取消", Tone::Outline, c, cx).min_w_20()
            .on_click(cx.listener(|this, _, win, cx| this.cancel_batch(win, cx)));
        let card = modal_surface(c).w(rems(23.)).max_w_full().max_h_full().p_6().flex().flex_col().gap_4().text_sm()
            .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).text_lg().child(title));
        let card = match dialog {
            BatchDialog::Remove { cancel: focus, confirm } => {
                let enabled = !self.saving && self.editable();
                let confirm_button = command("batch-confirm", "移除", Tone::Danger, c, cx).min_w_20().inactive(!enabled)
                    .on_click(cx.listener(|this, _, win, cx| this.confirm_batch_remove(win, cx)));
                card.child(div().text_color(c.soft).child("只从工作区移除，不会删除原文件。"))
                    .child(div().flex_none().flex().justify_end().gap_2()
                        .child(command_focus(focus, true, cancel, c))
                        .child(command_focus(confirm, enabled, confirm_button, c)))
            }
            BatchDialog::Move(picker) => {
                let list = picker.list("batch-destinations", c)
                    .children(self.data.groups.iter().enumerate().map(|(group, title)| {
                        let enabled = picker.enabled(group);
                        picker.row_style(group, c).child(destination_name(title.clone()))
                            .when(!enabled, |el| el.bg(c.tint).text_color(c.accent).child(div().flex_none().text_xs().child("当前分组")))
                            .when(enabled, |el| el.on_mouse_down(MouseButton::Left, |_, win, _| win.prevent_default())
                                .on_click(cx.listener(move |this, _, win, cx| this.move_batch_to(group, win, cx))))
                    }));
                card.child(list).child(div().flex_none().flex().justify_end().child(picker.back_button(cancel, c)))
            }
        };
        modal_scope().p_2()
            .key_context("Input").flex().items_center().justify_center()
            .on_action(cx.listener(|this, _: &input::IndentInline, win, cx| this.batch_tab(false, win, cx)))
            .on_action(cx.listener(|this, _: &input::OutdentInline, win, cx| this.batch_tab(true, win, cx)))
            .on_action(cx.listener(|this, _: &input::MoveUp, win, cx| this.batch_highlight(Highlight::Previous, win, cx)))
            .on_action(cx.listener(|this, _: &input::MoveDown, win, cx| this.batch_highlight(Highlight::Next, win, cx)))
            .on_action(cx.listener(|this, _: &input::MoveHome, win, cx| this.batch_highlight(Highlight::First, win, cx)))
            .on_action(cx.listener(|this, _: &input::MoveEnd, win, cx| this.batch_highlight(Highlight::Last, win, cx)))
            .on_key_down(cx.listener(Self::batch_key_down))
            .on_key_up(cx.listener(Self::batch_key_up))
            .child(card).into_any_element()
    }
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
