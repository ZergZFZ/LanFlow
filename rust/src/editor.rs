use crate::{launcher::Launcher, panel::Palette};
use flickd_preview::workspace::Edit;
use gpui::{prelude::*, *};
use gpui_component::input::{self, Input, InputState};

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
    confirm: FocusHandle,
    picking: bool,
    choosing_group: bool,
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

    fn tab(&self, reverse: bool, window: &mut Window, cx: &mut Context<Launcher>) {
        if self.picking || self.composing(window, cx) { return; }
        match self.kind {
            Form::AddItem | Form::EditItem(_) => {
                let fields = [&self.name, &self.path, &self.aliases];
                let current = fields.iter().position(|f| f.focus_handle(cx).is_focused(window)).unwrap_or(0);
                let next = (current + if reverse { 2 } else { 1 }) % fields.len();
                fields[next].update(cx, |state, cx| state.focus(window, cx));
            }
            Form::RemoveGroup(_) => self.confirm.focus(window),
            _ => self.name.update(cx, |state, cx| state.focus(window, cx)),
        }
    }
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
            Form::RenameGroup(index) | Form::RemoveGroup(index) => {
                let Some(title) = self.data.groups.get(index) else { return; };
                name = title.clone();
            }
            Form::AddItem if group.is_none() => {
                group = self.data.groups.iter().position(|title| title.trim() == "常用");
            }
            _ => {}
        }
        let hint = match kind {
            Form::AddItem => "留空时使用目标名称",
            Form::EditItem(_) => "项目名称",
            _ => "分组名称",
        };
        let mut field = |value: String, hint: &'static str| {
            cx.new(|cx| InputState::new(window, cx).default_value(value).placeholder(hint))
        };
        let editor = Editor {
            kind, group,
            name: field(name, hint),
            path: field(path, "输入本机文件或文件夹的完整路径"),
            aliases: field(aliases, "可选，用逗号分隔多个别名"),
            confirm: cx.focus_handle(),
            picking: false,
            choosing_group: false,
        };
        match kind {
            Form::RemoveGroup(_) => editor.confirm.focus(window),
            Form::AddItem => editor.path.update(cx, |state, cx| state.focus(window, cx)),
            _ => editor.name.update(cx, |state, cx| state.focus(window, cx)),
        }
        self.editor = Some(editor);
        self.message.clear();
        cx.notify();
    }

    pub fn close_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.editor {
            if editor.picking { return; }
            if editor.choosing_group {
                editor.choosing_group = false;
                cx.notify();
                return;
            }
        }
        if self.saving || self.editor.take().is_none() { return; }
        self.message.clear();
        self.focus(window, cx);
        cx.notify();
    }

    pub fn submit_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else { return; };
        if self.saving || editor.picking || editor.choosing_group || !self.editable() || editor.composing(window, cx) { return; }
        let name = editor.name.read(cx).value().trim().to_owned();
        let edit = match editor.kind {
            Form::AddGroup => Edit::AddGroup(name),
            Form::RenameGroup(group) => Edit::RenameGroup { group, name },
            Form::RemoveGroup(group) => {
                if self.counts.get(group) != Some(&0) { return; }
                Edit::RemoveGroup(group)
            }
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

    fn group_picker(&self, editor: &Editor, c: Palette, cx: &mut Context<Self>) -> AnyElement {
        let implicit = matches!(editor.kind, Form::AddItem)
            && !self.data.groups.iter().any(|g| g.trim() == "常用");
        let choices = implicit.then_some((None, "常用（自动创建）".to_string())).into_iter()
            .chain(self.data.groups.iter().enumerate().map(|(i,g)| (Some(i),g.clone())));
        let list = div().id("destinations").overflow_y_scroll().max_h(px(222.))
            .children(choices.enumerate().map(|(row,(group,title))| {
                let selected = group == editor.group;
                div().id(("destination",row)).h(px(37.)).px_3().rounded(px(10.))
                    .cursor_pointer().flex().items_center().gap_2()
                    .when(selected, |s| s.bg(c.tint).text_color(c.accent))
                    .when(!selected, |s| s.hover(move |s| s.bg(c.hover)))
                    .child(div().min_w_0().flex_1().truncate().child(title))
                    .when(selected, |s| s.child("✓"))
                    .on_click(cx.listener(move |this,_,_,cx| {
                        if let Some(editor) = &mut this.editor {
                            editor.group = group;
                            editor.choosing_group = false;
                            cx.notify();
                        }
                    }))
            }));
        div().absolute().top_0().left_0().size_full().occlude().bg(rgba(0x090e205e))
            .flex().items_center().justify_center()
            .child(div().w(px(330.)).p_4().bg(c.sheet).rounded(px(17.)).flex().flex_col().gap_2()
                .child(div().px_3().flex().justify_between().items_center().child("选择目标分组")
                    .child(div().id("dismiss-picker").cursor_pointer().text_color(c.accent).child("返回")
                        .on_click(cx.listener(|this,_,win,cx| this.close_editor(win,cx)))))
                .child(list)).into_any_element()
    }

    fn browse(&mut self, directory: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor else { return; };
        if self.saving || editor.picking { return; }
        editor.picking = true;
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
                editor.picking = false;
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.first().and_then(|p| p.to_str()) {
                            editor.path.update(cx, |f, cx| f.set_value(path.to_owned(), win, cx));
                            this.message.clear();
                        } else {
                            this.message = "无法读取所选路径，请手动输入".into();
                        }
                    }
                    Ok(Ok(None)) => {}
                    _ => this.message = "无法打开选择器，请手动输入路径".into(),
                }
                editor.path.update(cx, |f, cx| f.focus(win, cx));
                cx.notify();
            });
        }).detach();
    }

    pub fn editor_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(editor) = &self.editor else { return div().into_any_element(); };
        let c = Palette::themed(self.dark, self.prefs.accent);
        let busy = self.saving || editor.picking || editor.choosing_group;
        let danger = rgb(if self.dark { 0xffa5ad } else { 0xb33247 });
        let removing = matches!(editor.kind, Form::RemoveGroup(_));
        let title = match editor.kind {
            Form::AddGroup => "新建分组",
            Form::RenameGroup(_) => "重命名分组",
            Form::RemoveGroup(_) => "删除分组",
            Form::AddItem => "添加项目",
            Form::EditItem(_) => "编辑项目",
        };
        let row = |label: &'static str| div().flex().items_center().gap_2().h(px(40.))
            .child(div().flex_none().w(px(44.)).text_color(c.soft).child(label));
        let field = |state: &Entity<InputState>| div().flex_1().min_w_0()
            .child(Input::new(state).disabled(busy).rounded(px(11.)).bg(c.field));
        let button = |id: &'static str, text: &'static str| div().id(id).flex_none().h(px(36.))
            .flex().items_center().justify_center().px_3().rounded(px(11.)).bg(c.hover)
            .child(text).when(!busy, |el| el.cursor_pointer().hover(move |s| s.bg(c.tint)))
            .when(busy, |el| el.opacity(0.55));
        let mut card = div().w(px(500.)).p(px(24.)).flex().flex_col().gap(px(13.))
            .bg(c.sheet).rounded(px(22.)).border_1().border_color(c.line).text_size(px(13.))
            .child(div().pb_1().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).child(title));
        let mut blocked = false;
        if let Form::RemoveGroup(index) = editor.kind {
            blocked = self.counts.get(index) != Some(&0);
            card = card.child(div().truncate().text_color(c.accent).child(editor.name.read(cx).value()))
                .child(if blocked { "此分组还有项目，请先移走或移除全部项目。" }
                       else { "确定从工作区删除这个空分组吗？" });
        } else {
            card = card.child(row("名称").child(field(&editor.name)));
        }
        if matches!(editor.kind, Form::AddItem | Form::EditItem(_)) {
            let group = editor.group.and_then(|i| self.data.groups.get(i)).cloned().unwrap_or_else(|| "常用".into());
            let can_cycle = self.data.groups.len() > 1 || (matches!(editor.kind, Form::AddItem)
                && self.data.groups.len() == 1 && self.data.groups[0].trim() != "常用");
            card = card.child(row("路径").child(field(&editor.path))
                .child(button("pick-file", "文件").on_click(cx.listener(|this, _, win, cx| this.browse(false, win, cx))))
                .child(button("pick-folder", "文件夹").on_click(cx.listener(|this, _, win, cx| this.browse(true, win, cx)))))
                .child(row("别名").child(field(&editor.aliases)))
                .child(row("分组").child(div().id("edit-group").flex_1().min_w_0().h(px(38.))
                    .flex().items_center().gap_2().px_3().rounded(px(11.)).bg(c.field).border_1().border_color(c.line)
                    .child(div().flex_1().min_w_0().truncate().child(group))
                    .when(can_cycle, |el| el.child(div().text_color(c.accent).child("选择分组  ▾")))
                    .when(can_cycle && !busy, |el| el.cursor_pointer().hover(move |s| s.bg(c.hover))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(editor) = &mut this.editor {
                                editor.choosing_group = true;
                                cx.notify();
                            }
                        })))));
        }
        if !self.saving && !self.message.is_empty() {
            card = card.child(div().text_size(px(12.)).text_color(danger).truncate().child(self.message.clone()));
        }
        let submit = if self.saving { "保存中…" } else if removing { "确认删除" } else { "保存" };
        card = card.child(div().pt_1().flex().items_center().justify_end().gap_2()
            .child(button("edit-cancel", "取消").px_5().on_click(cx.listener(|this, _, win, cx| this.close_editor(win, cx))))
            .child(div().id("edit-save").h(px(36.)).flex().items_center().justify_center().px_5()
                .rounded(px(11.)).bg(if removing { danger } else { c.accent }).text_color(c.sheet).child(submit)
                .when(busy || blocked, |el| el.opacity(0.45))
                .when(!busy && !blocked, |el| el.cursor_pointer().hover(|s| s.opacity(0.88))
                    .on_click(cx.listener(|this, _, win, cx| this.submit_editor(win, cx))))));

        div().absolute().top_0().left_0().size_full().occlude().bg(rgba(0x090e205e))
            .flex().items_center().justify_center()
            .when(removing, |el| el.track_focus(&editor.confirm).key_context("Input"))
            .on_action(cx.listener(|this, _: &input::Enter, win, cx| this.submit_editor(win, cx)))
            .on_action(cx.listener(|this, _: &input::IndentInline, win, cx| {
                if let Some(editor) = &this.editor { editor.tab(false, win, cx); }
            }))
            .on_action(cx.listener(|this, _: &input::OutdentInline, win, cx| {
                if let Some(editor) = &this.editor { editor.tab(true, win, cx); }
            }))
            .child(card).when(editor.choosing_group, |s| s.child(self.group_picker(editor,c,cx))).into_any_element()
    }
}
