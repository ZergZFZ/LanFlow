//! Review an immutable batch from the shell. The worker only checks paths;
//! the normal workspace commit is still the sole writer and undo boundary.
use crate::{launcher::Launcher, panel::Palette, ui::{command, surfaces::{modal_scope, modal_surface}, CommandState, Tone}};
use flickd_preview::workspace::{Edit, Workspace};
use gpui::{prelude::*, *};
use gpui_component::{input, scroll::Scrollbar, tooltip::Tooltip};
use std::{path::PathBuf, sync::Arc};

pub(crate) struct ImportReview {
    group: Option<usize>,
    source: Arc<Workspace>,
    total: usize,
    batch: Option<Arc<Batch>>,
    scroll: UniformListScrollHandle,
    confirm: FocusHandle,
    cancel: FocusHandle,
    // Closing the sheet drops the receiver, so a late scan cannot populate
    // a different review (even if both drops have exactly the same paths).
    _scan: Task<()>,
}

struct Batch {
    rows: Vec<Row>,
    accepted: Vec<PathBuf>,
}

struct Row {
    name: SharedString,
    path: SharedString,
    reason: Option<SharedString>,
}

impl Row {
    fn status(&self) -> SharedString {
        match self.reason.as_deref() {
            Some(s) if s.starts_with("路径不存在") => "不存在或无法访问".into(),
            Some(s) if s.starts_with("请使用支持的") => "不支持此路径".into(),
            _ => self.reason.clone().unwrap_or_else(|| "可添加".into()),
        }
    }
}

impl Batch {
    fn check(source: &Workspace, group: Option<usize>, paths: Vec<PathBuf>) -> Self {
        let result = source.review_drop(group, &paths);
        let mut accepted = Vec::new();
        let rows = paths.into_iter().zip(result).map(|(path, status)| {
            let row = Row {
                name: path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned().into(),
                path: path.display().to_string().into(),
                reason: status.err().map(SharedString::from),
            };
            if row.reason.is_none() { accepted.push(path); }
            row
        }).collect();
        Self { rows, accepted }
    }
}

impl ImportReview {
    pub(crate) fn total(&self) -> usize { self.total }

    pub(crate) fn ready_count(&self) -> Option<usize> {
        self.batch.as_ref().map(|batch| batch.accepted.len())
    }

    fn can_add(&self) -> bool { self.ready_count().is_some_and(|n| n > 0) }

    fn tab(&self, win: &mut Window) {
        if self.can_add() && self.cancel.is_focused(win) { self.confirm.focus(win); }
        else { self.cancel.focus(win); }
    }

    fn page(&self, direction: f32, cx: &mut Context<Launcher>) {
        let handle = &self.scroll.0.borrow().base_handle;
        let mut offset = handle.offset();
        offset.y += handle.bounds().size.height * direction;
        handle.set_offset(offset);
        cx.notify();
    }

    fn list(&self, c: Palette) -> AnyElement {
        let Some(batch) = self.batch.clone() else {
            return div().flex_1().into_any_element();
        };
        let list = uniform_list("import-rows", self.total(), move |range, _, _| {
            range.map(|ix| {
                let row = &batch.rows[ix];
                let path = row.path.clone();
                let reason = row.reason.clone();
                // The immutable drop order distinguishes repeated occurrences of one path.
                div().id(("drop-row", ix)).h(rems(3.5)).w_full().px_4().flex().items_center()
                    .gap_3().border_b_1().border_color(c.line)
                    .tooltip(move |win,cx| {
                        let detail = match &reason {
                            Some(reason) => format!("{path} · {reason}"),
                            None => path.to_string(),
                        };
                        Tooltip::new(detail).build(win,cx)
                    })
                    .child(div().flex_1().min_w_0().flex().flex_col().gap_1()
                        .child(div().truncate().text_sm().child(row.name.clone()))
                        .child(div().truncate().text_xs().text_color(c.soft).child(row.path.clone())))
                    .child(div().w_32().flex_none().text_xs().text_right().truncate()
                        .text_color(if row.reason.is_some() { c.soft } else { c.accent })
                        .child(row.status()))
            }).collect()
        }).track_scroll(self.scroll.clone()).size_full();
        div().relative().flex_1().min_h_0().overflow_hidden().child(list)
            .child(Scrollbar::vertical(&self.scroll)).into_any_element()
    }
}

impl Launcher {
    pub fn add_paths(&mut self, paths: &[PathBuf], group: Option<usize>, win: &mut Window, cx: &mut Context<Self>) {
        if self.has_modal() || paths.is_empty() || self.saving { return; }
        if !self.editable() {
            self.message = "只读模式不能添加项目".into();
            cx.notify();
            return;
        }
        let paths = paths.to_vec();
        let total = paths.len();
        if total == 1 {
            self.save_edit(Edit::DropPaths { group, paths }, win, cx);
            return;
        }
        let source = self.data.clone();
        let scan = cx.background_executor().spawn(async move {
            Arc::new(Batch::check(&source, group, paths))
        });
        let confirm = cx.focus_handle();
        confirm.focus(win);
        self.message.clear();
        self.import = Some(ImportReview {
            group,
            source: self.data.clone(),
            total,
            batch: None,
            scroll: UniformListScrollHandle::new(),
            confirm,
            cancel: cx.focus_handle(),
            _scan: cx.spawn_in(win, async move |view,cx| {
                let batch = scan.await;
                let _ = view.update_in(cx, |this,win,cx| {
                    let Some(review) = &mut this.import else { return; };
                    if batch.accepted.is_empty() { review.cancel.focus(win); }
                    review.batch = Some(batch);
                    cx.notify();
                });
            }),
        });
        cx.notify();
    }

