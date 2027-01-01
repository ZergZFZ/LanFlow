//! Settings owns the scroll viewport. A preview holds the exact document to restore.
use crate::{backup, clipping::{SaveFormat, pick_save_path}, launcher::Launcher, panel::Palette,
    ui::{Tone, command, CommandState}};
use flickd_preview::{store::Store, workspace::Workspace};
use gpui::{prelude::*, *};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{ffi::OsStr, io::ErrorKind, path::{Path, PathBuf}, sync::Arc};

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

fn export_location_hint(low: bool) -> &'static str {
    if low { "当前以低完整性运行，请选当前数据目录或允许写入的本地目录。" }
    else { "请选择有写入权限的本地目录。" }
}

fn backup_error(error: backup::Error, export: bool, low: bool) -> String {
    match error.kind() {
        ErrorKind::AlreadyExists if export => "备份文件已存在，请换一个文件名。已有文件未被覆盖。".into(),
        ErrorKind::ResourceBusy => "备份文件或目录正在使用。请关闭占用它的程序后重试，或换一个位置。".into(),
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem if export => {
            format!("无法导出备份：没有写入权限或目录只读。{}", export_location_hint(low))
        }
        ErrorKind::PermissionDenied => "无法读取备份：当前运行权限无法访问所选文件或目录。请选择有读取权限的可信本地备份。".into(),
        _ => error.to_string(),
    }
}

impl Transfer {
    // Pointer identity stays unique even if settings is closed and recreated.
    fn owns(&self, ticket: &Arc<()>) -> bool {
        self.pending.as_ref().is_some_and(|active| Arc::ptr_eq(active, ticket))
    }
}

impl Launcher {
    fn can_transfer(&self) -> bool {
        self.settings.is_some() && self.editable() && !self.saving && !self.capture_busy
    }

