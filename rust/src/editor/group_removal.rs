use super::Editor;
use crate::{
    launcher::Launcher,
    panel::Palette,
    ui::{CommandState, Tone, check_slot, command, surfaces::{modal_scope, modal_surface}},
};
use flickd_preview::workspace::{Edit, GroupDisposition, Workspace};
use gpui::{prelude::*, *};
use gpui_component::{input::{self, Input, InputState}, scroll::Scrollbar, tooltip::Tooltip};
use std::{rc::Rc, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GroupRemovalChoice {
    Existing(usize),
    New,
    RemoveItems,
}

pub(super) struct GroupRemoval {
    snapshot: Arc<Workspace>,
    group: usize,
    count: usize,
    destinations: Rc<[usize]>,
    choice: Option<GroupRemovalChoice>,
    previous_target: Option<usize>,
    picker: Option<usize>, // Highlighted row; Enter commits it to the form, not to disk.
    picker_scroll: UniformListScrollHandle,
    options_scroll: ScrollHandle,
    focus: RemovalFocus,
    _name_changes: Subscription,
}

struct RemovalFocus {
    existing: FocusHandle,
    destination: FocusHandle,
    new: FocusHandle,
    remove_items: FocusHandle,
    cancel: FocusHandle,
    confirm: FocusHandle,
    picker_back: FocusHandle,
    picker_list: FocusHandle,
}

impl GroupRemoval {
    pub(super) fn new(
        snapshot: Arc<Workspace>, group: usize, name: &Entity<InputState>,
        win: &Window, cx: &mut Context<Launcher>,
    ) -> Self {
        let count = snapshot.items.iter().filter(|item| item.group == group).count();
        let destinations: Rc<[usize]> = if count == 0 {
            Rc::from([])
        } else {
            (0..snapshot.groups.len()).filter(|&target| target != group).collect()
        };
        let previous_target = destinations.first().copied();
        let choice = (count != 0).then(|| {
            previous_target.map_or(GroupRemovalChoice::New, GroupRemovalChoice::Existing)
        });
        Self {
            snapshot,
            group,
            count,
            destinations,
            choice,
            previous_target,
            picker: None,
            picker_scroll: UniformListScrollHandle::new(),
            options_scroll: ScrollHandle::new(),
            focus: RemovalFocus {
                existing: cx.focus_handle(),
                destination: cx.focus_handle(),
                new: cx.focus_handle(),
                remove_items: cx.focus_handle(),
                cancel: cx.focus_handle(),
                confirm: cx.focus_handle(),
                picker_back: cx.focus_handle(),
                picker_list: cx.focus_handle(),
            },
            _name_changes: cx.subscribe_in(name, win, |this, _, event: &input::InputEvent, _, cx| {
                if matches!(event, input::InputEvent::Change) && !this.saving {
                    this.message.clear();
                    cx.notify();
                }
            }),
        }
    }

    pub(super) fn focus_cancel(&self, win: &mut Window) {
        self.focus.cancel.focus(win);
    }

    fn tab(&self, editor: &Editor, available: bool, enabled: bool, reverse: bool, win: &mut Window, cx: &App) {
        let focus = &self.focus;
        // The optional scroll index is for the direct child containing this control.
        let mut stops = Vec::with_capacity(7);
        if self.picker.is_some() {
            if available { stops.push((focus.picker_list.clone(), None)); }
            stops.push((focus.picker_back.clone(), None));
        } else {
            if available && self.count > 0 {
                if !self.destinations.is_empty() {
                    stops.push((focus.existing.clone(), Some(0)));
                    if matches!(self.choice, Some(GroupRemovalChoice::Existing(_))) {
                        stops.push((focus.destination.clone(), Some(0)));
                    }
                }
                stops.push((focus.new.clone(), Some(self.new_section())));
                if self.choice == Some(GroupRemovalChoice::New) {
                    stops.push((editor.name.focus_handle(cx), Some(self.new_section())));
                }
                stops.push((focus.remove_items.clone(), Some(self.new_section() + 1)));
            }
            stops.push((focus.cancel.clone(), None));
            if enabled {
                stops.push((focus.confirm.clone(), None));
            }
        }
        let step = if reverse { stops.len() - 1 } else { 1 };
        let next = stops.iter().position(|(handle, _)| handle.is_focused(win))
            .map_or(if reverse { stops.len() - 1 } else { 0 }, |pos| (pos + step) % stops.len());
        let (handle, section) = &stops[next];
        if let Some(section) = section { self.options_scroll.scroll_to_item(*section); }
        handle.focus(win);
    }

    fn new_section(&self) -> usize {
        usize::from(!self.destinations.is_empty())
    }

    fn edit(&self, name: &str) -> Option<Edit> {
        let disposition = match self.choice {
            None if self.count == 0 => return Some(Edit::RemoveGroup(self.group)),
            Some(GroupRemovalChoice::Existing(group)) if self.destinations.contains(&group) => {
                GroupDisposition::MoveTo(group)
            }
            Some(GroupRemovalChoice::New) if !name.trim().is_empty() => {
                GroupDisposition::MoveToNew(name.trim().to_owned())
            }
            Some(GroupRemovalChoice::RemoveItems) => GroupDisposition::RemoveItems,
            _ => return None,
        };
        Some(Edit::DeleteGroup { group: self.group, disposition })
    }
}

fn focused_control(handle: &FocusHandle, control: impl IntoElement, c: Palette) -> Div {
    div().track_focus(handle).border_1().border_color(c.sheet).rounded_lg()
        .focus(move |style| style.border_color(c.accent)).child(control)
}

fn group_name(id: &'static str, name: SharedString) -> Stateful<Div> {
    div().id(id).min_w_0().truncate().child(name.clone())
        .tooltip(move |win, cx| Tooltip::new(name.clone()).build(win, cx))
}

fn heading(title: &'static str) -> Div {
    div().text_lg().font_weight(FontWeight::SEMIBOLD).child(title)
}

impl Launcher {
    fn group_removal(&self) -> Option<&GroupRemoval> {
        self.editor.as_ref()?.removal.as_ref()
    }

    fn group_removal_mut(&mut self) -> Option<&mut GroupRemoval> {
        self.editor.as_mut()?.removal.as_mut()
    }

    fn group_removal_enabled(&self, editor: &Editor, removal: &GroupRemoval, cx: &App) -> bool {
        self.group_removal_available(removal) && removal.picker.is_none()
            && (removal.choice != Some(GroupRemovalChoice::New) || !editor.name.read(cx).value().trim().is_empty())
    }

    fn group_removal_available(&self, removal: &GroupRemoval) -> bool {
        !self.saving && self.editable() && Arc::ptr_eq(&self.data, &removal.snapshot)
    }

    pub(crate) fn choose_group_removal(&mut self, choice: GroupRemovalChoice, win: &mut Window, cx: &mut Context<Self>) {
        if !self.group_removal().is_some_and(|removal| self.group_removal_available(removal)) { return; }
        let Some(editor) = &mut self.editor else { return; };
        let Some(removal) = &mut editor.removal else { return; };
        if removal.count == 0 { return; }
        match choice {
            GroupRemovalChoice::Existing(group) => {
                if !removal.destinations.contains(&group) { return; }
                removal.previous_target = Some(group);
                if removal.picker.take().is_some() {
                    removal.focus.destination.focus(win);
                } else {
                    removal.focus.existing.focus(win);
                }
            }
            GroupRemovalChoice::New if removal.picker.is_none() => {
                removal.options_scroll.scroll_to_item(removal.new_section());
                editor.name.update(cx, |name, cx| name.focus(win, cx));
            }
            GroupRemovalChoice::RemoveItems if removal.picker.is_none() => {
                removal.focus.remove_items.focus(win);
            }
            _ => return,
        }
        if removal.choice != Some(choice) {
            removal.choice = Some(choice);
            self.message.clear();
        }
        cx.notify();
    }

    pub(crate) fn open_group_removal_picker(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if !self.group_removal().is_some_and(|removal| self.group_removal_available(removal)) { return; }
        let Some(removal) = self.group_removal_mut() else { return; };
        let Some(GroupRemovalChoice::Existing(group)) = removal.choice else { return; };
        if removal.picker.is_some() { return; }
        let Some(row) = removal.destinations.iter().position(|&target| target == group) else { return; };
        removal.picker = Some(row);
        removal.picker_scroll.scroll_to_item(row, ScrollStrategy::Center);
        removal.focus.picker_list.focus(win);
        cx.notify();
    }

    pub(super) fn close_group_removal_picker(&mut self, win: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(removal) = self.group_removal_mut() else { return false; };
        if removal.picker.take().is_none() { return false; }
        removal.focus.destination.focus(win);
        cx.notify();
        true
    }

    pub(crate) fn confirm_group_removal(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else { return; };
        let Some(removal) = &editor.removal else { return; };
        if self.saving || removal.picker.is_some() || !self.editable() || editor.composing(win, cx) { return; }
        // Group indices only make sense relative to the exact reviewed workspace.
        if !Arc::ptr_eq(&self.data, &removal.snapshot) {
            self.message = "工作区已更改。请取消后重新打开删除分组。".into();
            cx.notify();
            return;
        }
        let Some(edit) = removal.edit(&editor.name.read(cx).value()) else { return; };
        // Don't leave an armed confirmation focused during a failed or slow write.
        removal.focus_cancel(win);
        self.message.clear();
        self.save_edit(edit, win, cx);
    }

    fn tab_group_removal(&self, reverse: bool, win: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else { return; };
        let Some(removal) = &editor.removal else { return; };
        if !self.saving && !editor.composing(win, cx) {
            removal.tab(editor, self.group_removal_available(removal), self.group_removal_enabled(editor, removal, cx), reverse, win, cx);
        }
    }

    fn activate_group_removal_control(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        let Some(removal) = self.group_removal() else { return; };
        if self.saving || self.editor.as_ref().is_some_and(|editor| editor.composing(win, cx)) { return; }
        let focus = &removal.focus;
        if let Some(row) = removal.picker {
            if focus.picker_back.is_focused(win) {
                self.close_editor(win, cx);
            } else if focus.picker_list.is_focused(win) {
                let group = removal.destinations[row];
                self.choose_group_removal(GroupRemovalChoice::Existing(group), win, cx);
            }
        } else if focus.confirm.is_focused(win) {
            self.confirm_group_removal(win, cx);
        } else if focus.cancel.is_focused(win) {
            self.close_editor(win, cx);
        } else if focus.destination.is_focused(win) {
            self.open_group_removal_picker(win, cx);
        } else if focus.existing.is_focused(win) {
            if let Some(group) = removal.previous_target {
                self.choose_group_removal(GroupRemovalChoice::Existing(group), win, cx);
            }
        } else if focus.new.is_focused(win) {
            self.choose_group_removal(GroupRemovalChoice::New, win, cx);
        } else if focus.remove_items.is_focused(win) {
            self.choose_group_removal(GroupRemovalChoice::RemoveItems, win, cx);
        }
    }

    fn move_group_removal_picker(&mut self, movement: PickerMove, win: &Window, cx: &mut Context<Self>) {
        if !self.group_removal().is_some_and(|removal| self.group_removal_available(removal)) { return; }
        let Some(removal) = self.group_removal_mut() else { return; };
        let Some(row) = removal.picker else { return; };
        if !removal.focus.picker_list.is_focused(win) { return; }
        let last = removal.destinations.len() - 1;
        let (next, strategy) = match movement {
            PickerMove::Back(rows) => (row.saturating_sub(rows), ScrollStrategy::Top),
            PickerMove::Forward(rows) => ((row + rows).min(last), ScrollStrategy::Bottom),
            PickerMove::First => (0, ScrollStrategy::Top),
            PickerMove::Last => (last, ScrollStrategy::Bottom),
        };
        removal.picker = Some(next);
        removal.picker_scroll.scroll_to_item(next, strategy);
        cx.notify();
        cx.stop_propagation();
    }

    pub(super) fn group_removal_overlay(&self, editor: &Editor, removal: &GroupRemoval, c: Palette, cx: &mut Context<Self>) -> AnyElement {
        let card = if let Some(row) = removal.picker {
            self.group_removal_picker(removal, row, c, cx)
        } else {
            self.group_removal_card(editor, removal, c, cx)
        };
        modal_scope().id("remove-group-overlay")
            .flex().items_center().justify_center().p_4().key_context("Input")
            .on_action(cx.listener(|this, action: &input::Enter, win, cx| {
                if !action.secondary { this.activate_group_removal_control(win, cx); }
            }))
            .on_action(cx.listener(|this, _: &input::IndentInline, win, cx| this.tab_group_removal(false, win, cx)))
            .on_action(cx.listener(|this, _: &input::OutdentInline, win, cx| this.tab_group_removal(true, win, cx)))
            .on_action(cx.listener(|this, _: &input::MoveUp, win, cx| this.move_group_removal_picker(PickerMove::Back(1), win, cx)))
            .on_action(cx.listener(|this, _: &input::MoveDown, win, cx| this.move_group_removal_picker(PickerMove::Forward(1), win, cx)))
            .on_action(cx.listener(|this, _: &input::MovePageUp, win, cx| this.move_group_removal_picker(PickerMove::Back(PICKER_VISIBLE_ROWS), win, cx)))
            .on_action(cx.listener(|this, _: &input::MovePageDown, win, cx| this.move_group_removal_picker(PickerMove::Forward(PICKER_VISIBLE_ROWS), win, cx)))
            .on_action(cx.listener(|this, _: &input::MoveHome, win, cx| this.move_group_removal_picker(PickerMove::First, win, cx)))
            .on_action(cx.listener(|this, _: &input::MoveEnd, win, cx| this.move_group_removal_picker(PickerMove::Last, win, cx)))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, win, cx| {
                if event.keystroke.modifiers.modified() { return; }
                if event.keystroke.key == "space" {
                    // This is not the Enter action: space must remain typable in a name.
                    if !event.is_held && this.editor.as_ref().is_some_and(|editor| !editor.name.focus_handle(cx).is_focused(win)) {
                        this.activate_group_removal_control(win, cx);
                        cx.stop_propagation();
                    }
                }
            }))
            .child(card).into_any_element()
    }

    fn group_removal_card(&self, editor: &Editor, removal: &GroupRemoval, c: Palette, cx: &mut Context<Self>) -> Div {
        let fresh = Arc::ptr_eq(&self.data, &removal.snapshot);
        let disabled = !self.group_removal_available(removal);
        let enabled = self.group_removal_enabled(editor, removal, cx);
        let empty = removal.count == 0;
        let source: SharedString = removal.snapshot.groups[removal.group].clone().into();
        let summary = if empty { "此分组没有项目。".to_owned() }
            else { format!("此分组包含 {} 个项目。请选择删除分组后如何处理这些项目。", removal.count) };
        let message = if !fresh { "工作区已更改。请取消后重新打开删除分组。" } else { &self.message };
        let confirm = if self.saving { "保存中…" } else {
            match removal.choice {
                None => "删除分组",
                Some(GroupRemovalChoice::RemoveItems) => "移除项目并删除分组",
                _ => "移动项目并删除分组",
            }
        };
        let cancel = command("remove-group-cancel", "取消", Tone::Outline, c, cx)
            .inactive(self.saving).on_click(cx.listener(|this, _, win, cx| this.close_editor(win, cx)));
        let submit = command("remove-group-confirm", confirm, if enabled { Tone::Danger } else { Tone::Outline }, c, cx)
            .inactive(!enabled).on_click(cx.listener(|this, _, win, cx| this.confirm_group_removal(win, cx)));
        modal_surface(c).min_w_0().w(rems(if empty { 24. } else { 29. })).max_w_full().max_h_full()
            .p_4().gap_3().flex().flex_col().text_sm()
            .child(heading("删除分组").flex_none())
            .child(div().min_w_0().flex_none().flex().flex_col().gap_1()
                .child(div().id("remove-group-source").min_w_0().whitespace_normal().line_clamp(2)
                    .text_color(c.accent).font_weight(FontWeight::MEDIUM).child(source.clone())
                    .tooltip(move |win, cx| Tooltip::new(source.clone()).build(win, cx)))
                .child(summary))
            .when(!empty, |card| card.child(self.group_removal_options(editor, removal, disabled, c, cx)))
            .when(!message.is_empty() && !self.saving, |card| {
                card.child(div().id("remove-group-error").flex_none().max_h_12().overflow_y_scroll()
                    .child(div().text_xs().text_color(c.danger).child(message.to_owned())))
            })
            .child(div().flex_none().flex().gap_2().justify_end()
                .child(focused_control(&removal.focus.cancel, cancel, c))
                .child(focused_control(&removal.focus.confirm, submit, c)))
    }

    fn group_removal_options(&self, editor: &Editor, removal: &GroupRemoval, disabled: bool, c: Palette, cx: &Context<Self>) -> Div {
        // 0.5.1 Radio's checked mark needs an SVG asset source. Draw the mark
        // with the same palette as the Button so it works without one.
        let option = |id: &'static str, caption: &'static str, choice, handle: &FocusHandle| {
            let selected = removal.choice == Some(choice);
            let mark = div().flex_none().size_4().flex().items_center().justify_center().rounded_full()
                .border_1().border_color(if selected { c.accent } else { c.soft })
                .when(selected, |el| el.child(div().size_2().rounded_full().bg(c.accent)));
            let button = command(id, caption, Tone::Outline, c, cx)
                .w_full().justify_start().gap_2().inactive(disabled)
                .child(mark)
                .when(selected, |el| el.bg(c.tint).border_color(c.accent))
                .on_click(cx.listener(move |this, _, win, cx| this.choose_group_removal(choice, win, cx)));
            focused_control(handle, button, c)
        };
        let section = || div().flex_none().min_w_0().flex().flex_col().gap_1();
        let body = div().id("remove-group-options").track_scroll(&removal.options_scroll)
            .overflow_y_scroll().w_full().min_w_0().min_h_0().pr_2().flex().flex_col().gap_1()
            .when_some(removal.previous_target, |form, group| {
                form.child(section()
                    .child(option("remove-group-existing", "移动到现有分组", GroupRemovalChoice::Existing(group), &removal.focus.existing))
                    .when(matches!(removal.choice, Some(GroupRemovalChoice::Existing(_))), |section| {
                        let title: SharedString = removal.snapshot.groups[group].clone().into();
                        let pick = command("remove-group-destination", "更换…", Tone::Outline, c, cx)
                            .inactive(disabled).on_click(cx.listener(|this, _, win, cx| this.open_group_removal_picker(win, cx)));
                        section.child(div().pl_6().pb_1().min_w_0().flex().gap_2().items_center()
                            .child(div().flex_1().min_w_0().child(group_name("remove-group-destination-name", title)))
                            .child(focused_control(&removal.focus.destination, pick, c)))
                    }))
            })
            .child(section()
                .child(option("remove-group-new", "新建分组并迁入", GroupRemovalChoice::New, &removal.focus.new))
                .when(removal.choice == Some(GroupRemovalChoice::New), |section| {
                    section.child(div().pl_6().pb_1().min_w_0().flex().flex_col().gap_1()
                        .child(div().text_xs().text_color(c.soft).child("新分组名称"))
                        .child(Input::new(&editor.name).disabled(disabled).bg(c.field)))
                }))
            .child(section()
                .child(option("remove-group-items", "从工作区移除这些项目", GroupRemovalChoice::RemoveItems, &removal.focus.remove_items))
                .child(div().pl_1().text_xs().text_color(c.soft).child("仅更改工作区，不会删除磁盘上的文件或应用。")));
        div().relative().min_h_0().flex().flex_col().child(body)
            .child(Scrollbar::vertical(&removal.options_scroll))
    }

    fn group_removal_picker(&self, removal: &GroupRemoval, active: usize, c: Palette, cx: &mut Context<Self>) -> Div {
        let groups = removal.snapshot.clone();
        let destinations = removal.destinations.clone();
        let count = destinations.len();
        let available = self.group_removal_available(removal);
        let current = removal.previous_target;
        let view = cx.entity().downgrade();
        let list = uniform_list("remove-group-targets", count, move |range, _, _| {
            range.map(|row| {
                let group = destinations[row];
                let title: SharedString = groups.groups[group].clone().into();
                let view = view.clone();
                div().id(("remove-group-target", group)).w_full().h_8().pl_2().pr_4().rounded_md()
                    .flex().items_center().gap_2()
                    .when(row == active, |el| el.bg(c.tint).text_color(c.accent).font_weight(FontWeight::MEDIUM))
                    .when(available && row != active, |el| el.hover(move |style| style.bg(c.hover)))
                    .child(div().flex_1().min_w_0().child(group_name("target-name", title)))
                    .child(check_slot(current == Some(group)))
                    .when(available, |el| el.active(move |style| style.bg(c.tint)).on_click(move |_, win, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.choose_group_removal(GroupRemovalChoice::Existing(group), win, cx);
                        });
                    }))
            }).collect()
        }).track_scroll(removal.picker_scroll.clone()).size_full();
        let back = command("remove-group-picker-back", "返回", Tone::Outline, c, cx)
            .on_click(cx.listener(|this, _, win, cx| this.close_editor(win, cx)));
        modal_surface(c).w(rems(26.)).max_w_full().max_h_full().p_4().gap_3().flex().flex_col().text_sm()
            .child(heading("选择目标分组"))
            .child(div().relative().h(rems(count.min(PICKER_VISIBLE_ROWS) as f32 * 2.)).min_h_0().overflow_hidden()
                .track_focus(&removal.focus.picker_list).border_1().rounded_lg().border_color(c.line)
                .focus(move |style| style.border_color(c.accent)).child(list)
                .child(Scrollbar::vertical(&removal.picker_scroll)))
            .child(div().flex_none().flex().justify_end().child(focused_control(&removal.focus.picker_back, back, c)))
    }

    pub(crate) fn smoke_group_removal(&self, cx: &App) -> Option<(usize, usize, Vec<usize>, Option<GroupRemovalChoice>, String)> {
        let editor = self.editor.as_ref()?;
        let removal = editor.removal.as_ref()?;
        Some((removal.group, removal.count, removal.destinations.to_vec(), removal.choice, editor.name.read(cx).value().to_string()))
    }

    pub(crate) fn smoke_focus_group_removal_confirm(&self, win: &mut Window, cx: &App) -> bool {
        let Some(editor) = &self.editor else { return false; };
        let Some(removal) = &editor.removal else { return false; };
        if !self.group_removal_enabled(editor, removal, cx) { return false; }
        removal.focus.confirm.focus(win);
        true
    }

    pub(crate) fn smoke_group_removal_cancel_focused(&self, win: &Window) -> bool {
        self.group_removal().is_some_and(|removal| removal.focus.cancel.is_focused(win))
    }

    pub(crate) fn smoke_group_removal_picker_open(&self) -> bool {
        self.group_removal().is_some_and(|removal| removal.picker.is_some())
    }
}

const PICKER_VISIBLE_ROWS: usize = 6;

enum PickerMove {
    Back(usize),
    Forward(usize),
    First,
    Last,
}
