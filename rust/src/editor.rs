use crate::{launcher::Launcher, panel::Palette, ui::{check_slot, command, glyph, icon_button, surfaces::{modal_scope, modal_surface}, CommandState, Tone}};
use flickd_preview::workspace::Edit;
use gpui::{prelude::*, *};
use gpui_component::{input::{self, Input, InputState}, scroll::Scrollbar};

mod group_removal;
pub(crate) mod keyboard;
mod keyboard_smoke;
use group_removal::GroupRemoval;
pub(crate) use group_removal::GroupRemovalChoice;
use keyboard::{ButtonPress, DestinationPicker, Highlight, command_focus, cycle_focus, destination_name};

#[derive(Clone, Copy)]
pub enum Form {
    AddGroup,
    RenameGroup(usize),
    RemoveGroup(usize),
    AddItem,
    EditItem(usize),
}

pub struct Editor {
    kind: Form,
    name: Entity<InputState>,
    path: Entity<InputState>,
    aliases: Entity<InputState>,
    group: Option<usize>,
    removal: Option<GroupRemoval>,
    scroll: ScrollHandle,
    picking: Option<Stop>,
    picker: Option<DestinationPicker>,
    controls: EditorControls,
    press: ButtonPress,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stop { Close, Name, Path, File, Folder, Aliases, Group, Cancel, Save }

impl Stop {
    fn is_input(self) -> bool { matches!(self, Self::Name | Self::Path | Self::Aliases) }

    fn section(self) -> Option<usize> {
        match self {
            Self::Name => Some(0),
            Self::Path | Self::File | Self::Folder => Some(1),
            Self::Aliases => Some(2),
            Self::Group => Some(3),
            _ => None,
        }
    }
}

struct EditorControls {
    close: FocusHandle,
    file: FocusHandle,
    folder: FocusHandle,
    group: FocusHandle,
    cancel: FocusHandle,
    save: FocusHandle,
}

impl EditorControls {
    fn new(cx: &Context<Launcher>) -> Self {
        Self {
            close: cx.focus_handle(), file: cx.focus_handle(), folder: cx.focus_handle(),
            group: cx.focus_handle(), cancel: cx.focus_handle(), save: cx.focus_handle(),
        }
    }
}

impl Editor {
    pub fn composing(&self, window: &mut Window, cx: &mut Context<Launcher>) -> bool {
        [&self.name, &self.path, &self.aliases].into_iter().any(|field| {
            field.update(cx, |state, cx| state.marked_text_range(window, cx).is_some())
        })
    }

    pub(crate) fn set_name(&self, name: &str, win: &mut Window, cx: &mut Context<Launcher>) {
        self.name.update(cx, |state, cx| state.set_value(name.to_owned(), win, cx));
    }

    fn stops(&self, editable: bool, can_choose: bool, cx: &App) -> Vec<(Stop, FocusHandle)> {
        use Stop::*;
        let handles = &self.controls;
        let mut stops = Vec::with_capacity(9);
        if self.is_item() { stops.push((Close, handles.close.clone())); }
        if editable {
            stops.push((Name, self.name.focus_handle(cx)));
            if self.is_item() {
                stops.extend([
                    (Path, self.path.focus_handle(cx)), (File, handles.file.clone()),
                    (Folder, handles.folder.clone()), (Aliases, self.aliases.focus_handle(cx)),
                ]);
                if can_choose { stops.push((Group, handles.group.clone())); }
            }
        }
        stops.push((Cancel, handles.cancel.clone()));
        if editable { stops.push((Save, handles.save.clone())); }
        stops
    }

    fn is_item(&self) -> bool { matches!(self.kind, Form::AddItem | Form::EditItem(_)) }

    fn implicit_group(&self, groups: &[String]) -> bool {
        matches!(self.kind, Form::AddItem) && !groups.iter().any(|group| group.trim() == "常用")
    }