    pub(crate) fn cancel_import(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.saving || self.import.take().is_none() { return; }
        self.message.clear();
        self.focus(win,cx);
        cx.notify();
    }

    pub(crate) fn confirm_import(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.saving || !self.editable() { return; }
        let Some(review) = self.import.as_ref().filter(|review| review.can_add()) else { return; };
        if !Arc::ptr_eq(&self.data, &review.source) {
            self.message = "工作区已改变，请取消后重新拖入。".into();
            cx.notify();
            return;
        }
        // Never reintroduce a previously skipped file, even if it appears on disk
        // after review. The worker revalidates all approved targets before saving.
        if let Some(batch) = &review.batch {
            self.save_edit(Edit::DropPaths { group: review.group, paths: batch.accepted.clone() }, win, cx);
        }
    }

    pub(crate) fn import_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(review) = &self.import else { return div().into_any_element(); };
        let c = Palette::themed(self.dark, self.prefs.accent);
        let group = review.group.and_then(|i| self.data.groups.get(i)).map(String::as_str).unwrap_or("常用");
        let destination: SharedString = format!("目标分组：{group}").into();
        let count = review.ready_count().unwrap_or(0);
        let total = review.total();
        let summary = match review.ready_count() {
            None => format!("正在核对 {total} 项…"),
            Some(n) => format!("共 {total} 项，{n} 项可添加，{} 项将跳过。", total-n),
        };
        let enabled = review.can_add() && !self.saving;
        let cancel = command("import-cancel", "取消", Tone::Outline, c, cx)
            .inactive(self.saving)
            .on_click(cx.listener(|app,_,win,cx| app.cancel_import(win,cx)));
        let tone = if enabled { Tone::Primary } else { Tone::Outline };
        let submit = command("import-submit", format!("添加 {count} 项"), tone, c, cx)
            .inactive(!enabled)
            .on_click(cx.listener(|app,_,win,cx| app.confirm_import(win,cx)));
        let action = |handle: &FocusHandle, button, active:bool| div().track_focus(handle)
            .border_1().rounded_lg().border_color(c.sheet)
            .when(active, |s|s.focus(move |st| st.border_color(c.accent))).child(button);
        let footer = div().h(rems(3.5)).flex_none().border_t_1().border_color(c.line).px_4()
            .flex().items_center().justify_end().gap_2()
            .child(action(&review.cancel,cancel,!self.saving))
            .child(action(&review.confirm,submit,enabled));
        let sheet = modal_surface(c).h_full().w(rems(30.)).max_w_full().flex().flex_col().text_sm()
            .child(div().flex().items_center().px_4().h(rems(3.5)).flex_none().border_b_1().border_color(c.line)
                .text_lg().font_weight(FontWeight::SEMIBOLD).child("核对导入"))
            .child(div().flex().flex_col().gap_2().p_4().flex_none().border_b_1().border_color(c.line)
                .child(div().id("import-destination").truncate().font_weight(FontWeight::MEDIUM)
                    .child(destination.clone()).tooltip(move |win,cx| Tooltip::new(destination.clone()).build(win,cx)))
                .child(summary)
                .child(div().text_xs().text_color(c.soft).child("只添加入口，不会移动或修改原文件。")))
            .child(review.list(c))
            .when(!self.message.is_empty(), |sheet| sheet.child(div().id("import-message").flex_none()
                .overflow_y_scroll().max_h_16().px_4().py_2().text_xs()
                .text_color(if self.saving { c.soft } else { c.danger }).child(self.message.clone())))
            .child(footer);
        modal_scope().id("import-overlay").p_2()
            .key_context("Input").tab_group().flex().justify_end()
            .on_action(cx.listener(|app,_:&input::Enter,win,cx| {
                if app.import.as_ref().is_some_and(|r| r.cancel.is_focused(win)) {
                    app.cancel_import(win,cx);
                } else { app.confirm_import(win,cx); }
            }))
            .on_action(cx.listener(|app,_:&input::IndentInline,win,_| {
                if let Some(r) = &app.import { r.tab(win); }
            }))
            .on_action(cx.listener(|app,_:&input::OutdentInline,win,_| {
                if let Some(r) = &app.import { r.tab(win); }
            }))
            .on_action(cx.listener(|app,_:&input::MovePageUp,_,cx| {
                if let Some(r) = &app.import { r.page(1.,cx); }
            }))
            .on_action(cx.listener(|app,_:&input::MovePageDown,_,cx| {
                if let Some(r) = &app.import { r.page(-1.,cx); }
            }))
            .child(sheet).into_any_element()
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::{Batch, Edit, Workspace};

    #[test]
    fn confirmation_only_rechecks_approved_targets_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let valid = dir.path().join("保留.txt");
        let expired = dir.path().join("失效.txt");
        let missing = dir.path().join("后来才创建.txt");
        std::fs::write(&valid, "test").unwrap();
        std::fs::write(&expired, "test").unwrap();
        let source = Workspace::empty();
        let batch = Batch::check(&source, None, vec![valid.clone(), expired.clone(), valid.clone(), missing.clone()]);
        assert_eq!(batch.accepted, [valid.clone(), expired.clone()]);
        assert_eq!(batch.rows[2].status(), "本批次重复");
        assert_eq!(batch.rows[3].status(), "不存在或无法访问");
        std::fs::remove_file(expired).unwrap();
        std::fs::write(&missing, "test").unwrap();
        let (next, _) = source.edited(Edit::DropPaths { group: None, paths: batch.accepted }).unwrap();
        assert_eq!(next.items.len(), 1);
        assert_eq!(next.items[0].path, valid.to_str().unwrap());
    }
}
