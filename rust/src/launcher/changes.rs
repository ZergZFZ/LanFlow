use super::*;
use crate::session::{self, Change, RESTORE_COPY_STATUS};
use flickd_preview::workspace::{Edit, GroupDisposition};

mod groups_smoke;
mod sidebar_smoke;

fn assert_root_backdrop(app: &Launcher, cx: &App) -> f32 {
    use flickd_preview::platform::desktop::PanelEdge;
    // The frame owns the opaque interior. Root must leave corners transparent
    // when either DWM or GPU clipping owns the silhouette, even in solid mode.
    let expected = if app.panel_edge() == PanelEdge::Square { 1. } else { 0. };
    let alpha = gpui_component::Theme::global(cx).background.a;
    assert_eq!(alpha, expected);
    alpha
}

enum GroupDeletion {
    Empty,
    Move,
    RemoveEntries,
}

async fn saved(view: &WeakEntity<Launcher>, cx: &mut AsyncWindowContext) {
    for _ in 0..100 {
        Timer::after(Duration::from_millis(25)).await;
        if view.update_in(cx, |app, _, _| !app.saving).unwrap() {
            return;
        }
    }
    panic!("preview save timed out");
}

impl Launcher {
    pub(super) async fn smoke_edits(view: WeakEntity<Self>, cx: &mut AsyncWindowContext) {
        use crate::editor::Form;
        use std::path::Path;

        async fn settings(view: &WeakEntity<Launcher>, cx: &mut AsyncWindowContext) -> AsyncWindowContext {
            view.update_in(cx, |app, win, cx| app.open_settings(win, cx)).unwrap();
            for _ in 0..100 {
                Timer::after(Duration::from_millis(25)).await;
                if let Some(handle) = view.read_with(cx, |app, _| app.settings_window()).unwrap() {
                    assert!(handle != cx.window_handle());
                    return handle.update(cx, |_, win, cx| {
                        assert_eq!(cx.windows().len(), 2);
                        win.to_async(cx)
                    }).unwrap();
                }
            }
            panic!("independent settings window did not open");
        }

        view.read_with(cx, |app, cx| {
            use flickd_preview::platform::desktop::Backdrop;
            assert!(app.smoke && !app.shell.integrated && !app.startup);
            assert_eq!(app.prefs.hotkey, "Shift,Shift");
            assert_eq!(app.prefs.capture_binding(), Some("Alt,Alt"));
            assert_eq!(app.dark, app.prefs.dark); // The --light smoke intentionally overrides dark.
            assert!(app.prefs.glass && !app.prefs.blur);
            assert_eq!((app.prefs.accent, app.prefs.opacity), (0, 85));
            // The opt-in visual workflow intentionally forces a solid baseline.
            if std::env::var_os("FLICKD_SMOKE_VISUAL").is_none() {
                let backdrop = app.panel_backdrop();
                assert!(matches!(backdrop, Backdrop::Solid | Backdrop::Transparent));
                assert_root_backdrop(app, cx);
                let paint = app.panel_paint_probe().unwrap().get().expect("paint initial panel");
                let expected = if backdrop == Backdrop::Transparent { 0.85 } else { 1. };
                assert_eq!(paint.alpha, expected);
                eprintln!("initial appearance smoke ok: dark={} blue, backdrop={backdrop:?}, painted alpha={expected}", app.dark);
            }
        }).unwrap();

        Self::smoke_native_chrome_switches(&view, cx).await;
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
        let paths = [second.clone(), second.clone(), temp.path().join("不存在.txt")];
        view.update_in(cx, |app,win,cx| {
            assert!(app.smoke && !app.shell.integrated);
            app.store = Some(Store::open_in(batch.clone()).unwrap().0);
            app.shell.store = Some(Prefs::load(batch.clone()).unwrap().0);
            app.select_group(Some(0),win,cx);
            app.add_paths(&paths,Some(0),win,cx);
            assert!(app.has_modal() && !app.saving && app.rows.len() == 1);
        }).unwrap();
        Self::smoke_visual(&view, cx, "import").await;
        for _ in 0..100 {
            if view.update_in(cx, |app,_,_| app.import.as_ref().and_then(|r|r.ready_count())).unwrap() == Some(1) { break; }
            Timer::after(Duration::from_millis(25)).await;
        }
        view.update_in(cx, |app,win,cx| {
            assert_eq!(app.import.as_ref().and_then(|r|r.ready_count()), Some(1));
            assert_eq!(app.rows.len(), 1);
            app.confirm_import(win,cx);
        }).unwrap();
        saved(&view,cx).await;
        view.update_in(cx, |app,win,cx| {
            assert!(!app.has_modal());
            assert_eq!(app.message, "已添加 1 项，跳过 2 项");
            assert_eq!(app.rows.len(), 2);
            app.save_edit(Edit::Reorder { ids: vec![0], before: None },win,cx);
        }).unwrap();
        saved(&view,cx).await;
        view.update_in(cx, |app,win,cx| {
            assert_eq!(app.data.items[1].name,"工作记录");
            app.save_edit(Edit::AddGroup("目标".into()),win,cx);
        }).unwrap();
        saved(&view,cx).await;
        Self::smoke_editor_and_batch_keys(&view, cx).await;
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
        let mut dialog = settings(&view, cx).await;
        view.update_in(&mut dialog, |app,win,cx| {
            assert!(app.data.items.is_empty());
            assert!(!app.shell.integrated);
            app.smoke_shortcut_draft(win,cx);
        }).unwrap();
        assert!(!batch.join("preferences.json").exists(), "invalid save or reset wrote the isolated preferences");
        let owner_bounds = cx.update(|win, _| win.bounds()).unwrap();
        let initial = dialog.update(|win, _| win.bounds()).unwrap();
        let original = view.read_with(cx, |app, _| (app.prefs.clone(), app.glass_active)).unwrap();
        let main_enabled = |win: &Window| {
            let handle = HasWindowHandle::window_handle(win).unwrap();
            let RawWindowHandle::Win32(raw) = handle.as_raw() else { unreachable!() };
            unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(raw.hwnd.get() as _) != 0 }
        };
        assert!(!cx.update(|win, _| main_enabled(win)).unwrap());
        for page in 0..5 {
            view.update_in(&mut dialog, |app,win,cx| {
                let s = app.settings.as_mut().unwrap();
                let preview = (s.preview_palette().base, s.preview_opacity(cx), s.preview_layout(cx), s.preview_sidebar_width(cx));
                s.smoke_page(page, win);
                assert_eq!(preview, (s.preview_palette().base, s.preview_opacity(cx), s.preview_layout(cx), s.preview_sidebar_width(cx)));
                cx.notify();
            }).unwrap();
            Timer::after(Duration::from_millis(150)).await;
            if matches!(page, 0 | 2 | 3) {
                dialog.update(|win, cx| win.draw(cx).clear()).unwrap();
                view.update_in(&mut dialog, |app, win, cx| app.smoke_settings_frame(win, cx)).unwrap();
            }
            if matches!(page, 0 | 2) {
                Self::smoke_visual(&view, cx, if page == 0 { "settings" } else { "appearance" }).await;
            }
            if matches!(page,2 | 3) {
                view.update_in(&mut dialog, |app, win, _| app.settings.as_ref().unwrap().smoke_focus_slider(win)).unwrap();
                Timer::after(Duration::from_millis(90)).await;
                let (low, high) = if page == 2 { (35, 95) } else { (32, 64) };
                for (key, expected) in [("home", low), ("left", low), ("right", low + 1),
                    ("end", high), ("right", high), ("left", high - 1)] {
                    dialog.update(|win, cx| {
                        assert!(win.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx));
                    }).unwrap();
                    view.update_in(cx, |app, _, cx| {
                        let settings = app.settings.as_ref().unwrap();
                        let value = if page == 2 { settings.preview_opacity(cx) }
                            else { settings.preview_layout(cx).1 };
                        assert_eq!(value, expected, "slider page={page}, key={key}");
                        assert!(!app.saving);
                    }).unwrap();
                }
                eprintln!("slider smoke ok: page={page} keyboard preview and bounds {low}..={high}");
                if page == 3 { sidebar_smoke::keyboard(&view, cx, &mut dialog); }
                for open in [true,false] {
                    view.update_in(&mut dialog, |app,_,cx| app.place_settings(open, cx)).unwrap();
                    Timer::after(Duration::from_millis(100)).await;
                    let moved = dialog.update(|win, _| win.bounds()).unwrap();
                    assert_eq!(owner_bounds, cx.update(|win, _| win.bounds()).unwrap());
                    if open {
                        eprintln!("settings smoke: main={owner_bounds:?}, centered={initial:?}, aside={moved:?}");
                        assert!(moved.left() < owner_bounds.left() || moved.right() > owner_bounds.right()
                            || moved.top() < owner_bounds.top() || moved.bottom() > owner_bounds.bottom());
                        if page == 3 {
                            view.update_in(&mut dialog, |app, win, cx| app.smoke_settings_frame(win, cx)).unwrap();
                            Self::smoke_visual(&view, cx, "r5-layout").await;
                        }
                    } else { assert_eq!(moved, initial); }
                }
            }
        }
        Self::smoke_about(&view, &mut dialog).await;
        view.update_in(&mut dialog, |app,win,cx| {
            let s = app.settings.as_mut().unwrap();
            assert_eq!((s.preview_opacity(cx), s.preview_layout(cx).1), (94,63));
            s.smoke_page(2, win);
            // The shortcut reset above loads defaults, which may differ from
            // the --light session. Explicitly preview the opposite of the owner.
            s.smoke_solid_preview(!app.dark);
            app.preview_material(cx);
        }).unwrap();
        for page in [3, 0, 1, 4, 5, 2] {
            view.update_in(&mut dialog, |app, win, cx| {
                app.settings.as_mut().unwrap().smoke_page(page, win);
                assert!(!app.glass_active);
                assert_root_backdrop(app, cx);
                let s = app.settings.as_ref().unwrap();
                assert_eq!((s.preview_opacity(cx), s.preview_layout(cx).1), (94,63));
                assert_eq!(s.preview_sidebar_width(cx), sidebar_smoke::MAX_WIDTH);
                assert_eq!(s.preview_palette().accent, crate::panel::Palette::themed(!app.dark,2).accent);
                cx.notify();
            }).unwrap();
        }
        dialog.update(|win, cx| win.draw(cx).clear()).unwrap();
        view.update_in(&mut dialog, |app, win, cx| app.smoke_settings_frame(win, cx)).unwrap();
        view.update_in(&mut dialog, |app,win,cx| { app.show_ocr("预览".into(), win, cx); cx.notify(); }).unwrap();
        Timer::after(Duration::from_millis(120)).await;
        Self::smoke_ocr_controls(&view, &mut dialog);
        for reviewing in [true, false] {
            Timer::after(Duration::from_millis(120)).await;
            dialog.update(|win, cx| win.draw(cx).clear()).unwrap();
            view.update_in(&mut dialog, |app,win,cx| {
                assert_eq!(app.ocr_result.is_some(), reviewing);
                assert!(app.settings.is_some());
                app.smoke_settings_frame(win, cx);
                win.dispatch_action(Box::new(gpui_component::input::Escape),cx);
            }).unwrap();
        }
        Timer::after(Duration::from_millis(100)).await;
        view.update_in(cx, |app,win,cx| {
            assert!(!app.has_modal() && app.managing);
            assert_eq!(cx.windows().len(), 1);
            assert_eq!(app.prefs, original.0);
            assert_eq!(app.glass_active, original.1);
            assert!(main_enabled(win));
            assert!(app.input.read(cx).focus_handle(cx).is_focused(win));
            eprintln!("settings smoke ok: six consistent tabs, OCR resume, cancel, owner focus and material restored");
        }).unwrap();
        sidebar_smoke::assert_cancelled(&view, cx, &batch);
        let mut theme_dialog = settings(&view, cx).await;
        view.update_in(&mut theme_dialog, |app, _, cx| app.smoke_preview_native_theme(cx)).unwrap();
        Timer::after(Duration::from_millis(100)).await;
        assert!(view.read_with(cx, |app, _| app.settings.is_none()).unwrap());
        let mut dialog = settings(&view, cx).await;
        sidebar_smoke::set_width_for_save(&view, &mut dialog, sidebar_smoke::DEFAULT_WIDTH, sidebar_smoke::MIN_WIDTH);
        view.update_in(&mut dialog, |app,win,cx| app.save_settings_draft(win,cx)).unwrap();
        saved(&view,cx).await;
        sidebar_smoke::assert_saved(&view, cx, &batch, sidebar_smoke::MIN_WIDTH, 7);
        sidebar_smoke::minimum_resize(&view, cx, &batch).await;
        let mut dialog = settings(&view, cx).await;
        sidebar_smoke::set_width_for_save(&view, &mut dialog, sidebar_smoke::MIN_WIDTH, sidebar_smoke::MAX_WIDTH);
        view.update_in(&mut dialog, |app,win,cx| app.save_settings_draft(win,cx)).unwrap();
        saved(&view,cx).await;
        sidebar_smoke::assert_saved(&view, cx, &batch, sidebar_smoke::MAX_WIDTH, 5);
        let mut dialog = settings(&view, cx).await;
        sidebar_smoke::reset_then_cancel(&view, cx, &mut dialog, &batch);
        Timer::after(Duration::from_millis(100)).await;
        sidebar_smoke::assert_saved(&view, cx, &batch, sidebar_smoke::MAX_WIDTH, 5);
        view.update_in(cx, |app,win,cx| {
            assert!(!app.has_modal() && app.prefs.icon_size == 46 && !app.startup);
            assert_eq!(cx.windows().len(), 1);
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
        use flickd_preview::platform::desktop::Backdrop;
        for (glass,blur,opacity) in [(true,true,72),(true,false,60),(false,false,60)] {
            view.update_in(cx, |app,win,cx| {
                app.apply_settings(Prefs { glass,blur,opacity,..app.prefs.clone() },false,win,cx);
            }).unwrap();
            saved(&view,cx).await;
            Timer::after(Duration::from_millis(120)).await;
            view.update_in(cx, |app,_,cx| {
                assert_eq!((app.prefs.glass,app.prefs.blur,app.prefs.opacity),(glass,blur,opacity));
                let alpha = assert_root_backdrop(app, cx);
                let backdrop = app.panel_backdrop();
                assert_eq!(app.glass_active, backdrop != Backdrop::Solid);
                match backdrop {
                    Backdrop::Solid => {} // Eligible system features may still be unavailable.
                    Backdrop::Transparent => assert!(glass),
                    Backdrop::System | Backdrop::GpuiBlur => assert!(glass && blur),
                }
                app.smoke_corners();
                eprintln!("material smoke: dark={} glass={glass} blur={blur} opacity={opacity} backdrop={backdrop:?} root_alpha={alpha}", app.dark);
            }).unwrap();
            if glass && blur { sidebar_smoke::frosted_resize(&view, cx, &batch).await; }
        }
        let archive = temp.path().join("备份.json");
        crate::backup::export(&data,&archive).unwrap();
        let imported = Arc::new(crate::backup::preview(&archive).unwrap());
        // Use only the isolated workspace. While Settings is open, a stale
        // restore must keep both the active snapshot and the preceding undo.
        view.update_in(cx, |app,win,cx| {
            app.save_edit(Edit::AddGroup("回退测试".into()),win,cx);
        }).unwrap();
        saved(&view,cx).await;
        let (active, undo, group) = view.read_with(cx, |app, _| {
            (app.data.clone(), app.undo.clone().unwrap(), app.group)
        }).unwrap();
        let workspace_file = batch.join("workspace.json");
        let expected = std::fs::read(&workspace_file).unwrap();
        let restore_copies = || std::fs::read_dir(&batch).unwrap().filter_map(|entry| {
            let entry = entry.unwrap();
            entry.file_name().to_string_lossy().starts_with("workspace-before-restore-").then(|| entry.path())
        }).collect::<Vec<_>>();
        assert!(restore_copies().is_empty());
        let external = br#"{"groups":[]}"#;
        assert_ne!(expected.as_slice(), external);
        std::fs::write(&workspace_file, external).unwrap();

        let mut dialog = settings(&view, cx).await;
        let attempt = Arc::clone(&imported);
        view.update_in(&mut dialog, |app,win,cx| {
            app.settings.as_mut().unwrap().smoke_page(4, win);
            app.with_settings_owner(cx, move |app, main, cx| app.restore_workspace(attempt, main, cx));
        }).unwrap();
        saved(&view,cx).await;
        view.update_in(&mut dialog, |app,_,_| {
            assert!(app.settings.is_some() && app.editable());
            assert!(app.message.contains("文件已被其他程序修改"), "{}", app.message);
            assert!(Arc::ptr_eq(&app.data, &active));
            assert_eq!(app.group, group);
            let current_undo = app.undo.as_ref().unwrap();
            assert!(Arc::ptr_eq(&current_undo.0, &undo.0));
            assert_eq!(current_undo.1, undo.1);
        }).unwrap();
        assert_eq!(std::fs::read(&workspace_file).unwrap(), external);
        assert!(restore_copies().is_empty());
        std::fs::write(&workspace_file, &expected).unwrap();
        view.update_in(&mut dialog, |app,_,cx| {
            app.with_settings_owner(cx, move |app, main, cx| app.restore_workspace(imported, main, cx));
        }).unwrap();
        saved(&view,cx).await;
        let copies = restore_copies();
        let [copy] = copies.as_slice() else { panic!("one restore copy expected: {copies:?}") };
        assert_eq!(std::fs::read(copy).unwrap(), expected);
        assert_eq!(crate::backup::preview(copy).unwrap().groups, active.groups);
        view.update_in(cx, |app,win,cx| {
            assert!(!app.has_modal() && app.undo.is_some());
            assert_eq!(app.counts,[1]);
            assert_eq!(app.prefs.accent,2);
            assert!(app.message.starts_with(RESTORE_COPY_STATUS));
            assert!(app.message.ends_with(copy.to_str().unwrap()));
            app.undo_last(win,cx);
        }).unwrap();
        saved(&view,cx).await;
        assert_eq!(restore_copies(), copies); // Undo does not create a second copy.
        let (_,bytes) = Store::open_in(batch.clone()).unwrap();
        let reloaded = Workspace::from_bytes(&bytes.unwrap(),&batch).unwrap();
        assert_eq!(reloaded.search(Some(1),""),[0,1]);
        assert_eq!(reloaded.groups.last().map(String::as_str), Some("回退测试"));
        assert_eq!(crate::backup::preview(&archive).unwrap().items.len(),1);
        eprintln!("backup smoke ok: conflict keeps old undo, retry archives exact bytes, undo and reopen keep the copy");
        view.update_in(cx, |app,win,cx| {
            app.show_ocr("FlickD\nOCR".into(),win,cx);
            cx.notify();
        }).unwrap();
        Timer::after(Duration::from_millis(160)).await;
        Self::smoke_ocr_controls(&view, cx);
        view.update_in(cx, |app,win,cx| {
            assert!(app.has_modal());
            win.dispatch_action(Box::new(gpui_component::input::Escape),cx);
        }).unwrap();
        Timer::after(Duration::from_millis(100)).await;
        view.update_in(cx, |app,_,_| {
            assert!(app.ocr_result.is_none());
        }).unwrap();
        groups_smoke::run(&view, cx, temp.path()).await;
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
        let dropped = match &change {
            Change::Edit(Edit::DropPaths { paths, .. }) => self.import.as_ref().map_or(paths.len(), |review| review.total()),
            _ => 0,
        };
        let group_deletion = match &change {
            Change::Edit(Edit::RemoveGroup(group)) => Some((*group, GroupDeletion::Empty)),
            Change::Edit(Edit::DeleteGroup { group, disposition }) => Some((*group, match disposition {
                GroupDisposition::MoveTo(_) | GroupDisposition::MoveToNew(_) => GroupDeletion::Move,
                GroupDisposition::RemoveItems => GroupDeletion::RemoveEntries,
            })),
            _ => None,
        };
        let removing = matches!(change, Change::Edit(Edit::Remove(_) | Edit::BatchRemove(_)));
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
                    Ok(((data, group), backup)) => {
                        let added = data.items.len().saturating_sub(old.0.items.len());
                        let deleted_group = group_deletion.map(|(source, disposition)| {
                            let name = &old.0.groups[source];
                            let count = this.counts[source];
                            let message = match disposition {
                                GroupDeletion::Empty => format!("已删除空分组“{name}”"),
                                GroupDeletion::Move => {
                                    let target = &data.groups[group.expect("group move returns a destination")];
                                    format!("已删除分组“{name}”，{count} 项已移至“{target}”")
                                }
                                GroupDeletion::RemoveEntries => {
                                    format!("已删除分组“{name}”，已移除 {count} 个入口，原文件未删除")
                                }
                            };
                            // Context-menu commands can target an unselected group. A
                            // surviving selection follows the same group, not its old index.
                            let selection = old.1.and_then(|selected| match selected.cmp(&source) {
                                std::cmp::Ordering::Less => Some(selected),
                                std::cmp::Ordering::Equal => group,
                                std::cmp::Ordering::Greater => Some(selected - 1),
                            });
                            (selection, message)
                        });
                        this.adopt(data, win);
                        this.editor = None;
                        this.import = None;
                        if restoring {
                            this.finish_settings(win, cx);
                            this.managing = false;
                        }
                        this.selection = Selection::default();
                        this.undo = (!undoing).then_some(old);
                        if let Some((selection, _)) = &deleted_group {
                            this.group = *selection;
                            this.filter(this.query.clone(), cx);
                            this.focus(win, cx);
                        } else if stay_in_view {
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
                            else if let Some(path) = backup { format!("{RESTORE_COPY_STATUS}{}", path.display()) }
                            else if restoring { "工作区已恢复，可撤销上一步".into() }
                            else if let Some((_, message)) = deleted_group { message }
                            else if removing { "已移除，原文件未删除".into() }
                            else if dropped > 0 { format!("已添加 {added} 项，跳过 {} 项", dropped.saturating_sub(added)) }
                            else { "已保存".into() };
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
        self.failed_launch = None;
        self.counts = counts;
        self.data = data;
        self.edit_revision += 1;
    }
}