    fn choice_count(&self, groups: &[String]) -> usize { groups.len() + usize::from(self.implicit_group(groups)) }
}

impl Launcher {
    pub fn open_editor(&mut self, kind: Form, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_modal() || self.saving || !self.editable() { return; }
        let mut name = String::new();
        let mut path = String::new();
        let mut aliases = String::new();
        let mut group = self.group;
        match kind {
            Form::EditItem(id) => {
                let Some(item) = self.data.items.get(id) else { return; };
                name = item.name.clone();
                path = item.path.clone();
                aliases = item.aliases.clone();
                group = Some(item.group);
            }
            Form::RenameGroup(index) => {
                let Some(title) = self.data.groups.get(index) else { return; };
                name = title.clone();
            }
            Form::RemoveGroup(index) if index >= self.data.groups.len() => return,
            Form::AddItem if group.is_none() => {
                group = self.data.groups.iter().position(|title| title.trim() == "常用");
            }
            _ => {}
        }
        let hint = match kind {
            Form::AddItem => "留空时使用目标名称",
            Form::EditItem(_) => "项目名称",
            Form::RemoveGroup(_) => "输入新分组名称",
            _ => "分组名称",
        };
        let mut field = |value: String, hint: &'static str| {
            cx.new(|cx| InputState::new(window, cx).default_value(value).placeholder(hint))
        };
        let name = field(name, hint);
        let path = field(path, "输入本机文件或文件夹的完整路径");
        let aliases = field(aliases, "可选，用逗号分隔多个别名");
        let removal = if let Form::RemoveGroup(index) = kind {
            Some(GroupRemoval::new(self.data.clone(), index, &name, window, cx))
        } else { None };
        let editor = Editor {
            kind, group, name, path, aliases, removal,
            scroll: ScrollHandle::new(),
            picking: None,
            picker: None,
            controls: EditorControls::new(cx),
            press: ButtonPress::default(),
        };
        match kind {
            Form::RemoveGroup(_) => {
                if let Some(removal) = &editor.removal { removal.focus_cancel(window); }
            }
            Form::AddItem => editor.path.update(cx, |state, cx| state.focus(window, cx)),
            _ => editor.name.update(cx, |state, cx| state.focus(window, cx)),
        }
        self.editor = Some(editor);
        self.message.clear();
        cx.notify();
    }

