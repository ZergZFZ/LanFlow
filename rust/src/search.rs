//! The search input is the default keyboard target; Tab can reach the inspector.
//! Both surfaces use the launcher's filtered item IDs, without a second ranking
//! or on-disk probing.
use crate::{editor::Form, launcher::Launcher, panel::Palette, ui::{command, icon_button, CommandState, Tone}};
use gpui::{prelude::*, *};
use gpui_component::{Sizable, tooltip::Tooltip};

fn copy_path_status(path: &str, write: impl FnOnce(&str) -> Result<(), String>) -> String {
    match write(path) {
        Ok(()) => "已复制路径".into(),
        Err(error) => format!("未复制路径：{error}"),
    }
}

fn caption(id: impl Into<ElementId>, text: String) -> Stateful<Div> {
    let text = SharedString::from(text);
    div().id(id).min_w_0().truncate().child(text.clone())
        .tooltip(move |win, cx| Tooltip::new(text.clone()).build(win, cx))
}

impl Launcher {
    fn result_icon(&mut self, id: usize, size: Rems) -> Div {
        let icon = self.icon(id);
        div().flex_none().size(size).flex().items_center().justify_center()
            .when_some(icon.clone(), |el, icon| el.child(img(icon).size_full().object_fit(ObjectFit::Contain)))
            .when(icon.is_none(), |el| el.font_weight(FontWeight::SEMIBOLD)
                .child(self.data.items[id].name.chars().next().unwrap_or('?').to_string()))
    }

    fn search_row(&mut self, pos: usize, c: Palette, cx: &mut Context<Self>) -> Div {
        let id = self.rows[pos];
        let icon = self.result_icon(id, rems(1.75));
        let item = &self.data.items[id];
        let active = self.selected == Some(pos);
        let can_open = item.enabled && !self.launch_busy();
        let can_inspect = !self.saving && !self.has_modal() && !self.capture_busy;
        let subtitle = if item.enabled { self.data.groups[item.group].clone() }
            else if item.path.is_empty() { "示例".into() } else { "不可用".into() };
        // Make the inspector trigger a sibling of the launch target. Showing
        // details must not accidentally dispatch an open on the same click.
        div().h(rems(3.5)).w_full().py_0p5().pl_2().pr_3()
            .child(div().size_full().flex().items_center().rounded_md().pr_1()
                .when(active, |s| s.bg(c.tint))
                .when(!active, |s| s.hover(move |st| st.bg(c.hover)))
                .child(div().id(("search-open", id)).occlude().flex_1().min_w_0().h_full()
                    .flex().items_center().gap_3().pl_2().pr_1()
                    .when(can_open, |s| s.cursor_pointer())
                    .child(icon)
                    .child(div().flex_1().min_w_0().flex().flex_col()
                        .child(div().truncate().text_sm().when(active, |s| s.font_weight(FontWeight::SEMIBOLD))
                            .child(item.name.clone()))
                        .child(div().truncate().text_xs().text_color(c.soft).child(subtitle)))
                    .when(can_open, |row| row.on_click(cx.listener(move |app, _, win, cx| {
                        if app.rows.get(pos) == Some(&id) { app.launch(pos, win, cx); }
                    }))))
                .child(command(("search-info", id), "详情", Tone::Ghost, c, cx)
                    .small().compact().inactive(!can_inspect)
                    .on_click(cx.listener(move |app, _, win, cx| {
                        if app.has_modal() || app.saving || app.capture_busy || app.rows.get(pos) != Some(&id) { return; }
                        app.selected = Some(pos);
                        app.focus(win, cx);
                        cx.notify();
                    }))))
    }

