use super::*;
use crate::session::{self, Change};
use flickd_preview::workspace::Edit;

impl Launcher {
    pub(super) async fn smoke_edits(view: WeakEntity<Self>, cx: &mut AsyncWindowContext) {
        use crate::editor::Form;
        use std::path::Path;

        async fn saved(view: &WeakEntity<Launcher>, cx: &mut AsyncWindowContext) {
            for _ in 0..100 {
                Timer::after(Duration::from_millis(25)).await;
                if view.update_in(cx, |app,_,_| !app.saving).unwrap() { return; }
            }
            panic!("preview save timed out");
        }

        let temp = tempfile::tempdir().expect("create isolated smoke workspace");
        let dir = temp.path().join("store");
        let path = temp.path().join("演示文档.txt");
        std::fs::write(&path, b"preview only").unwrap();
        let store = Store::open_in(dir.clone()).unwrap().0;
        view.update_in(cx, |app,win,cx| {
            assert!(!app.editable());
            app.store = Some(store);
            app.adopt(Arc::new(Workspace::empty()),win);
            app.select_group(None,win,cx);
            app.open_editor(Form::AddGroup,win,cx);
            app.editor.as_ref().unwrap().set_name("资料",win,cx);
        }).unwrap();
        Timer::after(Duration::from_millis(220)).await;
        view.update_in(cx, |_,win,cx| {
            win.dispatch_action(Box::new(gpui_component::input::Enter { secondary:false }),cx);
        }).unwrap();
        saved(&view,cx).await;
        view.update_in(cx, |app,win,cx| {
            assert_eq!(app.data.groups, ["资料"], "{}", app.message);
            assert_eq!(app.group, Some(0));
            assert!(app.editor.is_none());
            app.add_paths(std::slice::from_ref(&path), app.group, win, cx);
        }).unwrap();
        saved(&view,cx).await;
        view.update_in(cx, |app,win,cx| {
            assert_eq!(app.rows.len(), 1, "{}",app.message);
            assert_eq!(Path::new(&app.data.items[0].path), path);
            app.toggle_manage(win,cx);
            app.launch(0,win,cx);
            app.editor.as_ref().unwrap().set_name("工作记录",win,cx);
        }).unwrap();
        Timer::after(Duration::from_millis(180)).await;
        view.update_in(cx, |app,win,cx| app.submit_editor(win,cx)).unwrap();
        saved(&view,cx).await;
        view.update_in(cx, |app,win,cx| {
            assert_eq!(app.data.search(None,"gzjl"),[0]);
            app.select_group(None, win, cx);
            app.save_edit(Edit::Remove(0),win,cx);
        }).unwrap();
        saved(&view,cx).await;
        view.update_in(cx, |app,win,cx| {
            assert!(app.data.items.is_empty());
            assert_eq!(app.group, None);
            app.undo_last(win,cx);
        }).unwrap();
        saved(&view,cx).await;
        let (_, saved_bytes) = Store::open_in(dir.clone()).unwrap();
        let data = Workspace::from_bytes(&saved_bytes.unwrap(), &dir).unwrap();
        assert_eq!(data.items[0].name, "工作记录");
        assert_eq!(std::fs::read(&path).unwrap(), b"preview only");
        // An external edit must leave both the live snapshot and the form intact.
        std::fs::write(dir.join("workspace.json"), br#"{"groups":[]}"#).unwrap();
        view.update_in(cx, |app,win,cx| {
            app.open_editor(Form::RenameGroup(0),win,cx);
            app.editor.as_ref().unwrap().set_name("测试冲突", win, cx);
            app.submit_editor(win,cx);
        }).unwrap();
        saved(&view,cx).await;
        view.update_in(cx, |app,win,cx| {
            assert!(app.editor.is_some() && !app.message.is_empty());
            assert_eq!(app.data.groups, ["资料"]);
            app.close_editor(win,cx);
        }).unwrap();
        assert_eq!(std::fs::read(dir.join("workspace.json")).unwrap(), br#"{"groups":[]}"#);
        eprintln!("edit smoke ok: create group, add file, rename, remove, undo, reopen, reject conflict");

        let batch = temp.path().join("batch");
        let second = temp.path().join("另一份文档.txt");
        std::fs::write(&second, b"second").unwrap();
        view.update_in(cx, |app,win,cx| {
            assert!(app.smoke && !app.shell.integrated);
            app.store = Some(Store::open_in(batch.clone()).unwrap().0);
            app.shell.store = Some(Prefs::load(batch.clone()).unwrap().0);
            app.select_group(Some(0),win,cx);
            app.add_paths(std::slice::from_ref(&second),Some(0),win,cx);
        }).unwrap();
        saved(&view,cx).await;
        view.update_in(cx, |app,win,cx| {
            assert_eq!(app.rows.len(), 2);
            app.save_edit(Edit::Reorder { ids: vec![0], before: None },win,cx);
        }).unwrap();
        saved(&view,cx).await;
        view.update_in(cx, |app,win,cx| {
            assert_eq!(app.data.items[1].name,"工作记录");
            app.save_edit(Edit::AddGroup("目标".into()),win,cx);
        }).unwrap();
        saved(&view,cx).await;
        view.update_in(cx, |app,win,cx| {
            app.save_edit(Edit::BatchMove { ids: vec![0,1], group: 1 },win,cx);
        }).unwrap();
        saved(&view,cx).await;
        view.update_in(cx, |app,win,cx| {
            assert_eq!(app.counts,[0,2]);
            app.smoke_select_range(win,cx);
        }).unwrap();
        Timer::after(Duration::from_millis(180)).await;
        view.update_in(cx, |app,win,cx| {
            assert!(app.organizer_modal());
            win.dispatch_action(Box::new(gpui_component::input::Escape),cx);
        }).unwrap();
        Timer::after(Duration::from_millis(100)).await;
        view.update_in(cx, |app,win,cx| {
            assert!(!app.has_modal() && app.managing && app.rows.len() == 2);
            app.save_edit(Edit::BatchRemove(vec![0,1]),win,cx);
        }).unwrap();
        saved(&view,cx).await;
        view.update_in(cx, |app,win,cx| {
            assert!(app.data.items.is_empty());
            app.open_settings(win,cx);
            app.smoke_shortcut_draft(win,cx);
        }).unwrap();
        for page in 0..5 {
            view.update_in(cx, |app,_,cx| {
                app.settings.as_mut().unwrap().smoke_page(page);
                cx.notify();
            }).unwrap();
            Timer::after(Duration::from_millis(150)).await;
            if matches!(page,2 | 3) {
                for open in [true,false] {
                    view.update_in(cx, |app,win,cx| {
                        let s = app.settings.as_mut().unwrap();
                        s.smoke_peek(win,open);
                        assert_eq!(s.preview_layout(cx).is_some(),page==3);
                        assert_eq!(s.preview_palette().is_some(),page==2);
                        cx.notify();
                    }).unwrap();
                    Timer::after(Duration::from_millis(100)).await;
                }
            }
        }
        view.update_in(cx, |app,win,cx| {
            assert!(app.settings.is_some());
            win.dispatch_action(Box::new(gpui_component::input::Escape),cx);
        }).unwrap();
        Timer::after(Duration::from_millis(100)).await;
        view.update_in(cx, |app,win,cx| {
            assert!(!app.has_modal() && app.managing);
            app.open_settings(win,cx);
            app.save_settings_draft(win,cx);
        }).unwrap();
        saved(&view,cx).await;
        view.update_in(cx, |app,win,cx| {
            assert!(!app.has_modal() && app.prefs.icon_size == 46 && !app.startup);
            app.open_settings(win,cx);
            let next = Prefs { density: 0, icon_size: 64, labels: false, accent: 2,
                glass: false, dark: !app.dark, ..app.prefs.clone() };
            app.apply_settings(next,false,win,cx);
        }).unwrap();
        saved(&view,cx).await;
        view.update_in(cx, |app,win,cx| {
            assert!(!app.has_modal() && !app.glass_active && app.hotkey.is_none());
            assert_eq!(app.prefs, Prefs::load(batch.clone()).unwrap().1);
            assert_eq!(app.prefs.icon_size,64);
            app.undo_last(win,cx);
        }).unwrap();
        saved(&view,cx).await;
        view.update_in(cx, |app,_,_| {
            assert_eq!(app.counts,[0,2]);
            assert_eq!(app.prefs.accent,2);
        }).unwrap();
        assert_eq!(std::fs::read(&second).unwrap(),b"second");
        eprintln!("batch smoke ok: reorder, move, remove, settings Esc, layout save, undo, re-read");
        for (glass,blur,opacity) in [(true,true,72),(true,false,60),(false,false,60)] {
            view.update_in(cx, |app,win,cx| {
                app.apply_settings(Prefs { glass,blur,opacity,..app.prefs.clone() },false,win,cx);
            }).unwrap();
            saved(&view,cx).await;
            Timer::after(Duration::from_millis(120)).await;
            view.update_in(cx, |app,_,cx| {
                assert_eq!((app.prefs.glass,app.prefs.blur,app.prefs.opacity),(glass,blur,opacity));
                let alpha = gpui_component::Theme::global(cx).background.a;
                if app.glass_active { assert!(glass && alpha == 0.); }
                else { assert_eq!(alpha,1.); }
                eprintln!("material smoke: glass={glass} blur={blur} opacity={opacity} root_alpha={alpha}");
            }).unwrap();
        }
        let archive = temp.path().join("备份.json");
        crate::backup::export(&data,&archive).unwrap();
        let imported = Arc::new(crate::backup::preview(&archive).unwrap());
        view.update_in(cx, |app,win,cx| {
            app.open_settings(win,cx);
            app.settings.as_mut().unwrap().smoke_page(4);
            app.restore_workspace(imported,win,cx);
        }).unwrap();
        saved(&view,cx).await;
        view.update_in(cx, |app,win,cx| {
            assert!(!app.has_modal() && app.undo.is_some());
            assert_eq!(app.counts,[1]);
            assert_eq!(app.prefs.accent,2);
            app.undo_last(win,cx);
        }).unwrap();
        saved(&view,cx).await;
        let (_,bytes) = Store::open_in(batch.clone()).unwrap();
        let reloaded = Workspace::from_bytes(&bytes.unwrap(),&batch).unwrap();
        assert_eq!(reloaded.search(Some(1),""),[0,1]);
        assert_eq!(crate::backup::preview(&archive).unwrap().items.len(),1);
        eprintln!("backup smoke ok: export, preview, restore, undo, re-read");
        view.update_in(cx, |app,win,cx| {
            app.show_ocr("FlickD\nOCR".into(),win,cx);
            cx.notify();
        }).unwrap();
        Timer::after(Duration::from_millis(160)).await;
        view.update_in(cx, |app,win,cx| {
            assert!(app.has_modal());
            win.dispatch_action(Box::new(gpui_component::input::Escape),cx);
        }).unwrap();
        Timer::after(Duration::from_millis(100)).await;
        view.update_in(cx, |app,_,_| {
            assert!(app.ocr_result.is_none());
        }).unwrap();
        temp.close().unwrap();
        view.update_in(cx, |_,_,cx| cx.quit()).unwrap();
    }

    pub fn editable(&self) -> bool {
        self.store.is_some() || self.writing_workspace
    }

    pub fn has_saved(&self) -> bool {
        self.edit_revision > 0
    }

    pub fn toggle_manage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editable() || self.saving || self.has_modal() { return; }
        self.managing = !self.managing;
        self.selection = Selection::default();
        self.message.clear();
        self.focus(window, cx);
        cx.notify();
    }

    pub fn add_paths(&mut self, paths: &[std::path::PathBuf], group: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_modal() || paths.is_empty() || self.saving { return; }
        if !self.editable() {
            self.message = "只读模式不能添加项目".into();
            cx.notify();
            return;
        }
        self.save_edit(Edit::DropPaths { group, paths: paths.to_vec() }, window, cx);
    }

    pub fn save_edit(&mut self, edit: Edit, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_change(Change::Edit(edit), window, cx);
    }

    pub fn restore_workspace(&mut self, data: Arc<Workspace>, win: &mut Window, cx: &mut Context<Self>) {
        if self.settings.is_some() && self.editable() && !self.saving {
            self.apply_change(Change::Restore(data),win,cx);
        }
    }

    pub fn undo_last(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_modal() { return; }
        if let Some(snapshot) = self.undo.clone() {
            self.apply_change(Change::Undo(snapshot), window, cx);
        }
    }

    fn apply_change(&mut self, change: Change, window: &mut Window, cx: &mut Context<Self>) {
        // Transfer ownership to the worker. A second edit cannot race the first.
        let restoring = matches!(change,Change::Restore(_));
        if self.saving || self.settings.is_some() != restoring { return; }
        let Some(mut store) = self.store.take() else { return; };
        let undoing = matches!(change, Change::Undo(_));
        let dropped = match &change { Change::Edit(Edit::DropPaths{paths,..}) => paths.len(), _ => 0 };
        let removing = matches!(change, Change::Edit(Edit::Remove(_) | Edit::BatchRemove(_) | Edit::RemoveGroup(_)));
        let stay_in_view = matches!(change, Change::Edit(Edit::Remove(_) | Edit::BatchRemove(_) | Edit::Reorder { .. }));
        let old = (self.data.clone(), self.group);
        let source = self.data.clone();
        self.saving = true;
        self.writing_workspace = true;
        self.message = "正在保存…".into();
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            let result = session::commit(&mut store, &source, change);
            (store, result)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (store, result) = job.await;
            let _ = this.update_in(cx, |this, win, cx| {
                this.store = Some(store);
                this.saving = false;
                this.writing_workspace = false;
                match result {
                    Ok((data, group)) => {
                        let added = data.items.len().saturating_sub(old.0.items.len());
                        this.adopt(data, win);
                        this.editor = None;
                        if restoring {
                            this.settings = None;
                            this.transfer = Default::default();
                            this.managing = false;
                        }
                        this.selection = Selection::default();
                        this.undo = (!undoing).then_some(old);
                        if stay_in_view {
                            // Removing from All or search must not jump to the source group.
                            this.rows = this.data.search(this.group, &this.query);
                            this.selected = None;
                            this.hovered = None;
                            this.heat.clear();
                            this.target = None;
                            this.focus(win,cx);
                        } else {
                            this.select_group(group, win, cx);
                        }
                        this.message = if undoing { "已撤销上一步".into() }
                            else if restoring { "工作区已恢复，可撤销上一步".into() }
                            else if removing { "已移除，原文件未删除".into() }
                            else if dropped > 0 { format!("已添加 {added} 项，跳过 {} 项", dropped.saturating_sub(added)) }
                            else { "已保存到 Rust 工作区".into() };
                    }
                    Err(error) => this.message = error,
                }
                cx.notify();
            });
        }).detach();
    }

    // A list index can change on every edit. Only preserve image IDs when the
    // underlying target and custom icon still match. Delayed Shell results can
    // never attach themselves to an unrelated item that inherited the index.
    fn adopt(&mut self, data: Arc<Workspace>, window: &mut Window) {
        let previous: HashMap<_, _> = self.data.items.iter().zip(&self.icon_ids)
            .map(|(item, &id)| ((&item.path, &item.icon), id)).collect();
        let mut counts = vec![0; data.groups.len()];
        let ids: Vec<_> = data.items.iter().map(|item| {
            counts[item.group] += 1;
            previous.get(&(&item.path, &item.icon)).copied().unwrap_or_else(|| {
                let new = self.next_icon_id;
                self.next_icon_id += 1;
                new
            })
        }).collect();
        let kept = ids.iter().copied().collect::<std::collections::HashSet<_>>();
        self.cache.retain(|id, (image, _)| {
            if kept.contains(id) { return true; }
            if let Some(image) = image.take() { let _ = window.drop_image(image); }
            false
        });
        self.icon_ids = ids;
        self.counts = counts;
        self.data = data;
        self.edit_revision += 1;
    }
}