    pub fn close_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving { return; }
        if self.close_group_removal_picker(window, cx) { return; }
        if let Some(editor) = &mut self.editor {
            if editor.picking.is_some() { return; }
            if editor.picker.take().is_some() {
                editor.press.clear();
                editor.scroll.scroll_to_item(Stop::Group.section().unwrap());
                editor.controls.group.focus(window);
                cx.notify();
                return;
            }
        }
        if self.editor.take().is_none() { return; }
        self.message.clear();
        self.focus(window, cx);
        cx.notify();
    }

    pub fn submit_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else { return; };
        if self.saving || editor.picking.is_some() || editor.picker.is_some() || !self.editable() || editor.composing(window, cx) { return; }
        let name = editor.name.read(cx).value().trim().to_owned();
        let edit = match editor.kind {
            Form::AddGroup => Edit::AddGroup(name),
            Form::RenameGroup(group) => Edit::RenameGroup { group, name },
            Form::RemoveGroup(_) => return, // Only the explicit confirmation can delete a group.
            kind => {
                let path = editor.path.read(cx).value().trim().to_owned();
                let aliases = editor.aliases.read(cx).value().to_string();
                if let Form::EditItem(id) = kind {
                    let Some(group) = editor.group else { return; };
                    Edit::Update { id, group, name, path, aliases }
                } else {
                    Edit::Add { group: editor.group, name, path, aliases }
                }
            }
        };
        self.message.clear();
        self.save_edit(edit, window, cx);
    }

    fn editor_tab(&mut self, reverse: bool, win: &mut Window, cx: &mut Context<Self>) {
        let editable = self.editable();
        let Some(editor) = &mut self.editor else { return; };
        editor.press.clear();
        if self.saving || editor.picking.is_some() || editor.composing(win, cx) { return; }
        if let Some(picker) = &editor.picker {
            picker.tab(win);
            return;
        }
        let stops = editor.stops(editable, editor.choice_count(&self.data.groups) > 1, cx);
        if let Some((stop, handle)) = cycle_focus(&stops, reverse, win) {
            if editor.is_item() && let Some(section) = stop.section() {
                editor.scroll.scroll_to_item(section);
            }
            handle.focus(win);
        }
    }

    fn open_editor_picker(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.saving || !self.editable() { return; }
        let Some(editor) = &mut self.editor else { return; };
        if !editor.is_item() || editor.picking.is_some() || editor.picker.is_some() || editor.composing(win, cx) { return; }
        let count = editor.choice_count(&self.data.groups);
        if count <= 1 { return; }
        let offset = usize::from(editor.implicit_group(&self.data.groups));
        let preferred = editor.group.map_or(0, |group| group + offset);
        let picker = DestinationPicker::new(count, Some(preferred), None, cx);
        picker.focus_initial(win);
        editor.press.clear();
        editor.picker = Some(picker);
        cx.notify();
    }

    fn choose_editor_group(&mut self, row: usize, win: &mut Window, cx: &mut Context<Self>) {
        if !self.editable() || self.saving { return; }
        let Some(editor) = &mut self.editor else { return; };
        if !editor.picker.as_ref().is_some_and(|picker| picker.enabled(row)) { return; }
        editor.group = row.checked_sub(usize::from(editor.implicit_group(&self.data.groups)));
        self.close_editor(win, cx);
    }

    fn editor_picker_move(&mut self, to: Highlight, win: &Window, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.editor && let Some(picker) = &mut editor.picker
            && picker.move_highlight(to, win) {
            editor.press.clear();
            cx.notify();
        } else {
            cx.propagate();
        }
    }

    fn editor_key_down(&mut self, event: &KeyDownEvent, win: &mut Window, cx: &mut Context<Self>) {
        let editable = self.editable();
        let Some(editor) = &mut self.editor else { return; };
        if self.saving || editor.picking.is_some() || editor.composing(win, cx) {
            editor.press.clear();
            return;
        }
        let focus = if let Some(picker) = &editor.picker {
            picker.focused_control(win)
        } else {
            editor.stops(editable, editor.choice_count(&self.data.groups) > 1, cx).into_iter()
                .find(|(stop, handle)| !stop.is_input() && handle.is_focused(win)).map(|(_, handle)| handle)
        };
        if editor.press.press(event, focus) { cx.stop_propagation(); }
    }

    fn editor_key_up(&mut self, event: &KeyUpEvent, win: &mut Window, cx: &mut Context<Self>) {
        let editable = self.editable();
        let Some(editor) = &mut self.editor else { return; };
        if !editor.press.release(event, win) || self.saving || editor.picking.is_some() || editor.composing(win, cx) { return; }
        if let Some(picker) = &editor.picker {
            if picker.back_focused(win) { self.close_editor(win, cx); }
            else if picker.list_focused(win) && let Some(row) = picker.row() { self.choose_editor_group(row, win, cx); }
            cx.stop_propagation();
            return;
        }
        let stops = editor.stops(editable, editor.choice_count(&self.data.groups) > 1, cx);
        let Some((stop, _)) = stops.iter().find(|(_, handle)| handle.is_focused(win)) else { return; };
        match stop {
            Stop::Close | Stop::Cancel => self.close_editor(win, cx),
            Stop::File => self.browse(false, win, cx),
            Stop::Folder => self.browse(true, win, cx),
            Stop::Group => self.open_editor_picker(win, cx),
            Stop::Save => self.submit_editor(win, cx),
            // Single-line text is handled by Input (including default Enter).
            _ => return,
        }
        cx.stop_propagation();
    }

    fn group_picker(&self, editor: &Editor, picker: &DestinationPicker, c: Palette, cx: &mut Context<Self>) -> AnyElement {
        let implicit = editor.implicit_group(&self.data.groups);
        let choices = implicit.then_some((None, "常用（自动创建）".to_string())).into_iter()
            .chain(self.data.groups.iter().enumerate().map(|(i,g)| (Some(i),g.clone())));
        let list = picker.list("destinations", c)
            .children(choices.enumerate().map(|(row,(group,title))| {
                let selected = group == editor.group;
                picker.row_style(row, c)
                    .on_mouse_down(MouseButton::Left, |_, win, _| win.prevent_default())
                    .when(selected, |s| s.bg(c.tint).text_color(c.accent).font_weight(FontWeight::SEMIBOLD))
                    .child(destination_name(title))
                    .child(check_slot(selected))
                    .on_click(cx.listener(move |this, _, win, cx| this.choose_editor_group(row, win, cx)))
            }));
        let back = command("dismiss-picker", "返回", Tone::Ghost, c, cx)
            .on_click(cx.listener(|this, _, win, cx| this.close_editor(win, cx)));
        modal_scope().p_2().flex().items_center().justify_center()
            .on_action(cx.listener(|this, _: &input::MoveUp, win, cx| this.editor_picker_move(Highlight::Previous, win, cx)))
            .on_action(cx.listener(|this, _: &input::MoveDown, win, cx| this.editor_picker_move(Highlight::Next, win, cx)))
            .on_action(cx.listener(|this, _: &input::MoveHome, win, cx| this.editor_picker_move(Highlight::First, win, cx)))
            .on_action(cx.listener(|this, _: &input::MoveEnd, win, cx| this.editor_picker_move(Highlight::Last, win, cx)))
            .child(modal_surface(c).w(rems(21.)).max_w_full().max_h_full().p_4().flex().flex_col().gap_2()
                .child(div().pl_3().flex().justify_between().items_center().child("选择目标分组")
                    .child(picker.back_button(back, c)))
                .child(list)).into_any_element()
    }

    fn browse(&mut self, directory: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editable() || self.saving { return; }
        let Some(editor) = &mut self.editor else { return; };
        if !editor.is_item() || editor.picking.is_some() || editor.picker.is_some() || editor.composing(window, cx) { return; }
        editor.picking = Some(if directory { Stop::Folder } else { Stop::File });
        // The isolated smoke verifies the real key routes without opening an OS picker.
        if self.smoke {
            cx.notify();
            return;
        }
        let target = editor.path.entity_id();
        let result = cx.prompt_for_paths(PathPromptOptions {
            files: !directory, directories: directory, multiple: false,
            prompt: Some(if directory { "选择文件夹" } else { "选择文件" }.into()),
        });
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = result.await;
            let _ = this.update_in(cx, |this, win, cx| {
                let Some(editor) = &mut this.editor else { return; };
                // A delayed picker result must never overwrite a later form.
                if editor.path.entity_id() != target { return; }
                let Some(origin) = editor.picking.take() else { return; };
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.first().and_then(|p| p.to_str()) {
                            editor.path.update(cx, |f, cx| f.set_value(path.to_owned(), win, cx));
                            this.message.clear();
                        } else {
                            this.message = "无法读取所选路径，请手动输入".into();
                        }
                    }
                    Ok(Ok(None)) => {
                        editor.scroll.scroll_to_item(1);
                        let trigger = if origin == Stop::Folder { &editor.controls.folder } else { &editor.controls.file };
                        trigger.focus(win);
                        cx.notify();
                        return;
                    }
                    _ => this.message = "无法打开选择器，请手动输入路径".into(),
                }
                editor.scroll.scroll_to_item(1);
                editor.path.update(cx, |f, cx| f.focus(win, cx));
                cx.notify();
            });
        }).detach();
    }

    fn item_fields(&self, editor: &Editor, c: Palette, busy: bool, cx: &Context<Self>) -> Div {
        let field = |label: &'static str| div().flex_none().flex().flex_col().gap_1().px_4()
            .child(div().font_weight(FontWeight::MEDIUM).line_height(rems(1.25)).child(label));
        let input = |state: &Entity<InputState>| Input::new(state).disabled(busy).bg(c.field);
        let group = editor.group.and_then(|i| self.data.groups.get(i)).cloned()
            .unwrap_or_else(|| "常用（自动创建）".into());
        let can_choose = editor.choice_count(&self.data.groups) > 1;
        let picker = div().id("edit-group").h_8().flex().items_center().gap_2().px_3()
            .rounded_md().bg(c.field).border_1().border_color(c.soft)
            .child(div().id("edit-group-name").flex_1().min_w_0().truncate().child(group.clone())
                .tooltip(move |win, cx| gpui_component::tooltip::Tooltip::new(group.clone()).build(win, cx)))
            .when(can_choose, |el| el.child(glyph("\u{e70d}", 14.).text_color(c.soft)))
            .when(can_choose && !busy, |el| el.track_focus(&editor.controls.group)
                .focus(move |style| style.border_color(c.accent)).hover(move |s| s.bg(c.hover))
                .active(move |s| s.bg(c.tint).border_color(c.accent))
                .on_mouse_down(MouseButton::Left, |_, win, _| win.prevent_default())
                .on_click(cx.listener(|this, _, win, cx| this.open_editor_picker(win, cx))));
        let browse = |id: &'static str, name: &'static str, directory: bool, focus: &FocusHandle| {
            let button = command(id, name, Tone::Outline, c, cx).inactive(busy)
                .on_click(cx.listener(move |this, _, win, cx| this.browse(directory, win, cx)));
            command_focus(focus, !busy, button, c)
        };
        let body = div().id("editor-fields").size_full().flex().flex_col().gap_3()
            .overflow_y_scroll().track_scroll(&editor.scroll)
            .child(field("名称").pt_4().child(input(&editor.name)))
            .child(field("路径")
                .child(div().flex().gap_2().items_center()
                    .child(div().flex_1().min_w_0().child(input(&editor.path)))
                    .child(browse("pick-file", "文件…", false, &editor.controls.file))
                    .child(browse("pick-folder", "文件夹…", true, &editor.controls.folder)))
                 .child(div().text_xs().text_color(c.soft).child("仅支持本机应用、文件夹、常见文档和快捷方式。")))
            .child(field("别名").child(input(&editor.aliases)))
            .child(field("分组").pb_4().child(picker));
        div().relative().flex_1().min_h_0().overflow_hidden()
            .child(body).child(Scrollbar::vertical(&editor.scroll))
    }

    pub fn editor_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(editor) = &self.editor else { return div().into_any_element(); };
        let c = Palette::themed(self.dark, self.prefs.accent);
        if let Some(removal) = &editor.removal {
            return self.group_removal_overlay(editor, removal, c, cx);
        }
        let busy = self.saving || editor.picking.is_some() || editor.picker.is_some();
        let item = editor.is_item();
        let title = match editor.kind {
            Form::AddGroup => "新建分组",
            Form::RenameGroup(_) => "重命名分组",
            Form::AddItem => "添加项目",
            Form::EditItem(_) => "编辑项目",
            Form::RemoveGroup(_) => unreachable!("group removal has its own overlay"),
        };
        // Keep the existing modal focus and IME owner. A window-level Sheet would
        // install a separate Escape handler and could dismiss a pending save.
        let heading = div().text_lg().font_weight(FontWeight::SEMIBOLD).child(title);
        let mut card = modal_surface(c).flex().flex_col().text_sm().max_w_full();
        if item {
            let close = icon_button("editor-close", "\u{e8bb}", "关闭编辑器", c, cx).inactive(busy)
                .on_click(cx.listener(|this, _, win, cx| this.close_editor(win, cx)));
            card = card.w(rems(30.)).h_full()
                .child(div().flex_none().flex().items_center().justify_between().pl_4().pr_3().py_3()
                    .border_b_1().border_color(c.line).child(heading)
                    .child(command_focus(&editor.controls.close, !busy, close, c)))
                .child(self.item_fields(editor, c, busy || !self.editable(), cx));
        } else {
            card = card.w(rems(24.)).p_6().gap_4().child(heading)
                .child(div().flex().gap_2().items_center().child("名称")
                    .child(div().flex_1().min_w_0().child(Input::new(&editor.name).disabled(busy || !self.editable()).bg(c.field))));
        }
        if !self.saving && !self.message.is_empty() {
            card = card.child(div().id("editor-error").flex_none().max_h(rems(4.)).overflow_y_scroll()
                .when(item, |el| el.px_4().pb_2()).text_xs().text_color(c.danger).child(self.message.clone()));
        }
        let submit = if self.saving { "保存中…" } else { "保存" };
        let writable = !busy && self.editable();
        let tone = if writable { Tone::Primary } else { Tone::Outline };
        let cancel = command("edit-cancel", "取消", Tone::Outline, c, cx).min_w_20().inactive(busy)
            .on_click(cx.listener(|this, _, win, cx| this.close_editor(win, cx)));
        let save = command("edit-save", submit, tone, c, cx).min_w_20().inactive(!writable)
            .on_click(cx.listener(|this, _, win, cx| this.submit_editor(win, cx)));
        card = card.child(div().flex_none().flex().items_center().justify_end().gap_2()
            .when(item, |el| el.border_t_1().border_color(c.line).px_4().py_3())
            .child(command_focus(&editor.controls.cancel, !busy, cancel, c))
            .child(command_focus(&editor.controls.save, writable, save, c)));

        modal_scope().p_2()
            .flex().items_center().when(item, |el| el.justify_end()).when(!item, |el| el.justify_center())
            .key_context("Input")
            .on_action(cx.listener(|this, _: &input::Enter, win, cx| {
                if let Some(editor) = &this.editor && editor.picker.is_none()
                    && [&editor.name, &editor.path, &editor.aliases].iter().any(|field| field.focus_handle(cx).is_focused(win)) {
                    this.submit_editor(win, cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &input::IndentInline, win, cx| {
                this.editor_tab(false, win, cx);
            }))
            .on_action(cx.listener(|this, _: &input::OutdentInline, win, cx| {
                this.editor_tab(true, win, cx);
            }))
            .on_key_down(cx.listener(Self::editor_key_down))
            .on_key_up(cx.listener(Self::editor_key_up))
            .child(card).when_some(editor.picker.as_ref(), |s, picker| s.child(self.group_picker(editor, picker, c, cx))).into_any_element()
    }
}
