//! Settings owns the scroll viewport. A preview holds the exact document to restore.
use crate::{backup, launcher::Launcher, panel::Palette};
use flickd_preview::workspace::Workspace;
use gpui::{prelude::*, *};
use std::{path::{Path, PathBuf}, sync::Arc};

#[derive(Default)]
pub struct Transfer {
    pending: Option<Arc<()>>,
    exported: Option<PathBuf>,
    preview: Option<Preview>,
}

struct Preview {
    path: PathBuf,
    data: Arc<Workspace>,
    confirming: bool,
}

enum Outcome {
    Exported(PathBuf),
    Preview(Preview),
}

impl Transfer {
    // Pointer identity stays unique even if settings is closed and recreated.
    fn owns(&self, ticket: &Arc<()>) -> bool {
        self.pending.as_ref().is_some_and(|active| Arc::ptr_eq(active, ticket))
    }
}

impl Launcher {
    fn can_transfer(&self) -> bool {
        self.settings.is_some() && self.editable() && !self.saving
    }

    fn pick_backup(&mut self, export: bool, win: &mut Window, cx: &mut Context<Self>) {
        if !self.can_transfer() { return; }
        let ticket = Arc::new(());
        self.transfer.pending = Some(ticket.clone());
        self.transfer.exported = None;
        if let Some(preview) = &mut self.transfer.preview { preview.confirming = false; }
        self.saving = true;
        self.message.clear();
        cx.notify();

        // Start on the same side of the integrity boundary as the active store.
        // On a first run the data folder may not have been created yet.
        let dir = PathBuf::from(self.data_directory());
        let folder = if dir.is_dir() { dir.as_path() } else { dir.parent().unwrap_or(Path::new("")) };
        let save = export.then(|| cx.prompt_for_new_path(folder, Some("FlickD-工作区.json")));
        let open = (!export).then(|| cx.prompt_for_paths(PathPromptOptions {
            files: true, directories: false, multiple: false,
            prompt: Some("选择可信的本地 JSON 备份".into()),
        }));
        cx.spawn_in(win, async move |this, cx| {
            let chosen = match (save, open) {
                (Some(dialog), _) => dialog.await,
                (_, Some(dialog)) => dialog.await.map(|r| r.map(|files| files.and_then(|mut f| f.pop()))),
                _ => unreachable!(),
            };
            let Ok(job) = this.update_in(cx, |app, _, cx| {
                if !app.transfer.owns(&ticket) { return None; }
                if app.saving && app.settings.is_some() && app.editable() {
                    match chosen {
                        Ok(Ok(Some(path))) => {
                            if !export { app.transfer.preview = None; }
                            let source = app.data.clone();
                            return Some(cx.background_executor().spawn(async move {
                                if export {
                                    backup::export(&source, &path)?;
                                    Ok::<_, String>(Outcome::Exported(path))
                                } else {
                                    let data = Arc::new(backup::preview(&path)?);
                                    Ok(Outcome::Preview(Preview { path, data, confirming: false }))
                                }
                            }));
                        }
                        Ok(Ok(None)) => {}
                        _ => app.message = "无法打开文件选择器，请重试。".into(),
                    }
                }
                app.transfer.pending = None;
                app.saving = false;
                cx.notify();
                None
            }) else { return; };
            let Some(job) = job else { return; };
            let result = job.await;
            let _ = this.update_in(cx, |app, _, cx| {
                if !app.transfer.owns(&ticket) { return; }
                app.transfer.pending = None;
                app.saving = false;
                if app.settings.is_some() && app.editable() {
                    match result {
                        Ok(Outcome::Exported(path)) => app.transfer.exported = Some(path),
                        Ok(Outcome::Preview(preview)) => app.transfer.preview = Some(preview),
                        Err(error) => app.message = error,
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    pub fn transfer_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = Palette::themed(self.dark, self.prefs.accent);
        let danger = rgb(if self.dark { 0xffa5ad } else { 0xb33247 });
        let enabled = self.can_transfer();
        let button = |id: &'static str, label: &'static str| {
            div().id(id).flex_none().flex().items_center().justify_center().h(px(34.)).px_3()
                .rounded(px(10.)).border_1().border_color(c.line).text_color(c.accent)
                .when(enabled, |el| el.tab_index(0).cursor_pointer()
                    .hover(move |st| st.border_color(c.accent)).focus(move |st| st.border_color(c.accent)))
                .when(!enabled, |el| el.opacity(0.58)).child(label)
        };
        let note = |text: &'static str| div().text_size(px(12.)).line_height(px(18.)).text_color(c.soft).child(text);
        let card = || div().flex_none().flex().flex_col().gap_2().p_3().rounded(px(12.)).border_1().border_color(c.line);
        let summary = |data: &Workspace| format!("{} 个项目 · {} 个分组", data.items.len(), data.groups.len());
        let page = div().flex().flex_col().gap_3().min_w_0()
            .child(note("仅备份和恢复工作区，不导入系统偏好或开机启动项。"))
            .when(!self.editable(), |el| el.child(note("当前工作区只读，无法导入或导出。")))
            .child(card()
                .child(div().flex().items_center().justify_between().gap_2()
                    .child(div().min_w_0().flex().flex_col().child("当前工作区")
                        .child(div().text_color(c.soft).text_size(px(12.)).child(summary(&self.data))))
                    .child(button("backup-export", "导出备份").bg(c.tint)
                        .on_click(cx.listener(|app, _, win, cx| app.pick_backup(true, win, cx)))))
                .child(note("请选择可写目录下的新 .json 文件。不会覆盖已有备份，也不会复制程序或图标文件。"))
                .when_some(self.transfer.exported.as_ref(), |el, path| el.child(
                    div().text_size(px(12.)).text_color(c.accent).child(format!("已导出：{}", path.display())))));

        let mut import = card()
            .child(div().flex().items_center().justify_between().gap_2().child("从备份恢复")
                .child(button("backup-import", "选择备份").on_click(cx.listener(|app, _, win, cx| {
                    app.pick_backup(false, win, cx);
                }))))
            .child(note("仅选择可信的本地 JSON 文件。选择后先预览，不会立即恢复。"));
        if let Some(preview) = &self.transfer.preview {
            let data = preview.data.clone();
            let cancel = button("backup-cancel", "取消恢复").text_color(c.ink)
                .on_click(cx.listener(|app, _, _, cx| {
                    if !app.can_transfer() { return; }
                    app.transfer.preview = None;
                    app.message.clear();
                    cx.notify();
                }));
            let actions = div().flex().items_center().justify_between().gap_2();
            // Move the destructive action away from the first click to avoid double-click restores.
            let actions = if preview.confirming {
                actions.child(button("backup-confirm", "确认覆盖并恢复").text_color(danger).bg(rgba(0xd43f5814))
                    .on_click(cx.listener(move |app, _, win, cx| {
                        if !app.can_transfer() { return; }
                        let Some(current) = &mut app.transfer.preview else { return; };
                        if !current.confirming || !Arc::ptr_eq(&current.data, &data) { return; }
                        current.confirming = false;
                        app.message.clear();
                        app.restore_workspace(data.clone(), win, cx);
                    }))).child(cancel)
            } else {
                actions.child(cancel).child(button("backup-review", "恢复此备份").bg(c.tint)
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if !app.can_transfer() { return; }
                        let Some(current) = &mut app.transfer.preview else { return; };
                        if !Arc::ptr_eq(&current.data, &data) { return; }
                        current.confirming = true;
                        app.message.clear();
                        cx.notify();
                    })))
            };
            import = import.child(div().border_t_1().border_color(c.line).pt_2().text_color(c.accent)
                    .child(format!("备份预览：{}", summary(&preview.data))))
                .child(div().truncate().text_size(px(12.)).text_color(c.soft).child(preview.path.display().to_string()))
                .child(div().text_color(danger).font_weight(FontWeight::MEDIUM).child(if preview.confirming {
                    "确认用这份备份覆盖当前工作区？"
                } else { "恢复会覆盖当前所有项目和分组，不会合并。" }))
                .child(note("恢复后可撤销。未保存的设置草稿将被丢弃，不会随工作区恢复。"))
                .child(actions);
        }
        page.child(import).into_any_element()
    }
}
