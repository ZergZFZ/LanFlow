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
        temp.close().unwrap();
        view.update_in(cx, |_,_,cx| cx.quit()).unwrap();
    }

    pub fn editable(&self) -> bool {
        self.store.is_some() || self.saving
    }

    pub fn has_saved(&self) -> bool {
        self.edit_revision > 0
    }

    pub fn toggle_manage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editable() || self.saving || self.editor.is_some() { return; }
        self.managing = !self.managing;
        self.message.clear();
        self.focus(window, cx);
        cx.notify();
    }

    pub fn add_paths(&mut self, paths: &[std::path::PathBuf], group: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.is_some() || paths.is_empty() || self.saving { return; }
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

    pub fn undo_last(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.is_some() { return; }
        if let Some(snapshot) = self.undo.clone() {
            self.apply_change(Change::Undo(snapshot), window, cx);
        }
    }

    fn apply_change(&mut self, change: Change, window: &mut Window, cx: &mut Context<Self>) {
        // Transfer ownership to the worker. A second edit cannot race the first.
        let Some(mut store) = self.store.take() else { return; };
        let undoing = matches!(change, Change::Undo(_));
        let dropped = match &change { Change::Edit(Edit::DropPaths{paths,..}) => paths.len(), _ => 0 };
        let removing = matches!(change, Change::Edit(Edit::Remove(_) | Edit::RemoveGroup(_)));
        let stay_in_view = matches!(change, Change::Edit(Edit::Remove(_)));
        let old = (self.data.clone(), self.group);
        let source = self.data.clone();
        self.saving = true;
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
                match result {
                    Ok((data, group)) => {
                        let added = data.items.len().saturating_sub(old.0.items.len());
                        this.adopt(data, win);
                        this.editor = None;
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