    pub(crate) fn search_results(&mut self, c: Palette, cx: &mut Context<Self>) -> AnyElement {
        let list = uniform_list("search-list", self.rows.len(), cx.processor(
            move |app, range: std::ops::Range<usize>, _, cx| {
                app.painted = app.painted.wrapping_add(1);
                range.map(|pos| app.search_row(pos, c, cx)).collect::<Vec<_>>()
            },
        )).track_scroll(self.scroll.clone()).size_full();
        let mut content = div().flex().flex_1().min_h_0().min_w_0().pt_2()
            .child(self.scroll_results(list, cx));
        if let Some(pos) = self.selected && let Some(&id) = self.rows.get(pos) {
            let image = self.result_icon(id, rems(2.5));
            let item = &self.data.items[id];
            let failed = self.failed_launch == Some(id);
            let reason = item.match_reason(&self.query).unwrap_or_default();
            let path = if item.path.is_empty() { "无本地路径".to_owned() } else { item.path.clone() };
            let unavailable = !item.enabled;
            let can_open = item.enabled && !self.launch_busy();
            let actions_blocked = self.saving || self.has_modal() || self.capture_busy;
            let details = div().id(("search-details",id)).flex_1().min_h_0().overflow_y_scroll()
                .child(div().flex().flex_col().gap_2().p_3()
                    .child(image)
                    .child(caption("selected-name",item.name.clone()).text_base().font_weight(FontWeight::SEMIBOLD))
                    .child(caption("selected-reason",reason).text_xs().text_color(c.soft))
                    .child(div().flex().items_center().justify_between().text_xs().text_color(c.soft)
                        .child("目标位置")
                        .when(!item.path.is_empty(), |s| s.child(icon_button("copy-path", "\u{e8c8}", "复制路径", c, cx)
                            .tab_stop(true).inactive(actions_blocked)
                            .on_click(cx.listener(move |app, _, win, cx| app.copy_result_path(pos, id, win, cx))))))
                    .child(div().text_sm().whitespace_normal().child(path))
                    .when(unavailable || failed, |s| s.child(div().text_xs().text_color(if failed {c.danger} else {c.soft})
                        .child(if failed { "未能打开，请检查路径或访问权限。" } else { "示例、停用或不支持的目标。" }))));
            let actions = div().flex().flex_none().flex_wrap().items_center().gap_2().px_3().py_2()
                .child(command("open-search-result", if failed {"重试打开"} else {"打开"}, if can_open {Tone::Primary} else {Tone::Outline}, c, cx)
                    .compact().tab_stop(true).inactive(!can_open)
                    .on_click(cx.listener(move |app, _, win, cx| {
                        if app.rows.get(pos) == Some(&id) { app.launch(pos, win, cx); }
                    })))
                .when(self.editable(), |s| s.child(command("edit-search-result", if failed {"修复路径…"} else {"编辑…"}, Tone::Outline, c, cx)
                    .compact().tab_stop(true).inactive(actions_blocked)
                    .on_click(cx.listener(move |app, _, win, cx| {
                        if !app.capture_busy && app.rows.get(pos) == Some(&id) {
                            app.open_editor(Form::EditItem(id), win, cx);
                        }
                    }))));
            content = content.child(div().w(relative(0.42)).min_w(rems(12.)).flex_none().h_full().occlude()
                .border_l_1().border_color(c.line).flex().flex_col().child(details).child(actions));
        }
        content.into_any_element()
    }

    fn copy_result_path(&mut self, pos: usize, id: usize, win: &Window, cx: &mut Context<Self>) {
        if self.has_modal() || self.saving || self.capture_busy || self.rows.get(pos) != Some(&id) { return; }
        let Some(item) = self.data.items.get(id).filter(|item| !item.path.is_empty()) else { return; };
        self.message = copy_path_status(&item.path, |path| crate::clipping::copy_window_text(path, win, cx, self.smoke));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::copy_path_status;

    #[test]
    fn search_path_success_requires_writer_success() {
        let path = r"C:\测试\入口.lnk";
        assert_eq!(copy_path_status(path, |text| {
            assert_eq!(text, path);
            Err("剪贴板正在使用，请重试".into())
        }), "未复制路径：剪贴板正在使用，请重试");
        assert_eq!(copy_path_status(path, |_| Ok(())), "已复制路径");
    }
}