    fn pick_backup(&mut self, export: bool, win: &mut Window, cx: &mut Context<Self>) {
        if !self.can_transfer() { return; }
        let low = matches!(Store::is_low_integrity(), Ok(true));
        let save = if export {
            let Some(RawWindowHandle::Win32(owner)) = HasWindowHandle::window_handle(win).ok().map(|h| h.as_raw()) else {
                self.message = "无法打开导出对话框，请重新打开设置后重试。".into();
                cx.notify();
                return;
            };
            // Start at the active store, not the other side of the profile boundary.
            // On a first run the data folder may not have been created yet.
            let dir = PathBuf::from(self.data_directory());
            let folder = if dir.is_dir() { dir } else { dir.parent().unwrap_or(Path::new("")).to_owned() };
            Some((owner.hwnd.get(), folder))
        } else { None };
        let ticket = Arc::new(());
        self.transfer.pending = Some(ticket.clone());
        self.transfer.exported = None;
        if let Some(preview) = &mut self.transfer.preview { preview.confirming = false; }
        self.saving = true;
        self.message.clear();
        cx.notify();

        let open = (!export).then(|| cx.prompt_for_paths(PathPromptOptions {
            files: true, directories: false, multiple: false,
            prompt: Some("选择可信的本地 JSON 备份".into()),
        }));
        cx.spawn_in(win, async move |this, cx| {
            let chosen = match (save, open) {
                // Native modal runs on the UI STA, outside an App/Entity update borrow.
                (Some((owner, folder)), _) => pick_save_path(owner, &folder, OsStr::new("FlickD-工作区.json"), SaveFormat::Json)
                    .map_err(|error| if error.permission_denied() || low {
                        format!("{error}{}", export_location_hint(low))
                    } else { error.to_string() }),
                (_, Some(dialog)) => match dialog.await {
                    Ok(Ok(files)) => Ok(files.and_then(|mut paths| paths.pop())),
                    _ => Err("无法打开文件选择器，请重试。".into()),
                },
                _ => unreachable!(),
            };
            let Ok(job) = this.update_in(cx, |app, _, cx| {
                if !app.transfer.owns(&ticket) { return None; }
                if app.saving && app.settings.is_some() && app.editable() {
                    match chosen {
                        Ok(Some(path)) => {
                            if !export { app.transfer.preview = None; }
                            let source = app.data.clone();
                            return Some(cx.background_executor().spawn(async move {
                                if export {
                                    backup::export(&source, &path)?;
                                    Ok::<_, backup::Error>(Outcome::Exported(path))
                                } else {
                                    let data = Arc::new(backup::preview(&path)?);
                                    Ok(Outcome::Preview(Preview { path, data, confirming: false }))
                                }
                            }));
                        }
                        Ok(None) => {}
                        Err(error) => app.message = error,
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
                        Err(error) => app.message = backup_error(error, export, low),
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    pub fn transfer_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = Palette::themed(self.dark, self.prefs.accent);
        let enabled = self.can_transfer();
        let button = |id: &'static str, label: &'static str, tone: Tone| {
            command(id, label, if enabled { tone } else { Tone::Outline }, c, cx)
                .tab_stop(true).inactive(!enabled)
        };
        let note = |text: &'static str| div().text_xs().line_height(rems(1.125)).text_color(c.soft).child(text);
        let section = || div().flex_none().flex().flex_col().gap_3();
        let summary = |data: &Workspace| format!("{} 个项目 · {} 个分组", data.items.len(), data.groups.len());
        let integrity = Store::is_low_integrity().ok();
        let page = div().flex().flex_col().pt_4().gap_4().min_w_0()
            .child(note(match integrity {
                Some(true) => "低完整性运行 · 项目和设置保存在 LocalLow。",
                Some(false) => "普通运行 · 项目和设置保存在 Roaming，不会自动读取低完整性数据。",
                None => "无法识别当前运行权限，请核对「常规」中的数据目录。",
            }))
            .when(!self.editable(), |el| el.child(note("当前工作区只读，无法导入或导出。若加载失败，请按主窗口提示保全原件后手动恢复。")))
            .child(section()
                .child(div().flex().items_center().justify_between().gap_2()
                    .child(div().min_w_0().flex().flex_col().gap_1()
                        .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child("当前工作区"))
                        .child(div().text_color(c.soft).text_xs().child(summary(&self.data))))
                    .child(button("backup-export", "导出备份…", Tone::Outline)
                        .on_click(cx.listener(|app, _, win, cx| app.pick_backup(true, win, cx)))))
                .child(note(if integrity == Some(true) {
                    "请导出到当前数据目录或允许写入的本地目录。迁移时，可用资源管理器将备份复制到可信位置，再在普通运行的 FlickD 中选择它。"
                } else { "请选择可写目录中的新 JSON 文件。不会覆盖已有备份，也不会复制程序或图标。" }))
                .when_some(self.transfer.exported.as_ref(), |el, path| el.child(
                    div().text_xs().text_color(c.accent).child(format!("已导出：{}", path.display())))));

        let mut import = section().pt_4().border_t_1().border_color(c.line)
            .child(div().flex().items_center().justify_between().gap_2()
                .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child("从备份恢复"))
                .child(button("backup-import", "选择备份…", Tone::Outline).on_click(cx.listener(|app, _, win, cx| {
                    app.pick_backup(false, win, cx);
                }))))
            .child(note("仅选择可信的本地 JSON 文件。先预览数量，再确认恢复。"));
        import = import.child(note("恢复前的副本保存在当前数据目录，文件名以 workspace-before-restore- 开头。重启后仍可手动选择。"));
        if let Some(preview) = &self.transfer.preview {
            let data = preview.data.clone();
            let cancel = button("backup-cancel", "取消恢复", Tone::Outline)
                .on_click(cx.listener(|app, _, _, cx| {
                    if !app.can_transfer() { return; }
                    app.transfer.preview = None;
                    app.message.clear();
                    cx.notify();
                }));
            let actions = div().flex().items_center().justify_between().gap_2();
            // Move the destructive action away from the first click to avoid double-click restores.
            let actions = if preview.confirming {
                actions.child(button("backup-confirm", "确认覆盖并恢复", Tone::Danger)
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if !app.can_transfer() { return; }
                        let Some(current) = &mut app.transfer.preview else { return; };
                        if !current.confirming || !Arc::ptr_eq(&current.data, &data) { return; }
                        current.confirming = false;
                        app.message.clear();
                        let data = data.clone();
                        app.with_settings_owner(cx, move |app, main, cx| app.restore_workspace(data, main, cx));
                    }))).child(cancel)
            } else {
                actions.child(cancel).child(button("backup-review", "恢复此备份…", Tone::Outline)
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if !app.can_transfer() { return; }
                        let Some(current) = &mut app.transfer.preview else { return; };
                        if !Arc::ptr_eq(&current.data, &data) { return; }
                        current.confirming = true;
                        app.message.clear();
                        cx.notify();
                    })))
            };
            import = import.child(div().pt_1().font_weight(FontWeight::SEMIBOLD)
                    .child(format!("备份预览：{}", summary(&preview.data))))
                .child(div().text_xs().text_color(c.soft).child(preview.path.display().to_string()))
                .child(div().text_color(c.danger).font_weight(FontWeight::MEDIUM).child(if preview.confirming {
                    "用这份备份覆盖当前所有项目和分组？"
                } else { "恢复会覆盖当前所有项目和分组，不会合并。" }))
                .child(note("预览只显示数量。请先用文本编辑器核对备份中的启动目标、快捷方式和图标路径，不要恢复未经核对的备份。"))
                .child(note("如果当前工作区已保存，FlickD 会先在同一目录保留原文件的副本；留存失败时不会覆盖。"))
                .child(note("恢复成功后可撤销；未保存的设置草稿会被丢弃。若保存失败，当前工作区和上一步撤销不变。"))
                .child(actions);
        }
        page.child(import)
            .child(note("只迁移工作区。偏好请在原环境备份作参考，再在新环境逐项核对重设；不要整目录复制，不导入热键、开机启动项或截图历史。"))
            .into_any_element()
    }
}
